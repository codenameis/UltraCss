use crate::arena::{HotInherited, HotNonInherited, StyleArena};
use crate::bytecode::DeclarationPool;
use crate::calc::CalcContext;
use crate::color::ColorEvalContext;
use crate::error::CssError;
use crate::i18n::FontMetricsProvider;
use crate::i18n::font_metrics::{fallback_font_metrics, resolve_font_metrics};
use crate::media::{MediaActiveMask, MediaEnv};
use crate::parser::{CustomDecl, RULE_FLAG_HAS_EARLY_PROPS, Stylesheet};
use crate::var_eval::INLINE_CUSTOM_NAME_BIT;

use super::CascadeScratch;
use super::apply_pass::{BITSET_WORDS, CascadePassKind, evaluate_property_pass};
use super::apply_values::{
    CustomVarMeta, apply_custom_var_override, copy_cold_group_from_arena, extract_color,
    extract_font_size, extract_font_weight, extract_line_height_px, extract_writing_mode_key,
};
use super::container::ContainerDims;
use super::registered::{
    filter_non_inherited_registered, is_registered_inherited, resolve_registered_properties_pass1,
    resolve_registered_properties_pass2, resolve_registered_syntax_prepass,
};

const DEFAULT_LINE_HEIGHT_RATIO: f32 = 1.2;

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
    media_mask: &MediaActiveMask,
    metrics: &dyn FontMetricsProvider,
    arena: &mut StyleArena,
) -> Result<(u32, u32, bool), CssError> {
    scratch.custom_pairs.clear();
    scratch.custom_history.clear();
    scratch.pending_expanded_pool.clear();
    scratch.pending_cache.clear();
    scratch.deferred_reg_vars.clear();
    let parent_env_id = inherit_src_inh.custom_env_id;
    scratch
        .custom_pairs
        .extend_from_slice(arena.custom_env_slice(parent_env_id));
    filter_non_inherited_registered(
        &mut scratch.custom_pairs,
        &sheet.registered_properties,
        sheet,
        env,
    );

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
            let meta = CustomVarMeta {
                parent_env_id,
                entry,
                name_atom: cd.name_atom,
                is_inherited: is_registered_inherited(
                    cd.name_atom,
                    &sheet.registered_properties,
                    sheet,
                    env,
                ),
            };
            apply_custom_var_override(
                &mut scratch.custom_pairs,
                &mut scratch.custom_history,
                meta,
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
                let (n_off, n_len, v_off, v_len, is_imp) = scratch.inline_named_raw[idx];
                if is_imp != entry.imp_pass {
                    continue;
                }
                let name_atom = {
                    let raw_name = scratch.inline_pool.text_slice(n_off, n_len);
                    if let Some(atom) = sheet.atoms.get_id(raw_name) {
                        atom
                    } else {
                        INLINE_CUSTOM_NAME_BIT | arena.intern_string(raw_name)?
                    }
                };
                let raw_val = scratch.inline_pool.text_slice(v_off, v_len);
                let meta = CustomVarMeta {
                    parent_env_id,
                    entry,
                    name_atom,
                    is_inherited: is_registered_inherited(
                        name_atom,
                        &sheet.registered_properties,
                        sheet,
                        env,
                    ),
                };
                apply_custom_var_override(
                    &mut scratch.custom_pairs,
                    &mut scratch.custom_history,
                    meta,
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
    let root_fs = if is_root {
        parent_fs
    } else {
        arena.root_font_px
    };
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
    };
    let parent_color = extract_color(&parent_inh);
    let mut used_cq_runtime = false;

    let has_color_scheme_candidate = scratch.ordered_rules[..ordered_len].iter().any(|e| {
        e.is_inline
            || (sheet
                .rule_headers
                .get(e.rule_idx as usize)
                .map_or(0, |h| h.flags)
                & RULE_FLAG_HAS_EARLY_PROPS)
                != 0
    });
    if has_color_scheme_candidate {
        let initial_color_ctx = ColorEvalContext {
            current_color: Some(parent_color),
            is_dark: parent_inh.used_dark(env.prefers_dark),
        };
        if resolve_registered_syntax_prepass(
            scratch,
            diagnostics,
            parent_env_id,
            is_root,
            &parent_calc_ctx,
            initial_color_ctx,
            sheet,
            env,
            media_mask,
            arena,
            &mut used_cq_runtime,
        )? {
            inh.custom_env_id = arena.intern_custom_env(&scratch.custom_pairs)?;
            scratch.pending_cache.clear();
            scratch.pending_expanded_pool.clear();
        }
        evaluate_property_pass(
            scratch,
            diagnostics,
            CascadePassKind::ColorScheme,
            ordered_len,
            parent_wm_key,
            parent_rtl,
            is_root,
            &parent_inh,
            &parent_non_inh,
            &parent_calc_ctx,
            initial_color_ctx,
            sheet,
            media_mask,
            arena,
            &mut seen,
            &mut inh,
            &mut non_inh,
            &mut cold_inh_dirty,
            &mut used_cq_runtime,
        )?;
    }

    let elem_used_dark = inh.used_dark(env.prefers_dark);
    let early_color_ctx = ColorEvalContext {
        current_color: Some(parent_color),
        is_dark: elem_used_dark,
    };
    if resolve_registered_properties_pass1(
        scratch,
        diagnostics,
        parent_env_id,
        is_root,
        &parent_calc_ctx,
        early_color_ctx,
        sheet,
        env,
        media_mask,
        arena,
        &mut used_cq_runtime,
    )? {
        inh.custom_env_id = arena.intern_custom_env(&scratch.custom_pairs)?;
        scratch.pending_cache.clear();
        scratch.pending_expanded_pool.clear();
    }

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
        early_color_ctx,
        sheet,
        media_mask,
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
    let provided_metrics = metrics.metrics(
        &fam_buf[..fam_len],
        elem_fs,
        elem_weight,
        early_wm_key.is_vertical(),
    );
    let mut elem_metrics = resolve_font_metrics(
        metrics,
        &fam_buf[..fam_len],
        elem_fs,
        elem_weight,
        elem_fs * DEFAULT_LINE_HEIGHT_RATIO,
        early_wm_key.is_vertical(),
    );

    let elem_color = extract_color(&inh);
    let elem_color_ctx = ColorEvalContext {
        current_color: Some(elem_color),
        is_dark: elem_used_dark,
    };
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
    };
    let _ = &provided_metrics;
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
        elem_color_ctx,
        sheet,
        media_mask,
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
        ..lh_calc_ctx
    };
    if resolve_registered_properties_pass2(
        scratch,
        parent_env_id,
        &elem_calc_ctx,
        elem_color_ctx,
        sheet,
        env,
        arena,
        &mut used_cq_runtime,
    )? {
        inh.custom_env_id = arena.intern_custom_env(&scratch.custom_pairs)?;
        scratch.pending_cache.clear();
        scratch.pending_expanded_pool.clear();
    }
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
        elem_color_ctx,
        sheet,
        media_mask,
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

    let inh_groups = intern_cold_groups(arena, &scratch.cold_inh)?;
    let (inh_mask, inh_off) = arena.push_cold_mask_pool(&inh_groups)?;
    inh.cold_active_mask = inh_mask;
    inh.cold_pool_offset = inh_off;

    let non_inh_groups = intern_cold_groups(arena, &scratch.cold_non_inh)?;
    let (non_inh_mask, non_inh_off) = arena.push_cold_mask_pool(&non_inh_groups)?;
    non_inh.cold_active_mask = non_inh_mask;
    non_inh.cold_pool_offset = non_inh_off;

    let inh_id = arena.intern_inherited(inh)?;
    let non_inh_id = arena.intern_non_inherited(non_inh)?;
    Ok((inh_id, non_inh_id, used_cq_runtime))
}

fn intern_cold_groups(
    arena: &mut StyleArena,
    buckets: &[Vec<(u16, crate::values::ComputedValue)>; 16],
) -> Result<[Option<u32>; 16], CssError> {
    let mut groups: [Option<u32>; 16] = [None; 16];
    for (g, list) in buckets.iter().enumerate() {
        if !list.is_empty() {
            groups[g] = Some(arena.intern_cold_group(g, list)?);
        }
    }
    Ok(groups)
}
