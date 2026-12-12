use crate::hash_index::{BucketIndex, hash_bytes};
use crate::mem_report::vec_bytes;

/// Layer order reserved for unlayered declarations within an origin (`13` bits max).
pub const UNLAYERED_LAYER: u16 = 0x1FFF;
const SPEC_COMPONENT_MAX: u32 = 255;

/// CSS Cascade Origin levels ordered from lowest to highest normal priority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CascadeOrigin {
    UserAgent = 0,
    User = 1,
    #[default]
    Author = 2,
}

/// Packs `(a_id, b_class, c_type)` specificity into 24 bits.
#[inline(always)]
pub const fn pack_specificity(id: u32, class: u32, typ: u32) -> u32 {
    let a = if id > SPEC_COMPONENT_MAX {
        SPEC_COMPONENT_MAX
    } else {
        id
    };
    let b = if class > SPEC_COMPONENT_MAX {
        SPEC_COMPONENT_MAX
    } else {
        class
    };
    let c = if typ > SPEC_COMPONENT_MAX {
        SPEC_COMPONENT_MAX
    } else {
        typ
    };
    (a << 16) | (b << 8) | c
}

/// Packs `[important: 1 | eff_origin: 2 | eff_layer: 13 | specificity: 24 | source_order: 24]` into `u64`.
#[inline(always)]
pub const fn pack_cascade_key_with_origin(
    important: bool,
    origin: CascadeOrigin,
    layer_order: u16,
    specificity: u32,
    source_order: u32,
) -> u64 {
    let imp_bit = if important { 1u64 } else { 0u64 };
    let raw_origin = origin as u64;
    let eff_origin = if important {
        3u64 - raw_origin
    } else {
        raw_origin
    };
    let layer = (layer_order & UNLAYERED_LAYER) as u64;
    let eff_layer = if important {
        (UNLAYERED_LAYER as u64) - layer
    } else {
        layer
    };
    let spec = (specificity as u64) & 0x00FF_FFFF;
    let src = (source_order as u64) & 0x00FF_FFFF;
    (imp_bit << 63) | (eff_origin << 61) | (eff_layer << 48) | (spec << 24) | src
}

/// Packs Author-origin cascade key.
#[inline(always)]
pub const fn pack_cascade_key(
    important: bool,
    layer_order: u16,
    specificity: u32,
    source_order: u32,
) -> u64 {
    pack_cascade_key_with_origin(
        important,
        CascadeOrigin::Author,
        layer_order,
        specificity,
        source_order,
    )
}

/// Number of generated pseudo-element slots tracked in [`StyleArena`] and [`Stylesheet`].
pub const PSEUDO_ELEMENT_SLOTS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PseudoElement {
    None = 0,
    Before = 1,
    After = 2,
    Placeholder = 3,
    Selection = 4,
    Backdrop = 5,
}

impl PseudoElement {
    /// All generated / styled pseudo-element kinds in canonical slot order.
    pub const ALL_GENERATED: [Self; PSEUDO_ELEMENT_SLOTS] = [
        Self::Before,
        Self::After,
        Self::Placeholder,
        Self::Selection,
        Self::Backdrop,
    ];

    /// Maps a generated pseudo-element kind to its dense `0..5` array slot.
    #[inline(always)]
    pub const fn slot_index(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Before => Some(0),
            Self::After => Some(1),
            Self::Placeholder => Some(2),
            Self::Selection => Some(3),
            Self::Backdrop => Some(4),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Combinator {
    #[default]
    None = 0,
    Descendant = 1,
    Child = 2,
    NextSibling = 3,
    SubsequentSibling = 4,
}

impl Combinator {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Descendant,
            2 => Self::Child,
            3 => Self::NextSibling,
            4 => Self::SubsequentSibling,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AttrOp {
    Exists = 0,
    Equals = 1,
    Includes = 2,
    DashMatch = 3,
    Prefix = 4,
    Suffix = 5,
    Substring = 6,
}

impl AttrOp {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Equals,
            2 => Self::Includes,
            3 => Self::DashMatch,
            4 => Self::Prefix,
            5 => Self::Suffix,
            6 => Self::Substring,
            _ => Self::Exists,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum OpTag {
    Universal = 0,
    Tag = 1,
    Id = 2,
    Class = 3,
    Attr = 4,
    PseudoFlag = 5,
    Root = 6,
    Empty = 7,
    FirstChild = 8,
    LastChild = 9,
    OnlyChild = 10,
    FirstOfType = 11,
    LastOfType = 12,
    OnlyOfType = 13,
    NthChild = 14,
    NthOfType = 15,
    Lang = 16,
    Dir = 17,
    Enabled = 18,
    Link = 19,
    AnyLink = 20,
    Visited = 21,
    Host = 22,
    Has = 23,
    Is = 24,
    Where = 25,
    Not = 26,
    Scope = 27,
    Unsupported = 28,
    HostFn = 29,
    NthChildOf = 30,
}

impl OpTag {
    #[inline(always)]
    pub(crate) const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Universal,
            1 => Self::Tag,
            2 => Self::Id,
            3 => Self::Class,
            4 => Self::Attr,
            5 => Self::PseudoFlag,
            6 => Self::Root,
            7 => Self::Empty,
            8 => Self::FirstChild,
            9 => Self::LastChild,
            10 => Self::OnlyChild,
            11 => Self::FirstOfType,
            12 => Self::LastOfType,
            13 => Self::OnlyOfType,
            14 => Self::NthChild,
            15 => Self::NthOfType,
            16 => Self::Lang,
            17 => Self::Dir,
            18 => Self::Enabled,
            19 => Self::Link,
            20 => Self::AnyLink,
            21 => Self::Visited,
            22 => Self::Host,
            23 => Self::Has,
            24 => Self::Is,
            25 => Self::Where,
            26 => Self::Not,
            27 => Self::Scope,
            29 => Self::HostFn,
            30 => Self::NthChildOf,
            _ => Self::Unsupported,
        }
    }

    #[inline(always)]
    pub(crate) const fn word_len(self) -> usize {
        match self {
            Self::NthChildOf => 4,
            Self::Attr | Self::NthChild | Self::NthOfType => 3,
            Self::Tag
            | Self::Id
            | Self::Class
            | Self::Lang
            | Self::Has
            | Self::Is
            | Self::Where
            | Self::Not
            | Self::HostFn => 2,
            _ => 1,
        }
    }
}

/// Zero-alloc decoded selector instruction yielded when scanning a compound slice inside [`SelectorPool`].
#[derive(Clone, Copy, Debug)]
pub enum SimpleOp<'a> {
    Universal,
    Tag(u32),
    Id(u32),
    Class(u32),
    Attr {
        name: u32,
        op: AttrOp,
        value: &'a str,
        case_insensitive: bool,
    },
    PseudoFlag(u32),
    Root,
    Empty,
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    OnlyOfType,
    NthChild {
        a: i32,
        b: i32,
        from_end: bool,
    },
    NthChildOf {
        a: i32,
        b: i32,
        from_end: bool,
        list: &'a [Selector],
    },
    NthOfType {
        a: i32,
        b: i32,
        from_end: bool,
    },
    Lang(&'a str),
    Dir(bool),
    Enabled,
    Link,
    AnyLink,
    Visited,
    Host,
    HostFn(&'a [Selector]),
    Has(&'a [Selector]),
    Is(&'a [Selector]),
    Where(&'a [Selector]),
    Not(&'a [Selector]),
    Scope,
    Unsupported,
}

/// Fixed 32-byte `Copy` selector descriptor indexing flat compiled bytecode inside [`SelectorPool`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selector {
    pub required_bloom: u128,
    pub word_start: u32,
    pub specificity: u32,
    pub word_len: u16,
    pub compound_count: u8,
    pub pseudo_element: PseudoElement,
    pub leftmost_combinator: Combinator,
    pub uses_structural: bool,
    pub valid: bool,
}

/// Contiguous bytecode arena storing all compiled selectors with zero per-rule heap allocations.
#[derive(Clone, Debug, Default)]
pub struct SelectorPool {
    pub(crate) words: Vec<u32>,
    pub(crate) strings: Vec<u8>,
    pub(crate) str_spans: Vec<(u32, u16)>,
    pub(crate) str_index: BucketIndex,
    pub(crate) sub_selectors: Vec<Selector>,
    pub(crate) sub_lists: Vec<(u32, u16)>,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SelectorPool>();
};

impl SelectorPool {
    pub fn new() -> Self {
        let mut p = Self::default();
        p.intern_str("");
        p
    }

    pub(crate) fn intern_str(&mut self, s: &str) -> u32 {
        let raw = s.as_bytes();
        let len = raw.len().min(u16::MAX as usize);
        let slice = &raw[..len];
        let h = hash_bytes(slice);
        if let Some(hit) = self.str_index.find(h, |idx| {
            self.str_spans.get(idx as usize).is_some_and(|&(off, l)| {
                usize::from(l) == len
                    && self.strings.get(off as usize..off as usize + len) == Some(slice)
            })
        }) {
            return hit;
        }
        let off = u32::try_from(self.strings.len()).unwrap_or(u32::MAX);
        self.strings.extend_from_slice(slice);
        let id = self.str_spans.len() as u32;
        self.str_spans.push((off, len as u16));
        self.str_index.push(h, id);
        id
    }

    #[inline]
    pub fn get_str(&self, id: u32) -> &str {
        let Some(&(off, len)) = self.str_spans.get(id as usize) else {
            return "";
        };
        let s = off as usize;
        let e = s.saturating_add(usize::from(len));
        let slice = self.strings.get(s..e).unwrap_or(&[]);
        core::str::from_utf8(slice).unwrap_or("")
    }

    pub(crate) fn push_sub_list(&mut self, sels: &[Selector]) -> u32 {
        let start = self.sub_selectors.len() as u32;
        let len = sels.len().min(u16::MAX as usize) as u16;
        self.sub_selectors.extend_from_slice(&sels[..len as usize]);
        let id = self.sub_lists.len() as u32;
        self.sub_lists.push((start, len));
        id
    }

    #[inline]
    pub fn sub_list(&self, list_id: u32) -> &[Selector] {
        let Some(&(start, len)) = self.sub_lists.get(list_id as usize) else {
            return &[];
        };
        let s = start as usize;
        let e = s.saturating_add(usize::from(len));
        self.sub_selectors.get(s..e).unwrap_or(&[])
    }

    #[inline]
    pub fn selector_words(&self, sel: &Selector) -> &[u32] {
        let s = sel.word_start as usize;
        let e = s.saturating_add(usize::from(sel.word_len));
        self.words.get(s..e).unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn heap_bytes(&self) -> usize {
        vec_bytes(&self.words)
            .saturating_add(vec_bytes(&self.strings))
            .saturating_add(vec_bytes(&self.str_spans))
            .saturating_add(self.str_index.heap_bytes())
            .saturating_add(vec_bytes(&self.sub_selectors))
            .saturating_add(vec_bytes(&self.sub_lists))
    }

    #[inline]
    pub fn iter_compounds<'a>(&'a self, sel: &Selector) -> CompoundIter<'a> {
        CompoundIter {
            pool: self,
            words: self.selector_words(sel),
            cursor: 0,
        }
    }

    #[inline]
    pub(crate) fn decode_op<'a>(
        &'a self,
        words: &[u32],
        pos: usize,
    ) -> Option<(SimpleOp<'a>, usize)> {
        let hdr = *words.get(pos)?;
        let tag = OpTag::from_u8((hdr & 0xFF) as u8);
        let flags = ((hdr >> 8) & 0xFF) as u8;
        let payload16 = (hdr >> 16) as u16;
        let step = tag.word_len();
        if pos + step > words.len() {
            return None;
        }
        let op = match tag {
            OpTag::Universal => SimpleOp::Universal,
            OpTag::Tag => SimpleOp::Tag(words[pos + 1]),
            OpTag::Id => SimpleOp::Id(words[pos + 1]),
            OpTag::Class => SimpleOp::Class(words[pos + 1]),
            OpTag::Attr => SimpleOp::Attr {
                name: words[pos + 1],
                op: AttrOp::from_u8(flags),
                value: self.get_str(words[pos + 2]),
                case_insensitive: payload16 != 0,
            },
            OpTag::PseudoFlag => SimpleOp::PseudoFlag(1u32 << (flags & 31)),
            OpTag::Root => SimpleOp::Root,
            OpTag::Empty => SimpleOp::Empty,
            OpTag::FirstChild => SimpleOp::FirstChild,
            OpTag::LastChild => SimpleOp::LastChild,
            OpTag::OnlyChild => SimpleOp::OnlyChild,
            OpTag::FirstOfType => SimpleOp::FirstOfType,
            OpTag::LastOfType => SimpleOp::LastOfType,
            OpTag::OnlyOfType => SimpleOp::OnlyOfType,
            OpTag::NthChild => SimpleOp::NthChild {
                a: words[pos + 1] as i32,
                b: words[pos + 2] as i32,
                from_end: flags != 0,
            },
            OpTag::NthChildOf => SimpleOp::NthChildOf {
                a: words[pos + 1] as i32,
                b: words[pos + 2] as i32,
                from_end: flags != 0,
                list: self.sub_list(words[pos + 3]),
            },
            OpTag::NthOfType => SimpleOp::NthOfType {
                a: words[pos + 1] as i32,
                b: words[pos + 2] as i32,
                from_end: flags != 0,
            },
            OpTag::Lang => SimpleOp::Lang(self.get_str(words[pos + 1])),
            OpTag::Dir => SimpleOp::Dir(flags != 0),
            OpTag::Enabled => SimpleOp::Enabled,
            OpTag::Link => SimpleOp::Link,
            OpTag::AnyLink => SimpleOp::AnyLink,
            OpTag::Visited => SimpleOp::Visited,
            OpTag::Host => SimpleOp::Host,
            OpTag::HostFn => SimpleOp::HostFn(self.sub_list(words[pos + 1])),
            OpTag::Has => SimpleOp::Has(self.sub_list(words[pos + 1])),
            OpTag::Is => SimpleOp::Is(self.sub_list(words[pos + 1])),
            OpTag::Where => SimpleOp::Where(self.sub_list(words[pos + 1])),
            OpTag::Not => SimpleOp::Not(self.sub_list(words[pos + 1])),
            OpTag::Scope => SimpleOp::Scope,
            OpTag::Unsupported => SimpleOp::Unsupported,
        };
        Some((op, step))
    }
}

#[inline(always)]
pub(crate) fn pack_compound_header(comb: Combinator, total_words: u16) -> u32 {
    u32::from(comb as u8) | (u32::from(total_words) << 16)
}

#[inline(always)]
pub(crate) fn pack_op_header(tag: OpTag, flags: u8, payload16: u16) -> u32 {
    u32::from(tag as u8) | (u32::from(flags) << 8) | (u32::from(payload16) << 16)
}

/// Zero-alloc compound slice view decoded from [`SelectorPool`].
#[derive(Clone, Copy)]
pub struct CompoundView<'a> {
    pub pool: &'a SelectorPool,
    pub combinator_to_left: Combinator,
    pub parts_words: &'a [u32],
}

impl<'a> CompoundView<'a> {
    #[inline]
    pub fn iter_parts(self) -> PartsIter<'a> {
        PartsIter {
            pool: self.pool,
            words: self.parts_words,
            pos: 0,
        }
    }
}

pub struct CompoundIter<'a> {
    pool: &'a SelectorPool,
    words: &'a [u32],
    cursor: usize,
}

impl<'a> Iterator for CompoundIter<'a> {
    type Item = CompoundView<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let &hdr = self.words.get(self.cursor)?;
        let comb = Combinator::from_u8((hdr & 0xFF) as u8);
        let total = ((hdr >> 16) as usize).max(1);
        let end = (self.cursor + total).min(self.words.len());
        let parts_words = self.words.get(self.cursor + 1..end).unwrap_or(&[]);
        self.cursor = end;
        Some(CompoundView {
            pool: self.pool,
            combinator_to_left: comb,
            parts_words,
        })
    }
}

pub struct PartsIter<'a> {
    pool: &'a SelectorPool,
    words: &'a [u32],
    pos: usize,
}

impl<'a> Iterator for PartsIter<'a> {
    type Item = SimpleOp<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (op, step) = self.pool.decode_op(self.words, self.pos)?;
        self.pos += step;
        Some(op)
    }
}
