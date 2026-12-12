use crate::arena::{CustomVarPair, StyleArena};
use crate::error::CssError;
use crate::media::MediaActiveMask;
use crate::parser::RegisteredProperty;
use crate::selector::AtomTable;
use crate::tokenizer::advance_escape;
pub(crate) use crate::tokenizer::is_css_ident_byte;

/// Maximum nested `var()` substitution depth before treating evaluation as cyclic.
pub const MAX_VAR_DEPTH: usize = 32;
/// Maximum expanded byte length produced by nested `var()` substitution.
pub const MAX_VAR_OUTPUT_BYTES: usize = 64 * 1024;
/// Maximum total `var()` substitutions within a single property value evaluation.
pub const MAX_VAR_SUBSTITUTIONS: usize = 1024;

/// High-bit tag distinguishing inline custom property names interned into [`StyleArena`].
pub(crate) const INLINE_CUSTOM_NAME_BIT: u32 = 0x8000_0000;
const INLINE_STACK_BIT: u32 = 0x4000_0000;
const REGISTERED_STACK_BIT: u32 = 0x2000_0000;

/// Result of resolving `var()` references in a property value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VarResolveOutcome {
    Resolved,
    InvalidAtComputedValueTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VarStep {
    Resolved,
    Invalid,
    CycleRoot(u32),
}

struct VarBudget {
    substitutions: usize,
    cycle_name: Option<String>,
}

fn is_valid_custom_prop_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if !name.starts_with("--") || bytes.len() <= 2 {
        return false;
    }
    let mut i = 2usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            if i + 1 >= bytes.len() {
                return false;
            }
            i = advance_escape(name, bytes, i);
        } else if is_css_ident_byte(b) {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

#[inline]
fn push_str_bounded(out: &mut String, s: &str) -> Result<(), CssError> {
    if out.len().saturating_add(s.len()) > MAX_VAR_OUTPUT_BYTES {
        return Err(CssError::VarCycle(
            "var() output size limit exceeded".to_owned(),
        ));
    }
    out.push_str(s);
    Ok(())
}

#[inline]
fn push_char_bounded(out: &mut String, ch: char) -> Result<(), CssError> {
    if out.len().saturating_add(ch.len_utf8()) > MAX_VAR_OUTPUT_BYTES {
        return Err(CssError::VarCycle(
            "var() output size limit exceeded".to_owned(),
        ));
    }
    out.push(ch);
    Ok(())
}

/// Expands CSS `var(--name[, fallback])` calls with exact cycle detection and quote safety.
#[expect(clippy::too_many_arguments)]
pub(crate) fn resolve_var_into(
    expr: &str,
    custom_pairs: &[CustomVarPair],
    inline_named_customs: &[(String, String)],
    atoms: &AtomTable,
    registered_props: &[RegisteredProperty],
    media_mask: Option<&MediaActiveMask>,
    arena: &StyleArena,
    out: &mut String,
    active_stack: &mut Vec<u32>,
    depth: usize,
) -> Result<VarResolveOutcome, CssError> {
    let mut budget = VarBudget {
        substitutions: 0,
        cycle_name: None,
    };
    match resolve_var_step(
        expr,
        custom_pairs,
        inline_named_customs,
        atoms,
        registered_props,
        media_mask,
        arena,
        out,
        active_stack,
        &mut budget,
        depth,
    )? {
        VarStep::Resolved => Ok(VarResolveOutcome::Resolved),
        VarStep::CycleRoot(_) => Err(CssError::VarCycle(
            budget.cycle_name.unwrap_or_else(|| expr.trim().to_owned()),
        )),
        VarStep::Invalid => {
            if let Some(name) = budget.cycle_name {
                Err(CssError::VarCycle(name))
            } else {
                Ok(VarResolveOutcome::InvalidAtComputedValueTime)
            }
        }
    }
}

#[expect(clippy::too_many_arguments)]
fn resolve_var_step(
    expr: &str,
    custom_pairs: &[CustomVarPair],
    inline_named_customs: &[(String, String)],
    atoms: &AtomTable,
    registered_props: &[RegisteredProperty],
    media_mask: Option<&MediaActiveMask>,
    arena: &StyleArena,
    out: &mut String,
    active_stack: &mut Vec<u32>,
    budget: &mut VarBudget,
    depth: usize,
) -> Result<VarStep, CssError> {
    if depth >= MAX_VAR_DEPTH {
        return Err(CssError::VarCycle(expr.trim().to_owned()));
    }
    let bytes = expr.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            let next = advance_escape(expr, bytes, i);
            if let Some(s) = expr.get(i..next) {
                push_str_bounded(out, s)?;
            }
            i = next;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            let ch = expr.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
            push_char_bounded(out, ch)?;
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            push_char_bounded(out, char::from(b))?;
            i += 1;
            continue;
        }
        let prev_is_ident = i > 0 && is_css_ident_byte(bytes[i - 1]);
        if !prev_is_ident
            && i + 4 <= bytes.len()
            && bytes[i].eq_ignore_ascii_case(&b'v')
            && bytes[i + 1].eq_ignore_ascii_case(&b'a')
            && bytes[i + 2].eq_ignore_ascii_case(&b'r')
            && bytes[i + 3] == b'('
            && let Some(end) = find_paren_end(expr, bytes, i + 3)
        {
            budget.substitutions += 1;
            if budget.substitutions > MAX_VAR_SUBSTITUTIONS {
                return Err(CssError::VarCycle(
                    "var() substitution limit exceeded".to_owned(),
                ));
            }
            let inner = expr.get(i + 4..end).unwrap_or("");
            let (raw_name, fallback) = split_var_args(inner);
            let var_name = raw_name.trim();
            if !is_valid_custom_prop_name(var_name) {
                return Ok(VarStep::Invalid);
            }

            let mut need_fallback = true;
            let mut recovered_cycle = false;
            if let Some((stack_id, val_str)) = lookup_custom_var(
                var_name,
                custom_pairs,
                inline_named_customs,
                atoms,
                registered_props,
                media_mask,
                arena,
            ) {
                if active_stack.contains(&stack_id) {
                    if budget.cycle_name.is_none() {
                        budget.cycle_name = Some(var_name.to_owned());
                    }
                    return Ok(VarStep::CycleRoot(stack_id));
                }
                let saved_len = out.len();
                active_stack.push(stack_id);
                let step = resolve_var_step(
                    val_str,
                    custom_pairs,
                    inline_named_customs,
                    atoms,
                    registered_props,
                    media_mask,
                    arena,
                    out,
                    active_stack,
                    budget,
                    depth + 1,
                );
                active_stack.pop();
                match step? {
                    VarStep::Resolved => {
                        need_fallback = false;
                    }
                    VarStep::Invalid => {
                        out.truncate(saved_len);
                    }
                    VarStep::CycleRoot(root_id) => {
                        out.truncate(saved_len);
                        if active_stack.contains(&root_id) {
                            return Ok(VarStep::CycleRoot(root_id));
                        }
                        recovered_cycle = true;
                    }
                }
            }
            if need_fallback {
                if let Some(fb) = fallback {
                    if recovered_cycle {
                        budget.cycle_name = None;
                    }
                    match resolve_var_step(
                        fb.trim(),
                        custom_pairs,
                        inline_named_customs,
                        atoms,
                        registered_props,
                        media_mask,
                        arena,
                        out,
                        active_stack,
                        budget,
                        depth + 1,
                    )? {
                        VarStep::Resolved => {}
                        VarStep::Invalid => return Ok(VarStep::Invalid),
                        VarStep::CycleRoot(root_id) => return Ok(VarStep::CycleRoot(root_id)),
                    }
                } else {
                    return Ok(VarStep::Invalid);
                }
            }
            i = end + 1;
            continue;
        }
        let ch = expr.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
        push_char_bounded(out, ch)?;
        i += ch.len_utf8();
    }
    Ok(VarStep::Resolved)
}

fn lookup_custom_var<'a>(
    name: &str,
    custom_pairs: &[CustomVarPair],
    inline_named_customs: &'a [(String, String)],
    atoms: &AtomTable,
    registered_props: &'a [RegisteredProperty],
    media_mask: Option<&MediaActiveMask>,
    arena: &'a StyleArena,
) -> Option<(u32, &'a str)> {
    if !name.starts_with("--") || name.len() <= 2 {
        return None;
    }
    let atom_opt = atoms.get_id(name);
    if let Some(pair) = custom_pairs.iter().rev().find(|p| {
        Some(p.name_atom) == atom_opt
            || ((p.name_atom & INLINE_CUSTOM_NAME_BIT) != 0
                && arena.get_string(p.name_atom & !INLINE_CUSTOM_NAME_BIT) == name)
    }) {
        return Some((pair.name_atom, arena.get_string(pair.text_id)));
    }
    if let Some(found) = inline_named_customs
        .iter()
        .enumerate()
        .rev()
        .find(|(_, (n, _))| n == name)
        .map(|(idx, (_, v))| (INLINE_STACK_BIT | (idx as u32), v.as_str()))
    {
        return Some(found);
    }
    if !registered_props.is_empty() {
        for (idx, reg) in registered_props.iter().enumerate().rev() {
            if let Some(mask) = media_mask
                && !mask.is_active(reg.media_idx)
            {
                continue;
            }
            if atom_opt.is_some_and(|a| a == reg.name_atom) || reg.name == name {
                return reg
                    .initial_value
                    .as_deref()
                    .map(|init| (REGISTERED_STACK_BIT | (idx as u32), init));
            }
        }
    }
    None
}

fn find_paren_end(src: &str, bytes: &[u8], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open_idx;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(src, bytes, i);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn split_var_args(inner: &str) -> (&str, Option<&str>) {
    let bytes = inner.as_bytes();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(inner, bytes, i);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b',' if paren == 0 && bracket == 0 => {
                return (
                    inner.get(..i).unwrap_or(""),
                    Some(inner.get(i + 1..).unwrap_or("")),
                );
            }
            _ => {}
        }
        i += 1;
    }
    (inner, None)
}

#[cfg(test)]
mod tests {
    use super::{VarResolveOutcome, resolve_var_into};
    use crate::arena::StyleArena;
    use crate::selector::AtomTable;

    #[test]
    fn var_eval_respects_ident_boundaries() {
        let mut atoms = AtomTable::new();
        let x_atom = atoms.intern("--x");
        let _ = x_atom;
        let arena = StyleArena::with_node_capacity(1);
        let mut out = String::new();
        let mut stack = Vec::new();
        let ok_lit = resolve_var_into(
            "myvar(--x)",
            &[],
            &[],
            &atoms,
            &[],
            None,
            &arena,
            &mut out,
            &mut stack,
            0,
        )
        .expect("myvar(--x) should pass through literally");
        assert_eq!(ok_lit, VarResolveOutcome::Resolved);
        assert_eq!(out, "myvar(--x)");

        let mut out_subst = String::new();
        let inline = vec![("--x".to_owned(), "12px".to_owned())];
        let ok_sub = resolve_var_into(
            "calc(var(--x) + 4px)",
            &[],
            &inline,
            &atoms,
            &[],
            None,
            &arena,
            &mut out_subst,
            &mut stack,
            0,
        )
        .expect("var(--x) must still resolve");
        assert_eq!(ok_sub, VarResolveOutcome::Resolved);
        assert_eq!(out_subst, "calc(12px + 4px)");

        let mut out_missing = String::new();
        let iacvt = resolve_var_into(
            "red var(--missing)",
            &[],
            &[],
            &atoms,
            &[],
            None,
            &arena,
            &mut out_missing,
            &mut stack,
            0,
        )
        .expect("missing var returns IACVT");
        assert_eq!(iacvt, VarResolveOutcome::InvalidAtComputedValueTime);
    }
}
