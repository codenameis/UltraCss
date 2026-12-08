use crate::arena::{CustomVarPair, StyleArena};
use crate::calc::CalcContext;
use crate::color::{ColorEvalContext, uses_light_dark};
use crate::error::CssError;
use crate::media::{MediaActiveMask, MediaEnv};
use crate::parser::{
    RegisteredProperty, Stylesheet, needs_element_context_for_registered_value,
    validate_and_compute_registered_value,
};
use crate::values::contains_var_call;
use crate::var_eval::{VarResolveOutcome, resolve_var_into};

use super::{CascadeScratch, apply_values::contains_cq_unit_token};

#[inline]
fn active_registered_for_atom<'a>(
    registered: &'a [RegisteredProperty],
    name_atom: u32,
    sheet: &Stylesheet,
    env: &MediaEnv,
) -> Option<(usize, &'a RegisteredProperty)> {
    registered
        .iter()
        .enumerate()
        .rev()
        .find(|(_, reg)| reg.name_atom == name_atom && sheet.is_media_active(reg.media_idx, env))
}

#[inline]
fn is_effective_active_reg(
    registered: &[RegisteredProperty],
    idx: usize,
    sheet: &Stylesheet,
    env: &MediaEnv,
) -> bool {
    let reg = &registered[idx];
    if !sheet.is_media_active(reg.media_idx, env) {
        return false;
    }
    !registered[idx + 1..]
        .iter()
        .any(|later| later.name_atom == reg.name_atom && sheet.is_media_active(later.media_idx, env))
}

#[inline]
pub(crate) fn filter_non_inherited_registered(
    custom_pairs: &mut Vec<CustomVarPair>,
    registered: &[RegisteredProperty],
    sheet: &Stylesheet,
    env: &MediaEnv,
) {
    if registered.is_empty() || custom_pairs.is_empty() {
        return;
    }
    custom_pairs.retain(|pair| {
        active_registered_for_atom(registered, pair.name_atom, sheet, env)
            .is_none_or(|(_, reg)| reg.inherits)
    });
}

#[inline]
pub(crate) fn is_registered_inherited(
    name_atom: u32,
    registered: &[RegisteredProperty],
    sheet: &Stylesheet,
    env: &MediaEnv,
) -> bool {
    active_registered_for_atom(registered, name_atom, sheet, env)
        .is_none_or(|(_, reg)| reg.inherits)
}

fn revert_registered_to_fallback(
    custom_pairs: &mut Vec<CustomVarPair>,
    parent_env_id: u32,
    reg: &RegisteredProperty,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    arena: &mut StyleArena,
    used_cq_runtime: &mut bool,
) -> Result<(), CssError> {
    if reg.inherits
        && let Some(parent_pair) = arena
            .custom_env_slice(parent_env_id)
            .iter()
            .find(|p| p.name_atom == reg.name_atom)
    {
        if let Some(ex) = custom_pairs.iter_mut().find(|p| p.name_atom == reg.name_atom) {
            ex.text_id = parent_pair.text_id;
        } else {
            custom_pairs.push(*parent_pair);
        }
        return Ok(());
    }
    if let Some(init) = reg.initial_value.as_deref() {
        if contains_cq_unit_token(init) {
            *used_cq_runtime = true;
        }
        let computed = validate_and_compute_registered_value(&reg.syntax, init, calc_ctx, color_ctx)
            .unwrap_or_else(|| init.to_owned());
        let tid = arena.intern_string(&computed)?;
        upsert_custom_pair(custom_pairs, reg.name_atom, tid);
        return Ok(());
    }
    custom_pairs.retain(|p| p.name_atom != reg.name_atom);
    Ok(())
}

fn upsert_custom_pair(custom_pairs: &mut Vec<CustomVarPair>, name_atom: u32, text_id: u32) {
    if let Some(ex) = custom_pairs.iter_mut().find(|p| p.name_atom == name_atom) {
        ex.text_id = text_id;
    } else {
        custom_pairs.push(CustomVarPair { name_atom, text_id });
    }
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn resolve_registered_syntax_prepass(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    parent_env_id: u32,
    is_root: bool,
    parent_calc_ctx: &CalcContext,
    early_color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    env: &MediaEnv,
    media_mask: &MediaActiveMask,
    arena: &mut StyleArena,
    used_cq_runtime: &mut bool,
) -> Result<bool, CssError> {
    resolve_registered_impl(
        scratch,
        diagnostics,
        parent_env_id,
        is_root,
        parent_calc_ctx,
        early_color_ctx,
        sheet,
        env,
        media_mask,
        arena,
        true,
        used_cq_runtime,
    )
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn resolve_registered_properties_pass1(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    parent_env_id: u32,
    is_root: bool,
    parent_calc_ctx: &CalcContext,
    early_color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    env: &MediaEnv,
    media_mask: &MediaActiveMask,
    arena: &mut StyleArena,
    used_cq_runtime: &mut bool,
) -> Result<bool, CssError> {
    scratch.deferred_reg_vars.clear();
    resolve_registered_impl(
        scratch,
        diagnostics,
        parent_env_id,
        is_root,
        parent_calc_ctx,
        early_color_ctx,
        sheet,
        env,
        media_mask,
        arena,
        false,
        used_cq_runtime,
    )
}

#[expect(clippy::too_many_arguments)]
fn resolve_registered_impl(
    scratch: &mut CascadeScratch,
    diagnostics: &mut Vec<CssError>,
    parent_env_id: u32,
    is_root: bool,
    parent_calc_ctx: &CalcContext,
    early_color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    env: &MediaEnv,
    media_mask: &MediaActiveMask,
    arena: &mut StyleArena,
    skip_light_dark: bool,
    used_cq_runtime: &mut bool,
) -> Result<bool, CssError> {
    if sheet.registered_properties.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    for process_var_exprs in [false, true] {
        for (idx, reg) in sheet.registered_properties.iter().enumerate() {
            if !is_effective_active_reg(&sheet.registered_properties, idx, sheet, env) {
                continue;
            }
            let was_overridden = scratch
                .custom_history
                .iter()
                .any(|&(atom, _, _, _, _)| atom == reg.name_atom);
            if !was_overridden {
                continue;
            }
            let Some(pair_pos) = scratch
                .custom_pairs
                .iter()
                .position(|p| p.name_atom == reg.name_atom)
            else {
                continue;
            };
            let orig_tid = scratch.custom_pairs[pair_pos].text_id;
            let raw_orig = arena.get_string(orig_tid);
            if skip_light_dark && uses_light_dark(raw_orig) {
                continue;
            }
            let has_var = contains_var_call(raw_orig);
            if has_var != process_var_exprs {
                continue;
            }
            if contains_cq_unit_token(raw_orig) {
                *used_cq_runtime = true;
            }

            scratch.var_buf_a.clear();
            scratch.var_stack.clear();
            scratch.var_stack.push(reg.name_atom);
            let outcome = {
                let raw = arena.get_string(orig_tid);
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
            scratch.var_stack.clear();

            match outcome {
                Err(err) => {
                    diagnostics.push(err);
                    revert_registered_to_fallback(
                        &mut scratch.custom_pairs,
                        parent_env_id,
                        reg,
                        parent_calc_ctx,
                        early_color_ctx,
                        arena,
                        used_cq_runtime,
                    )?;
                    changed = true;
                }
                Ok(VarResolveOutcome::InvalidAtComputedValueTime) => {
                    revert_registered_to_fallback(
                        &mut scratch.custom_pairs,
                        parent_env_id,
                        reg,
                        parent_calc_ctx,
                        early_color_ctx,
                        arena,
                        used_cq_runtime,
                    )?;
                    changed = true;
                }
                Ok(VarResolveOutcome::Resolved) => {
                    let candidate = scratch.var_buf_a.as_str();
                    if contains_cq_unit_token(candidate) {
                        *used_cq_runtime = true;
                    }
                    if skip_light_dark && uses_light_dark(candidate) {
                        continue;
                    }
                    if needs_element_context_for_registered_value(candidate, is_root) {
                        if validate_and_compute_registered_value(
                            &reg.syntax,
                            candidate,
                            parent_calc_ctx,
                            early_color_ctx,
                        )
                        .is_none()
                        {
                            revert_registered_to_fallback(
                                &mut scratch.custom_pairs,
                                parent_env_id,
                                reg,
                                parent_calc_ctx,
                                early_color_ctx,
                                arena,
                                used_cq_runtime,
                            )?;
                            changed = true;
                        } else {
                            let cand_tid = if candidate == arena.get_string(orig_tid) {
                                orig_tid
                            } else {
                                arena.intern_string(candidate)?
                            };
                            if cand_tid != orig_tid {
                                upsert_custom_pair(
                                    &mut scratch.custom_pairs,
                                    reg.name_atom,
                                    cand_tid,
                                );
                                changed = true;
                            }
                            if !skip_light_dark {
                                scratch.deferred_reg_vars.push((reg.name_atom, cand_tid));
                            }
                        }
                    } else if let Some(computed) = validate_and_compute_registered_value(
                        &reg.syntax,
                        candidate,
                        parent_calc_ctx,
                        early_color_ctx,
                    ) {
                        if computed != arena.get_string(orig_tid) {
                            let new_tid = arena.intern_string(&computed)?;
                            upsert_custom_pair(&mut scratch.custom_pairs, reg.name_atom, new_tid);
                            changed = true;
                        }
                    } else {
                        revert_registered_to_fallback(
                            &mut scratch.custom_pairs,
                            parent_env_id,
                            reg,
                            parent_calc_ctx,
                            early_color_ctx,
                            arena,
                            used_cq_runtime,
                        )?;
                        changed = true;
                    }
                }
            }
        }
    }
    Ok(changed)
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn resolve_registered_properties_pass2(
    scratch: &mut CascadeScratch,
    parent_env_id: u32,
    elem_calc_ctx: &CalcContext,
    elem_color_ctx: ColorEvalContext,
    sheet: &Stylesheet,
    env: &MediaEnv,
    arena: &mut StyleArena,
    used_cq_runtime: &mut bool,
) -> Result<bool, CssError> {
    if scratch.deferred_reg_vars.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    for i in 0..scratch.deferred_reg_vars.len() {
        let (reg_atom, cand_tid) = scratch.deferred_reg_vars[i];
        let Some((_, reg)) =
            active_registered_for_atom(&sheet.registered_properties, reg_atom, sheet, env)
        else {
            continue;
        };
        let cand = arena.get_string(cand_tid);
        if contains_cq_unit_token(cand) {
            *used_cq_runtime = true;
        }
        if let Some(computed) =
            validate_and_compute_registered_value(&reg.syntax, cand, elem_calc_ctx, elem_color_ctx)
        {
            if computed != cand {
                let new_tid = arena.intern_string(&computed)?;
                upsert_custom_pair(&mut scratch.custom_pairs, reg_atom, new_tid);
                changed = true;
            }
        } else {
            revert_registered_to_fallback(
                &mut scratch.custom_pairs,
                parent_env_id,
                reg,
                elem_calc_ctx,
                elem_color_ctx,
                arena,
                used_cq_runtime,
            )?;
            changed = true;
        }
    }
    Ok(changed)
}
