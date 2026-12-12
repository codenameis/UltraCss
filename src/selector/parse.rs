use crate::tokenizer::{advance_escape, unescape_css_ident, utf8_char_len};

use super::atom::AtomTable;
use super::bloom::AncestorBloom;
use super::bytecode::{
    Combinator, OpTag, PseudoElement, Selector, SelectorPool, SimpleOp, pack_compound_header,
    pack_op_header, pack_specificity,
};
use super::parse_pseudo::{ParseCtx, push_attr_op, push_fn_pseudo, push_simple_pseudo};

/// Maximum nested functional pseudo-class depth (`:is(:not(...))`).
pub const MAX_SELECTOR_DEPTH: usize = 32;

/// Compiles a comma-separated selector list directly into `pool`, interning tokens in `atoms`.
pub fn parse_selector_list_into(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
) -> Vec<Selector> {
    let mut hit_depth_limit = false;
    let ctx = ParseCtx {
        depth: 0,
        allow_relative: false,
        in_has: false,
    };
    parse_list_inner(raw, atoms, pool, ctx, &mut hit_depth_limit)
}

/// Compiles a relative selector list (allowing leading `>`/`+`/`~`) into `pool` (`:has()`, `@scope`).
pub(crate) fn parse_relative_selector_list_into(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
) -> Vec<Selector> {
    let mut hit_depth_limit = false;
    let ctx = ParseCtx {
        depth: 0,
        allow_relative: true,
        in_has: false,
    };
    parse_list_inner(raw, atoms, pool, ctx, &mut hit_depth_limit)
}

pub(super) fn parse_list_inner(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    ctx: ParseCtx,
    hit_depth_limit: &mut bool,
) -> Vec<Selector> {
    if ctx.depth >= MAX_SELECTOR_DEPTH {
        *hit_depth_limit = true;
        return Vec::new();
    }
    let mut out = Vec::new();
    for item in split_top_level(raw, b',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sel) = parse_single_selector(trimmed, atoms, pool, ctx, hit_depth_limit) {
            out.push(sel);
        }
    }
    out
}

fn parse_single_selector(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    ctx: ParseCtx,
    hit_depth_limit: &mut bool,
) -> Option<Selector> {
    let mut compound_ranges_ltr: Vec<(Combinator, usize, usize)> = Vec::new();
    let mut staged_words: Vec<u32> = Vec::new();
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut pending_comb = Combinator::None;
    let mut pseudo_element = PseudoElement::None;
    let mut valid = ctx.depth < MAX_SELECTOR_DEPTH && !*hit_depth_limit;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if compound_ranges_ltr.is_empty() && pending_comb == Combinator::None {
            match bytes[i] {
                b'>' => {
                    if !ctx.allow_relative {
                        valid = false;
                    }
                    i += 1;
                    pending_comb = Combinator::Child;
                    continue;
                }
                b'+' => {
                    if !ctx.allow_relative {
                        valid = false;
                    }
                    i += 1;
                    pending_comb = Combinator::NextSibling;
                    continue;
                }
                b'~' => {
                    if !ctx.allow_relative {
                        valid = false;
                    }
                    i += 1;
                    pending_comb = Combinator::SubsequentSibling;
                    continue;
                }
                _ => {}
            }
        }
        if pseudo_element != PseudoElement::None {
            valid = false;
        }
        let p_start = staged_words.len();
        while i < len {
            let b = bytes[i];
            if b.is_ascii_whitespace() || b == b'>' || b == b'+' || b == b'~' {
                break;
            }
            match b {
                b'*' => {
                    if pseudo_element != PseudoElement::None {
                        valid = false;
                    }
                    staged_words.push(pack_op_header(OpTag::Universal, 0, 0));
                    i += 1;
                }
                b'.' => {
                    if pseudo_element != PseudoElement::None {
                        valid = false;
                    }
                    i += 1;
                    let start = i;
                    i = scan_selector_ident(raw, bytes, i);
                    if i == start {
                        valid = false;
                        break;
                    }
                    let ident = unescape_css_ident(raw.get(start..i).unwrap_or(""));
                    let atom = atoms.intern(&ident);
                    staged_words.push(pack_op_header(OpTag::Class, 0, 0));
                    staged_words.push(atom);
                }
                b'#' => {
                    if pseudo_element != PseudoElement::None {
                        valid = false;
                    }
                    i += 1;
                    let start = i;
                    i = scan_selector_ident(raw, bytes, i);
                    if i == start {
                        valid = false;
                        break;
                    }
                    let ident = unescape_css_ident(raw.get(start..i).unwrap_or(""));
                    let atom = atoms.intern(&ident);
                    staged_words.push(pack_op_header(OpTag::Id, 0, 0));
                    staged_words.push(atom);
                }
                b'[' => {
                    if pseudo_element != PseudoElement::None {
                        valid = false;
                    }
                    let end = find_matching(raw, bytes, i, b'[', b']')?;
                    let inner = raw.get(i + 1..end).unwrap_or("");
                    push_attr_op(inner, atoms, pool, &mut staged_words, &mut valid);
                    i = end + 1;
                }
                b':' => {
                    let is_double = bytes.get(i + 1) == Some(&b':');
                    i += if is_double { 2 } else { 1 };
                    let start = i;
                    i = scan_selector_ident(raw, bytes, i);
                    let name = raw.get(start..i).unwrap_or("");
                    if bytes.get(i) == Some(&b'(') {
                        let end = find_matching(raw, bytes, i, b'(', b')')?;
                        let inner = raw.get(i + 1..end).unwrap_or("");
                        i = end + 1;
                        if is_double || pseudo_element != PseudoElement::None {
                            valid = false;
                            staged_words.push(pack_op_header(OpTag::Unsupported, 0, 0));
                        } else {
                            push_fn_pseudo(
                                name,
                                inner,
                                atoms,
                                pool,
                                &mut staged_words,
                                &mut valid,
                                ctx,
                                hit_depth_limit,
                            );
                        }
                    } else if is_double
                        || name.eq_ignore_ascii_case("before")
                        || name.eq_ignore_ascii_case("after")
                    {
                        if ctx.depth > 0 || pseudo_element != PseudoElement::None {
                            valid = false;
                            staged_words.push(pack_op_header(OpTag::Unsupported, 0, 0));
                        } else if name.eq_ignore_ascii_case("before") {
                            pseudo_element = PseudoElement::Before;
                        } else if name.eq_ignore_ascii_case("after") {
                            pseudo_element = PseudoElement::After;
                        } else if is_double && name.eq_ignore_ascii_case("placeholder") {
                            pseudo_element = PseudoElement::Placeholder;
                        } else if is_double && name.eq_ignore_ascii_case("selection") {
                            pseudo_element = PseudoElement::Selection;
                        } else if is_double && name.eq_ignore_ascii_case("backdrop") {
                            pseudo_element = PseudoElement::Backdrop;
                        } else {
                            valid = false;
                            staged_words.push(pack_op_header(OpTag::Unsupported, 0, 0));
                        }
                    } else {
                        if pseudo_element != PseudoElement::None {
                            valid = false;
                        }
                        push_simple_pseudo(name, &mut staged_words, &mut valid);
                    }
                }
                _ => {
                    if pseudo_element != PseudoElement::None {
                        valid = false;
                    }
                    let start = i;
                    i = scan_selector_ident(raw, bytes, i);
                    if i == start {
                        valid = false;
                        i += if b >= 0x80 { utf8_char_len(raw, i) } else { 1 };
                        break;
                    }
                    let ident = unescape_css_ident(raw.get(start..i).unwrap_or(""));
                    let atom = atoms.intern_lower(&ident);
                    staged_words.push(pack_op_header(OpTag::Tag, 0, 0));
                    staged_words.push(atom);
                }
            }
        }
        let p_end = staged_words.len();
        if p_end == p_start && pseudo_element == PseudoElement::None {
            valid = false;
        }
        compound_ranges_ltr.push((pending_comb, p_start, p_end));
        pending_comb = Combinator::None;

        let mut saw_ws = false;
        while i < len && bytes[i].is_ascii_whitespace() {
            saw_ws = true;
            i += 1;
        }
        if i >= len {
            break;
        }
        pending_comb = match bytes[i] {
            b'>' => {
                i += 1;
                Combinator::Child
            }
            b'+' => {
                i += 1;
                Combinator::NextSibling
            }
            b'~' => {
                i += 1;
                Combinator::SubsequentSibling
            }
            _ if saw_ws => Combinator::Descendant,
            _ => Combinator::None,
        };
    }

    if pending_comb != Combinator::None {
        valid = false;
    }

    if compound_ranges_ltr.is_empty() {
        return None;
    }

    let compound_count = compound_ranges_ltr.len().min(u8::MAX as usize) as u8;
    let leftmost_combinator = compound_ranges_ltr[0].0;

    // Emit compounds in RTL order directly into SelectorPool::words
    let word_start = pool.words.len() as u32;
    for &(comb, s, e) in compound_ranges_ltr.iter().rev() {
        let body_len = e - s;
        let total = (1 + body_len).min(u16::MAX as usize) as u16;
        pool.words.push(pack_compound_header(comb, total));
        pool.words
            .extend_from_slice(&staged_words[s..s + total as usize - 1]);
    }
    let word_len = (pool.words.len() - word_start as usize).min(u16::MAX as usize) as u16;

    let tmp_sel = Selector {
        required_bloom: 0,
        word_start,
        specificity: 0,
        word_len,
        compound_count,
        pseudo_element,
        leftmost_combinator,
        uses_structural: false,
        valid: valid && !*hit_depth_limit,
    };
    let (specificity, required_bloom, uses_structural) = compute_selector_meta(pool, &tmp_sel);
    Some(Selector {
        required_bloom,
        specificity,
        uses_structural,
        ..tmp_sel
    })
}

fn compute_selector_meta(pool: &SelectorPool, sel: &Selector) -> (u32, u128, bool) {
    let mut id_cnt = 0u32;
    let mut class_cnt = 0u32;
    let mut type_cnt = u32::from(sel.pseudo_element != PseudoElement::None);
    let mut bloom = 0u128;
    let mut structural = false;
    let mut prev_comb = Combinator::None;

    for (idx, comp) in pool.iter_compounds(sel).enumerate() {
        let is_ancestor_part =
            idx > 0 && matches!(prev_comb, Combinator::Descendant | Combinator::Child);
        if idx > 0
            && matches!(
                prev_comb,
                Combinator::NextSibling | Combinator::SubsequentSibling
            )
        {
            structural = true;
        }
        prev_comb = comp.combinator_to_left;

        for part in comp.iter_parts() {
            match part {
                SimpleOp::Universal => {}
                SimpleOp::Tag(a) => {
                    type_cnt += 1;
                    if is_ancestor_part {
                        bloom |= AncestorBloom::mask_for_atom(a);
                    }
                }
                SimpleOp::Id(a) => {
                    id_cnt += 1;
                    if is_ancestor_part {
                        bloom |= AncestorBloom::mask_for_atom(a);
                    }
                }
                SimpleOp::Class(a) => {
                    class_cnt += 1;
                    if is_ancestor_part {
                        bloom |= AncestorBloom::mask_for_atom(a);
                    }
                }
                SimpleOp::Attr { .. }
                | SimpleOp::PseudoFlag(_)
                | SimpleOp::Root
                | SimpleOp::Host
                | SimpleOp::Scope
                | SimpleOp::Lang(_)
                | SimpleOp::Dir(_)
                | SimpleOp::Enabled
                | SimpleOp::Link
                | SimpleOp::AnyLink
                | SimpleOp::Visited => {
                    class_cnt += 1;
                }
                SimpleOp::Empty
                | SimpleOp::FirstChild
                | SimpleOp::LastChild
                | SimpleOp::OnlyChild
                | SimpleOp::FirstOfType
                | SimpleOp::LastOfType
                | SimpleOp::OnlyOfType
                | SimpleOp::NthChild { .. }
                | SimpleOp::NthOfType { .. } => {
                    class_cnt += 1;
                    structural = true;
                }
                SimpleOp::Is(inner) | SimpleOp::Not(inner) | SimpleOp::Has(inner) => {
                    if matches!(part, SimpleOp::Has(_)) {
                        structural = true;
                    }
                    let max_spec = inner
                        .iter()
                        .filter(|s| s.valid)
                        .map(|s| s.specificity)
                        .max()
                        .unwrap_or(0);
                    id_cnt += (max_spec >> 16) & 0xFF;
                    class_cnt += (max_spec >> 8) & 0xFF;
                    type_cnt += max_spec & 0xFF;
                    if inner.iter().any(|s| s.uses_structural) {
                        structural = true;
                    }
                }
                SimpleOp::NthChildOf { list, .. } => {
                    class_cnt += 1;
                    structural = true;
                    let max_spec = list
                        .iter()
                        .filter(|s| s.valid)
                        .map(|s| s.specificity)
                        .max()
                        .unwrap_or(0);
                    id_cnt += (max_spec >> 16) & 0xFF;
                    class_cnt += (max_spec >> 8) & 0xFF;
                    type_cnt += max_spec & 0xFF;
                }
                SimpleOp::HostFn(inner) => {
                    class_cnt += 1;
                    let max_spec = inner
                        .iter()
                        .filter(|s| s.valid)
                        .map(|s| s.specificity)
                        .max()
                        .unwrap_or(0);
                    id_cnt += (max_spec >> 16) & 0xFF;
                    class_cnt += (max_spec >> 8) & 0xFF;
                    type_cnt += max_spec & 0xFF;
                    if inner.iter().any(|s| s.uses_structural) {
                        structural = true;
                    }
                }
                SimpleOp::Where(inner) => {
                    if inner.iter().any(|s| s.uses_structural) {
                        structural = true;
                    }
                }
                SimpleOp::Unsupported => {}
            }
        }
    }

    (
        pack_specificity(id_cnt, class_cnt, type_cnt),
        bloom,
        structural,
    )
}

pub(super) fn scan_selector_ident(src: &str, bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(src, bytes, i);
            continue;
        }
        if b >= 0x80 {
            i += utf8_char_len(src, i);
        } else if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            i += 1;
        } else {
            break;
        }
    }
    i
}

fn find_matching(src: &str, bytes: &[u8], open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = advance_escape(src, bytes, i);
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != q {
                if bytes[i] == b'\\' {
                    i = advance_escape(src, bytes, i);
                } else if bytes[i] >= 0x80 {
                    i += utf8_char_len(src, i);
                } else {
                    i += 1;
                }
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        } else if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += if bytes[i] >= 0x80 {
            utf8_char_len(src, i)
        } else {
            1
        };
    }
    None
}

pub(super) fn split_top_level(s: &str, sep: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(s, bytes, i);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'(' => depth_paren += 1,
                b')' => depth_paren = depth_paren.saturating_sub(1),
                b'[' => depth_bracket += 1,
                b']' => depth_bracket = depth_bracket.saturating_sub(1),
                _ if b == sep && depth_paren == 0 && depth_bracket == 0 => {
                    if let Some(seg) = s.get(start..i) {
                        out.push(seg);
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += if b >= 0x80 { utf8_char_len(s, i) } else { 1 };
    }
    if let Some(tail) = s.get(start..) {
        out.push(tail);
    }
    out
}
