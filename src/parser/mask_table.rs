use crate::hash_index::{BucketIndex, hash_u64_pair};
use crate::mem_report::vec_bytes;

static ZERO_MASK: [u64; 8] = [0u64; 8];

#[inline]
fn hash_mask(m: &[u64; 8]) -> u64 {
    let mut h = hash_u64_pair(m[0], m[1]);
    h = hash_u64_pair(h ^ m[2], m[3]);
    h = hash_u64_pair(h ^ m[4], m[5]);
    hash_u64_pair(h ^ m[6], m[7])
}

/// Deduplicated table of 512-bit rule property bitmasks (`[u64; 8]`).
#[derive(Clone, Debug)]
pub(crate) struct MaskTable {
    masks: Vec<[u64; 8]>,
    index: BucketIndex,
}

impl Default for MaskTable {
    fn default() -> Self {
        Self::new()
    }
}

impl MaskTable {
    pub(crate) fn new() -> Self {
        let mut index = BucketIndex::default();
        index.push(hash_mask(&ZERO_MASK), 0);
        Self {
            masks: vec![ZERO_MASK],
            index,
        }
    }

    pub(crate) fn intern(&mut self, m: [u64; 8]) -> u32 {
        if m == ZERO_MASK {
            return 0;
        }
        let h = hash_mask(&m);
        if let Some(hit) = self
            .index
            .find(h, |id| self.masks.get(id as usize) == Some(&m))
        {
            return hit;
        }
        let Ok(id) = u32::try_from(self.masks.len()) else {
            return 0;
        };
        self.masks.push(m);
        self.index.push(h, id);
        id
    }

    #[inline]
    pub(crate) fn get(&self, id: u32) -> &[u64; 8] {
        self.masks.get(id as usize).unwrap_or(&ZERO_MASK)
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        vec_bytes(&self.masks).saturating_add(self.index.heap_bytes())
    }
}
