const BUCKET_EMPTY: u32 = u32::MAX;
const INITIAL_BUCKETS: usize = 16;

/// Flat open-addressed hash-bucket index backed purely by `Vec` (zero `HashMap`/SipHash overhead).
#[derive(Clone, Debug, Default)]
pub(crate) struct BucketIndex {
    buckets: Vec<u32>,
    hashes: Vec<u64>,
    next: Vec<u32>,
}

impl BucketIndex {
    #[inline]
    pub(crate) fn find(&self, hash: u64, mut eq: impl FnMut(u32) -> bool) -> Option<u32> {
        if self.buckets.is_empty() {
            return None;
        }
        let slot = (hash as usize) & (self.buckets.len() - 1);
        let mut cur = *self.buckets.get(slot)?;
        while cur != BUCKET_EMPTY {
            if self.hashes.get(cur as usize).copied() == Some(hash) && eq(cur) {
                return Some(cur);
            }
            cur = *self.next.get(cur as usize).unwrap_or(&BUCKET_EMPTY);
        }
        None
    }

    #[inline]
    pub(crate) fn push(&mut self, hash: u64, id: u32) {
        let idx = id as usize;
        let needed_len = self.hashes.len().max(idx + 1);
        if self.buckets.is_empty() {
            self.buckets.resize(INITIAL_BUCKETS, BUCKET_EMPTY);
        } else if needed_len * 4 >= self.buckets.len() * 3 {
            let target = needed_len.saturating_mul(2).max(self.buckets.len() * 2);
            self.rehash(target);
        }
        if idx >= self.hashes.len() {
            self.hashes.resize(idx + 1, 0);
            self.next.resize(idx + 1, BUCKET_EMPTY);
        }
        self.hashes[idx] = hash;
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
        for (id, &h) in self.hashes.iter().enumerate() {
            let slot = (h as usize) & mask;
            self.next[id] = self.buckets[slot];
            self.buckets[slot] = id as u32;
        }
    }

    #[inline]
    pub(crate) fn shrink_to_fit(&mut self) {
        self.buckets.shrink_to_fit();
        self.hashes.shrink_to_fit();
        self.next.shrink_to_fit();
    }
}

const FNV_OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01B3;
const GOLDEN_MIX: u64 = 0x9E37_79B9_7F4A_7C15;

#[inline]
pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET_BASIS;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

#[inline]
pub(crate) fn hash_u32_slice(slice: &[u32]) -> u64 {
    let mut h = FNV_OFFSET_BASIS;
    for &w in slice {
        h ^= u64::from(w);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

#[inline]
pub(crate) fn hash_u64_pair(a: u64, b: u64) -> u64 {
    let mut h = a.wrapping_mul(GOLDEN_MIX);
    h ^= b.rotate_left(17);
    h.wrapping_mul(FNV_PRIME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rehash_across_many_entries_has_no_cycles() {
        let mut idx = BucketIndex::default();
        for i in 0..256u32 {
            let key = format!("entry-{i}");
            let h = hash_bytes(key.as_bytes());
            assert_eq!(idx.find(h, |existing| existing == i), None);
            idx.push(h, i);
        }
        for i in 0..256u32 {
            let key = format!("entry-{i}");
            let h = hash_bytes(key.as_bytes());
            assert_eq!(idx.find(h, |existing| existing == i), Some(i));
        }
        let miss_h = hash_bytes(b"definitely-missing");
        assert_eq!(idx.find(miss_h, |_| true), None);
    }
}
