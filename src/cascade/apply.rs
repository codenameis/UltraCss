use crate::arena::{HotInherited, HotNonInherited, StyleArena};
use crate::bytecode::{CssWide, DeclarationPool, ValueTag, unpack_header};
use crate::calc::CalcContext;
use crate::color::Rgba8;
use crate::error::CssError;
use crate::i18n::font_metrics::{fallback_font_metrics, resolve_font_metrics};
use crate::i18n::{
    FontMetricsProvider, WritingModeKey, resolve_logical_keyword, resolve_logical_property,
    resolve_text_align_match_parent,
};
use crate::media::MediaEnv;
use crate::parser::{
    CustomDecl, RULE_FLAG_HAS_REVERT, RULE_FLAG_USES_LOGICAL, Stylesheet,
};
use crate::registry::{
    GrammarId, PROP_LINE_HEIGHT, PROP_TEXT_ALIGN, PropertyId, descriptor, keyword_str,
};
use crate::values::{ComputedValue, parse_css_wide_code};
use crate::var_eval::{INLINE_CUSTOM_NAME_BIT, VarResolveOutcome, resolve_var_into};

use super::apply_values::{
    apply_css_wide, apply_custom_var_override, contains_cq_unit_token, copy_cold_group_from_arena,
    eval_bytecode_checked, extract_color, extract_font_size, extract_font_weight,
    extract_line_height_px, extract_writing_mode_key, is_early_font_scale_prop,
    is_reverted_for_entry, parse_computed_checked, resolve_shadow_value,
    store_computed_into_builders,
};
use super::container::ContainerDims;
use super::{CascadeRuleEntry, CascadeScratch};

const DEFAULT_LINE_HEIGHT_RATIO: f32 = 1.2;
const BITSET_WORDS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CascadePassKind {
    EarlyFontScale,
    LineHeight,
    Remaining,
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn apply_cascade(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    parent_inh: HotInherited,
    parent_non_inh: HotNonInherited,
    inherit_src_inh: HotInherited,
    elem_lang_opt: Option<&str>,
    is_root: bool,
    cq_dims: ContainerDims,
    sheet: &Stylesheet,
    env: &MediaEnv,
    metrics: &dyn FontMetricsProvider,
    arena: &mut StyleArena,
) -> Result<(u32, u32, bool), CssError> {
    scratch.custom_pairs.clear();
    scratch.custom_history.clear();
    let parent_env_id = inherit_src_inh.custom_env_id;
    scratch
        .custom_pairs
        .extend_from_slice(arena.custom_env_slice(parent_env_id));

    let ordered_len = scratch.ordered_rules.len();
    for i in (0..ordered_len).rev() {
        let entry = scratch.ordered_rules[i];
        let (custom_decls, text_pool, is_reversed): (&[CustomDecl], &DeclarationPool, bool) =
            if entry.is_inline {
                (&scratch.inline_customs, &scratch.inline_pool, false)
            } else if let Some(rule) = sheet.rules.get(entry.rule_idx as usize) {
                (sheet.custom_decls_slice(rule), &sheet.pool, true)
            } else {
                continue;
            };

        let mut apply_one = |cd: CustomDecl| -> Result<(), CssError> {
            if cd.important != entry.imp_pass {
                return Ok(());
            }
            let raw_val = text_pool.text_slice(cd.val_off, cd.val_len);
            apply_custom_var_override(
                &mut scratch.custom_pairs,
                &mut scratch.custom_history,
                parent_env_id,
                entry,
                cd.name_atom,
                raw_val,
                arena,
            )
        };
        if is_reversed {
            for &cd in custom_decls.iter().rev() {
                apply_one(cd)?;
            }
        } else {
            for &cd in custom_decls {
                apply_one(cd)?;
            }
        }

        if entry.is_inline {
            for idx in 0..scratch.inline_named_raw.len() {
                let span = scratch.inline_named_raw[idx];
                if span.important != entry.imp_pass {
                    continue;
                }
                let raw_name = scratch.inline_pool.text_slice(span.name_off, span.name_len);
                let name_atom = if let Some(atom) = sheet.atoms.get_id(raw_name) {
                    atom
                } else {
                    INLINE_CUSTOM_NAME_BIT | arena.intern_string(raw_name)?
                };
                let raw_val = scratch.inline_pool.text_slice(span.val_off, span.val_len);
                apply_custom_var_override(
                    &mut scratch.custom_pairs,
                    &mut scratch.custom_history,
                    parent_env_id,
                    entry,
                    name_atom,
                    raw_val,
                    arena,
                )?;
            }
        }
    }

    let custom_env_id = arena.intern_custom_env(&scratch.custom_pairs)?;
    let mut seen = [0u64; BITSET_WORDS];
    let mut inh = inherit_src_inh;
    inh.custom_env_id = custom_env_id;
    if let Some(raw_lang) = elem_lang_opt {
        let trimmed = raw_lang.trim();
        inh.effective_lang_str_id = if trimmed.is_empty() {
            0
        } else {
            arena.intern_string(trimmed)?
        };
    }

    let mut non_inh = arena.initial_non_inherited();
    scratch.cold_inh_builder = *arena.get_cold_inherited(inh.cold_inh_id);
    let mut cold_inh_dirty = false;
    scratch.clear_cold();
    if inh.cold_active_mask != 0 {
        for (g, dst) in scratch.cold_inh.iter_mut().enumerate() {
            if (inh.cold_active_mask & (1u16 << g)) != 0 {
                copy_cold_group_from_arena(
                    arena,
                    inh.cold_active_mask,
                    inh.cold_pool_offset,
                    g,
                    dst,
                );
            }
        }
    }

    let parent_wm_key = extract_writing_mode_key(&parent_inh);
    let parent_rtl = parent_wm_key.is_rtl();
    let parent_fs = extract_font_size(&parent_inh);
    let root_fs = if is_root { parent_fs } else { arena.root_font_px };
    let root_metrics = if is_root {
        fallback_font_metrics(root_fs, root_fs * DEFAULT_LINE_HEIGHT_RATIO)
    } else {
        arena.root_metrics
    };
    let parent_calc_ctx = CalcContext {
        root_font_px: root_fs,
        elem_font_px: parent_fs,
        viewport_w: env.viewport_w,
        viewport_h: env.viewport_h,
        root_metrics,
        elem_metrics: root_metrics,
        container_w_px: cq_dims.width,
        container_h_px: cq_dims.height,
        container_inline_px: cq_dims.inline,
        container_block_px: cq_dims.block,
        pct_base_px: Some(parent_fs),
    };
    let parent_color = extract_color(&parent_inh);
    let mut used_cq_runtime = false;

    evaluate_property_pass(
        scratch,
        diagnostics,
        CascadePassKind::EarlyFontScale,
        ordered_len,
        parent_wm_key,
        parent_rtl,
        is_root,
        &parent_inh,
        &parent_non_inh,
        &parent_calc_ctx,
        parent_color,
        sheet,
        arena,
        &mut seen,
        &mut inh,
        &mut non_inh,
        &mut cold_inh_dirty,
        &mut used_cq_runtime,
    )?;

    let early_wm_key = extract_writing_mode_key(&inh);
    let elem_fs = extract_font_size(&inh);
    let elem_weight = extract_font_weight(&inh);
    let mut fam_buf: [&str; 32] = [""; 32];
    let fam_len = {
        let ids = arena.font_family_span_ids(inh.font_family_slice_id);
        let len = ids.len().min(32);
        for (idx, &sid) in ids.iter().take(len).enumerate() {
            fam_buf[idx] = arena.get_string(sid);
        }
        len
    };
    let mut elem_metrics = resolve_font_metrics(
        metrics,
        &fam_buf[..fam_len],
        elem_fs,
        elem_weight,
        elem_fs * DEFAULT_LINE_HEIGHT_RATIO,
        early_wm_key.is_vertical(),
    );

    let elem_color = extract_color(&inh);
    let mid_root_fs = if is_root { elem_fs } else { arena.root_font_px };
    let mut mid_root_metrics = if is_root {
        elem_metrics
    } else {
        arena.root_metrics
    };
    if is_root {
        arena.root_font_px = elem_fs;
        arena.root_metrics = elem_metrics;
    }

    let lh_calc_ctx = CalcContext {
        root_font_px: mid_root_fs,
        elem_font_px: elem_fs,
        viewport_w: env.viewport_w,
        viewport_h: env.viewport_h,
        root_metrics: mid_root_metrics,
        elem_metrics,
        container_w_px: cq_dims.width,
        container_h_px: cq_dims.height,
        container_inline_px: cq_dims.inline,
        container_block_px: cq_dims.block,
        pct_base_px: Some(elem_fs),
    };
    evaluate_property_pass(
        scratch,
        diagnostics,
        CascadePassKind::LineHeight,
        ordered_len,
        early_wm_key,
        parent_rtl,
        is_root,
        &parent_inh,
        &parent_non_inh,
        &lh_calc_ctx,
        elem_color,
        sheet,
        arena,
        &mut seen,
        &mut inh,
        &mut non_inh,
        &mut cold_inh_dirty,
        &mut used_cq_runtime,
    )?;

    if let Some(lh_px) = extract_line_height_px(arena, &inh, elem_fs) {
        elem_metrics.line_height_px = lh_px;
        if is_root {
            mid_root_metrics.line_height_px = lh_px;
            arena.root_metrics.line_height_px = lh_px;
        }
    }

    let elem_calc_ctx = CalcContext {
        elem_metrics,
        root_metrics: mid_root_metrics,
        pct_base_px: None,
        ..lh_calc_ctx
    };
    evaluate_property_pass(
        scratch,
        diagnostics,
        CascadePassKind::Remaining,
        ordered_len,
        early_wm_key,
        parent_rtl,
        is_root,
        &parent_inh,
        &parent_non_inh,
        &elem_calc_ctx,
        elem_color,
        sheet,
        arena,
        &mut seen,
        &mut inh,
        &mut non_inh,
        &mut cold_inh_dirty,
        &mut used_cq_runtime,
    )?;

    if cold_inh_dirty {
        inh.cold_inh_id = arena.intern_cold_inherited(scratch.cold_inh_builder)?;
    }

    let mut inh_groups: [Option<u32>; 16] = [None; 16];
    for g in 0..16 {
        if !scratch.cold_inh[g].is_empty() {
            inh_groups[g] = Some(arena.intern_cold_group(g, &scratch.cold_inh[g])?);
        }
    }
    let (inh_mask, inh_off) = arena.push_cold_mask_pool(&inh_groups)?;
    inh.cold_active_mask = inh_mask;
    inh.cold_pool_offset = inh_off;

    let mut non_inh_groups: [Option<u32>; 16] = [None; 16];
    for g in 0..16 {
        if !scratch.cold_non_inh[g].is_empty() {
            non_inh_groups[g] = Some(arena.intern_cold_group(g, &scratch.cold_non_inh[g])?);
        }
    }
    let (non_inh_mask, non_inh_off) = arena.push_cold_mask_pool(&non_inh_groups)?;
    non_inh.cold_active_mask = non_inh_mask;
    non_inh.cold_pool_offset = non_inh_off;

    let inh_id = arena.intern_inherited(inh)?;
    let non_inh_id = arena.intern_non_inherited(non_inh)?;
    Ok((inh_id, non_inh_id, used_cq_runtime))
}

#[expect(clippy::too_many_arguments)]
fn evaluate_property_pass(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    pass: CascadePassKind,
    ordered_len: usize,
    wm_key: WritingModeKey,
    parent_rtl: bool,
    is_root: bool,
    parent_inh: &HotInherited,
    parent_non_inh: &HotNonInherited,
    calc_ctx: &CalcContext,
    current_color: Rgba8,
    sheet: &Stylesheet,
    arena: &mut StyleArena,
    seen: &mut [u64; BITSET_WORDS],
    inh: &mut HotInherited,
    non_inh: &mut HotNonInherited,
    cold_inh_dirty: &mut bool,
    used_cq_runtime: &mut bool,
) -> Result<(), CssError> {
    scratch.reverts.clear();
    let use_bitmask_skip = pass == CascadePassKind::Remaining
        && scratch.ordered_rules[..ordered_len].iter().all(|e| {
            !e.is_inline
                && (sheet.rule_headers.get(e.rule_idx as usize).map_or(0, |h| h.flags)
                    & (RULE_FLAG_HAS_REVERT | RULE_FLAG_USES_LOGICAL))
                    == 0
        });
    let mut unassigned = [0u64; BITSET_WORDS];
    if use_bitmask_skip {
        for &e in &scratch.ordered_rules[..ordered_len] {
            let rmask = if e.imp_pass {
                sheet.rule_imp_masks.get(e.rule_idx as usize)
            } else {
                sheet.rule_normal_masks.get(e.rule_idx as usize)
            };
            if let Some(rmask) = rmask {
                for (u, (&m, &s)) in unassigned.iter_mut().zip(rmask.iter().zip(seen.iter())) {
                    *u |= m & !s;
                }
            }
        }
        if unassigned == [0u64; BITSET_WORDS] {
            return Ok(());
        }
    }

    for idx in 0..ordered_len {
        let entry = scratch.ordered_rules[idx];
        if entry.is_inline {
            let len = scratch.inline_pool.words.len();
            scratch.rule_instr_offs.clear();
            let mut cursor = 0usize;
            while cursor < len {
                let header = scratch.inline_pool.words[cursor];
                let (_, _, tag, _) = unpack_header(header);
                scratch.rule_instr_offs.push(cursor);
                cursor += DeclarationPool::instruction_word_len(tag);
            }
            for rev_i in (0..scratch.rule_instr_offs.len()).rev() {
                let off = scratch.rule_instr_offs[rev_i];
                let header = scratch.inline_pool.words[off];
                let (pid_raw, decl_imp, tag, payload) = unpack_header(header);
                if decl_imp != entry.imp_pass {
                    continue;
                }
                let wlen = DeclarationPool::instruction_word_len(tag);
                let mut extra_buf = [0u32; 2];
                let extra_cnt = (wlen - 1).min(2);
                for (k, slot) in extra_buf.iter_mut().take(extra_cnt).enumerate() {
                    *slot = scratch.inline_pool.words.get(off + 1 + k).copied().unwrap_or(0);
                }
                apply_instruction(
                    scratch,
                    diagnostics,
                    pass,
                    entry,
                    wm_key,
                    parent_rtl,
                    is_root,
                    parent_inh,
                    parent_non_inh,
                    calc_ctx,
                    current_color,
                    sheet,
                    arena,
                    seen,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                    used_cq_runtime,
                    pid_raw,
                    tag,
                    payload,
                    &extra_buf[..extra_cnt],
                    true,
                )?;
            }
        } else {
            if use_bitmask_skip {
                let rmask = if entry.imp_pass {
                    sheet.rule_imp_masks.get(entry.rule_idx as usize)
                } else {
                    sheet.rule_normal_masks.get(entry.rule_idx as usize)
                };
                if let Some(rmask) = rmask {
                    let mut overlap = 0u64;
                    for (&m, &u) in rmask.iter().zip(unassigned.iter()) {
                        overlap |= m & u;
                    }
                    if overlap == 0 {
                        continue;
                    }
                }
            }
            let Some(rule) = sheet.rules.get(entry.rule_idx as usize) else {
                continue;
            };
            let block = rule.decls;
            let mut cursor = block.word_start as usize;
            let block_end = cursor.saturating_add(block.word_len as usize).min(sheet.pool.words.len());
            while cursor < block_end {
                let header = sheet.pool.words[cursor];
                let (pid_raw, decl_imp, tag, payload) = unpack_header(header);
                let wlen = DeclarationPool::instruction_word_len(tag);
                let extra_end = (cursor + wlen).min(block_end);
                if decl_imp == entry.imp_pass {
                    apply_instruction(
                        scratch,
                        diagnostics,
                        pass,
                        entry,
                        wm_key,
                        parent_rtl,
                        is_root,
                        parent_inh,
                        parent_non_inh,
                        calc_ctx,
                        current_color,
                        sheet,
                        arena,
                        seen,
                        inh,
                        non_inh,
                        cold_inh_dirty,
                        used_cq_runtime,
                        pid_raw,
                        tag,
                        payload,
                        &sheet.pool.words[cursor + 1..extra_end],
                        false,
                    )?;
                }
                cursor += wlen;
            }
            if use_bitmask_skip {
                let mut rem = 0u64;
                for (u, &s) in unassigned.iter_mut().zip(seen.iter()) {
                    *u &= !s;
                    rem |= *u;
                }
                if rem == 0 {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[expect(clippy::too_many_arguments)]
fn apply_instruction(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    pass: CascadePassKind,
    entry: CascadeRuleEntry,
    wm_key: WritingModeKey,
    parent_rtl: bool,
    is_root: bool,
    parent_inh: &HotInherited,
    parent_non_inh: &HotNonInherited,
    calc_ctx: &CalcContext,
    current_color: Rgba8,
    sheet: &Stylesheet,
    arena: &mut StyleArena,
    seen: &mut [u64; BITSET_WORDS],
    inh: &mut HotInherited,
    non_inh: &mut HotNonInherited,
    cold_inh_dirty: &mut bool,
    used_cq_runtime: &mut bool,
    pid_raw: PropertyId,
    tag: ValueTag,
    payload: u16,
    extra: &[u32],
    from_inline: bool,
) -> Result<(), CssError> {
    let pid = if pass == CascadePassKind::Remaining {
        resolve_logical_property(wm_key, pid_raw)
    } else {
        pid_raw
    };
    let in_pass = match pass {
        CascadePassKind::EarlyFontScale => is_early_font_scale_prop(pid),
        CascadePassKind::LineHeight => pid == PROP_LINE_HEIGHT,
        CascadePassKind::Remaining => !is_early_font_scale_prop(pid) && pid != PROP_LINE_HEIGHT,
    };
    if !in_pass {
        return Ok(());
    }

    let p_idx = pid.0 as usize;
    let word = p_idx / 64;
    let bit = 1u64 << (p_idx % 64);
    if (seen[word] & bit) != 0 || is_reverted_for_entry(&scratch.reverts, pid, entry) {
        return Ok(());
    }
    let Some(desc) = descriptor(pid) else {
        return Ok(());
    };

    if tag == ValueTag::CssWide {
        return apply_css_wide(
            scratch,
            CssWide::from_u16(payload),
            entry,
            pid,
            desc,
            parent_inh,
            parent_non_inh,
            calc_ctx,
            current_color,
            arena,
            seen,
            word,
            bit,
            inh,
            non_inh,
            cold_inh_dirty,
        );
    }

    seen[word] |= bit;
    let text_pool = if from_inline {
        &scratch.inline_pool
    } else {
        &sheet.pool
    };
    let computed = if tag == ValueTag::VarSlice {
        let off = extra.first().copied().unwrap_or(0);
        let raw = text_pool.text_slice(off, payload);
        scratch.var_buf_a.clear();
        scratch.var_stack.clear();
        match resolve_var_into(
            raw,
            &scratch.custom_pairs,
            &sheet.atoms,
            arena,
            &mut scratch.var_buf_a,
            &mut scratch.var_stack,
            0,
        ) {
            Ok(VarResolveOutcome::InvalidAtComputedValueTime) => {
                return apply_css_wide(
                    scratch,
                    CssWide::Unset,
                    entry,
                    pid,
                    desc,
                    parent_inh,
                    parent_non_inh,
                    calc_ctx,
                    current_color,
                    arena,
                    seen,
                    word,
                    bit,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                );
            }
            Ok(VarResolveOutcome::Resolved) => {
                let res_trimmed = scratch.var_buf_a.trim();
                if contains_cq_unit_token(res_trimmed) {
                    *used_cq_runtime = true;
                }
                if let Some(wide_u16) = parse_css_wide_code(res_trimmed) {
                    return apply_css_wide(
                        scratch,
                        CssWide::from_u16(wide_u16),
                        entry,
                        pid,
                        desc,
                        parent_inh,
                        parent_non_inh,
                        calc_ctx,
                        current_color,
                        arena,
                        seen,
                        word,
                        bit,
                        inh,
                        non_inh,
                        cold_inh_dirty,
                    );
                } else if res_trimmed.is_empty() {
                    return apply_css_wide(
                        scratch,
                        CssWide::Unset,
                        entry,
                        pid,
                        desc,
                        parent_inh,
                        parent_non_inh,
                        calc_ctx,
                        current_color,
                        arena,
                        seen,
                        word,
                        bit,
                        inh,
                        non_inh,
                        cold_inh_dirty,
                    );
                } else if GrammarId::from_u8(desc.grammar_id) == GrammarId::ShadowList {
                    resolve_shadow_value(
                        res_trimmed,
                        calc_ctx,
                        current_color,
                        &mut scratch.shadow_scratch,
                        arena,
                    )?
                } else {
                    parse_computed_checked(desc, res_trimmed, calc_ctx, current_color, arena)?
                }
            }
            Err(err) => {
                diagnostics.push(err);
                return apply_css_wide(
                    scratch,
                    CssWide::Unset,
                    entry,
                    pid,
                    desc,
                    parent_inh,
                    parent_non_inh,
                    calc_ctx,
                    current_color,
                    arena,
                    seen,
                    word,
                    bit,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                );
            }
        }
    } else if tag == ValueTag::RawSlice && GrammarId::from_u8(desc.grammar_id) == GrammarId::ShadowList
    {
        let off = extra.first().copied().unwrap_or(0);
        resolve_shadow_value(
            text_pool.text_slice(off, payload),
            calc_ctx,
            current_color,
            &mut scratch.shadow_scratch,
            arena,
        )?
    } else {
        eval_bytecode_checked(
            desc,
            tag,
            payload,
            extra,
            text_pool,
            calc_ctx,
            current_color,
            arena,
        )?
    };

    if let Some(mut cv) = computed {
        if let ComputedValue::Keyword(kw) = cv {
            let resolved_kw = if pid == PROP_TEXT_ALIGN
                && keyword_str(desc, kw).is_some_and(|s| s == "match-parent")
            {
                resolve_text_align_match_parent(parent_inh.get_keyword(desc), parent_rtl, is_root)
            } else {
                resolve_logical_keyword(wm_key, pid, kw, parent_rtl)
            };
            cv = ComputedValue::Keyword(resolved_kw);
        }
        store_computed_into_builders(scratch, arena, pid, desc, cv, inh, non_inh, cold_inh_dirty)?;
    } else if tag == ValueTag::VarSlice {
        apply_css_wide(
            scratch,
            CssWide::Unset,
            entry,
            pid,
            desc,
            parent_inh,
            parent_non_inh,
            calc_ctx,
            current_color,
            arena,
            seen,
            word,
            bit,
            inh,
            non_inh,
            cold_inh_dirty,
        )?;
    }
    Ok(())
}
