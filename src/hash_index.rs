use crate::mem_report::vec_bytes;

const BUCKET_EMPTY: u32 = u32::MAX;
const INITIAL_BUCKETS: usize = 16;

/// Flat open-addressed hash-bucket index backed purely by `Vec` (zero `HashMap`/SipHash overhead).
#[derive(Clone, Debug, Default)]
pub(crate) struct BucketIndex {
    buckets: Vec<u32>,
    fingerprints: Vec<u32>,
    next: Vec<u32>,
}

impl BucketIndex {
    #[inline]
    pub(crate) fn find(&self, hash: u64, mut eq: impl FnMut(u32) -> bool) -> Option<u32> {
        if self.buckets.is_empty() {
            return None;
        }
        let fp = hash as u32;
        let slot = (hash as usize) & (self.buckets.len() - 1);
        let mut cur = *self.buckets.get(slot)?;
        while cur != BUCKET_EMPTY {
            if self.fingerprints.get(cur as usize).copied() == Some(fp) && eq(cur) {
                return Some(cur);
            }
            cur = *self.next.get(cur as usize).unwrap_or(&BUCKET_EMPTY);
        }
        None
    }

    #[inline]
    pub(crate) fn push(&mut self, hash: u64, id: u32) {
        let idx = id as usize;
        let needed_len = self.fingerprints.len().max(idx + 1);
        if self.buckets.is_empty() {
            self.buckets.resize(INITIAL_BUCKETS, BUCKET_EMPTY);
        } else if needed_len * 4 >= self.buckets.len() * 3 {
            let target = needed_len.saturating_mul(2).max(self.buckets.len() * 2);
            self.rehash(target);
        }
        if idx >= self.fingerprints.len() {
            self.fingerprints.resize(idx + 1, 0);
            self.next.resize(idx + 1, BUCKET_EMPTY);
        }
        self.fingerprints[idx] = hash as u32;
        let slot = (hash as usize) & (self.buckets.len() - 1);
        let prev = self.buckets[slot];
        self.next[idx] = prev;
        self.buckets[slot] = id;
    }

    pub(crate) fn rehash(&mut self, new_cap: usize) {
        let cap = new_cap.max(INITIAL_BUCKETS).next_power_of_two();
        self.buckets.clear();
        self.buckets.resize(cap, BUCKET_EMPTY);
        let mask = cap - 1;
        for (id, &fp) in self.fingerprints.iter().enumerate() {
            let slot = (fp as usize) & mask;
            self.next[id] = self.buckets[slot];
            self.buckets[slot] = id as u32;
        }
    }

    #[inline]
    pub(crate) fn shrink_to_fit(&mut self) {
        self.buckets.shrink_to_fit();
        self.fingerprints.shrink_to_fit();
        self.next.shrink_to_fit();
    }

    #[inline]
    pub(crate) fn heap_bytes(&self) -> usize {
        vec_bytes(&self.buckets)
            .saturating_add(vec_bytes(&self.fingerprints))
            .saturating_add(vec_bytes(&self.next))
    }
}

const SECRET0: u64 = 0xA076_1D64_78BD_642F;
const SECRET1: u64 = 0xE703_7ED1_A0B4_28DB;
const SECRET2: u64 = 0x8EBC_6AF0_9C88_C6E3;
const SECRET3: u64 = 0x5899_65CC_7537_4CC3;

#[inline(always)]
fn mum(a: u64, b: u64) -> u64 {
    let r = u128::from(a) * u128::from(b);
    (r as u64) ^ ((r >> 64) as u64)
}

#[inline]
pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let len = bytes.len() as u64;
    let mut seed = SECRET0 ^ len.wrapping_mul(SECRET1);
    let (chunks, rem) = bytes.as_chunks::<8>();
    for &arr in chunks {
        let w = u64::from_le_bytes(arr);
        seed = mum(seed ^ w, SECRET2);
    }
    let tail = if rem.is_empty() {
        0u64
    } else {
        let mut buf = [0u8; 8];
        buf[..rem.len()].copy_from_slice(rem);
        u64::from_le_bytes(buf)
    };
    hash_u64_pair(seed ^ tail ^ SECRET0, len ^ SECRET3)
}

#[inline]
pub(crate) fn hash_u32_slice(slice: &[u32]) -> u64 {
    let len = slice.len() as u64;
    let mut seed = SECRET0 ^ len.wrapping_mul(SECRET1);
    let (chunks, rem) = slice.as_chunks::<2>();
    for &[lo, hi] in chunks {
        let w = u64::from(lo) | (u64::from(hi) << 32);
        seed = mum(seed ^ w, SECRET2);
    }
    let tail = rem.first().copied().map_or(0u64, u64::from);
    hash_u64_pair(seed ^ tail ^ SECRET0, len ^ SECRET3)
}

#[inline]
pub(crate) fn hash_u64_pair(a: u64, b: u64) -> u64 {
    let mut z = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.rotate_left(32);
    z ^= z >> 30;
    z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z ^= z >> 27;
    z = z.wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    z
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_avalanche_bias_below_threshold() {
        let mut flipped_bits_a: u64 = 0;
        let mut flipped_bits_b: u64 = 0;
        let total_bits = 256u64 * 64 * 64;

        for i in 0..256u64 {
            let a = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA076_1D64_78BD_642F;
            let b = i.wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ 0xE703_7ED1_A0B4_28DB;
            let base = hash_u64_pair(a, b);
            for bit in 0..64 {
                let mask = 1u64 << bit;
                flipped_bits_a += u64::from((base ^ hash_u64_pair(a ^ mask, b)).count_ones());
                flipped_bits_b += u64::from((base ^ hash_u64_pair(a, b ^ mask)).count_ones());
            }
        }

        let rate_a = flipped_bits_a as f64 / total_bits as f64;
        let rate_b = flipped_bits_b as f64 / total_bits as f64;
        assert!(
            (0.48..=0.52).contains(&rate_a),
            "avalanche rate for `a` out of range: {rate_a}"
        );
        assert!(
            (0.48..=0.52).contains(&rate_b),
            "avalanche rate for `b` out of range: {rate_b}"
        );
    }

    #[test]
    fn hash_bytes_distinct_for_prefix_lengths() {
        let buf = [0u8; 17];
        let mut seen = Vec::with_capacity(18);
        for len in 0..=17 {
            let h = hash_bytes(&buf[..len]);
            assert!(
                !seen.contains(&h),
                "duplicate hash {h:#x} for zero-prefix length {len}"
            );
            seen.push(h);
        }

        let mut patterned = [0u8; 17];
        for (i, byte) in patterned.iter_mut().enumerate() {
            *byte = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
        let mut seen_pat = Vec::with_capacity(18);
        for len in 0..=17 {
            let h = hash_bytes(&patterned[..len]);
            assert!(
                !seen_pat.contains(&h),
                "duplicate hash {h:#x} for patterned-prefix length {len}"
            );
            seen_pat.push(h);
        }
    }
}
