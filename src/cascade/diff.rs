use crate::arena::cold::iter_cold_items;
use crate::arena::{
    DAMAGE_COMPOSITE, DAMAGE_CONTAINER, DAMAGE_LAYOUT, DAMAGE_NONE, DAMAGE_PAINT, StyleArena,
};
use crate::registry::{
    COLD_GROUP_SLOT_PIDS, COLD_INH_SLOT_PIDS, COMPOSITE_DAMAGE_MASK, DESCRIPTORS, FLAG_INHERITED,
    HOT_INH_I18N_PROPS, HOT_INH_KW_WORD_PROPS, HOT_INH_KW_WORDS, HOT_INH_SCALAR_PIDS,
    HOT_NON_INH_KW_WORD_PROPS, HOT_NON_INH_KW_WORDS, HOT_NON_INH_SCALAR_PIDS, LAYOUT_DAMAGE_MASK,
    PROP_CONTAINER_NAME, PROP_CONTAINER_TYPE, PROP_FONT_SIZE, PROP_LINE_HEIGHT, PROP_WRITING_MODE,
    PropertyDescriptor, PropertyId,
};
use crate::values::ComputedValue;

use super::container::is_container_type_active;
use super::set_mask_bit;

/// Computes exact changed-property bitmask and UI damage flags via sparse record & XOR diffing.
#[expect(clippy::too_many_arguments)]
pub(crate) fn diff_and_classify(
    arena: &StyleArena,
    old_inh_id: u32,
    old_non_inh_id: u32,
    new_inh_id: u32,
    new_non_inh_id: u32,
    old_before: Option<(u32, u32)>,
    new_before: Option<(u32, u32)>,
    old_after: Option<(u32, u32)>,
    new_after: Option<(u32, u32)>,
    cold_prev_scratch: &mut Vec<(u16, ComputedValue)>,
    cold_next_scratch: &mut Vec<(u16, ComputedValue)>,
    out_mask: &mut [u64; 8],
) -> u8 {
    diff_style_pair_sparse(
        arena,
        old_inh_id,
        old_non_inh_id,
        new_inh_id,
        new_non_inh_id,
        cold_prev_scratch,
        cold_next_scratch,
        out_mask,
    );

    let mut pseudo_toggled = false;
    match (old_before, new_before) {
        (Some((obi, obni)), Some((nbi, nbni))) => {
            diff_style_pair_sparse(
                arena,
                obi,
                obni,
                nbi,
                nbni,
                cold_prev_scratch,
                cold_next_scratch,
                out_mask,
            );
        }
        (a, b) if a != b => pseudo_toggled = true,
        _ => {}
    }
    match (old_after, new_after) {
        (Some((oai, oani)), Some((nai, nani))) => {
            diff_style_pair_sparse(
                arena,
                oai,
                oani,
                nai,
                nani,
                cold_prev_scratch,
                cold_next_scratch,
                out_mask,
            );
        }
        (a, b) if a != b => pseudo_toggled = true,
        _ => {}
    }

    let mut damage = if pseudo_toggled {
        DAMAGE_PAINT
    } else {
        DAMAGE_NONE
    };
    for (w_idx, &w) in out_mask.iter().enumerate() {
        if w == 0 {
            continue;
        }
        if (w & LAYOUT_DAMAGE_MASK[w_idx]) != 0 {
            damage |= DAMAGE_LAYOUT;
        }
        if (w & COMPOSITE_DAMAGE_MASK[w_idx]) != 0 {
            damage |= DAMAGE_COMPOSITE;
        }
        if (w & !COMPOSITE_DAMAGE_MASK[w_idx]) != 0 {
            damage |= DAMAGE_PAINT;
        }
    }

    if is_prop_changed(out_mask, PROP_CONTAINER_TYPE)
        || is_prop_changed(out_mask, PROP_CONTAINER_NAME)
        || is_prop_changed(out_mask, PROP_WRITING_MODE)
        || ((is_prop_changed(out_mask, PROP_FONT_SIZE)
            || is_prop_changed(out_mask, PROP_LINE_HEIGHT))
            && (is_container_type_active(arena, old_inh_id, old_non_inh_id)
                || is_container_type_active(arena, new_inh_id, new_non_inh_id)))
    {
        damage |= DAMAGE_CONTAINER;
    }

    damage
}

#[inline(always)]
pub(crate) fn is_prop_changed(mask: &[u64; 8], pid: PropertyId) -> bool {
    let idx = pid.0 as usize;
    let w = idx / 64;
    let b = idx % 64;
    mask.get(w).is_some_and(|&v| (v & (1u64 << b)) != 0)
}

#[expect(clippy::too_many_arguments)]
fn diff_style_pair_sparse(
    arena: &StyleArena,
    old_inh_id: u32,
    old_non_inh_id: u32,
    new_inh_id: u32,
    new_non_inh_id: u32,
    prev_buf: &mut Vec<(u16, ComputedValue)>,
    next_buf: &mut Vec<(u16, ComputedValue)>,
    out_mask: &mut [u64; 8],
) {
    if old_inh_id == new_inh_id && old_non_inh_id == new_non_inh_id {
        return;
    }

    if old_inh_id != new_inh_id
        && let (Some(old_inh), Some(new_inh)) = (
            arena.hot_inherited.get(old_inh_id as usize),
            arena.hot_inherited.get(new_inh_id as usize),
        )
    {
        for (w, &pids) in HOT_INH_KW_WORD_PROPS.iter().take(HOT_INH_KW_WORDS).enumerate() {
            if old_inh.keywords[w] != new_inh.keywords[w] {
                for &pid_raw in pids {
                    if let Some(desc) = DESCRIPTORS.get(pid_raw as usize)
                        && old_inh.get_keyword(desc) != new_inh.get_keyword(desc)
                    {
                        set_mask_bit(out_mask, PropertyId(pid_raw));
                    }
                }
            }
        }
        if old_inh.i18n_bits != new_inh.i18n_bits {
            for &pid_raw in HOT_INH_I18N_PROPS {
                if let Some(desc) = DESCRIPTORS.get(pid_raw as usize)
                    && old_inh.get_keyword(desc) != new_inh.get_keyword(desc)
                {
                    set_mask_bit(out_mask, PropertyId(pid_raw));
                }
            }
        }
        if old_inh.scalars != new_inh.scalars || old_inh.scalar_kinds != new_inh.scalar_kinds {
            for (slot, &pid_raw) in HOT_INH_SCALAR_PIDS.iter().enumerate() {
                if (old_inh.scalars[slot] != new_inh.scalars[slot]
                    || old_inh.scalar_kinds != new_inh.scalar_kinds)
                    && arena.get_inh_scalar(old_inh, slot) != arena.get_inh_scalar(new_inh, slot)
                {
                    set_mask_bit(out_mask, PropertyId(pid_raw));
                }
            }
        }
        if old_inh.cold_inh_id != new_inh.cold_inh_id {
            let old_c = arena.get_cold_inherited(old_inh.cold_inh_id);
            let new_c = arena.get_cold_inherited(new_inh.cold_inh_id);
            for (slot, &pid_raw) in COLD_INH_SLOT_PIDS.iter().enumerate() {
                if old_c.get_slot(slot) != new_c.get_slot(slot) {
                    set_mask_bit(out_mask, PropertyId(pid_raw));
                }
            }
        }

        if old_inh.cold_active_mask != new_inh.cold_active_mask
            || old_inh.cold_pool_offset != new_inh.cold_pool_offset
        {
            diff_cold_pool(
                arena,
                true,
                old_inh.cold_active_mask,
                old_inh.cold_pool_offset,
                new_inh.cold_active_mask,
                new_inh.cold_pool_offset,
                prev_buf,
                next_buf,
                out_mask,
            );
        }
    }

    if old_non_inh_id != new_non_inh_id
        && let (Some(old_non), Some(new_non)) = (
            arena.hot_non_inherited.get(old_non_inh_id as usize),
            arena.hot_non_inherited.get(new_non_inh_id as usize),
        )
    {
        for (w, &pids) in HOT_NON_INH_KW_WORD_PROPS
            .iter()
            .take(HOT_NON_INH_KW_WORDS)
            .enumerate()
        {
            if old_non.keywords[w] != new_non.keywords[w] {
                for &pid_raw in pids {
                    if let Some(desc) = DESCRIPTORS.get(pid_raw as usize)
                        && old_non.get_keyword(desc) != new_non.get_keyword(desc)
                    {
                        set_mask_bit(out_mask, PropertyId(pid_raw));
                    }
                }
            }
        }
        if old_non.scalars != new_non.scalars || old_non.scalar_kinds != new_non.scalar_kinds {
            for (slot, &pid_raw) in HOT_NON_INH_SCALAR_PIDS.iter().enumerate() {
                if (old_non.scalars[slot] != new_non.scalars[slot]
                    || old_non.scalar_kinds != new_non.scalar_kinds)
                    && arena.get_non_inh_scalar(old_non, slot)
                        != arena.get_non_inh_scalar(new_non, slot)
                {
                    set_mask_bit(out_mask, PropertyId(pid_raw));
                }
            }
        }

        if old_non.cold_active_mask != new_non.cold_active_mask
            || old_non.cold_pool_offset != new_non.cold_pool_offset
        {
            diff_cold_pool(
                arena,
                false,
                old_non.cold_active_mask,
                old_non.cold_pool_offset,
                new_non.cold_active_mask,
                new_non.cold_pool_offset,
                prev_buf,
                next_buf,
                out_mask,
            );
        }
    }
}

#[expect(clippy::too_many_arguments)]
fn diff_cold_pool(
    arena: &StyleArena,
    is_inh: bool,
    old_mask: u16,
    old_off: u32,
    new_mask: u16,
    new_off: u32,
    prev_buf: &mut Vec<(u16, ComputedValue)>,
    next_buf: &mut Vec<(u16, ComputedValue)>,
    out_mask: &mut [u64; 8],
) {
    let union = old_mask | new_mask;
    let mut rem = union;
    while rem != 0 {
        let g = rem.trailing_zeros() as usize;
        rem &= rem - 1;
        let bit = 1u16 << g;

        let old_rec = cold_record_words(arena, old_mask, old_off, g, bit);
        let new_rec = cold_record_words(arena, new_mask, new_off, g, bit);
        if old_rec == new_rec {
            continue;
        }
        prev_buf.clear();
        next_buf.clear();
        if let Some(words) = old_rec {
            iter_cold_items(words, |slot, cv| prev_buf.push((slot, cv)));
        }
        if let Some(words) = new_rec {
            iter_cold_items(words, |slot, cv| next_buf.push((slot, cv)));
        }

        let slot_pids = COLD_GROUP_SLOT_PIDS.get(g).copied().unwrap_or(&[]);
        for &(slot, pv) in prev_buf.iter() {
            let nv = next_buf.iter().find(|&&(s, _)| s == slot).map(|&(_, v)| v);
            if Some(pv) != nv
                && let Some(&pid_raw) = slot_pids.get(slot as usize)
                && let Some(desc) = DESCRIPTORS.get(pid_raw as usize)
                && ((desc.flags & FLAG_INHERITED) != 0) == is_inh
            {
                set_mask_bit(out_mask, PropertyId(pid_raw));
            }
        }
        for &(slot, _) in next_buf.iter() {
            if !prev_buf.iter().any(|&(s, _)| s == slot)
                && let Some(&pid_raw) = slot_pids.get(slot as usize)
                && let Some(desc) = DESCRIPTORS.get(pid_raw as usize)
                && ((desc.flags & FLAG_INHERITED) != 0) == is_inh
            {
                set_mask_bit(out_mask, PropertyId(pid_raw));
            }
        }
    }
}

#[inline]
fn cold_record_words(
    arena: &StyleArena,
    mask: u16,
    off: u32,
    group: usize,
    bit: u16,
) -> Option<&[u32]> {
    if (mask & bit) == 0 {
        return None;
    }
    let pop = (mask & (bit - 1)).count_ones();
    let rec_id = *arena.cold_pool.get((off + pop) as usize)?;
    let &(start, len) = arena.cold_records.get(group)?.get(rec_id as usize)?;
    arena
        .cold_items
        .get(start as usize..start as usize + len as usize)
}

/// Checks whether a 512-bit property change mask affects layout.
#[inline(always)]
pub fn has_layout_damage(changed_mask: &[u64; 8]) -> bool {
    let mut i = 0usize;
    while i < 8 {
        if (changed_mask[i] & LAYOUT_DAMAGE_MASK[i]) != 0 {
            return true;
        }
        i += 1;
    }
    false
}

/// Convenience check using [`crate::parser::is_layout_damage_prop`] when checking individual properties.
#[inline(always)]
pub fn prop_causes_layout(pid: PropertyId) -> bool {
    crate::parser::is_layout_damage_prop(pid)
}

const _: fn(&PropertyDescriptor) = |_| {};
