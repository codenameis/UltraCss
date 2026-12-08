use crate::calc_linear::LinearCalc;
use crate::color::Rgba8;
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

/// Length unit code for relative dimensions deferred until cascade/layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum RelLengthUnit {
    Rem = 0,
    Em = 1,
    Vw = 2,
    Vh = 3,
    Ch = 4,
    Rch = 5,
    Ex = 6,
    Rex = 7,
    Ic = 8,
    Ric = 9,
    Cap = 10,
    Rcap = 11,
    Lh = 12,
    Rlh = 13,
    Vmin = 14,
    Vmax = 15,
    Cqw = 16,
    Cqh = 17,
    Cqi = 18,
    Cqb = 19,
    Cqmin = 20,
    Cqmax = 21,
}

impl RelLengthUnit {
    #[inline(always)]
    pub const fn from_u16(v: u16) -> Self {
        match v {
            0 => Self::Rem,
            1 => Self::Em,
            2 => Self::Vw,
            3 => Self::Vh,
            4 => Self::Ch,
            5 => Self::Rch,
            6 => Self::Ex,
            7 => Self::Rex,
            8 => Self::Ic,
            9 => Self::Ric,
            10 => Self::Cap,
            11 => Self::Rcap,
            12 => Self::Lh,
            13 => Self::Rlh,
            14 => Self::Vmin,
            15 => Self::Vmax,
            16 => Self::Cqw,
            17 => Self::Cqh,
            18 => Self::Cqi,
            19 => Self::Cqb,
            20 => Self::Cqmin,
            _ => Self::Cqmax,
        }
    }

    #[inline]
    pub fn from_str_unit(unit: &str) -> Option<Self> {
        let bytes = unit.as_bytes();
        if bytes.len() < 2 || bytes.len() > 6 {
            return None;
        }
        let mut low = [0u8; 6];
        for (dst, &src) in low.iter_mut().zip(bytes.iter()) {
            if !src.is_ascii() {
                return None;
            }
            *dst = src.to_ascii_lowercase();
        }
        match &low[..bytes.len()] {
            b"rem" => Some(Self::Rem),
            b"em" => Some(Self::Em),
            b"vw" | b"svw" | b"lvw" | b"dvw" => Some(Self::Vw),
            b"vh" | b"svh" | b"lvh" | b"dvh" => Some(Self::Vh),
            b"vmin" | b"svmin" | b"lvmin" | b"dvmin" => Some(Self::Vmin),
            b"vmax" | b"svmax" | b"lvmax" | b"dvmax" => Some(Self::Vmax),
            b"ch" => Some(Self::Ch),
            b"rch" => Some(Self::Rch),
            b"ex" => Some(Self::Ex),
            b"rex" => Some(Self::Rex),
            b"ic" => Some(Self::Ic),
            b"ric" => Some(Self::Ric),
            b"cap" => Some(Self::Cap),
            b"rcap" => Some(Self::Rcap),
            b"lh" => Some(Self::Lh),
            b"rlh" => Some(Self::Rlh),
            b"cqw" => Some(Self::Cqw),
            b"cqh" => Some(Self::Cqh),
            b"cqi" => Some(Self::Cqi),
            b"cqb" => Some(Self::Cqb),
            b"cqmin" => Some(Self::Cqmin),
            b"cqmax" => Some(Self::Cqmax),
            _ => None,
        }
    }

    #[inline(always)]
    pub const fn is_root_font_relative(self) -> bool {
        matches!(
            self,
            Self::Rem | Self::Rch | Self::Rex | Self::Ric | Self::Rcap | Self::Rlh
        )
    }

    #[inline(always)]
    pub const fn is_container_relative(self) -> bool {
        matches!(
            self,
            Self::Cqw | Self::Cqh | Self::Cqi | Self::Cqb | Self::Cqmin | Self::Cqmax
        )
    }
}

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

/// Contiguous `u32` bytecode pool storing all declarations with zero per-declaration heap allocs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PoolCheckpoint {
    pub words: usize,
    pub text: usize,
    pub linear_calcs: usize,
}

#[derive(Clone, Debug, Default)]
pub struct DeclarationPool {
    pub(crate) words: Vec<u32>,
    pub(crate) text: Vec<u8>,
    pub(crate) linear_calcs: Vec<LinearCalc>,
}

impl DeclarationPool {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn words(&self) -> &[u32] {
        &self.words
    }

    #[inline]
    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    #[inline]
    pub(crate) fn checkpoint(&self) -> PoolCheckpoint {
        PoolCheckpoint {
            words: self.words.len(),
            text: self.text.len(),
            linear_calcs: self.linear_calcs.len(),
        }
    }

    #[inline]
    pub(crate) fn rollback(&mut self, cp: PoolCheckpoint) {
        self.words.truncate(cp.words);
        self.text.truncate(cp.text);
        self.linear_calcs.truncate(cp.linear_calcs);
    }

    #[inline]
    pub fn clear(&mut self) {
        self.words.clear();
        self.text.clear();
        self.linear_calcs.clear();
    }

    pub fn push_text(&mut self, s: &str) -> (u32, u16) {
        let trimmed = s.trim();
        let bytes = trimmed.as_bytes();
        // Fast check against tail reuse if identical or simple append
        let off = u32::try_from(self.text.len()).unwrap_or(u32::MAX);
        let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
        self.text.extend_from_slice(&bytes[..len as usize]);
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

    pub fn push_f32(&mut self, prop: PropertyId, important: bool, tag: ValueTag, payload: u16, val: f32) {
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
        self.words.push(pack_header(prop, important, ValueTag::ColorRgba, 0));
        self.words.push(rgba.0);
    }

    pub fn push_i32(&mut self, prop: PropertyId, important: bool, v: i32) {
        self.words.push(pack_header(prop, important, ValueTag::Integer, 0));
        self.words.push(v as u32);
    }

    pub fn push_ratio(&mut self, prop: PropertyId, important: bool, a: f32, b: f32) {
        self.words.push(pack_header(prop, important, ValueTag::Ratio, 0));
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
            | ValueTag::LinearCalc => 2,
        }
    }

    /// Returns the raw bytecode slice for `block`.
    #[inline]
    pub fn block_slice(&self, block: DeclBlock) -> &[u32] {
        let start = block.word_start as usize;
        let end = start.saturating_add(block.word_len as usize).min(self.words.len());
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
        let extra = self.slice.get(self.cursor + 1..self.cursor + wlen).unwrap_or(&[]);
        self.cursor += wlen;
        Some((prop, imp, tag, payload, extra))
    }
}
