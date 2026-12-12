use crate::calc_linear::LinearCalc;
use crate::color::Rgba8;
use crate::mem_report::vec_bytes;
use crate::registry::PropertyId;

/// Value tag encoded in bits 16..21 of a bytecode header word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ValueTag {
    CssWide = 0,
    Keyword = 1,
    InlinePxHalf = 2,
    LengthF32 = 3,
    LengthUnit = 4,
    Percentage = 5,
    Number = 6,
    Integer = 7,
    ColorRgba = 8,
    CurrentColor = 9,
    Auto = 10,
    NoneVal = 11,
    Normal = 12,
    AngleDeg = 13,
    TimeMs = 14,
    Ratio = 15,
    VarSlice = 16,
    RawSlice = 17,
    LinearCalc = 18,
    PendingShorthand = 19,
}

impl ValueTag {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::CssWide,
            1 => Self::Keyword,
            2 => Self::InlinePxHalf,
            3 => Self::LengthF32,
            4 => Self::LengthUnit,
            5 => Self::Percentage,
            6 => Self::Number,
            7 => Self::Integer,
            8 => Self::ColorRgba,
            9 => Self::CurrentColor,
            10 => Self::Auto,
            11 => Self::NoneVal,
            12 => Self::Normal,
            13 => Self::AngleDeg,
            14 => Self::TimeMs,
            15 => Self::Ratio,
            16 => Self::VarSlice,
            17 => Self::RawSlice,
            18 => Self::LinearCalc,
            19 => Self::PendingShorthand,
            _ => Self::RawSlice,
        }
    }
}

/// CSS-wide keyword identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum CssWide {
    Inherit = 0,
    Initial = 1,
    Unset = 2,
    Revert = 3,
    RevertLayer = 4,
}

impl CssWide {
    #[inline(always)]
    pub const fn from_u16(v: u16) -> Self {
        match v {
            0 => Self::Inherit,
            1 => Self::Initial,
            2 => Self::Unset,
            3 => Self::Revert,
            _ => Self::RevertLayer,
        }
    }
}

const INLINE_PX_SCALE: f32 = 2.0;
const INLINE_PX_MIN: f32 = -16000.0;
const INLINE_PX_MAX: f32 = 16000.0;
const INLINE_PX_ROUND_EPSILON: f32 = 1e-4;

pub use crate::tokenizer::RelLengthUnit;

/// Packs header `[prop_id: 10 | important: 1 | value_tag: 5 | payload: 16]`.
#[inline(always)]
pub const fn pack_header(prop: PropertyId, important: bool, tag: ValueTag, payload: u16) -> u32 {
    let pid = (prop.0 as u32) & 0x03FF;
    let imp = if important { 1u32 } else { 0u32 };
    let vt = (tag as u32) & 0x1F;
    (pid << 22) | (imp << 21) | (vt << 16) | (payload as u32)
}

#[inline(always)]
pub const fn unpack_header(word: u32) -> (PropertyId, bool, ValueTag, u16) {
    let pid = PropertyId(((word >> 22) & 0x03FF) as u16);
    let imp = ((word >> 21) & 1) != 0;
    let tag = ValueTag::from_u8(((word >> 16) & 0x1F) as u8);
    let payload = (word & 0xFFFF) as u16;
    (pid, imp, tag, payload)
}

/// Range `(word_start, word_len)` inside [`DeclarationPool`] representing one CSS declaration block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DeclBlock {
    pub word_start: u32,
    pub word_len: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingShorthandEntry {
    pub shorthand_id: u16,
    pub text_len: u16,
    pub text_off: u32,
}

/// Contiguous `u32` bytecode pool storing all declarations with zero per-declaration heap allocs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PoolCheckpoint {
    pub words: usize,
    pub text: usize,
    pub linear_calcs: usize,
    pub pending_shorthands: usize,
}

#[derive(Clone, Debug, Default)]
pub struct DeclarationPool {
    pub words: Vec<u32>,
    pub(crate) text: Vec<u8>,
    pub(crate) linear_calcs: Vec<LinearCalc>,
    pub(crate) pending_shorthands: Vec<PendingShorthandEntry>,
}

impl DeclarationPool {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    #[inline]
    pub(crate) fn heap_bytes(&self) -> usize {
        vec_bytes(&self.words)
            .saturating_add(vec_bytes(&self.text))
            .saturating_add(vec_bytes(&self.linear_calcs))
            .saturating_add(vec_bytes(&self.pending_shorthands))
    }

    #[inline]
    pub(crate) fn checkpoint(&self) -> PoolCheckpoint {
        PoolCheckpoint {
            words: self.words.len(),
            text: self.text.len(),
            linear_calcs: self.linear_calcs.len(),
            pending_shorthands: self.pending_shorthands.len(),
        }
    }

    #[inline]
    pub(crate) fn rollback(&mut self, cp: PoolCheckpoint) {
        self.words.truncate(cp.words);
        self.text.truncate(cp.text);
        self.linear_calcs.truncate(cp.linear_calcs);
        self.pending_shorthands.truncate(cp.pending_shorthands);
    }

    #[inline]
    pub fn clear(&mut self) {
        self.words.clear();
        self.text.clear();
        self.linear_calcs.clear();
        self.pending_shorthands.clear();
    }

    pub(crate) fn push_text_checked(&mut self, s: &str) -> (u32, u16, bool) {
        let trimmed = s.trim();
        let max_len = u16::MAX as usize;
        let truncated = trimmed.len() > max_len;
        let mut cap = trimmed.len().min(max_len);
        while cap > 0 && !trimmed.is_char_boundary(cap) {
            cap -= 1;
        }
        let bytes = &trimmed.as_bytes()[..cap];
        let off = u32::try_from(self.text.len()).unwrap_or(u32::MAX);
        self.text.extend_from_slice(bytes);
        (off, cap as u16, truncated)
    }

    pub fn push_text(&mut self, s: &str) -> (u32, u16) {
        let (off, len, _) = self.push_text_checked(s);
        (off, len)
    }

    #[inline(always)]
    pub fn text_slice(&self, off: u32, len: u16) -> &str {
        let s = off as usize;
        let e = s.saturating_add(len as usize);
        let slice = self.text.get(s..e).unwrap_or(&[]);
        core::str::from_utf8(slice).unwrap_or("")
    }

    pub fn push_simple(&mut self, prop: PropertyId, important: bool, tag: ValueTag, payload: u16) {
        self.words.push(pack_header(prop, important, tag, payload));
    }

    pub fn push_f32(
        &mut self,
        prop: PropertyId,
        important: bool,
        tag: ValueTag,
        payload: u16,
        val: f32,
    ) {
        self.words.push(pack_header(prop, important, tag, payload));
        self.words.push(val.to_bits());
    }

    pub fn push_px(&mut self, prop: PropertyId, important: bool, px: f32) {
        let scaled = px * INLINE_PX_SCALE;
        if px.is_finite()
            && (INLINE_PX_MIN..=INLINE_PX_MAX).contains(&px)
            && (scaled - scaled.round()).abs() < INLINE_PX_ROUND_EPSILON
        {
            let fixed = scaled.round() as i16 as u16;
            self.push_simple(prop, important, ValueTag::InlinePxHalf, fixed);
        } else {
            self.push_f32(prop, important, ValueTag::LengthF32, 0, px);
        }
    }

    pub fn push_color(&mut self, prop: PropertyId, important: bool, rgba: Rgba8) {
        self.words
            .push(pack_header(prop, important, ValueTag::ColorRgba, 0));
        self.words.push(rgba.0);
    }

    pub fn push_i32(&mut self, prop: PropertyId, important: bool, v: i32) {
        self.words
            .push(pack_header(prop, important, ValueTag::Integer, 0));
        self.words.push(v as u32);
    }

    pub fn push_ratio(&mut self, prop: PropertyId, important: bool, a: f32, b: f32) {
        self.words
            .push(pack_header(prop, important, ValueTag::Ratio, 0));
        self.words.push(a.to_bits());
        self.words.push(b.to_bits());
    }

    pub fn push_text_ref(&mut self, prop: PropertyId, important: bool, tag: ValueTag, s: &str) {
        let (off, len) = self.push_text(s);
        self.words.push(pack_header(prop, important, tag, len));
        self.words.push(off);
    }

    #[inline]
    pub(crate) fn push_linear_calc(&mut self, prop: PropertyId, important: bool, lc: LinearCalc) {
        let idx = u32::try_from(self.linear_calcs.len()).unwrap_or(u32::MAX);
        self.linear_calcs.push(lc);
        self.words
            .push(pack_header(prop, important, ValueTag::LinearCalc, 0));
        self.words.push(idx);
    }

    #[inline(always)]
    pub fn linear_calc(&self, idx: u32) -> Option<LinearCalc> {
        self.linear_calcs.get(idx as usize).copied()
    }

    pub(crate) fn push_pending_shorthand_entry(&mut self, shorthand_id: u16, s: &str) -> u32 {
        let (text_off, text_len) = self.push_text(s);
        let idx = u32::try_from(self.pending_shorthands.len()).unwrap_or(u32::MAX);
        self.pending_shorthands.push(PendingShorthandEntry {
            shorthand_id,
            text_len,
            text_off,
        });
        idx
    }

    #[inline]
    pub(crate) fn push_pending_shorthand(
        &mut self,
        prop: PropertyId,
        important: bool,
        pending_idx: u32,
    ) {
        self.words
            .push(pack_header(prop, important, ValueTag::PendingShorthand, 0));
        self.words.push(pending_idx);
    }

    #[inline(always)]
    pub fn pending_shorthand(&self, idx: u32) -> Option<PendingShorthandEntry> {
        self.pending_shorthands.get(idx as usize).copied()
    }

    /// Number of words occupied by the instruction starting at `cursor`.
    #[inline(always)]
    pub fn instruction_word_len(tag: ValueTag) -> usize {
        match tag {
            ValueTag::CssWide
            | ValueTag::Keyword
            | ValueTag::InlinePxHalf
            | ValueTag::CurrentColor
            | ValueTag::Auto
            | ValueTag::NoneVal
            | ValueTag::Normal => 1,
            ValueTag::Ratio => 3,
            ValueTag::LengthF32
            | ValueTag::LengthUnit
            | ValueTag::Percentage
            | ValueTag::Number
            | ValueTag::Integer
            | ValueTag::ColorRgba
            | ValueTag::AngleDeg
            | ValueTag::TimeMs
            | ValueTag::VarSlice
            | ValueTag::RawSlice
            | ValueTag::LinearCalc
            | ValueTag::PendingShorthand => 2,
        }
    }

    /// Returns the raw bytecode slice for `block`.
    #[inline]
    pub fn block_slice(&self, block: DeclBlock) -> &[u32] {
        let start = block.word_start as usize;
        let end = start
            .saturating_add(block.word_len as usize)
            .min(self.words.len());
        self.words.get(start..end).unwrap_or(&[])
    }

    /// Iterates `(prop_id, important, tag, payload, extra_words)` across `block`.
    pub fn iter_block<'a>(
        &'a self,
        block: DeclBlock,
    ) -> impl Iterator<Item = (PropertyId, bool, ValueTag, u16, &'a [u32])> + 'a {
        let slice = self.block_slice(block);
        BlockIter { slice, cursor: 0 }
    }
}

struct BlockIter<'a> {
    slice: &'a [u32],
    cursor: usize,
}

impl<'a> Iterator for BlockIter<'a> {
    type Item = (PropertyId, bool, ValueTag, u16, &'a [u32]);

    fn next(&mut self) -> Option<Self::Item> {
        let &header = self.slice.get(self.cursor)?;
        let (prop, imp, tag, payload) = unpack_header(header);
        let wlen = DeclarationPool::instruction_word_len(tag);
        let extra = self
            .slice
            .get(self.cursor + 1..self.cursor + wlen)
            .unwrap_or(&[]);
        self.cursor += wlen;
        Some((prop, imp, tag, payload, extra))
    }
}
