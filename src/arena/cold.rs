use core::mem::size_of;

use crate::calc::CalcContext;
use crate::color::{CssColor, Rgba8};
use crate::registry::{
    COLD_INH_PROP_COUNT, DESCRIPTORS, PropertyId, SG_COLD_INH_SUBARENA, initial_value_str,
};
use crate::values::{ComputedValue, ShadowLayer, parse_computed_value};

use super::index::{BucketIndex, hash_u32_slice, hash_u64_pair};

/// Compact custom property environment entry (`(name_atom, text_id)` slice).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomVarPair {
    pub name_atom: u32,
    pub text_id: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct CustomEnvSpan {
    pub(crate) start: u32,
    pub(crate) len: u16,
}

/// Pseudo-element mapping entry linking an element `node_id` to a deduplicated `(inh_id, non_inh_id)` pair.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PseudoEntry {
    pub node_id: u32,
    pub pair_idx: u32,
}

const _: () = assert!(size_of::<PseudoEntry>() == 8);

/// Compact 16-byte rule-tree node stored inside [`crate::arena::StyleArena`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RuleTreeNode {
    pub parent: u32,
    pub rule_idx: u32,
    pub static_non_inh_id: u32,
    pub flags: u16,
    pub imp_pass: u8,
    pub _pad: u8,
}

const _: () = assert!(size_of::<RuleTreeNode>() == 16);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum ColdInhTag {
    #[default]
    NoneVal = 0,
    Auto = 1,
    Normal = 2,
    Keyword = 3,
    LengthPx = 4,
    Percentage = 5,
    Integer = 6,
    ColorRgba = 7,
    CurrentColor = 8,
    InternedText = 9,
    LengthPct = 10,
    Number = 11,
}

/// Single compact slot inside [`ColdInherited`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ColdInhSlot {
    pub(crate) tag: ColdInhTag,
    pub(crate) a: u32,
    pub(crate) b: u32,
}

impl ColdInhSlot {
    pub(crate) fn from_computed(cv: ComputedValue) -> Self {
        match cv {
            ComputedValue::NoneVal => Self {
                tag: ColdInhTag::NoneVal,
                a: 0,
                b: 0,
            },
            ComputedValue::Auto => Self {
                tag: ColdInhTag::Auto,
                a: 0,
                b: 0,
            },
            ComputedValue::Normal => Self {
                tag: ColdInhTag::Normal,
                a: 0,
                b: 0,
            },
            ComputedValue::Keyword(k) => Self {
                tag: ColdInhTag::Keyword,
                a: u32::from(k),
                b: 0,
            },
            ComputedValue::LengthPx(v) => Self {
                tag: ColdInhTag::LengthPx,
                a: v.to_bits(),
                b: 0,
            },
            ComputedValue::Percentage(p) => Self {
                tag: ColdInhTag::Percentage,
                a: p.to_bits(),
                b: 0,
            },
            ComputedValue::Integer(i) => Self {
                tag: ColdInhTag::Integer,
                a: i as u32,
                b: 0,
            },
            ComputedValue::Color(CssColor::Rgba(c)) => Self {
                tag: ColdInhTag::ColorRgba,
                a: c.0,
                b: 0,
            },
            ComputedValue::Color(CssColor::CurrentColor) => Self {
                tag: ColdInhTag::CurrentColor,
                a: 0,
                b: 0,
            },
            ComputedValue::InternedText(tid) => Self {
                tag: ColdInhTag::InternedText,
                a: tid,
                b: 0,
            },
            ComputedValue::LengthPct { px, pct } => Self {
                tag: ColdInhTag::LengthPct,
                a: px.to_bits(),
                b: pct.to_bits(),
            },
            ComputedValue::Number(v) => Self {
                tag: ColdInhTag::Number,
                a: v.to_bits(),
                b: 0,
            },
            _ => Self::default(),
        }
    }

    pub(crate) fn to_computed(self) -> ComputedValue {
        match self.tag {
            ColdInhTag::NoneVal => ComputedValue::NoneVal,
            ColdInhTag::Auto => ComputedValue::Auto,
            ColdInhTag::Normal => ComputedValue::Normal,
            ColdInhTag::Keyword => ComputedValue::Keyword(self.a as u16),
            ColdInhTag::LengthPx => ComputedValue::LengthPx(f32::from_bits(self.a)),
            ColdInhTag::Percentage => ComputedValue::Percentage(f32::from_bits(self.a)),
            ColdInhTag::Integer => ComputedValue::Integer(self.a as i32),
            ColdInhTag::ColorRgba => ComputedValue::Color(CssColor::Rgba(Rgba8(self.a))),
            ColdInhTag::CurrentColor => ComputedValue::Color(CssColor::CurrentColor),
            ColdInhTag::InternedText => ComputedValue::InternedText(self.a),
            ColdInhTag::LengthPct => ComputedValue::LengthPct {
                px: f32::from_bits(self.a),
                pct: f32::from_bits(self.b),
            },
            ColdInhTag::Number => ComputedValue::Number(f32::from_bits(self.a)),
        }
    }
}

/// Low-frequency / variable-data multilingual inherited property record (`arena.cold_inherited`).
/// Default entry `cold_inherited[0]` is shared across all untouched nodes with 0 incremental heap cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColdInherited {
    pub(crate) slots: [ColdInhSlot; COLD_INH_PROP_COUNT],
}

impl Default for ColdInherited {
    fn default() -> Self {
        let mut s = Self {
            slots: [ColdInhSlot::default(); COLD_INH_PROP_COUNT],
        };
        let ctx = CalcContext::default();
        for (pid_raw, desc) in DESCRIPTORS.iter().enumerate() {
            if desc.storage_group != SG_COLD_INH_SUBARENA {
                continue;
            }
            let pid = PropertyId(pid_raw as u16);
            if let Some(cv) =
                parse_computed_value(desc, initial_value_str(pid), &ctx, Rgba8::BLACK, &mut |_| 0)
                && let Some(slot) = s.slots.get_mut(desc.bit_offset as usize)
            {
                *slot = ColdInhSlot::from_computed(cv);
            }
        }
        s
    }
}

impl ColdInherited {
    #[inline]
    pub fn get_slot(&self, slot_idx: usize) -> Option<ComputedValue> {
        self.slots.get(slot_idx).map(|s| s.to_computed())
    }

    #[inline]
    pub(crate) fn set_slot(&mut self, slot_idx: usize, val: ComputedValue) {
        if let Some(dst) = self.slots.get_mut(slot_idx) {
            *dst = ColdInhSlot::from_computed(val);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum ColdValTag {
    Keyword = 0,
    LengthPx = 1,
    Percentage = 2,
    Number = 3,
    Integer = 4,
    ColorRgba = 5,
    CurrentColor = 6,
    AngleDeg = 7,
    TimeMs = 8,
    Ratio = 9,
    Shadow = 10,
    InternedText = 11,
    LengthPct = 12,
    Auto = 13,
    NoneVal = 14,
    Normal = 15,
    ShadowList = 16,
}

impl ColdValTag {
    const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Keyword,
            1 => Self::LengthPx,
            2 => Self::Percentage,
            3 => Self::Number,
            4 => Self::Integer,
            5 => Self::ColorRgba,
            6 => Self::CurrentColor,
            7 => Self::AngleDeg,
            8 => Self::TimeMs,
            9 => Self::Ratio,
            10 => Self::Shadow,
            11 => Self::InternedText,
            12 => Self::LengthPct,
            13 => Self::Auto,
            14 => Self::NoneVal,
            15 => Self::Normal,
            16 => Self::ShadowList,
            _ => Self::Normal,
        }
    }
}

#[inline]
pub(crate) fn hash_cold_inherited(rec: &ColdInherited) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for s in &rec.slots {
        let w0 = (u64::from(s.tag as u8) << 56) | u64::from(s.a);
        h = hash_u64_pair(h, w0);
        h = hash_u64_pair(h, u64::from(s.b));
    }
    h
}

#[inline]
pub(crate) fn hash_length_pct(px: f32, pct: f32) -> u64 {
    hash_u64_pair(u64::from(px.to_bits()), u64::from(pct.to_bits()))
}

#[inline]
pub(crate) fn hash_custom_pairs(pairs: &[CustomVarPair]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for p in pairs {
        h = hash_u64_pair(h, (u64::from(p.name_atom) << 32) | u64::from(p.text_id));
    }
    h
}

#[inline]
pub(crate) fn hash_shadow_layers(layers: &[ShadowLayer]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for l in layers {
        h = hash_u64_pair(
            h,
            (u64::from(l.offset_x.to_bits()) << 32) | u64::from(l.offset_y.to_bits()),
        );
        h = hash_u64_pair(
            h,
            (u64::from(l.blur.to_bits()) << 32) | u64::from(l.spread.to_bits()),
        );
        h = hash_u64_pair(h, (u64::from(l.color.0) << 1) | u64::from(l.inset));
    }
    h
}

pub(crate) fn encode_cold_item(out: &mut Vec<u32>, local_slot: u16, val: ComputedValue) {
    let tag = match val {
        ComputedValue::Keyword(_) => ColdValTag::Keyword,
        ComputedValue::LengthPx(_) => ColdValTag::LengthPx,
        ComputedValue::Percentage(_) => ColdValTag::Percentage,
        ComputedValue::Number(_) => ColdValTag::Number,
        ComputedValue::Integer(_) => ColdValTag::Integer,
        ComputedValue::Color(CssColor::Rgba(_)) => ColdValTag::ColorRgba,
        ComputedValue::Color(CssColor::CurrentColor) => ColdValTag::CurrentColor,
        ComputedValue::AngleDeg(_) => ColdValTag::AngleDeg,
        ComputedValue::TimeMs(_) => ColdValTag::TimeMs,
        ComputedValue::Ratio(_, _) => ColdValTag::Ratio,
        ComputedValue::Shadow(_) => ColdValTag::Shadow,
        ComputedValue::ShadowList(_) => ColdValTag::ShadowList,
        ComputedValue::InternedText(_) => ColdValTag::InternedText,
        ComputedValue::LengthPct { .. } => ColdValTag::LengthPct,
        ComputedValue::Auto => ColdValTag::Auto,
        ComputedValue::NoneVal => ColdValTag::NoneVal,
        ComputedValue::Normal => ColdValTag::Normal,
    };
    let extra_words: u16 = match val {
        ComputedValue::Shadow(_) => 6,
        ComputedValue::Ratio(_, _) | ComputedValue::LengthPct { .. } => 2,
        ComputedValue::Auto
        | ComputedValue::NoneVal
        | ComputedValue::Normal
        | ComputedValue::Color(CssColor::CurrentColor) => 0,
        _ => 1,
    };
    let hdr = (u32::from(local_slot) << 16) | (u32::from(tag as u8) << 8) | u32::from(extra_words);
    out.push(hdr);
    match val {
        ComputedValue::Keyword(k) => out.push(u32::from(k)),
        ComputedValue::LengthPx(v)
        | ComputedValue::Percentage(v)
        | ComputedValue::Number(v)
        | ComputedValue::AngleDeg(v)
        | ComputedValue::TimeMs(v) => out.push(v.to_bits()),
        ComputedValue::Integer(i) => out.push(i as u32),
        ComputedValue::Color(CssColor::Rgba(c)) => out.push(c.0),
        ComputedValue::InternedText(tid) | ComputedValue::ShadowList(tid) => out.push(tid),
        ComputedValue::Ratio(a, b) => {
            out.push(a.to_bits());
            out.push(b.to_bits());
        }
        ComputedValue::LengthPct { px, pct } => {
            out.push(px.to_bits());
            out.push(pct.to_bits());
        }
        ComputedValue::Shadow(s) => {
            out.push(s.offset_x.to_bits());
            out.push(s.offset_y.to_bits());
            out.push(s.blur.to_bits());
            out.push(s.spread.to_bits());
            out.push(s.color.0);
            out.push(u32::from(s.inset));
        }
        ComputedValue::Auto
        | ComputedValue::NoneVal
        | ComputedValue::Normal
        | ComputedValue::Color(CssColor::CurrentColor) => {}
    }
}

pub(crate) fn lookup_cold_item(words: &[u32], target_slot: u16) -> Option<ComputedValue> {
    let mut i = 0usize;
    while let Some(&hdr) = words.get(i) {
        let slot = (hdr >> 16) as u16;
        let tag = ColdValTag::from_u8(((hdr >> 8) & 0xFF) as u8);
        let extra = (hdr & 0xFF) as usize;
        if slot == target_slot {
            return match tag {
                ColdValTag::Keyword => Some(ComputedValue::Keyword(*words.get(i + 1)? as u16)),
                ColdValTag::LengthPx => {
                    Some(ComputedValue::LengthPx(f32::from_bits(*words.get(i + 1)?)))
                }
                ColdValTag::Percentage => Some(ComputedValue::Percentage(f32::from_bits(
                    *words.get(i + 1)?,
                ))),
                ColdValTag::Number => {
                    Some(ComputedValue::Number(f32::from_bits(*words.get(i + 1)?)))
                }
                ColdValTag::Integer => Some(ComputedValue::Integer(*words.get(i + 1)? as i32)),
                ColdValTag::ColorRgba => Some(ComputedValue::Color(CssColor::Rgba(Rgba8(
                    *words.get(i + 1)?,
                )))),
                ColdValTag::CurrentColor => Some(ComputedValue::Color(CssColor::CurrentColor)),
                ColdValTag::AngleDeg => {
                    Some(ComputedValue::AngleDeg(f32::from_bits(*words.get(i + 1)?)))
                }
                ColdValTag::TimeMs => {
                    Some(ComputedValue::TimeMs(f32::from_bits(*words.get(i + 1)?)))
                }
                ColdValTag::InternedText => Some(ComputedValue::InternedText(*words.get(i + 1)?)),
                ColdValTag::ShadowList => Some(ComputedValue::ShadowList(*words.get(i + 1)?)),
                ColdValTag::Ratio => Some(ComputedValue::Ratio(
                    f32::from_bits(*words.get(i + 1)?),
                    f32::from_bits(*words.get(i + 2)?),
                )),
                ColdValTag::LengthPct => Some(ComputedValue::LengthPct {
                    px: f32::from_bits(*words.get(i + 1)?),
                    pct: f32::from_bits(*words.get(i + 2)?),
                }),
                ColdValTag::Shadow => Some(ComputedValue::Shadow(ShadowLayer {
                    offset_x: f32::from_bits(*words.get(i + 1)?),
                    offset_y: f32::from_bits(*words.get(i + 2)?),
                    blur: f32::from_bits(*words.get(i + 3)?),
                    spread: f32::from_bits(*words.get(i + 4)?),
                    color: Rgba8(*words.get(i + 5)?),
                    inset: *words.get(i + 6)? != 0,
                })),
                ColdValTag::Auto => Some(ComputedValue::Auto),
                ColdValTag::NoneVal => Some(ComputedValue::NoneVal),
                ColdValTag::Normal => Some(ComputedValue::Normal),
            };
        }
        i += 1 + extra;
    }
    None
}

pub(crate) fn iter_cold_items(words: &[u32], mut cb: impl FnMut(u16, ComputedValue)) {
    let mut i = 0usize;
    while let Some(&hdr) = words.get(i) {
        let slot = (hdr >> 16) as u16;
        let extra = (hdr & 0xFF) as usize;
        if let Some(cv) = lookup_cold_item(&words[i..i + 1 + extra.min(words.len() - i - 1)], slot)
        {
            cb(slot, cv);
        }
        i += 1 + extra;
    }
}

pub(crate) fn mark_cold_item_refs(words: &[u32], str_live: &mut [bool], shadow_live: &mut [bool]) {
    let mut i = 0usize;
    while let Some(&hdr) = words.get(i) {
        let tag = ColdValTag::from_u8(((hdr >> 8) & 0xFF) as u8);
        let extra = (hdr & 0xFF) as usize;
        if extra >= 1
            && let Some(&word) = words.get(i + 1)
        {
            if tag == ColdValTag::InternedText {
                if let Some(b) = str_live.get_mut(word as usize) {
                    *b = true;
                }
            } else if tag == ColdValTag::ShadowList
                && let Some(b) = shadow_live.get_mut(word as usize)
            {
                *b = true;
            }
        }
        i += 1 + extra;
    }
}

pub(crate) fn copy_cold_items_remapped(
    words: &[u32],
    str_remap: &[u32],
    shadow_remap: &[u32],
    out: &mut Vec<u32>,
) {
    let mut i = 0usize;
    while let Some(&hdr) = words.get(i) {
        let tag = ColdValTag::from_u8(((hdr >> 8) & 0xFF) as u8);
        let extra = (hdr & 0xFF) as usize;
        let Some(slice) = words.get(i..i + 1 + extra) else {
            break;
        };
        let dst = out.len();
        out.extend_from_slice(slice);
        if extra >= 1 {
            if tag == ColdValTag::InternedText {
                let mapped = str_remap.get(out[dst + 1] as usize).copied().unwrap_or(0);
                out[dst + 1] = if mapped == u32::MAX { 0 } else { mapped };
            } else if tag == ColdValTag::ShadowList {
                let mapped = shadow_remap
                    .get(out[dst + 1] as usize)
                    .copied()
                    .unwrap_or(0);
                out[dst + 1] = if mapped == u32::MAX { 0 } else { mapped };
            }
        }
        i += 1 + extra;
    }
}

pub(crate) fn remap_cold_pool_ref(
    old_mask: u16,
    old_off: u32,
    old_pool: &[u32],
    rec_remap: &[Vec<u32>; 16],
    pool_out: &mut Vec<u32>,
    entries_out: &mut Vec<(u16, u32, u8)>,
    idx_out: &mut BucketIndex,
) -> (u16, u32) {
    if old_mask == 0 {
        return (0, 0);
    }
    let mut remapped = [0u32; 16];
    let mut count = 0usize;
    let mut new_mask = 0u16;
    let mut pop = 0usize;
    for (g, rm) in rec_remap.iter().enumerate() {
        if (old_mask & (1u16 << g)) != 0 {
            if let Some(&old_rid) = old_pool.get(old_off as usize + pop)
                && let Some(&new_rid) = rm.get(old_rid as usize)
                && new_rid != u32::MAX
            {
                remapped[count] = new_rid;
                count += 1;
                new_mask |= 1u16 << g;
            }
            pop += 1;
        }
    }
    if new_mask == 0 {
        return (0, 0);
    }
    let slice = &remapped[..count];
    let h = hash_u64_pair(u64::from(new_mask), hash_u32_slice(slice));
    if let Some(eid) = idx_out.find(h, |i| {
        let Some(&(em, eoff, elen)) = entries_out.get(i as usize) else {
            return false;
        };
        em == new_mask
            && usize::from(elen) == count
            && pool_out.get(eoff as usize..eoff as usize + count) == Some(slice)
    }) && let Some(&(em, eoff, _)) = entries_out.get(eid as usize)
    {
        return (em, eoff);
    }
    let off = pool_out.len() as u32;
    pool_out.extend_from_slice(slice);
    let eid = entries_out.len() as u32;
    entries_out.push((new_mask, off, count as u8));
    idx_out.push(h, eid);
    (new_mask, off)
}

#[cfg(test)]
mod tests {
    use super::{ColdInhSlot, ColdInhTag};
    use crate::values::ComputedValue;

    #[test]
    fn cold_inh_slot_preserves_number_distinct_from_length_px() {
        let num_slot = ColdInhSlot::from_computed(ComputedValue::Number(1.75));
        assert_eq!(num_slot.tag, ColdInhTag::Number);
        assert_eq!(num_slot.to_computed(), ComputedValue::Number(1.75));

        let px_slot = ColdInhSlot::from_computed(ComputedValue::LengthPx(1.75));
        assert_eq!(px_slot.tag, ColdInhTag::LengthPx);
        assert_eq!(px_slot.to_computed(), ComputedValue::LengthPx(1.75));
    }
}
