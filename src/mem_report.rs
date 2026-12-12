/// Breakdown of heap allocations grouped by named subsystem or field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryBreakdown {
    pub entries: Vec<(&'static str, usize)>,
}

impl MemoryBreakdown {
    /// Sums all reported heap byte counts across [`Self::entries`].
    pub fn total(&self) -> usize {
        self.entries.iter().map(|(_, b)| *b).sum()
    }
}

/// Returns the heap buffer size in bytes reserved by `v`.
#[inline]
pub(crate) fn vec_bytes<T>(v: &Vec<T>) -> usize {
    v.capacity().saturating_mul(core::mem::size_of::<T>())
}

/// Returns the heap buffer size in bytes reserved by `s`.
#[inline]
pub(crate) fn string_bytes(s: &String) -> usize {
    s.capacity()
}
