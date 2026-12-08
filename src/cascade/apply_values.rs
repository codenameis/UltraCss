use crate::arena::{CustomVarPair, HotInherited, HotNonInherited, StyleArena};
use crate::bytecode::{CssWide, DeclarationPool, ValueTag};
use crate::calc::CalcContext;
use crate::color::{CssColor, Rgba8};
use crate::error::CssError;
use crate::i18n::WritingModeKey;
use crate::registry::{
    COLD_GROUP_INH_SLOTS, FLAG_INHERITED, PROP_COLOR, PROP_CONTENT, PROP_DIRECTION,
    PROP_FONT_FAMILY, PROP_FONT_SIZE, PROP_FONT_WEIGHT, PROP_LINE_HEIGHT, PROP_TEXT_ORIENTATION,
    PROP_WRITING_MODE, PropertyDescriptor, PropertyId, StorageClass, descriptor, initial_value_str,
    keyword_str,
};
use crate::selector::CascadeOrigin;
use crate::values::{
    ComputedValue, ShadowLayer, eval_bytecode_to_computed, parse_computed_value,
    parse_font_family_list_into_spans, parse_shadow_layers_with_current_into,
};

use super::{CascadeRuleEntry, CascadeScratch, DEFAULT_FONT_SIZE_PX, RevertScope};

const DEFAULT_FONT_WEIGHT: f32 = 400.0;
const BOLD_FONT_WEIGHT: f32 = 700.0;
const PERCENT_TO_FRACTION: f32 = 0.01;

#[inline(always)]
pub(crate) fn is_early_font_scale_prop(pid: PropertyId) -> bool {
    pid == PROP_FONT_SIZE
        || pid == PROP_COLOR
        || pid == PROP_DIRECTION
        || pid == PROP_WRITING_MODE
        || pid == PROP_TEXT_ORIENTATION
        || pid == PROP_FONT_FAMILY
        || pid == PROP_FONT_WEIGHT
}

pub(crate) fn apply_custom_var_override(
    custom_pairs: &mut Vec<CustomVarPair>,
    custom_history: &mut Vec<(u32, CascadeOrigin, u16, bool, Option<u32>)>,
    parent_env_id: u32,
    entry: CascadeRuleEntry,
    name_atom: u32,
    raw_val: &str,
    arena: &mut StyleArena,
) -> Result<(), CssError> {
    let trimmed = raw_val.trim();
    let set_pair = |pairs: &mut Vec<CustomVarPair>, val_opt: Option<u32>| {
        if let Some(text_id) = val_opt {
            if let Some(ex) = pairs.iter_mut().find(|p| p.name_atom == name_atom) {
                ex.text_id = text_id;
            } else {
                pairs.push(CustomVarPair { name_atom, text_id });
            }
        } else {
            pairs.retain(|p| p.name_atom != name_atom);
        }
    };
    let parent_val = || {
        arena
            .custom_env_slice(parent_env_id)
            .iter()
            .find(|p| p.name_atom == name_atom)
            .map(|p| p.text_id)
    };

    let resolved_opt = if trimmed.eq_ignore_ascii_case("initial") {
        None
    } else if trimmed.eq_ignore_ascii_case("inherit") || trimmed.eq_ignore_ascii_case("unset") {
        parent_val()
    } else if trimmed.eq_ignore_ascii_case("revert") {
        if let Some(&(_, _, _, _, prev)) = custom_history
            .iter()
            .rev()
            .find(|&&(atom, orig, _, _, _)| atom == name_atom && orig != entry.origin)
        {
            prev
        } else {
            parent_val()
        }
    } else if trimmed.eq_ignore_ascii_case("revert-layer") {
        if let Some(&(_, _, _, _, prev)) = custom_history.iter().rev().find(|&&(atom, orig, layer, inline, _)| {
            atom == name_atom
                && (orig != entry.origin
                    || (!inline && entry.is_inline)
                    || (!inline && !entry.is_inline && layer < entry.layer_order))
        }) {
            prev
        } else {
            parent_val()
        }
    } else {
        Some(arena.intern_string(raw_val)?)
    };

    set_pair(custom_pairs, resolved_opt);
    custom_history.push((
        name_atom,
        entry.origin,
        entry.layer_order,
        entry.is_inline,
        resolved_opt,
    ));
    Ok(())
}

pub(crate) fn record_revert(
    reverts: &mut Vec<(u16, RevertScope)>,
    pid: PropertyId,
    scope: RevertScope,
) {
    if let Some(ex) = reverts.iter_mut().find(|(id, _)| *id == pid.0) {
        ex.1 = scope;
    } else {
        reverts.push((pid.0, scope));
    }
}

pub(crate) fn is_reverted_for_entry(
    reverts: &[(u16, RevertScope)],
    pid: PropertyId,
    entry: CascadeRuleEntry,
) -> bool {
    let Some((_, scope)) = reverts.iter().find(|(id, _)| *id == pid.0) else {
        return false;
    };
    match *scope {
        RevertScope::Origin(orig) => entry.origin == orig,
        RevertScope::Layer {
            origin,
            layer_order,
            is_inline,
        } => {
            entry.origin == origin
                && entry.is_inline == is_inline
                && entry.layer_order == layer_order
        }
    }
}

pub(crate) fn resolve_shadow_value(
    raw: &str,
    calc_ctx: &CalcContext,
    current_color: Rgba8,
    shadow_scratch: &mut Vec<ShadowLayer>,
    arena: &mut StyleArena,
) -> Result<Option<ComputedValue>, CssError> {
    if !parse_shadow_layers_with_current_into(raw, calc_ctx, current_color, shadow_scratch) {
        return Ok(None);
    }
    match shadow_scratch.len() {
        0 => Ok(Some(ComputedValue::NoneVal)),
        1 => Ok(Some(ComputedValue::Shadow(shadow_scratch[0]))),
        _ => Ok(Some(ComputedValue::ShadowList(
            arena.intern_shadow_list(shadow_scratch)?,
        ))),
    }
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn store_computed_into_builders(
    scratch: &mut CascadeScratch,
    arena: &mut StyleArena,
    pid: PropertyId,
    desc: &PropertyDescriptor,
    val: ComputedValue,
    inh: &mut HotInherited,
    non_inh: &mut HotNonInherited,
    cold_inh_dirty: &mut bool,
) -> Result<(), CssError> {
    if pid == PROP_FONT_FAMILY
        && let ComputedValue::InternedText(tid) = val
    {
        let mut spans = [(0usize, 0usize); 32];
        let cnt = parse_font_family_list_into_spans(
            arena.get_string(tid),
            &mut scratch.font_fam_scratch,
            &mut spans,
        );
        let mut refs: [&str; 32] = [""; 32];
        for (i, &(s, e)) in spans[..cnt].iter().enumerate() {
            refs[i] = &scratch.font_fam_scratch[s..e];
        }
        inh.font_family_slice_id = arena.intern_font_family_list(&refs[..cnt])?;
    }
    match desc.storage_class() {
        StorageClass::HotInhKw | StorageClass::HotInhI18n => {
            if let ComputedValue::Keyword(k) = val {
                inh.set_keyword(desc, k);
            }
        }
        StorageClass::HotNonInhKw => {
            if let ComputedValue::Keyword(k) = val {
                non_inh.set_keyword(desc, k);
            }
        }
        StorageClass::HotInhScalar(slot) => arena.set_inh_scalar(inh, slot as usize, val)?,
        StorageClass::HotNonInhScalar(slot) => {
            arena.set_non_inh_scalar(non_inh, slot as usize, val)?;
        }
        StorageClass::ColdInh(slot) => {
            scratch.cold_inh_builder.set_slot(slot as usize, val);
            *cold_inh_dirty = true;
        }
        StorageClass::ColdGroup { group, inherited } => {
            let list = if inherited {
                &mut scratch.cold_inh[group as usize]
            } else {
                &mut scratch.cold_non_inh[group as usize]
            };
            if let Some(ex) = list.iter_mut().find(|(s, _)| *s == desc.bit_offset) {
                ex.1 = val;
            } else {
                list.push((desc.bit_offset, val));
            }
        }
    }
    Ok(())
}

pub(crate) fn copy_computed_from_parents(
    arena: &StyleArena,
    parent_inh: &HotInherited,
    parent_non_inh: &HotNonInherited,
    pid: PropertyId,
    desc: &PropertyDescriptor,
) -> ComputedValue {
    match desc.storage_class() {
        StorageClass::HotInhKw | StorageClass::HotInhI18n => {
            ComputedValue::Keyword(parent_inh.get_keyword(desc))
        }
        StorageClass::HotNonInhKw => ComputedValue::Keyword(parent_non_inh.get_keyword(desc)),
        StorageClass::HotInhScalar(slot) => arena
            .get_inh_scalar(parent_inh, slot as usize)
            .unwrap_or(ComputedValue::Auto),
        StorageClass::HotNonInhScalar(slot) => arena
            .get_non_inh_scalar(parent_non_inh, slot as usize)
            .unwrap_or(ComputedValue::Auto),
        StorageClass::ColdInh(slot) => arena
            .get_cold_inherited(parent_inh.cold_inh_id)
            .get_slot(slot as usize)
            .unwrap_or_else(|| {
                parse_computed_value(
                    desc,
                    initial_value_str(pid),
                    &CalcContext::default(),
                    Rgba8::BLACK,
                    &mut |_| 0,
                )
                .unwrap_or(ComputedValue::Normal)
            }),
        StorageClass::ColdGroup { group, inherited } => {
            let (mask, off) = if inherited {
                (parent_inh.cold_active_mask, parent_inh.cold_pool_offset)
            } else {
                (
                    parent_non_inh.cold_active_mask,
                    parent_non_inh.cold_pool_offset,
                )
            };
            arena
                .read_cold_value(mask, off, group as usize, desc.bit_offset)
                .unwrap_or_else(|| {
                    parse_computed_value(
                        desc,
                        initial_value_str(pid),
                        &CalcContext::default(),
                        Rgba8::BLACK,
                        &mut |_| 0,
                    )
                    .unwrap_or(ComputedValue::NoneVal)
                })
        }
    }
}

pub(crate) fn copy_cold_group_from_arena(
    arena: &StyleArena,
    mask: u16,
    off: u32,
    group: usize,
    dst: &mut Vec<(u16, ComputedValue)>,
) {
    let Some(slots) = COLD_GROUP_INH_SLOTS.get(group) else {
        return;
    };
    for &(local_slot, _) in *slots {
        if let Some(cv) = arena.read_cold_value(mask, off, group, local_slot) {
            dst.push((local_slot, cv));
        }
    }
}

pub(crate) fn is_content_active(arena: &StyleArena, non_inh_id: u32) -> bool {
    let Some(desc) = descriptor(PROP_CONTENT) else {
        return false;
    };
    let Some(rec) = arena.hot_non_inherited.get(non_inh_id as usize) else {
        return false;
    };
    let StorageClass::ColdGroup { group, .. } = desc.storage_class() else {
        return false;
    };
    if let Some(cv) = arena.read_cold_value(
        rec.cold_active_mask,
        rec.cold_pool_offset,
        group as usize,
        desc.bit_offset,
    ) {
        return !matches!(
            cv,
            ComputedValue::NoneVal | ComputedValue::Normal | ComputedValue::Keyword(_)
        );
    }
    false
}

#[inline]
pub(crate) fn extract_writing_mode_key(inh: &HotInherited) -> WritingModeKey {
    let wm = descriptor(PROP_WRITING_MODE).map_or(0, |d| inh.get_keyword(d) as u8);
    let rtl =
        descriptor(PROP_DIRECTION).and_then(|d| keyword_str(d, inh.get_keyword(d))) == Some("rtl");
    WritingModeKey::from_mode_dir(wm, rtl)
}

#[inline]
pub(crate) fn extract_color(inh: &HotInherited) -> Rgba8 {
    let Some(desc) = descriptor(PROP_COLOR) else {
        return Rgba8::BLACK;
    };
    match inh.get_scalar(desc.bit_width as usize) {
        Some(ComputedValue::Color(CssColor::Rgba(c))) => c,
        _ => Rgba8::BLACK,
    }
}

#[inline]
pub(crate) fn extract_font_size(inh: &HotInherited) -> f32 {
    let Some(desc) = descriptor(PROP_FONT_SIZE) else {
        return DEFAULT_FONT_SIZE_PX;
    };
    match inh.get_scalar(desc.bit_width as usize) {
        Some(ComputedValue::LengthPx(px)) if px.is_finite() && px > 0.0 => px,
        _ => DEFAULT_FONT_SIZE_PX,
    }
}

#[inline]
pub(crate) fn extract_font_weight(inh: &HotInherited) -> f32 {
    let Some(desc) = descriptor(PROP_FONT_WEIGHT) else {
        return DEFAULT_FONT_WEIGHT;
    };
    match inh.get_scalar(desc.bit_width as usize) {
        Some(ComputedValue::Number(w)) if w.is_finite() && w > 0.0 => w,
        Some(ComputedValue::Keyword(kw)) if keyword_str(desc, kw) == Some("bold") => BOLD_FONT_WEIGHT,
        _ => DEFAULT_FONT_WEIGHT,
    }
}

#[inline]
pub(crate) fn extract_line_height_px(
    arena: &StyleArena,
    inh: &HotInherited,
    elem_fs: f32,
) -> Option<f32> {
    let desc = descriptor(PROP_LINE_HEIGHT)?;
    match arena.get_inh_scalar(inh, desc.bit_width as usize)? {
        ComputedValue::LengthPx(px) if px.is_finite() && px > 0.0 => Some(px),
        ComputedValue::Number(n) if n.is_finite() && n > 0.0 => Some(n * elem_fs),
        ComputedValue::Percentage(p) if p.is_finite() && p > 0.0 => {
            Some(elem_fs * p * PERCENT_TO_FRACTION)
        }
        _ => None,
    }
}

#[inline]
pub(crate) fn contains_cq_unit_token(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i + 2 < b.len() {
        if i > 0
            && (b[i - 1].is_ascii_digit() || b[i - 1] == b'.')
            && (b[i] | 32) == b'c'
            && (b[i + 1] | 32) == b'q'
        {
            let rest = &b[i + 2..];
            let suffix_len = if rest.len() >= 3
                && (((rest[0] | 32) == b'm'
                    && (rest[1] | 32) == b'i'
                    && (rest[2] | 32) == b'n')
                    || ((rest[0] | 32) == b'm'
                        && (rest[1] | 32) == b'a'
                        && (rest[2] | 32) == b'x'))
            {
                3
            } else if matches!(rest.first().map(|c| c | 32), Some(b'w' | b'h' | b'i' | b'b')) {
                1
            } else {
                0
            };
            if suffix_len > 0 {
                let next = rest.get(suffix_len).copied().unwrap_or(b' ');
                if !next.is_ascii_alphanumeric() && next != b'-' && next != b'_' {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn apply_css_wide(
    scratch: &mut CascadeScratch,
    wide: CssWide,
    entry: CascadeRuleEntry,
    pid: PropertyId,
    desc: &PropertyDescriptor,
    parent_inh: &HotInherited,
    parent_non_inh: &HotNonInherited,
    calc_ctx: &CalcContext,
    current_color: Rgba8,
    arena: &mut StyleArena,
    seen: &mut [u64; 8],
    word: usize,
    bit: u64,
    inh: &mut HotInherited,
    non_inh: &mut HotNonInherited,
    cold_inh_dirty: &mut bool,
) -> Result<(), CssError> {
    match wide {
        CssWide::Revert => {
            seen[word] &= !bit;
            record_revert(&mut scratch.reverts, pid, RevertScope::Origin(entry.origin));
        }
        CssWide::RevertLayer => {
            seen[word] &= !bit;
            record_revert(
                &mut scratch.reverts,
                pid,
                RevertScope::Layer {
                    origin: entry.origin,
                    layer_order: entry.layer_order,
                    is_inline: entry.is_inline,
                },
            );
        }
        CssWide::Inherit => {
            seen[word] |= bit;
            let val = copy_computed_from_parents(arena, parent_inh, parent_non_inh, pid, desc);
            store_computed_into_builders(
                scratch,
                arena,
                pid,
                desc,
                val,
                inh,
                non_inh,
                cold_inh_dirty,
            )?;
            if pid == PROP_FONT_FAMILY {
                inh.font_family_slice_id = parent_inh.font_family_slice_id;
            }
        }
        CssWide::Initial => {
            seen[word] |= bit;
            let init_s = initial_value_str(pid);
            if let Some(cv) = parse_computed_checked(desc, init_s, calc_ctx, current_color, arena)?
            {
                store_computed_into_builders(
                    scratch,
                    arena,
                    pid,
                    desc,
                    cv,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                )?;
            }
        }
        CssWide::Unset => {
            seen[word] |= bit;
            if (desc.flags & FLAG_INHERITED) != 0 {
                let val = copy_computed_from_parents(arena, parent_inh, parent_non_inh, pid, desc);
                store_computed_into_builders(
                    scratch,
                    arena,
                    pid,
                    desc,
                    val,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                )?;
                if pid == PROP_FONT_FAMILY {
                    inh.font_family_slice_id = parent_inh.font_family_slice_id;
                }
            } else {
                let init_s = initial_value_str(pid);
                if let Some(cv) =
                    parse_computed_checked(desc, init_s, calc_ctx, current_color, arena)?
                {
                    store_computed_into_builders(
                        scratch,
                        arena,
                        pid,
                        desc,
                        cv,
                        inh,
                        non_inh,
                        cold_inh_dirty,
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[inline]
pub(crate) fn parse_computed_checked(
    desc: &PropertyDescriptor,
    raw: &str,
    calc_ctx: &CalcContext,
    current_color: Rgba8,
    arena: &mut StyleArena,
) -> Result<Option<ComputedValue>, CssError> {
    let mut err: Option<CssError> = None;
    let mut intern = |s: &str| match arena.intern_string(s) {
        Ok(id) => id,
        Err(e) => {
            if err.is_none() {
                err = Some(e);
            }
            0
        }
    };
    let cv = parse_computed_value(desc, raw, calc_ctx, current_color, &mut intern);
    if let Some(e) = err {
        return Err(e);
    }
    Ok(cv)
}

#[expect(clippy::too_many_arguments)]
#[inline]
pub(crate) fn eval_bytecode_checked(
    desc: &PropertyDescriptor,
    tag: ValueTag,
    payload: u16,
    extra: &[u32],
    text_pool: &DeclarationPool,
    calc_ctx: &CalcContext,
    current_color: Rgba8,
    arena: &mut StyleArena,
) -> Result<Option<ComputedValue>, CssError> {
    let mut err: Option<CssError> = None;
    let mut intern = |s: &str| match arena.intern_string(s) {
        Ok(id) => id,
        Err(e) => {
            if err.is_none() {
                err = Some(e);
            }
            0
        }
    };
    let cv = eval_bytecode_to_computed(
        desc,
        tag,
        payload,
        extra,
        text_pool,
        calc_ctx,
        current_color,
        &mut intern,
    );
    if let Some(e) = err {
        return Err(e);
    }
    Ok(cv)
}
