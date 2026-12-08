use std::borrow::Cow;

use super::{
    CustomDecl, RULE_FLAG_HAS_EARLY_PROPS, RULE_FLAG_HAS_IMPORTANT, RULE_FLAG_HAS_REVERT,
    RULE_FLAG_USES_CQ_UNITS, RULE_FLAG_USES_LOGICAL, RULE_FLAG_USES_ROOT_FONT_UNITS,
    RULE_FLAG_USES_VAR,
};
use crate::bytecode::{
    CssWide, DeclarationPool, RelLengthUnit, ValueTag, pack_header, unpack_header,
};
use crate::error::CssError;
use crate::i18n::logical::logical_group_id;
use crate::registry::{PropertyId, props};
use crate::selector::AtomTable;
use crate::tokenizer::{
    Token, TokenKind, advance_escape, is_css_ident_byte, tokenize, utf8_char_len,
};
use crate::values::compile_declaration;

const BITSET_WORDS: usize = 8;

pub(super) struct FinalizedRuleDecls {
    pub word_len: u16,
    pub custom_len: u16,
    pub normal_mask: [u64; BITSET_WORDS],
    pub imp_mask: [u64; BITSET_WORDS],
    pub truncated: bool,
}

/// Finalizes declarations inside `pool.words[word_start..]` into winner-first order,
/// deduplicating ONLY exact `(PropertyId, important)` duplicates while preserving relative
/// source order between distinct logical and physical properties in the same group.
pub(super) fn finalize_rule_decls_winner_first(
    pool: &mut DeclarationPool,
    word_start: usize,
    custom_decls: &mut Vec<CustomDecl>,
    custom_start: usize,
    flags_out: &mut u16,
    scratch_spans: &mut Vec<(usize, usize)>,
    scratch_words: &mut Vec<u32>,
) -> FinalizedRuleDecls {
    let words = &pool.words[word_start..];
    scratch_spans.clear();
    let mut cursor = 0usize;
    while cursor < words.len() {
        let header = words[cursor];
        let (_, _, tag, _) = unpack_header(header);
        let wlen = DeclarationPool::instruction_word_len(tag).min(words.len() - cursor);
        if wlen == 0 {
            break;
        }
        scratch_spans.push((cursor, wlen));
        cursor += wlen;
    }

    let mut seen_normal = [0u64; BITSET_WORDS];
    let mut seen_important = [0u64; BITSET_WORDS];
    scratch_words.clear();

    for &(off, wlen) in scratch_spans.iter().rev() {
        let header = words[off];
        let (pid, important, tag, payload) = unpack_header(header);
        let idx = pid.0 as usize;
        let word_i = idx / 64;
        let bit_i = idx % 64;
        if word_i < BITSET_WORDS {
            let bitset = if important {
                &mut seen_important
            } else {
                &mut seen_normal
            };
            let mask = 1u64 << bit_i;
            if (bitset[word_i] & mask) != 0 {
                continue;
            }
            bitset[word_i] |= mask;
        }
        let extra = &words[off + 1..off + wlen];
        accumulate_instr_flags(pid, important, tag, payload, extra, pool, flags_out);
        scratch_words.push(pack_header(pid, important, tag, payload));
        scratch_words.extend_from_slice(extra);
    }

    pool.words.truncate(word_start);
    pool.words.extend_from_slice(scratch_words);
    let raw_word_len = pool.words.len().saturating_sub(word_start);
    let final_word_len = raw_word_len.min(u16::MAX as usize) as u16;
    let words_truncated = raw_word_len > u16::MAX as usize;

    // Deduplicate identical custom properties per (name_atom, important) keeping last declaration first.
    if custom_start < custom_decls.len() {
        let mut kept: Vec<CustomDecl> = Vec::with_capacity(custom_decls.len() - custom_start);
        for cd in custom_decls[custom_start..].iter().rev() {
            if !kept
                .iter()
                .any(|k| k.name_atom == cd.name_atom && k.important == cd.important)
            {
                if cd.important {
                    *flags_out |= RULE_FLAG_HAS_IMPORTANT;
                }
                kept.push(*cd);
            }
        }
        custom_decls.truncate(custom_start);
        custom_decls.extend_from_slice(&kept);
    }
    let raw_custom_len = custom_decls.len().saturating_sub(custom_start);
    let final_custom_len = raw_custom_len.min(u16::MAX as usize) as u16;
    let custom_truncated = raw_custom_len > u16::MAX as usize;

    FinalizedRuleDecls {
        word_len: final_word_len,
        custom_len: final_custom_len,
        normal_mask: seen_normal,
        imp_mask: seen_important,
        truncated: words_truncated || custom_truncated,
    }
}

fn accumulate_instr_flags(
    pid: PropertyId,
    important: bool,
    tag: ValueTag,
    payload: u16,
    extra: &[u32],
    pool: &DeclarationPool,
    flags: &mut u16,
) {
    if important {
        *flags |= RULE_FLAG_HAS_IMPORTANT;
    }
    if pid == props::PROP_WRITING_MODE
        || pid == props::PROP_DIRECTION
        || pid == props::PROP_TEXT_ORIENTATION
        || pid == props::PROP_FONT_SIZE
        || pid == props::PROP_COLOR_SCHEME
    {
        *flags |= RULE_FLAG_HAS_EARLY_PROPS;
    }
    if logical_group_id(pid).is_some()
        || pid == props::PROP_FLOAT
        || pid == props::PROP_CLEAR
        || pid == props::PROP_TEXT_ALIGN
        || pid == props::PROP_RESIZE
    {
        *flags |= RULE_FLAG_USES_LOGICAL;
    }
    match tag {
        ValueTag::VarSlice => {
            *flags |= RULE_FLAG_USES_VAR;
            if let Some(&off) = extra.first() {
                let s = pool.text_slice(off, payload);
                scan_text_unit_flags(s, flags);
            }
        }
        ValueTag::CssWide => {
            let wide = CssWide::from_u16(payload);
            if matches!(wide, CssWide::Revert | CssWide::RevertLayer) {
                *flags |= RULE_FLAG_HAS_REVERT;
            }
        }
        ValueTag::LengthUnit => {
            let unit = RelLengthUnit::from_u16(payload);
            if unit.is_container_relative() {
                *flags |= RULE_FLAG_USES_CQ_UNITS;
            }
            if unit.is_root_font_relative() {
                *flags |= RULE_FLAG_USES_ROOT_FONT_UNITS;
            }
        }
        ValueTag::LinearCalc => {
            if let Some(&idx) = extra.first()
                && let Some(lc) = pool.linear_calc(idx)
            {
                if lc.uses_cq_units() {
                    *flags |= RULE_FLAG_USES_CQ_UNITS;
                }
                if lc.uses_root_font_units() {
                    *flags |= RULE_FLAG_USES_ROOT_FONT_UNITS;
                }
            }
        }
        ValueTag::RawSlice => {
            if let Some(&off) = extra.first() {
                let s = pool.text_slice(off, payload);
                scan_text_unit_flags(s, flags);
            }
        }
        ValueTag::PendingShorthand => {
            *flags |= RULE_FLAG_USES_VAR;
            if let Some(&idx) = extra.first()
                && let Some(pe) = pool.pending_shorthand(idx)
            {
                let s = pool.text_slice(pe.text_off, pe.text_len);
                scan_text_unit_flags(s, flags);
            }
        }
        _ => {}
    }
}

fn scan_text_unit_flags(s: &str, flags: &mut u16) {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() {
            let st = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let ident = s.get(st..i).unwrap_or("");
            if !ident.is_empty() && st > 0 && is_css_ident_byte(bytes[st - 1]) {
                // Only check unit tokens following a digit/dot cleanly
                if (bytes[st - 1].is_ascii_digit() || bytes[st - 1] == b'.')
                    && let Some(unit) = RelLengthUnit::from_str_unit(ident)
                {
                    if unit.is_container_relative() {
                        *flags |= RULE_FLAG_USES_CQ_UNITS;
                    }
                    if unit.is_root_font_relative() {
                        *flags |= RULE_FLAG_USES_ROOT_FONT_UNITS;
                    }
                }
            }
            continue;
        }
        i += 1;
    }
}

/// Parses an element's inline `style="..."` declaration list into scratch storage.
pub(crate) fn parse_inline_declarations(
    raw_inline: &str,
    atoms: &AtomTable,
    pool: &mut DeclarationPool,
    custom_out: &mut Vec<CustomDecl>,
    inline_named_customs: &mut Vec<(u32, u16, u32, u16, bool)>,
    tok_buf: &mut Vec<Token>,
    diagnostics: &mut Vec<CssError>,
) {
    let cleaned = strip_comments(raw_inline);
    let bytes = cleaned.as_bytes();
    let end = bytes.len();
    let mut p = 0usize;
    while p < end {
        p = skip_ws(bytes, p, end);
        if p >= end {
            break;
        }
        if bytes[p] == b';' {
            p += 1;
            continue;
        }
        let decl_str =
            if let Some((is_nested, end_idx)) = scan_decl_or_nested(&cleaned, bytes, p, end) {
                if is_nested {
                    let n_end =
                        find_matching_brace(&cleaned, bytes, end_idx + 1, end).unwrap_or(end);
                    p = (n_end + 1).min(end);
                    continue;
                }
                let s = cleaned.get(p..end_idx).unwrap_or("");
                p = (end_idx + 1).min(end);
                s
            } else {
                let s = cleaned.get(p..end).unwrap_or("");
                p = end;
                s
            };
        if decl_str.trim().is_empty() {
            continue;
        }
        let Some((name, val, important)) = split_declaration_with_tokens(decl_str, tok_buf) else {
            diagnostics.push(CssError::Syntax {
                offset: 0,
                reason: "malformed inline CSS declaration",
            });
            continue;
        };
        if name.starts_with("--") {
            if let Some(atom) = atoms.get_id(name) {
                let (val_off, val_len, truncated) = pool.push_text_checked(val);
                if truncated {
                    diagnostics.push(CssError::Syntax {
                        offset: 0,
                        reason: "custom property value exceeded u16 capacity",
                    });
                }
                custom_out.push(CustomDecl {
                    name_atom: atom,
                    val_off,
                    val_len,
                    important,
                });
            } else {
                let (n_off, n_len, n_trunc) = pool.push_text_checked(name);
                let (v_off, v_len, v_trunc) = pool.push_text_checked(val);
                if n_trunc || v_trunc {
                    diagnostics.push(CssError::Syntax {
                        offset: 0,
                        reason: "inline custom property exceeded u16 capacity",
                    });
                }
                inline_named_customs.push((n_off, n_len, v_off, v_len, important));
            }
            continue;
        }
        if let Err(err) = compile_declaration(name, val, important, pool) {
            diagnostics.push(err);
        }
    }
}

pub(crate) fn split_declaration_with_tokens<'a>(
    raw: &'a str,
    tok_buf: &mut Vec<Token>,
) -> Option<(&'a str, &'a str, bool)> {
    tokenize(raw, tok_buf);
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut colon_idx: Option<usize> = None;

    for (idx, tok) in tok_buf.iter().enumerate() {
        match tok.kind {
            TokenKind::Function | TokenKind::LParen => paren += 1,
            TokenKind::RParen => paren = paren.saturating_sub(1),
            TokenKind::LBracket => bracket += 1,
            TokenKind::RBracket => bracket = bracket.saturating_sub(1),
            TokenKind::LBrace => brace += 1,
            TokenKind::RBrace => brace = brace.saturating_sub(1),
            TokenKind::Colon if paren == 0 && bracket == 0 && brace == 0 => {
                colon_idx = Some(idx);
                break;
            }
            _ => {}
        }
    }

    let c_idx = colon_idx?;
    let colon_tok = tok_buf[c_idx];
    let colon_start = colon_tok.start as usize;
    let colon_end = colon_start.saturating_add(colon_tok.len as usize);
    let name = raw.get(..colon_start)?.trim();
    if name.is_empty() {
        return None;
    }

    let mut rev_tail = tok_buf
        .get(c_idx + 1..)?
        .iter()
        .rev()
        .filter(|t| t.kind != TokenKind::Whitespace);
    let (important, val_end) = match (rev_tail.next(), rev_tail.next()) {
        (Some(kw), Some(bang))
            if bang.kind == TokenKind::Delim
                && bang.slice(raw) == "!"
                && kw.kind == TokenKind::Ident
                && kw.slice(raw).eq_ignore_ascii_case("important") =>
        {
            (true, bang.start as usize)
        }
        _ => (false, raw.len()),
    };

    let val = raw.get(colon_end..val_end)?.trim();
    if val.is_empty() {
        return None;
    }
    Some((name, val, important))
}

pub(super) fn strip_comments(src: &str) -> Cow<'_, str> {
    if !src.contains("/*") {
        return Cow::Borrowed(src);
    }
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        if let Some(q) = in_quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                let next_i = advance_escape(src, bytes, i);
                if let Some(seg) = src.get(i..next_i) {
                    out.push_str(seg);
                }
                i = next_i;
                continue;
            }
            let ch = src.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
            out.push(ch);
            if bytes[i] == q {
                in_quote = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            in_quote = Some(bytes[i]);
            let ch = src.get(i..).and_then(|s| s.chars().next()).unwrap_or('"');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
            continue;
        }
        let ch = src.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    Cow::Owned(out)
}

#[inline]
pub(super) fn skip_ws(bytes: &[u8], mut pos: usize, end: usize) -> usize {
    while pos < end && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    pos
}

pub(super) fn scan_prelude_end(
    src: &str,
    bytes: &[u8],
    mut pos: usize,
    end: usize,
) -> (Option<u8>, usize) {
    let mut in_quote: Option<u8> = None;
    let mut paren = 0usize;
    while pos < end {
        let b = bytes[pos];
        if b == b'\\' {
            pos = advance_escape(src, bytes, pos).min(end);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b'{' | b';' if paren == 0 => return (Some(b), pos),
                _ => {}
            }
        }
        pos += if b >= 0x80 {
            utf8_char_len(src, pos)
        } else {
            1
        };
    }
    (None, end)
}

pub(super) fn scan_decl_or_nested(
    src: &str,
    bytes: &[u8],
    mut pos: usize,
    end: usize,
) -> Option<(bool, usize)> {
    let mut in_quote: Option<u8> = None;
    let mut paren = 0usize;
    while pos < end {
        let b = bytes[pos];
        if b == b'\\' {
            pos = advance_escape(src, bytes, pos).min(end);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b';' if paren == 0 => return Some((false, pos)),
                b'{' if paren == 0 => return Some((true, pos)),
                _ => {}
            }
        }
        pos += if b >= 0x80 {
            utf8_char_len(src, pos)
        } else {
            1
        };
    }
    None
}

pub(super) fn find_matching_brace(
    src: &str,
    bytes: &[u8],
    mut pos: usize,
    end: usize,
) -> Option<usize> {
    let mut depth = 1usize;
    let mut in_quote: Option<u8> = None;
    while pos < end {
        let b = bytes[pos];
        if b == b'\\' {
            pos = advance_escape(src, bytes, pos).min(end);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(pos);
                    }
                }
                _ => {}
            }
        }
        pos += if b >= 0x80 {
            utf8_char_len(src, pos)
        } else {
            1
        };
    }
    None
}
