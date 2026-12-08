use crate::tokenizer::{advance_escape, ascii_lower_buf, unescape_css_ident, utf8_char_len};

use super::atom::AtomTable;
use super::bloom::AncestorBloom;
use super::bytecode::{
    AttrOp, Combinator, OpTag, PseudoElement, Selector, SelectorPool, SimpleOp, pack_compound_header,
    pack_op_header, pack_specificity,
};
use super::view::PseudoState;

/// Maximum nested functional pseudo-class depth (`:is(:not(...))`).
pub const MAX_SELECTOR_DEPTH: usize = 32;

/// Compiles a comma-separated selector list directly into `pool`, interning tokens in `atoms`.
pub fn parse_selector_list_into(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
) -> Vec<Selector> {
    let mut hit_depth_limit = false;
    parse_list_inner(raw, atoms, pool, 0, &mut hit_depth_limit)
}

fn parse_list_inner(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    depth: usize,
    hit_depth_limit: &mut bool,
) -> Vec<Selector> {
    if depth >= MAX_SELECTOR_DEPTH {
        *hit_depth_limit = true;
        return Vec::new();
    }
    let mut out = Vec::new();
    for item in split_top_level(raw, b',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sel) = parse_single_selector(trimmed, atoms, pool, depth, hit_depth_limit) {
            out.push(sel);
        }
    }
    out
}

fn parse_single_selector(
    raw: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    depth: usize,
    hit_depth_limit: &mut bool,
) -> Option<Selector> {
    let mut compound_ranges_ltr: Vec<(Combinator, usize, usize)> = Vec::new();
    let mut staged_words: Vec<u32> = Vec::new();
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut pending_comb = Combinator::None;
    let mut pseudo_element = PseudoElement::None;
    let mut valid = depth < MAX_SELECTOR_DEPTH && !*hit_depth_limit;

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
                    i += 1;
                    pending_comb = Combinator::Child;
                    continue;
                }
                b'+' => {
                    i += 1;
                    pending_comb = Combinator::NextSibling;
                    continue;
                }
                b'~' => {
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
                    push_attr_op(inner, atoms, pool, &mut staged_words);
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
                                depth,
                                hit_depth_limit,
                            );
                        }
                    } else if is_double || name.eq_ignore_ascii_case("before") || name.eq_ignore_ascii_case("after") {
                        if pseudo_element != PseudoElement::None {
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
        pool.words.extend_from_slice(&staged_words[s..s + total as usize - 1]);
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
                SimpleOp::Where(inner) => {
                    if inner.iter().any(|s| s.uses_structural) {
                        structural = true;
                    }
                }
                SimpleOp::Unsupported => {}
            }
        }
    }

    (pack_specificity(id_cnt, class_cnt, type_cnt), bloom, structural)
}

#[inline(always)]
fn pack_pseudo_flag_op(flag: u32) -> u32 {
    pack_op_header(OpTag::PseudoFlag, flag.trailing_zeros() as u8, 0)
}

fn push_simple_pseudo(name: &str, out: &mut Vec<u32>, valid: &mut bool) {
    let mut nbuf = [0u8; 24];
    let hdr = match ascii_lower_buf(name, &mut nbuf).unwrap_or("") {
        "hover" => pack_pseudo_flag_op(PseudoState::HOVER),
        "active" => pack_pseudo_flag_op(PseudoState::ACTIVE),
        "focus" => pack_pseudo_flag_op(PseudoState::FOCUS),
        "focus-visible" => pack_pseudo_flag_op(PseudoState::FOCUS_VISIBLE),
        "focus-within" => pack_pseudo_flag_op(PseudoState::FOCUS_WITHIN),
        "disabled" => pack_pseudo_flag_op(PseudoState::DISABLED),
        "checked" => pack_pseudo_flag_op(PseudoState::CHECKED),
        "placeholder-shown" => pack_pseudo_flag_op(PseudoState::PLACEHOLDER_SHOWN),
        "indeterminate" => pack_pseudo_flag_op(PseudoState::INDETERMINATE),
        "read-only" => pack_pseudo_flag_op(PseudoState::READ_ONLY),
        "read-write" => pack_pseudo_flag_op(PseudoState::READ_WRITE),
        "required" => pack_pseudo_flag_op(PseudoState::REQUIRED),
        "valid" => pack_pseudo_flag_op(PseudoState::VALID),
        "invalid" => pack_pseudo_flag_op(PseudoState::INVALID),
        "open" => pack_pseudo_flag_op(PseudoState::OPEN),
        "modal" => pack_pseudo_flag_op(PseudoState::MODAL),
        "enabled" => pack_op_header(OpTag::Enabled, 0, 0),
        "link" => pack_op_header(OpTag::Link, 0, 0),
        "any-link" => pack_op_header(OpTag::AnyLink, 0, 0),
        "visited" => pack_op_header(OpTag::Visited, 0, 0),
        "root" => pack_op_header(OpTag::Root, 0, 0),
        "empty" => pack_op_header(OpTag::Empty, 0, 0),
        "first-child" => pack_op_header(OpTag::FirstChild, 0, 0),
        "last-child" => pack_op_header(OpTag::LastChild, 0, 0),
        "only-child" => pack_op_header(OpTag::OnlyChild, 0, 0),
        "first-of-type" => pack_op_header(OpTag::FirstOfType, 0, 0),
        "last-of-type" => pack_op_header(OpTag::LastOfType, 0, 0),
        "only-of-type" => pack_op_header(OpTag::OnlyOfType, 0, 0),
        "host" => pack_op_header(OpTag::Host, 0, 0),
        "scope" => pack_op_header(OpTag::Scope, 0, 0),
        "default" | "defined" => pack_op_header(OpTag::Unsupported, 0, 0),
        _ => {
            *valid = false;
            pack_op_header(OpTag::Unsupported, 0, 0)
        }
    };
    out.push(hdr);
}

#[expect(clippy::too_many_arguments)]
fn push_fn_pseudo(
    name: &str,
    inner: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    out: &mut Vec<u32>,
    valid: &mut bool,
    depth: usize,
    hit_depth_limit: &mut bool,
) {
    if depth + 1 >= MAX_SELECTOR_DEPTH {
        *valid = false;
        *hit_depth_limit = true;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let mut nbuf = [0u8; 24];
    let nlow = ascii_lower_buf(name, &mut nbuf).unwrap_or("");
    match nlow {
        "is" | "where" | "not" | "has" => {
            let tag = match nlow {
                "is" => OpTag::Is,
                "where" => OpTag::Where,
                "not" => OpTag::Not,
                _ => OpTag::Has,
            };
            let subs = parse_list_inner(inner, atoms, pool, depth + 1, hit_depth_limit);
            let lid = pool.push_sub_list(&subs);
            out.push(pack_op_header(tag, 0, 0));
            out.push(lid);
        }
        "host" => out.push(pack_op_header(OpTag::Host, 0, 0)),
        "lang" => {
            let trimmed = inner.trim();
            if trimmed.is_empty() {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
            } else {
                let sid = pool.intern_str(trimmed);
                out.push(pack_op_header(OpTag::Lang, 0, 0));
                out.push(sid);
            }
        }
        "dir" => {
            let dir_t = inner.trim();
            if dir_t.eq_ignore_ascii_case("rtl") {
                out.push(pack_op_header(OpTag::Dir, 1, 0));
            } else if dir_t.eq_ignore_ascii_case("ltr") {
                out.push(pack_op_header(OpTag::Dir, 0, 0));
            } else {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
            }
        }
        "nth-child" => push_nth(inner, OpTag::NthChild, false, out, valid),
        "nth-last-child" => push_nth(inner, OpTag::NthChild, true, out, valid),
        "nth-of-type" => push_nth(inner, OpTag::NthOfType, false, out, valid),
        "nth-last-of-type" => push_nth(inner, OpTag::NthOfType, true, out, valid),
        _ => {
            *valid = false;
            out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        }
    }
}

fn push_nth(inner: &str, tag: OpTag, from_end: bool, out: &mut Vec<u32>, valid: &mut bool) {
    if let Some((a, b)) = parse_an_plus_b(inner) {
        out.push(pack_op_header(tag, u8::from(from_end), 0));
        out.push(a as u32);
        out.push(b as u32);
    } else {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
    }
}

fn parse_an_plus_b(raw: &str) -> Option<(i32, i32)> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("odd") {
        return Some((2, 1));
    }
    if s.eq_ignore_ascii_case("even") {
        return Some((2, 0));
    }
    if let Ok(b) = s.parse::<i32>() {
        return Some((0, b));
    }
    let mut nbuf = [0u8; 32];
    let mut nlen = 0usize;
    for b in s.bytes() {
        if !b.is_ascii_whitespace() {
            if nlen >= nbuf.len() {
                return None;
            }
            nbuf[nlen] = b.to_ascii_lowercase();
            nlen += 1;
        }
    }
    let clean = core::str::from_utf8(nbuf.get(..nlen)?).ok()?;
    if let Some((a_part, b_part)) = clean.split_once('n') {
        let a = match a_part {
            "" | "+" => 1,
            "-" => -1,
            _ => a_part.parse::<i32>().ok()?,
        };
        let b = if b_part.is_empty() {
            0
        } else {
            b_part.parse::<i32>().ok()?
        };
        return Some((a, b));
    }
    None
}

fn push_attr_op(inner: &str, atoms: &mut AtomTable, pool: &mut SelectorPool, out: &mut Vec<u32>) {
    let mut trimmed = inner.trim();
    let mut ci = false;
    if (trimmed.ends_with(" i") || trimmed.ends_with(" I")) && trimmed.len() >= 2 {
        ci = true;
        trimmed = trimmed[..trimmed.len() - 2].trim_end();
    }
    let ops = [
        ("~=", AttrOp::Includes),
        ("|=", AttrOp::DashMatch),
        ("^=", AttrOp::Prefix),
        ("$=", AttrOp::Suffix),
        ("*=", AttrOp::Substring),
        ("=", AttrOp::Equals),
    ];
    for &(sym, op) in &ops {
        if let Some((lhs, rhs)) = trimmed.split_once(sym) {
            let name = atoms.intern_lower(lhs.trim());
            let rhs_t = rhs.trim();
            let val = if rhs_t.len() >= 2
                && ((rhs_t.starts_with('"') && rhs_t.ends_with('"'))
                    || (rhs_t.starts_with('\'') && rhs_t.ends_with('\'')))
            {
                &rhs_t[1..rhs_t.len() - 1]
            } else {
                rhs_t
            };
            let sid = pool.intern_str(val);
            out.push(pack_op_header(OpTag::Attr, op as u8, u16::from(ci)));
            out.push(name);
            out.push(sid);
            return;
        }
    }
    let name = atoms.intern_lower(trimmed);
    out.push(pack_op_header(OpTag::Attr, AttrOp::Exists as u8, u16::from(ci)));
    out.push(name);
    out.push(0);
}

fn scan_selector_ident(src: &str, bytes: &[u8], mut i: usize) -> usize {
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
        i += if bytes[i] >= 0x80 { utf8_char_len(src, i) } else { 1 };
    }
    None
}

fn split_top_level(s: &str, sep: u8) -> Vec<&str> {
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
