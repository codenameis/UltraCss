use crate::calc::CalcContext;
use crate::color::{CssColor, Rgba8};
use crate::hash_index::hash_u64_pair;
use crate::i18n::logical::WritingModeKey;
use crate::registry::{
    DESCRIPTORS, FLAG_INHERITED, HOT_INH_KW_WORDS, HOT_INH_SCALAR_COUNT, HOT_NON_INH_KW_WORDS,
    HOT_NON_INH_SCALAR_COUNT, PropertyDescriptor, PropertyId, SG_HOT_INH_I18N, SG_HOT_INH_SCALAR,
    SG_HOT_NON_INH_SCALAR, i18n_bits, initial_value_str,
};
use crate::values::{
    COLOR_SCHEME_HAS_DARK, COLOR_SCHEME_HAS_LIGHT, ComputedValue, parse_computed_value,
};

pub(crate) const COLOR_SCHEME_SHIFT: u32 = 27;
pub(crate) const COLOR_SCHEME_MASK: u32 = 0b111 << COLOR_SCHEME_SHIFT;
const KIND_NIBBLE_MASK: u64 = 0xF;
const KINDS_PER_U64: usize = 16;
const BITS_PER_KIND: usize = 4;
const BITS_PER_U64: usize = u64::BITS as usize;

pub(crate) const KIND_INITIAL_KW: u8 = 0;
pub(crate) const KIND_LENGTH_PX: u8 = 1;
pub(crate) const KIND_PCT: u8 = 2;
pub(crate) const KIND_NUMBER: u8 = 3;
pub(crate) const KIND_INTEGER: u8 = 4;
pub(crate) const KIND_COLOR_RGBA: u8 = 5;
pub(crate) const KIND_CURRENT_COLOR: u8 = 6;
pub(crate) const KIND_AUTO_NONE_NORM: u8 = 7;
pub(crate) const KIND_LENGTH_PCT: u8 = 8;

#[inline(always)]
pub(crate) fn get_scalar_kind(words: &[u64], slot: usize) -> u8 {
    let word_idx = slot / KINDS_PER_U64;
    let shift = (slot % KINDS_PER_U64) * BITS_PER_KIND;
    ((words.get(word_idx).copied().unwrap_or(0) >> shift) & KIND_NIBBLE_MASK) as u8
}

#[inline(always)]
pub(crate) fn set_scalar_kind(words: &mut [u64], slot: usize, kind: u8) {
    let word_idx = slot / KINDS_PER_U64;
    let shift = (slot % KINDS_PER_U64) * BITS_PER_KIND;
    let k = u64::from(kind) & KIND_NIBBLE_MASK;
    if let Some(w) = words.get_mut(word_idx) {
        *w = (*w & !(KIND_NIBBLE_MASK << shift)) | (k << shift);
    }
}

#[inline(always)]
fn read_kw_bits(words: &[u64], desc: &PropertyDescriptor) -> u16 {
    let off = desc.bit_offset as usize;
    let bw = desc.bit_width as usize;
    let word = off / BITS_PER_U64;
    let shift = off % BITS_PER_U64;
    let mask = (1u64 << bw) - 1;
    let w0 = words.get(word).copied().unwrap_or(0);
    let lo = (w0 >> shift) & mask;
    if shift + bw <= BITS_PER_U64 {
        lo as u16
    } else {
        let spill = shift + bw - BITS_PER_U64;
        let w1 = words.get(word + 1).copied().unwrap_or(0);
        let hi = (w1 & ((1u64 << spill) - 1)) << (BITS_PER_U64 - shift);
        (lo | hi) as u16
    }
}

#[inline(always)]
fn write_kw_bits(words: &mut [u64], desc: &PropertyDescriptor, val: u16) {
    let off = desc.bit_offset as usize;
    let bw = desc.bit_width as usize;
    let word = off / BITS_PER_U64;
    let shift = off % BITS_PER_U64;
    let mask = (1u64 << bw) - 1;
    let v = u64::from(val) & mask;
    if let Some(w0) = words.get_mut(word) {
        *w0 = (*w0 & !(mask << shift)) | (v << shift);
    }
    if shift + bw > BITS_PER_U64
        && let Some(w1) = words.get_mut(word + 1)
    {
        let spill = shift + bw - BITS_PER_U64;
        let spill_mask = (1u64 << spill) - 1;
        *w1 = (*w1 & !spill_mask) | (v >> (BITS_PER_U64 - shift));
    }
}

#[inline(always)]
fn read_i18n_field(bits: u32, desc: &PropertyDescriptor) -> u16 {
    let mask = (1u32 << desc.bit_width) - 1;
    ((bits >> desc.bit_offset) & mask) as u16
}

#[inline(always)]
fn write_i18n_field(bits: &mut u32, desc: &PropertyDescriptor, val: u16) {
    let mask = (1u32 << desc.bit_width) - 1;
    let v = u32::from(val) & mask;
    *bits = (*bits & !(mask << desc.bit_offset)) | (v << desc.bit_offset);
}

/// Deduplicated hot inherited style record with 27-bit i18n pack, shared `cold_inh_id`,
/// interned `effective_lang` / `font-family`, and tight `[u64; HOT_INH_KW_WORDS]` bitfield.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotInherited {
    pub(crate) keywords: [u64; HOT_INH_KW_WORDS],
    pub(crate) scalars: [u32; HOT_INH_SCALAR_COUNT],
    pub(crate) scalar_kinds: [u64; HOT_INH_SCALAR_COUNT.div_ceil(KINDS_PER_U64)],
    pub(crate) i18n_bits: u32,
    pub(crate) cold_inh_id: u16,
    pub(crate) cold_active_mask: u16,
    pub(crate) effective_lang_str_id: u32,
    pub(crate) font_family_slice_id: u32,
    pub(crate) custom_env_id: u32,
    pub(crate) cold_pool_offset: u32,
}

impl Default for HotInherited {
    fn default() -> Self {
        let mut s = Self {
            keywords: [0; HOT_INH_KW_WORDS],
            scalars: [0; HOT_INH_SCALAR_COUNT],
            scalar_kinds: [0; HOT_INH_SCALAR_COUNT.div_ceil(KINDS_PER_U64)],
            i18n_bits: 0,
            cold_inh_id: 0,
            cold_active_mask: 0,
            effective_lang_str_id: 0,
            font_family_slice_id: 0,
            custom_env_id: 0,
            cold_pool_offset: 0,
        };
        let ctx = CalcContext::default();
        for (pid_raw, desc) in DESCRIPTORS.iter().enumerate() {
            if (desc.flags & FLAG_INHERITED) == 0 {
                continue;
            }
            let pid = PropertyId(pid_raw as u16);
            if desc.storage_group == SG_HOT_INH_SCALAR
                && let Some(cv) = parse_computed_value(
                    desc,
                    initial_value_str(pid),
                    &ctx,
                    Rgba8::BLACK,
                    &mut |_| 0,
                )
            {
                s.set_scalar(desc.bit_width as usize, cv);
            }
        }
        s
    }
}

impl HotInherited {
    #[inline(always)]
    pub fn get_keyword(&self, desc: &PropertyDescriptor) -> u16 {
        if desc.storage_group == SG_HOT_INH_I18N {
            read_i18n_field(self.i18n_bits, desc)
        } else {
            read_kw_bits(&self.keywords, desc)
        }
    }

    #[inline(always)]
    pub fn set_keyword(&mut self, desc: &PropertyDescriptor, val: u16) {
        if desc.storage_group == SG_HOT_INH_I18N {
            write_i18n_field(&mut self.i18n_bits, desc, val);
        } else {
            write_kw_bits(&mut self.keywords, desc, val);
        }
    }

    #[inline(always)]
    pub fn get_scalar(&self, slot: usize) -> Option<ComputedValue> {
        let kind = get_scalar_kind(&self.scalar_kinds, slot);
        let raw = *self.scalars.get(slot)?;
        decode_scalar(kind, raw)
    }

    #[inline(always)]
    pub fn set_scalar(&mut self, slot: usize, val: ComputedValue) {
        if let Some((kind, raw)) = encode_scalar(val)
            && let Some(dst) = self.scalars.get_mut(slot)
        {
            *dst = raw;
            set_scalar_kind(&mut self.scalar_kinds, slot, kind);
        }
    }

    /// Returns the compact 4-bit [`WritingModeKey`] derived from packed `writing-mode` + `direction`.
    #[inline(always)]
    pub fn writing_mode_key(&self) -> WritingModeKey {
        let wm_mask = (1u32 << i18n_bits::WRITING_MODE_WIDTH) - 1;
        let wm = ((self.i18n_bits >> i18n_bits::WRITING_MODE_SHIFT) & wm_mask) as u8;
        let dir_mask = (1u32 << i18n_bits::DIRECTION_WIDTH) - 1;
        let rtl = ((self.i18n_bits >> i18n_bits::DIRECTION_SHIFT) & dir_mask) != 0;
        WritingModeKey::from_mode_dir(wm, rtl)
    }

    #[inline(always)]
    pub fn i18n_bits(&self) -> u32 {
        self.i18n_bits
    }

    #[inline(always)]
    pub fn color_scheme_flags(&self) -> u8 {
        ((self.i18n_bits >> COLOR_SCHEME_SHIFT) & 0b111) as u8
    }

    #[inline(always)]
    pub(crate) fn set_color_scheme_flags(&mut self, flags: u8) {
        let f = u32::from(flags) & 0b111;
        self.i18n_bits = (self.i18n_bits & !COLOR_SCHEME_MASK) | (f << COLOR_SCHEME_SHIFT);
    }

    #[inline(always)]
    pub fn used_dark(&self, prefers_dark: bool) -> bool {
        let flags = self.color_scheme_flags();
        let has_light = (flags & COLOR_SCHEME_HAS_LIGHT) != 0;
        let has_dark = (flags & COLOR_SCHEME_HAS_DARK) != 0;
        if has_light == has_dark {
            prefers_dark
        } else {
            has_dark
        }
    }
}

/// Deduplicated hot non-inherited style record (`[u64; HOT_NON_INH_KW_WORDS]` + scalars + POPCNT mask).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotNonInherited {
    pub(crate) keywords: [u64; HOT_NON_INH_KW_WORDS],
    pub(crate) scalars: [u32; HOT_NON_INH_SCALAR_COUNT],
    pub(crate) scalar_kinds: [u64; HOT_NON_INH_SCALAR_COUNT.div_ceil(KINDS_PER_U64)],
    pub(crate) cold_active_mask: u16,
    pub(crate) cold_pool_offset: u32,
}

impl Default for HotNonInherited {
    fn default() -> Self {
        let mut s = Self {
            keywords: [0; HOT_NON_INH_KW_WORDS],
            scalars: [0; HOT_NON_INH_SCALAR_COUNT],
            scalar_kinds: [0; HOT_NON_INH_SCALAR_COUNT.div_ceil(KINDS_PER_U64)],
            cold_active_mask: 0,
            cold_pool_offset: 0,
        };
        let ctx = CalcContext::default();
        for (pid_raw, desc) in DESCRIPTORS.iter().enumerate() {
            if (desc.flags & FLAG_INHERITED) != 0 {
                continue;
            }
            let pid = PropertyId(pid_raw as u16);
            if desc.storage_group == SG_HOT_NON_INH_SCALAR
                && let Some(cv) = parse_computed_value(
                    desc,
                    initial_value_str(pid),
                    &ctx,
                    Rgba8::BLACK,
                    &mut |_| 0,
                )
            {
                s.set_scalar(desc.bit_width as usize, cv);
            }
        }
        s
    }
}

impl HotNonInherited {
    #[inline(always)]
    pub fn get_keyword(&self, desc: &PropertyDescriptor) -> u16 {
        read_kw_bits(&self.keywords, desc)
    }

    #[inline(always)]
    pub fn set_keyword(&mut self, desc: &PropertyDescriptor, val: u16) {
        write_kw_bits(&mut self.keywords, desc, val);
    }

    #[inline(always)]
    pub fn get_scalar(&self, slot: usize) -> Option<ComputedValue> {
        let kind = get_scalar_kind(&self.scalar_kinds, slot);
        let raw = *self.scalars.get(slot)?;
        decode_scalar(kind, raw)
    }

    #[inline(always)]
    pub fn set_scalar(&mut self, slot: usize, val: ComputedValue) {
        if let Some((kind, raw)) = encode_scalar(val)
            && let Some(dst) = self.scalars.get_mut(slot)
        {
            *dst = raw;
            set_scalar_kind(&mut self.scalar_kinds, slot, kind);
        }
    }
}

#[inline(always)]
pub(crate) fn encode_scalar(val: ComputedValue) -> Option<(u8, u32)> {
    match val {
        ComputedValue::Keyword(k) => Some((KIND_INITIAL_KW, u32::from(k))),
        ComputedValue::LengthPx(px) => Some((KIND_LENGTH_PX, px.to_bits())),
        ComputedValue::Percentage(p) => Some((KIND_PCT, p.to_bits())),
        ComputedValue::Number(n) => Some((KIND_NUMBER, n.to_bits())),
        ComputedValue::Integer(i) => Some((KIND_INTEGER, i as u32)),
        ComputedValue::Color(CssColor::Rgba(c)) => Some((KIND_COLOR_RGBA, c.0)),
        ComputedValue::Color(CssColor::CurrentColor) => Some((KIND_CURRENT_COLOR, 0)),
        ComputedValue::Auto => Some((KIND_AUTO_NONE_NORM, 0)),
        ComputedValue::NoneVal => Some((KIND_AUTO_NONE_NORM, 1)),
        ComputedValue::Normal => Some((KIND_AUTO_NONE_NORM, 2)),
        ComputedValue::Ratio(a, b) => Some((KIND_NUMBER, (a / b.max(1e-5)).to_bits())),
        _ => None,
    }
}

#[inline(always)]
pub(crate) fn decode_scalar(kind: u8, raw: u32) -> Option<ComputedValue> {
    match kind {
        KIND_INITIAL_KW => Some(ComputedValue::Keyword(raw as u16)),
        KIND_LENGTH_PX => Some(ComputedValue::LengthPx(f32::from_bits(raw))),
        KIND_PCT => Some(ComputedValue::Percentage(f32::from_bits(raw))),
        KIND_NUMBER => Some(ComputedValue::Number(f32::from_bits(raw))),
        KIND_INTEGER => Some(ComputedValue::Integer(raw as i32)),
        KIND_COLOR_RGBA => Some(ComputedValue::Color(CssColor::Rgba(Rgba8(raw)))),
        KIND_CURRENT_COLOR => Some(ComputedValue::Color(CssColor::CurrentColor)),
        KIND_AUTO_NONE_NORM => match raw {
            0 => Some(ComputedValue::Auto),
            1 => Some(ComputedValue::NoneVal),
            _ => Some(ComputedValue::Normal),
        },
        _ => None,
    }
}

#[inline]
pub(crate) fn hash_hot_inh(rec: &HotInherited) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &w in &rec.keywords {
        h = hash_u64_pair(h, w);
    }
    for &w in &rec.scalars {
        h = hash_u64_pair(h, u64::from(w));
    }
    for &w in &rec.scalar_kinds {
        h = hash_u64_pair(h, w);
    }
    h = hash_u64_pair(
        h,
        u64::from(rec.i18n_bits)
            | (u64::from(rec.cold_inh_id) << 32)
            | (u64::from(rec.cold_active_mask) << 48),
    );
    h = hash_u64_pair(
        h,
        (u64::from(rec.effective_lang_str_id) << 32) | u64::from(rec.font_family_slice_id),
    );
    hash_u64_pair(
        h,
        (u64::from(rec.custom_env_id) << 32) | u64::from(rec.cold_pool_offset),
    )
}

#[inline]
pub(crate) fn hash_hot_non_inh(rec: &HotNonInherited) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &w in &rec.keywords {
        h = hash_u64_pair(h, w);
    }
    for &w in &rec.scalars {
        h = hash_u64_pair(h, u64::from(w));
    }
    for &w in &rec.scalar_kinds {
        h = hash_u64_pair(h, w);
    }
    hash_u64_pair(
        h,
        (u64::from(rec.cold_active_mask) << 32) | u64::from(rec.cold_pool_offset),
    )
}
