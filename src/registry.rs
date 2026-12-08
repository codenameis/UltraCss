use core::mem::size_of;

/// Canonical identifier for a standard W3C/SVG CSS longhand property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct PropertyId(pub u16);

/// Canonical identifier for a standard CSS shorthand property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ShorthandId(pub u16);

/// Result of resolving a property name (including vendor prefixes and custom properties).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedProperty {
    /// Canonical W3C/SVG longhand property.
    Longhand(PropertyId),
    /// Canonical CSS shorthand property.
    Shorthand(ShorthandId),
    /// Custom property (`--*`).
    Custom,
}

/// Shared ~40 primitive grammars driving table-based parsing and serialization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GrammarId {
    Keyword = 0,
    Length = 1,
    LengthAuto = 2,
    LengthPct = 3,
    LengthPctAuto = 4,
    LengthPctNone = 5,
    Number = 6,
    NumberAuto = 7,
    NumberNone = 8,
    Integer = 9,
    IntegerAuto = 10,
    Percentage = 11,
    Color = 12,
    ColorCurrent = 13,
    LineWidth = 14,
    CornerRadius = 15,
    ShadowList = 16,
    BoxRect = 17,
    BgSize = 18,
    BgPos = 19,
    BgImage = 20,
    FontFamily = 21,
    FontSize = 22,
    FontWeight = 23,
    LineHeight = 24,
    Time = 25,
    Angle = 26,
    TimingFn = 27,
    TransformList = 28,
    FilterList = 29,
    GridTrackList = 30,
    GridLine = 31,
    TrackSize = 32,
    StringOrNone = 33,
    ContentList = 34,
    IdentList = 35,
    UrlOrNone = 36,
    NumberList = 37,
    Ratio = 38,
    Paint = 39,
}

impl GrammarId {
    /// Converts a raw descriptor `grammar_id` byte into a [`GrammarId`].
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Keyword,
            1 => Self::Length,
            2 => Self::LengthAuto,
            3 => Self::LengthPct,
            4 => Self::LengthPctAuto,
            5 => Self::LengthPctNone,
            6 => Self::Number,
            7 => Self::NumberAuto,
            8 => Self::NumberNone,
            9 => Self::Integer,
            10 => Self::IntegerAuto,
            11 => Self::Percentage,
            12 => Self::Color,
            13 => Self::ColorCurrent,
            14 => Self::LineWidth,
            15 => Self::CornerRadius,
            16 => Self::ShadowList,
            17 => Self::BoxRect,
            18 => Self::BgSize,
            19 => Self::BgPos,
            20 => Self::BgImage,
            21 => Self::FontFamily,
            22 => Self::FontSize,
            23 => Self::FontWeight,
            24 => Self::LineHeight,
            25 => Self::Time,
            26 => Self::Angle,
            27 => Self::TimingFn,
            28 => Self::TransformList,
            29 => Self::FilterList,
            30 => Self::GridTrackList,
            31 => Self::GridLine,
            32 => Self::TrackSize,
            33 => Self::StringOrNone,
            34 => Self::ContentList,
            35 => Self::IdentList,
            36 => Self::UrlOrNone,
            37 => Self::NumberList,
            38 => Self::Ratio,
            _ => Self::Paint,
        }
    }
}

/// Compact 16-byte static property descriptor (stored in `.rodata`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropertyDescriptor {
    pub grammar_id: u8,
    pub flags: u8,
    pub storage_group: u8,
    pub bit_width: u8,
    pub bit_offset: u16,
    pub initial_idx: u16,
    pub keyword_slice_start: u16,
    pub keyword_slice_len: u16,
    pub name_offset: u16,
    pub name_len: u16,
}

const _: () = assert!(size_of::<PropertyDescriptor>() == 16);

pub const FLAG_INHERITED: u8 = 1 << 0;
pub const FLAG_LAYOUT_DAMAGE: u8 = 1 << 1;
pub const FLAG_HOT_SCALAR: u8 = 1 << 2;
pub const FLAG_COMPOSITE_DAMAGE: u8 = 1 << 3;
pub const FLAG_I18N_PACK: u8 = 1 << 4;
pub const FLAG_COLD_INH: u8 = 1 << 5;

pub const SG_HOT_INH_BITFIELD: u8 = 0;
pub const SG_HOT_NON_INH_BITFIELD: u8 = 1;
pub const SG_HOT_INH_SCALAR: u8 = 2;
pub const SG_HOT_NON_INH_SCALAR: u8 = 3;
pub const SG_COLD_BASE: u8 = 4;
pub const SG_HOT_INH_I18N: u8 = 20;
pub const SG_COLD_INH_SUBARENA: u8 = 21;

/// Exhaustive storage class decoded once from a [`PropertyDescriptor`] to eliminate scattered
/// raw-tag `match` arms across cascade, arena indexing, and diffing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageClass {
    HotInhKw,
    HotInhI18n,
    HotNonInhKw,
    HotInhScalar(u8),
    HotNonInhScalar(u8),
    ColdInh(u16),
    ColdGroup { group: u8, inherited: bool },
}

impl PropertyDescriptor {
    #[inline(always)]
    pub(crate) const fn storage_class(&self) -> StorageClass {
        match self.storage_group {
            SG_HOT_INH_BITFIELD => StorageClass::HotInhKw,
            SG_HOT_INH_I18N => StorageClass::HotInhI18n,
            SG_HOT_NON_INH_BITFIELD => StorageClass::HotNonInhKw,
            SG_HOT_INH_SCALAR => StorageClass::HotInhScalar(self.bit_width),
            SG_HOT_NON_INH_SCALAR => StorageClass::HotNonInhScalar(self.bit_width),
            SG_COLD_INH_SUBARENA => StorageClass::ColdInh(self.bit_offset),
            sg => StorageClass::ColdGroup {
                group: sg.saturating_sub(SG_COLD_BASE),
                inherited: (self.flags & FLAG_INHERITED) != 0,
            },
        }
    }
}

pub const SH_FOUR_SIDES: u8 = 0;
pub const SH_TWO_AXIS: u8 = 1;
pub const SH_BORDER_FULL: u8 = 2;
pub const SH_BORDER_3: u8 = 3;
pub const SH_RADIUS: u8 = 4;
pub const SH_FLEX: u8 = 5;
pub const SH_FLEX_FLOW: u8 = 6;
pub const SH_FONT: u8 = 7;
pub const SH_BACKGROUND: u8 = 8;
pub const SH_TRANSITION: u8 = 9;
pub const SH_ANIMATION: u8 = 10;
pub const SH_GRID_LINE_PAIR: u8 = 11;
pub const SH_GRID_AREA: u8 = 12;
pub const SH_GRID_TEMPLATE: u8 = 13;
pub const SH_GRID: u8 = 14;
pub const SH_SEQUENCE: u8 = 15;
pub const SH_ALL: u8 = 16;

/// Static shorthand descriptor (8 bytes in `.rodata`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShorthandDescriptor {
    pub name_offset: u16,
    pub name_len: u16,
    pub targets_start: u16,
    pub targets_len: u8,
    pub kind: u8,
}

/// Static vendor-prefix alias descriptor (8 bytes in `.rodata`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VendorAliasDescriptor {
    pub name_offset: u16,
    pub name_len: u16,
    pub target_id: u16,
    pub is_shorthand: u8,
    pub _pad: u8,
}

const MPH_KIND_SHORTHAND: u16 = 1 << 14;
const MPH_KIND_ALIAS: u16 = 1 << 15;
const MPH_ID_MASK: u16 = 0x3FFF;
const MPH_EMPTY: u16 = u16::MAX;
const FNV_OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01B3;
const MIX_GOLDEN_RATIO: u64 = 0x9E37_79B9_7F4A_7C15;
const MIX_MUL_A: u64 = 0x517C_C1B7_2722_0A95;
const MIX_MUL_B: u64 = 0x94D0_49BB_1331_11EB;
const MIX_FINAL: u64 = 0xBF58_476D_1CE4_E5B9;

#[expect(dead_code)]
mod generated {
    use super::{PropertyDescriptor, PropertyId, ShorthandDescriptor, VendorAliasDescriptor};
    include!(concat!(env!("OUT_DIR"), "/generated_tables.rs"));
}

pub use generated::{
    COLD_GROUP_INH_SLOTS, COLD_GROUP_SLOT_PIDS, COLD_INH_PROP_COUNT, COLD_INH_SLOT_PIDS,
    COMPOSITE_DAMAGE_MASK, DESCRIPTORS, HOT_INH_I18N_PROPS, HOT_INH_KW_WORD_PROPS,
    HOT_INH_KW_WORDS, HOT_INH_SCALAR_COUNT, HOT_INH_SCALAR_PIDS, HOT_NON_INH_KW_WORD_PROPS,
    HOT_NON_INH_KW_WORDS, HOT_NON_INH_SCALAR_COUNT, HOT_NON_INH_SCALAR_PIDS, INHERITED_MASK,
    INITIAL_SPANS, LAYOUT_DAMAGE_MASK, LOGICAL_GROUP_BY_PROP, LOGICAL_PROP_COUNT,
    LOGICAL_SLOT_BY_PROP, LOGICAL_TO_PHYSICAL, LONGHAND_COUNT, SHORTHANDS, SHORTHAND_COUNT,
    VENDOR_ALIASES, VENDOR_ALIAS_COUNT, i18n_bits, props,
};
pub use generated::props::*;

#[inline(always)]
fn blob_str(blob: &'static [u8], off: u16, len: u16) -> &'static str {
    let start = off as usize;
    let end = start.saturating_add(len as usize);
    let slice = blob.get(start..end).unwrap_or(&[]);
    core::str::from_utf8(slice).unwrap_or("")
}

#[inline(always)]
fn mph_probe(name: &str) -> Option<u16> {
    let mut h1 = FNV_OFFSET_BASIS;
    let mut h2 = MIX_GOLDEN_RATIO;
    for &b in name.as_bytes() {
        let lb = b.to_ascii_lowercase();
        h1 ^= u64::from(lb);
        h1 = h1.wrapping_mul(FNV_PRIME);
        h2 = h2.wrapping_mul(MIX_MUL_A) ^ u64::from(lb).wrapping_mul(MIX_MUL_B);
    }
    let b_idx = (h1 as usize) & (generated::MPH_DISP.len() - 1);
    let seed = generated::MPH_DISP[b_idx];
    let mixed = h2
        .wrapping_add(u64::from(seed).wrapping_mul(MIX_GOLDEN_RATIO))
        ^ h1.rotate_left(u32::from(seed & 31));
    let final_h = mixed.wrapping_mul(MIX_FINAL);
    let slot = ((final_h ^ (final_h >> 30)) as usize) & (generated::MPH_TARGETS.len() - 1);
    let encoded = generated::MPH_TARGETS[slot];
    if encoded == MPH_EMPTY {
        return None;
    }
    let (off, len) = generated::MPH_NAME_SPANS[slot];
    let candidate = blob_str(generated::NAME_BLOB, off, len);
    candidate.eq_ignore_ascii_case(name).then_some(encoded)
}

#[inline(always)]
const fn decode_mph_target(encoded: u16) -> ResolvedProperty {
    let id = encoded & MPH_ID_MASK;
    if (encoded & MPH_KIND_SHORTHAND) != 0 {
        ResolvedProperty::Shorthand(ShorthandId(id))
    } else {
        ResolvedProperty::Longhand(PropertyId(id))
    }
}

/// Returns the static canonical descriptor for `id`.
#[inline(always)]
pub fn descriptor(id: PropertyId) -> Option<&'static PropertyDescriptor> {
    DESCRIPTORS.get(id.0 as usize)
}

/// Returns the canonical ASCII kebab-case name of a longhand property.
#[inline(always)]
pub fn property_name(id: PropertyId) -> &'static str {
    let Some(d) = descriptor(id) else {
        return "";
    };
    blob_str(generated::NAME_BLOB, d.name_offset, d.name_len)
}

/// Returns the canonical initial CSS value string for `id`.
#[inline(always)]
pub fn initial_value_str(id: PropertyId) -> &'static str {
    let Some(d) = descriptor(id) else {
        return "";
    };
    let Some(&(off, len)) = INITIAL_SPANS.get(d.initial_idx as usize) else {
        return "";
    };
    blob_str(generated::NAME_BLOB, off, len)
}

/// Returns the canonical ASCII kebab-case name of a shorthand property.
#[inline(always)]
pub fn shorthand_name(id: ShorthandId) -> &'static str {
    let Some(s) = SHORTHANDS.get(id.0 as usize) else {
        return "";
    };
    blob_str(generated::NAME_BLOB, s.name_offset, s.name_len)
}

/// Returns the slice of target [`PropertyId`] entries expanded by a shorthand.
#[inline(always)]
pub fn shorthand_targets(id: ShorthandId) -> &'static [u16] {
    let Some(s) = SHORTHANDS.get(id.0 as usize) else {
        return &[];
    };
    let start = s.targets_start as usize;
    let end = start.saturating_add(s.targets_len as usize);
    generated::SHORTHAND_TARGETS.get(start..end).unwrap_or(&[])
}

/// Returns the vendor prefix alias name at `idx`.
#[inline(always)]
pub fn vendor_alias_name(idx: usize) -> &'static str {
    let Some(a) = VENDOR_ALIASES.get(idx) else {
        return "";
    };
    blob_str(generated::NAME_BLOB, a.name_offset, a.name_len)
}

/// Returns the `n`-th keyword string attached to `desc`.
#[inline(always)]
pub fn keyword_str(desc: &PropertyDescriptor, local_idx: u16) -> Option<&'static str> {
    if local_idx >= desc.keyword_slice_len {
        return None;
    }
    let list_idx = (desc.keyword_slice_start as usize).checked_add(local_idx as usize)?;
    let entry_id = *generated::KEYWORD_LIST.get(list_idx)?;
    let &(off, len) = generated::KEYWORD_ENTRIES.get(entry_id as usize)?;
    Some(blob_str(generated::KEYWORD_BLOB, off, len))
}

/// Finds a matching keyword index (case-insensitive ASCII) for `desc`.
#[inline]
pub fn find_keyword(desc: &PropertyDescriptor, candidate: &str) -> Option<u16> {
    for i in 0..desc.keyword_slice_len {
        if let Some(kw) = keyword_str(desc, i)
            && kw.eq_ignore_ascii_case(candidate)
        {
            return Some(i);
        }
    }
    None
}

/// Looks up a canonical longhand property by name in O(1) via compile-time MPH.
#[inline]
pub fn lookup_longhand(name: &str) -> Option<PropertyId> {
    let encoded = mph_probe(name)?;
    if (encoded & (MPH_KIND_ALIAS | MPH_KIND_SHORTHAND)) == 0 {
        Some(PropertyId(encoded))
    } else {
        None
    }
}

/// Looks up a canonical shorthand property by name in O(1) via compile-time MPH.
#[inline]
pub fn lookup_shorthand(name: &str) -> Option<ShorthandId> {
    let encoded = mph_probe(name)?;
    if (encoded & MPH_KIND_ALIAS) == 0 && (encoded & MPH_KIND_SHORTHAND) != 0 {
        Some(ShorthandId(encoded & MPH_ID_MASK))
    } else {
        None
    }
}

/// Looks up a vendor-prefixed alias in O(1) and returns the canonical property or shorthand.
#[inline]
pub fn lookup_vendor_alias(name: &str) -> Option<ResolvedProperty> {
    let encoded = mph_probe(name)?;
    if (encoded & MPH_KIND_ALIAS) != 0 {
        Some(decode_mph_target(encoded))
    } else {
        None
    }
}

/// Resolves any CSS property name in O(1): custom (`--*`), longhand, shorthand, or vendor alias.
#[inline]
pub fn resolve_property_name(name: &str) -> Option<ResolvedProperty> {
    if name.starts_with("--") {
        return Some(ResolvedProperty::Custom);
    }
    mph_probe(name).map(decode_mph_target)
}
