use crate::tokenizer::{
    advance_escape, ascii_lower_buf, decode_css_escape, is_css_ident_byte, unescape_css_ident,
    utf8_char_len,
};

use super::atom::AtomTable;
use super::bytecode::{AttrOp, OpTag, PseudoElement, SelectorPool, pack_op_header};
use super::parse::{MAX_SELECTOR_DEPTH, parse_list_inner, scan_selector_ident, split_top_level};
use super::view::PseudoState;

#[derive(Clone, Copy)]
pub(super) struct ParseCtx {
    pub(super) depth: usize,
    pub(super) allow_relative: bool,
    pub(super) in_has: bool,
}

#[inline(always)]
fn pack_pseudo_flag_op(flag: u32) -> u32 {
    pack_op_header(OpTag::PseudoFlag, flag.trailing_zeros() as u8, 0)
}

pub(super) fn push_simple_pseudo(name: &str, out: &mut Vec<u32>, valid: &mut bool) {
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
pub(super) fn push_fn_pseudo(
    name: &str,
    inner: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    out: &mut Vec<u32>,
    valid: &mut bool,
    ctx: ParseCtx,
    hit_depth_limit: &mut bool,
) {
    if ctx.depth + 1 >= MAX_SELECTOR_DEPTH {
        *valid = false;
        *hit_depth_limit = true;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let mut nbuf = [0u8; 24];
    let nlow = ascii_lower_buf(name, &mut nbuf).unwrap_or("");
    match nlow {
        "is" | "where" | "not" | "has" => {
            if nlow == "has" && ctx.in_has {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
                return;
            }
            if inner.trim().is_empty() {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
                return;
            }
            let raw_items = split_top_level(inner, b',');
            let has_empty = raw_items.is_empty() || raw_items.iter().any(|it| it.trim().is_empty());
            let sub_ctx = ParseCtx {
                depth: ctx.depth + 1,
                allow_relative: nlow == "has",
                in_has: ctx.in_has || nlow == "has",
            };
            let subs = parse_list_inner(inner, atoms, pool, sub_ctx, hit_depth_limit);
            if subs.is_empty() {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
                return;
            }
            if matches!(nlow, "not" | "has")
                && (has_empty
                    || subs.len() != raw_items.len()
                    || !subs.iter().all(|s| s.valid))
            {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
                return;
            }
            let tag = match nlow {
                "is" => OpTag::Is,
                "where" => OpTag::Where,
                "not" => OpTag::Not,
                _ => OpTag::Has,
            };
            let lid = pool.push_sub_list(&subs);
            out.push(pack_op_header(tag, 0, 0));
            out.push(lid);
        }
        "host" => {
            let raw_items = split_top_level(inner, b',');
            if inner.trim().is_empty() || raw_items.len() != 1 {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
                return;
            }
            let sub_ctx = ParseCtx {
                depth: ctx.depth + 1,
                allow_relative: false,
                in_has: ctx.in_has,
            };
            let subs = parse_list_inner(inner, atoms, pool, sub_ctx, hit_depth_limit);
            if subs.len() == 1
                && subs[0].valid
                && subs[0].compound_count == 1
                && subs[0].pseudo_element == PseudoElement::None
            {
                let lid = pool.push_sub_list(&subs);
                out.push(pack_op_header(OpTag::HostFn, 0, 0));
                out.push(lid);
            } else {
                *valid = false;
                out.push(pack_op_header(OpTag::Unsupported, 0, 0));
            }
        }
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
        "nth-child" => push_nth_child(
            inner,
            false,
            atoms,
            pool,
            out,
            valid,
            ctx,
            hit_depth_limit,
        ),
        "nth-last-child" => push_nth_child(
            inner,
            true,
            atoms,
            pool,
            out,
            valid,
            ctx,
            hit_depth_limit,
        ),
        "nth-of-type" => push_nth(inner, OpTag::NthOfType, false, out, valid),
        "nth-last-of-type" => push_nth(inner, OpTag::NthOfType, true, out, valid),
        _ => {
            *valid = false;
            out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        }
    }
}

#[expect(clippy::too_many_arguments)]
fn push_nth_child(
    inner: &str,
    from_end: bool,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    out: &mut Vec<u32>,
    valid: &mut bool,
    ctx: ParseCtx,
    hit_depth_limit: &mut bool,
) {
    let Some((anb_raw, sel_raw)) = split_nth_of_clause(inner) else {
        push_nth(inner, OpTag::NthChild, from_end, out, valid);
        return;
    };
    let sel_trimmed = sel_raw.trim();
    let Some((a, b)) = parse_an_plus_b(anb_raw) else {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    };
    if sel_trimmed.is_empty() {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let raw_items = split_top_level(sel_trimmed, b',');
    let has_empty = raw_items.is_empty() || raw_items.iter().any(|it| it.trim().is_empty());
    let sub_ctx = ParseCtx {
        depth: ctx.depth + 1,
        allow_relative: false,
        in_has: ctx.in_has,
    };
    let subs = parse_list_inner(sel_trimmed, atoms, pool, sub_ctx, hit_depth_limit);
    if has_empty
        || subs.is_empty()
        || subs.len() != raw_items.len()
        || subs
            .iter()
            .any(|s| !s.valid || s.pseudo_element != PseudoElement::None)
    {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let lid = pool.push_sub_list(&subs);
    out.push(pack_op_header(OpTag::NthChildOf, u8::from(from_end), 0));
    out.push(a as u32);
    out.push(b as u32);
    out.push(lid);
}

fn split_nth_of_clause(inner: &str) -> Option<(&str, &str)> {
    let bytes = inner.as_bytes();
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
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
            i += if b >= 0x80 {
                utf8_char_len(inner, i)
            } else {
                1
            };
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'(' => depth_paren += 1,
            b')' => depth_paren = depth_paren.saturating_sub(1),
            b'[' => depth_bracket += 1,
            b']' => depth_bracket = depth_bracket.saturating_sub(1),
            _ if depth_paren == 0
                && depth_bracket == 0
                && i > 0
                && bytes[i - 1].is_ascii_whitespace()
                && bytes
                    .get(i..i + 2)
                    .is_some_and(|w| w.eq_ignore_ascii_case(b"of")) =>
            {
                let after = bytes.get(i + 2).copied();
                let ident_ends = after
                    .is_none_or(|nx| nx.is_ascii_whitespace() || (!is_css_ident_byte(nx) && nx != b'\\'));
                if ident_ends {
                    return Some((inner.get(..i)?, inner.get(i + 2..)?));
                }
            }
            _ => {}
        }
        i += if b >= 0x80 {
            utf8_char_len(inner, i)
        } else {
            1
        };
    }
    None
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

pub(super) fn push_attr_op(
    inner: &str,
    atoms: &mut AtomTable,
    pool: &mut SelectorPool,
    out: &mut Vec<u32>,
    valid: &mut bool,
) {
    let bytes = inner.as_bytes();
    let len = bytes.len();
    let mut p = 0usize;
    while p < len && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    let name_start = p;
    p = scan_selector_ident(inner, bytes, p);
    if p == name_start {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let attr_name = unescape_css_ident(inner.get(name_start..p).unwrap_or(""));
    let name = atoms.intern_lower(&attr_name);
    while p < len && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= len {
        out.push(pack_op_header(OpTag::Attr, AttrOp::Exists as u8, 0));
        out.push(name);
        out.push(0);
        return;
    }
    let op = match bytes.get(p..p + 2) {
        Some(b"~=") => {
            p += 2;
            AttrOp::Includes
        }
        Some(b"|=") => {
            p += 2;
            AttrOp::DashMatch
        }
        Some(b"^=") => {
            p += 2;
            AttrOp::Prefix
        }
        Some(b"$=") => {
            p += 2;
            AttrOp::Suffix
        }
        Some(b"*=") => {
            p += 2;
            AttrOp::Substring
        }
        _ if bytes[p] == b'=' => {
            p += 1;
            AttrOp::Equals
        }
        _ => {
            *valid = false;
            out.push(pack_op_header(OpTag::Unsupported, 0, 0));
            return;
        }
    };
    while p < len && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= len {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let val = if bytes[p] == b'"' || bytes[p] == b'\'' {
        let quote = bytes[p];
        p += 1;
        let mut decoded = String::new();
        let mut closed = false;
        while p < len {
            let b = bytes[p];
            if b == b'\\' {
                p = decode_css_escape(inner, bytes, p, &mut decoded);
                continue;
            }
            if b == quote {
                p += 1;
                closed = true;
                break;
            }
            let ch = inner.get(p..).and_then(|s| s.chars().next()).unwrap_or(' ');
            decoded.push(ch);
            p += ch.len_utf8();
        }
        if !closed {
            *valid = false;
            out.push(pack_op_header(OpTag::Unsupported, 0, 0));
            return;
        }
        decoded
    } else {
        let val_start = p;
        p = scan_selector_ident(inner, bytes, p);
        if p == val_start {
            *valid = false;
            out.push(pack_op_header(OpTag::Unsupported, 0, 0));
            return;
        }
        unescape_css_ident(inner.get(val_start..p).unwrap_or("")).into_owned()
    };
    while p < len && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    let mut ci = false;
    if p < len && matches!(bytes[p], b'i' | b'I' | b's' | b'S') {
        ci = matches!(bytes[p], b'i' | b'I');
        p += 1;
        while p < len && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
    }
    if p < len {
        *valid = false;
        out.push(pack_op_header(OpTag::Unsupported, 0, 0));
        return;
    }
    let sid = pool.intern_str(&val);
    out.push(pack_op_header(OpTag::Attr, op as u8, u16::from(ci)));
    out.push(name);
    out.push(sid);
}
