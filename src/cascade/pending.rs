use crate::arena::StyleArena;
use crate::bytecode::{CssWide, DeclarationPool, ValueTag, unpack_header};
use crate::calc::CalcContext;
use crate::color::ColorEvalContext;
use crate::error::CssError;
use crate::media::MediaActiveMask;
use crate::parser::Stylesheet;
use crate::registry::{GrammarId, PropertyDescriptor, PropertyId, ShorthandId};
use crate::selector::AtomTable;
use crate::values::{ComputedValue, compile_shorthand, contains_var_call, parse_css_wide_code};
use crate::var_eval::{VarResolveOutcome, resolve_var_into};

use super::CascadeScratch;
use super::apply_values::{
    contains_cq_unit_token, eval_bytecode_checked, parse_computed_checked, resolve_shadow_value,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum PendingSlotOutcome {
    CssWide(CssWide),
    Computed(Option<ComputedValue>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PendingEvalResult {
    Invalid,
    CssWide(CssWide),
    Expanded { word_start: u32, word_len: u16 },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingCacheEntry {
    pub from_inline: bool,
    pub pending_idx: u32,
    pub important: bool,
    pub used_cq: bool,
    pub result: PendingEvalResult,
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn resolve_pending_shorthand(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    sheet_pool: &DeclarationPool,
    sheet_atoms: &AtomTable,
    registered_props: &[crate::parser::RegisteredProperty],
    media_mask: &MediaActiveMask,
    arena: &mut StyleArena,
    pending_idx: u32,
    decl_imp: bool,
    from_inline: bool,
    used_cq_runtime: &mut bool,
) -> PendingEvalResult {
    if let Some(hit) = scratch.pending_cache.iter().find(|e| {
        e.from_inline == from_inline && e.pending_idx == pending_idx && e.important == decl_imp
    }) {
        if hit.used_cq {
            *used_cq_runtime = true;
        }
        return hit.result;
    }

    let entry = {
        let src_pool = if from_inline {
            &scratch.inline_pool
        } else {
            sheet_pool
        };
        src_pool.pending_shorthand(pending_idx)
    };
    let Some(pe) = entry else {
        return PendingEvalResult::Invalid;
    };

    let outcome = {
        let src_pool = if from_inline {
            &scratch.inline_pool
        } else {
            sheet_pool
        };
        let raw = src_pool.text_slice(pe.text_off, pe.text_len);
        scratch.var_buf_a.clear();
        scratch.var_stack.clear();
        resolve_var_into(
            raw,
            &scratch.custom_pairs,
            &[],
            sheet_atoms,
            registered_props,
            Some(media_mask),
            arena,
            &mut scratch.var_buf_a,
            &mut scratch.var_stack,
            0,
        )
    };

    let mut used_cq = false;
    let result = match outcome {
        Err(err) => {
            diagnostics.push(err);
            PendingEvalResult::Invalid
        }
        Ok(VarResolveOutcome::InvalidAtComputedValueTime) => PendingEvalResult::Invalid,
        Ok(VarResolveOutcome::Resolved) => {
            let res_trimmed = scratch.var_buf_a.trim();
            if contains_cq_unit_token(res_trimmed) {
                used_cq = true;
                *used_cq_runtime = true;
            }
            if let Some(wide_u16) = parse_css_wide_code(res_trimmed) {
                PendingEvalResult::CssWide(CssWide::from_u16(wide_u16))
            } else if res_trimmed.is_empty() || contains_var_call(res_trimmed) {
                PendingEvalResult::Invalid
            } else {
                let cp = scratch.pending_expanded_pool.checkpoint();
                if compile_shorthand(
                    ShorthandId(pe.shorthand_id),
                    res_trimmed,
                    decl_imp,
                    &mut scratch.pending_expanded_pool,
                )
                .is_ok()
                {
                    let word_start = u32::try_from(cp.words).unwrap_or(u32::MAX);
                    let len = scratch
                        .pending_expanded_pool
                        .words
                        .len()
                        .saturating_sub(cp.words);
                    let word_len = u16::try_from(len).unwrap_or(u16::MAX);
                    PendingEvalResult::Expanded {
                        word_start,
                        word_len,
                    }
                } else {
                    scratch.pending_expanded_pool.rollback(cp);
                    PendingEvalResult::Invalid
                }
            }
        }
    };

    scratch.pending_cache.push(PendingCacheEntry {
        from_inline,
        pending_idx,
        important: decl_imp,
        used_cq,
        result,
    });
    result
}

pub(crate) fn find_pending_longhand_instr(
    pool: &DeclarationPool,
    word_start: u32,
    word_len: u16,
    pid_raw: PropertyId,
) -> Option<(ValueTag, u16, [u32; 2], usize)> {
    let start = word_start as usize;
    let end = start
        .saturating_add(word_len as usize)
        .min(pool.words.len());
    let mut cursor = start;
    let mut found = None;
    while cursor < end {
        let header = pool.words[cursor];
        let (p, _, tag, payload) = unpack_header(header);
        let wlen = DeclarationPool::instruction_word_len(tag);
        let extra_end = (cursor + wlen).min(end);
        if p == pid_raw {
            let mut buf = [0u32; 2];
            let cnt = extra_end.saturating_sub(cursor + 1).min(2);
            for (k, slot) in buf.iter_mut().take(cnt).enumerate() {
                *slot = pool.words.get(cursor + 1 + k).copied().unwrap_or(0);
            }
            found = Some((tag, payload, buf, cnt));
        }
        cursor += wlen;
    }
    found
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn eval_pending_shorthand_value(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    pid_raw: PropertyId,
    desc: &PropertyDescriptor,
    decl_imp: bool,
    from_inline: bool,
    pending_idx: u32,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    media_mask: &MediaActiveMask,
    arena: &mut StyleArena,
    used_cq_runtime: &mut bool,
) -> Result<PendingSlotOutcome, CssError> {
    let res = resolve_pending_shorthand(
        scratch,
        diagnostics,
        &sheet.pool,
        &sheet.atoms,
        &sheet.registered_properties,
        media_mask,
        arena,
        pending_idx,
        decl_imp,
        from_inline,
        used_cq_runtime,
    );
    match res {
        PendingEvalResult::Invalid => Ok(PendingSlotOutcome::Computed(None)),
        PendingEvalResult::CssWide(wide) => Ok(PendingSlotOutcome::CssWide(wide)),
        PendingEvalResult::Expanded {
            word_start,
            word_len,
        } => {
            let Some((sub_tag, sub_payload, sub_extra, sub_cnt)) = find_pending_longhand_instr(
                &scratch.pending_expanded_pool,
                word_start,
                word_len,
                pid_raw,
            ) else {
                return Ok(PendingSlotOutcome::Computed(None));
            };
            if sub_tag == ValueTag::CssWide {
                return Ok(PendingSlotOutcome::CssWide(CssWide::from_u16(sub_payload)));
            }
            if sub_tag == ValueTag::PendingShorthand {
                return Ok(PendingSlotOutcome::Computed(None));
            }
            if sub_tag == ValueTag::RawSlice
                && GrammarId::from_u8(desc.grammar_id) == GrammarId::ShadowList
            {
                let off = sub_extra[..sub_cnt].first().copied().unwrap_or(0);
                let cv = resolve_shadow_value(
                    scratch.pending_expanded_pool.text_slice(off, sub_payload),
                    calc_ctx,
                    color_ctx,
                    arena,
                )?;
                return Ok(PendingSlotOutcome::Computed(cv));
            }
            let cv = eval_bytecode_checked(
                desc,
                sub_tag,
                sub_payload,
                &sub_extra[..sub_cnt],
                &scratch.pending_expanded_pool,
                calc_ctx,
                color_ctx,
                arena,
            )?;
            Ok(PendingSlotOutcome::Computed(cv))
        }
    }
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn eval_var_slice_value(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    desc: &PropertyDescriptor,
    from_inline: bool,
    payload: u16,
    extra: &[u32],
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    media_mask: &MediaActiveMask,
    arena: &mut StyleArena,
    used_cq_runtime: &mut bool,
) -> Result<PendingSlotOutcome, CssError> {
    scratch.var_buf_a.clear();
    scratch.var_stack.clear();
    let outcome = {
        let text_pool = if from_inline {
            &scratch.inline_pool
        } else {
            &sheet.pool
        };
        let off = extra.first().copied().unwrap_or(0);
        let raw = text_pool.text_slice(off, payload);
        resolve_var_into(
            raw,
            &scratch.custom_pairs,
            &[],
            &sheet.atoms,
            &sheet.registered_properties,
            Some(media_mask),
            arena,
            &mut scratch.var_buf_a,
            &mut scratch.var_stack,
            0,
        )
    };
    match outcome {
        Ok(VarResolveOutcome::InvalidAtComputedValueTime) => {
            Ok(PendingSlotOutcome::CssWide(CssWide::Unset))
        }
        Ok(VarResolveOutcome::Resolved) => {
            let res_trimmed = scratch.var_buf_a.trim();
            if contains_cq_unit_token(res_trimmed) {
                *used_cq_runtime = true;
            }
            if let Some(wide_u16) = parse_css_wide_code(res_trimmed) {
                Ok(PendingSlotOutcome::CssWide(CssWide::from_u16(wide_u16)))
            } else if res_trimmed.is_empty() {
                Ok(PendingSlotOutcome::CssWide(CssWide::Unset))
            } else if GrammarId::from_u8(desc.grammar_id) == GrammarId::ShadowList {
                Ok(PendingSlotOutcome::Computed(resolve_shadow_value(
                    res_trimmed,
                    calc_ctx,
                    color_ctx,
                    arena,
                )?))
            } else {
                Ok(PendingSlotOutcome::Computed(parse_computed_checked(
                    desc,
                    res_trimmed,
                    calc_ctx,
                    color_ctx,
                    arena,
                )?))
            }
        }
        Err(err) => {
            diagnostics.push(err);
            Ok(PendingSlotOutcome::CssWide(CssWide::Unset))
        }
    }
}
