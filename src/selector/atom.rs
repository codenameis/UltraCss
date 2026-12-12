use crate::hash_index::{BucketIndex, hash_bytes};
use crate::mem_report::vec_bytes;

/// High-bit tag identifying host-local DOM atoms absent from the frozen CSS `Stylesheet`.
/// Host-local atoms never match any rule in a stylesheet while preserving exact tag identity
/// for `:nth-of-type`, `*-of-type`, and `AncestorChainId`.
pub const HOST_LOCAL_ATOM_BIT: u32 = 0x8000_0000;

const INLINE_LOWER_BUF: usize = 128;

/// Returns `true` when `atom` belongs to the host DOM namespace rather than a stylesheet's `AtomTable`.
#[inline(always)]
pub const fn is_host_local_atom(atom: u32) -> bool {
    (atom & HOST_LOCAL_ATOM_BIT) != 0
}

/// Compact single-slab interning table mapping strings to dense `u32` atoms (`1..N`, `0` = empty)
/// backed by an open-addressed [`BucketIndex`] with zero per-atom heap allocations or `HashMap`.
#[derive(Clone, Debug)]
pub struct AtomTable {
    bytes: Vec<u8>,
    spans: Vec<(u32, u16)>,
    index: BucketIndex,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AtomTable>();
};

impl Default for AtomTable {
    fn default() -> Self {
        Self::new()
    }
}

impl AtomTable {
    pub fn new() -> Self {
        let mut t = Self {
            bytes: Vec::with_capacity(2048),
            spans: Vec::with_capacity(256),
            index: BucketIndex::default(),
        };
        t.spans.push((0, 0));
        t.index.push(hash_bytes(&[]), 0);
        t
    }

    /// Number of interned atoms including reserved empty atom `0`.
    #[inline]
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.spans.len() <= 1
    }

    pub fn intern(&mut self, s: &str) -> u32 {
        let raw = s.as_bytes();
        let len = raw.len().min(u16::MAX as usize);
        let slice = &raw[..len];
        let h = hash_bytes(slice);
        if let Some(hit) = self.index.find(h, |idx| {
            self.spans.get(idx as usize).is_some_and(|&(off, l)| {
                usize::from(l) == len
                    && self.bytes.get(off as usize..off as usize + len) == Some(slice)
            })
        }) {
            return hit;
        }
        let off = u32::try_from(self.bytes.len()).unwrap_or(u32::MAX);
        self.bytes.extend_from_slice(slice);
        let id = u32::try_from(self.spans.len()).unwrap_or(0) & !HOST_LOCAL_ATOM_BIT;
        self.spans.push((off, len as u16));
        self.index.push(h, id);
        id
    }

    pub fn intern_lower(&mut self, s: &str) -> u32 {
        if s.bytes().all(|b| !b.is_ascii_uppercase()) {
            return self.intern(s);
        }
        let raw = s.as_bytes();
        if raw.len() <= INLINE_LOWER_BUF {
            let mut buf = [0u8; INLINE_LOWER_BUF];
            for (dst, &b) in buf[..raw.len()].iter_mut().zip(raw.iter()) {
                *dst = b.to_ascii_lowercase();
            }
            if let Ok(low) = core::str::from_utf8(&buf[..raw.len()]) {
                return self.intern(low);
            }
        }
        self.intern(&s.to_ascii_lowercase())
    }

    #[inline]
    pub fn get_id(&self, s: &str) -> Option<u32> {
        let raw = s.as_bytes();
        let h = hash_bytes(raw);
        self.index.find(h, |idx| {
            self.spans.get(idx as usize).is_some_and(|&(off, len)| {
                usize::from(len) == raw.len()
                    && self
                        .bytes
                        .get(off as usize..off as usize + usize::from(len))
                        == Some(raw)
            })
        })
    }

    #[inline]
    pub fn resolve(&self, atom: u32) -> &str {
        if is_host_local_atom(atom) {
            return "";
        }
        let Some(&(off, len)) = self.spans.get(atom as usize) else {
            return "";
        };
        let start = off as usize;
        let end = start.saturating_add(usize::from(len));
        let slice = self.bytes.get(start..end).unwrap_or(&[]);
        core::str::from_utf8(slice).unwrap_or("")
    }

    #[inline]
    pub(crate) fn heap_bytes(&self) -> usize {
        vec_bytes(&self.bytes)
            .saturating_add(vec_bytes(&self.spans))
            .saturating_add(self.index.heap_bytes())
    }
}
