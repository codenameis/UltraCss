use crate::arena::{HotInherited, HotNonInherited, StyleArena};
use crate::bytecode::{CssWide, DeclarationPool, ValueTag, unpack_header};
use crate::calc::CalcContext;
use crate::color::ColorEvalContext;
use crate::error::CssError;
use crate::i18n::{
    WritingModeKey, resolve_logical_keyword, resolve_logical_property,
    resolve_text_align_match_parent,
};
use crate::media::MediaActiveMask;
use crate::parser::{RULE_FLAG_HAS_REVERT, RULE_FLAG_USES_LOGICAL, Stylesheet};
use crate::registry::{
    GrammarId, PROP_COLOR_SCHEME, PROP_LINE_HEIGHT, PROP_TEXT_ALIGN, PropertyId, descriptor,
    keyword_str,
};
use crate::values::ComputedValue;

use super::apply_values::{
    apply_css_wide, eval_bytecode_checked, is_early_font_scale_prop, is_reverted_for_entry,
    resolve_shadow_value, store_computed_into_builders,
};
use super::pending::{PendingSlotOutcome, eval_pending_shorthand_value, eval_var_slice_value};
use super::{CascadeRuleEntry, CascadeScratch};

pub(super) const BITSET_WORDS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CascadePassKind {
    ColorScheme,
    EarlyFontScale,
    LineHeight,
    Remaining,
}

#[expect(clippy::too_many_arguments)]
pub(super) fn evaluate_property_pass(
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
    color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    media_mask: &MediaActiveMask,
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
                && (sheet
                    .rule_headers
                    .get(e.rule_idx as usize)
                    .map_or(0, |h| h.flags)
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
                    *slot = scratch
                        .inline_pool
                        .words
                        .get(off + 1 + k)
                        .copied()
                        .unwrap_or(0);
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
                    color_ctx,
                    sheet,
                    media_mask,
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
            let block_end = cursor
                .saturating_add(block.word_len as usize)
                .min(sheet.pool.words.len());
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
                        color_ctx,
                        sheet,
                        media_mask,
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
    color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    media_mask: &MediaActiveMask,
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
        CascadePassKind::ColorScheme => pid == PROP_COLOR_SCHEME,
        CascadePassKind::EarlyFontScale => is_early_font_scale_prop(pid),
        CascadePassKind::LineHeight => pid == PROP_LINE_HEIGHT,
        CascadePassKind::Remaining => {
            !is_early_font_scale_prop(pid) && pid != PROP_LINE_HEIGHT && pid != PROP_COLOR_SCHEME
        }
    };
    if !in_pass {
        return Ok(());
    }

    let Some(desc) = descriptor(pid) else {
        return Ok(());
    };
    let p_idx = pid.0 as usize;
    let word = p_idx / 64;
    let bit = 1u64 << (p_idx % 64);
    if seen.get(word).is_none_or(|&w| (w & bit) != 0)
        || is_reverted_for_entry(&scratch.reverts, pid, entry)
    {
        return Ok(());
    }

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
            color_ctx,
            arena,
            seen,
            word,
            bit,
            inh,
            non_inh,
            cold_inh_dirty,
        );
    }

    let Some(slot) = seen.get_mut(word) else {
        return Ok(());
    };
    *slot |= bit;
    let computed = if tag == ValueTag::PendingShorthand {
        let pending_idx = extra.first().copied().unwrap_or(0);
        match eval_pending_shorthand_value(
            scratch,
            diagnostics,
            pid_raw,
            desc,
            entry.imp_pass,
            from_inline,
            pending_idx,
            calc_ctx,
            color_ctx,
            sheet,
            media_mask,
            arena,
            used_cq_runtime,
        )? {
            PendingSlotOutcome::CssWide(wide) => {
                return apply_css_wide(
                    scratch,
                    wide,
                    entry,
                    pid,
                    desc,
                    parent_inh,
                    parent_non_inh,
                    calc_ctx,
                    color_ctx,
                    arena,
                    seen,
                    word,
                    bit,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                );
            }
            PendingSlotOutcome::Computed(cv) => cv,
        }
    } else if tag == ValueTag::VarSlice {
        match eval_var_slice_value(
            scratch,
            diagnostics,
            desc,
            from_inline,
            payload,
            extra,
            calc_ctx,
            color_ctx,
            sheet,
            media_mask,
            arena,
            used_cq_runtime,
        )? {
            PendingSlotOutcome::CssWide(wide) => {
                return apply_css_wide(
                    scratch,
                    wide,
                    entry,
                    pid,
                    desc,
                    parent_inh,
                    parent_non_inh,
                    calc_ctx,
                    color_ctx,
                    arena,
                    seen,
                    word,
                    bit,
                    inh,
                    non_inh,
                    cold_inh_dirty,
                );
            }
            PendingSlotOutcome::Computed(cv) => cv,
        }
    } else if tag == ValueTag::RawSlice
        && GrammarId::from_u8(desc.grammar_id) == GrammarId::ShadowList
    {
        let text_pool = if from_inline {
            &scratch.inline_pool
        } else {
            &sheet.pool
        };
        let off = extra.first().copied().unwrap_or(0);
        resolve_shadow_value(
            text_pool.text_slice(off, payload),
            calc_ctx,
            color_ctx,
            arena,
        )?
    } else {
        let text_pool = if from_inline {
            &scratch.inline_pool
        } else {
            &sheet.pool
        };
        eval_bytecode_checked(
            desc, tag, payload, extra, text_pool, calc_ctx, color_ctx, arena,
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
    } else if tag == ValueTag::VarSlice || tag == ValueTag::PendingShorthand {
        apply_css_wide(
            scratch,
            CssWide::Unset,
            entry,
            pid,
            desc,
            parent_inh,
            parent_non_inh,
            calc_ctx,
            color_ctx,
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
