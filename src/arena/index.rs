pub(crate) use crate::hash_index::{BucketIndex, hash_bytes, hash_u32_slice, hash_u64_pair};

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
