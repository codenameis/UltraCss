use super::decls::{scan_decl_or_nested, skip_ws};
use super::index::StagingBuckets;
use super::layers::is_valid_layer_path;
use super::nesting::{contains_unquoted_ampersand, resolve_nested_selector};
use super::{ImportRule, ScopeRule, Stylesheet};
use crate::selector::{
    AtomTable, CascadeOrigin, Selector, SelectorPool, parse_relative_selector_list_into,
    parse_selector_list_into,
};
use crate::tokenizer::{Token, advance_escape, decode_css_escape, utf8_char_len};
use crate::values::split_top_level_comma;

/// Maximum ancestor hops searched when resolving `@scope` roots and donut limits.
pub(crate) const MAX_SCOPE_ANCESTOR_HOPS: usize = 1024;

/// Parses `@import <url> [layer | layer(<name>)]? [supports(<cond>)]? <media>?;`.
pub(crate) fn parse_import_rule(header: &str) -> Option<ImportRule> {
    let trimmed = header.trim();
    if !trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("@import"))
    {
        return None;
    }
    let raw_after = trimmed.get(7..)?;
    if !matches!(
        raw_after.as_bytes().first().copied(),
        Some(b) if b.is_ascii_whitespace() || b == b'"' || b == b'\''
    ) {
        return None;
    }
    let after = raw_after.trim_start();
    if after.is_empty() {
        return None;
    }

    let (url, mut rest) = extract_import_url(after)?;
    if url.is_empty() {
        return None;
    }
    rest = rest.trim_start();

    let mut layer: Option<String> = None;
    if starts_with_ci(rest, "layer(") {
        let (parsed_layer, next_rest) = parse_optional_fn(rest, "layer(")?;
        if parsed_layer.is_empty() || !is_valid_layer_path(&parsed_layer) {
            return None;
        }
        layer = Some(parsed_layer);
        rest = next_rest.trim_start();
    } else if let Some(after_kw) = strip_ci_word(rest, "layer") {
        layer = Some(String::new());
        rest = after_kw.trim_start();
    }

    let mut supports: Option<String> = None;
    if starts_with_ci(rest, "supports(") {
        let (parsed_sup, next_rest) = parse_optional_fn(rest, "supports(")?;
        if parsed_sup.is_empty() {
            return None;
        }
        supports = Some(parsed_sup);
        rest = next_rest.trim_start();
    }

    let media_trimmed = rest.trim();
    if !media_trimmed.is_empty() && !is_valid_import_media_tail(media_trimmed) {
        return None;
    }
    let media = (!media_trimmed.is_empty()).then(|| media_trimmed.to_owned());

    Some(ImportRule {
        url,
        layer,
        supports,
        media,
    })
}

/// Parses `@scope [(<start>)]? [to (<end>)]?` header into a compiled [`ScopeRule`].
pub(crate) fn parse_scope_rule(
    header: &str,
    parent_selector: &str,
    parent_scope: Option<u16>,
    rule_start_idx: usize,
    atoms: &mut AtomTable,
    selector_pool: &mut SelectorPool,
) -> Option<ScopeRule> {
    let trimmed = header.trim();
    if !trimmed
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("@scope"))
    {
        return None;
    }
    let after_kw = trimmed.get(6..)?;
    if let Some(&b) = after_kw.as_bytes().first()
        && !b.is_ascii_whitespace()
        && b != b'('
    {
        return None;
    }
    let mut rest = after_kw.trim_start();

    let mut start: Option<Vec<Selector>> = None;
    if rest.starts_with('(') {
        let close = find_matching_paren(rest, 0)?;
        let raw_start = rest.get(1..close)?.trim();
        let effective_start = expand_parent_in_scope(raw_start, parent_selector);
        let parsed = if parent_scope.is_some() {
            parse_relative_selector_list_into(&effective_start, atoms, selector_pool)
        } else {
            parse_selector_list_into(&effective_start, atoms, selector_pool)
        };
        if parsed.is_empty() || !parsed.iter().any(|s| s.valid) {
            return None;
        }
        start = Some(parsed);
        rest = rest.get(close + 1..)?.trim_start();
    }

    let mut end: Option<Vec<Selector>> = None;
    if rest.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("to")) {
        let after_to = rest.get(2..)?;
        if let Some(&b) = after_to.as_bytes().first()
            && !b.is_ascii_whitespace()
            && b != b'('
        {
            return None;
        }
        let limit_part = after_to.trim_start();
        if !limit_part.starts_with('(') {
            return None;
        }
        let close = find_matching_paren(limit_part, 0)?;
        let raw_end = limit_part.get(1..close)?.trim();
        let effective_end = expand_parent_in_scope(raw_end, parent_selector);
        let parsed = parse_relative_selector_list_into(&effective_end, atoms, selector_pool);
        if parsed.is_empty() || !parsed.iter().any(|s| s.valid) {
            return None;
        }
        end = Some(parsed);
        rest = limit_part.get(close + 1..)?.trim();
    }

    if !rest.is_empty() {
        return None;
    }

    Some(ScopeRule {
        start,
        end,
        parent_scope,
        rule_range: (rule_start_idx, rule_start_idx),
    })
}

fn expand_parent_in_scope(raw: &str, parent_selector: &str) -> String {
    if parent_selector.is_empty() || !contains_unquoted_ampersand(raw) {
        return raw.to_owned();
    }
    let branches = split_top_level_comma(raw);
    if branches.is_empty() {
        return raw.to_owned();
    }
    let out: Vec<String> = branches
        .into_iter()
        .map(|branch| {
            let trimmed = branch.trim();
            if contains_unquoted_ampersand(trimmed) {
                resolve_nested_selector(parent_selector, trimmed)
            } else {
                trimmed.to_owned()
            }
        })
        .collect();
    out.join(", ")
}

fn extract_import_url(s: &str) -> Option<(String, &str)> {
    let bytes = s.as_bytes();
    let first = *bytes.first()?;
    if first == b'"' || first == b'\'' {
        let (decoded, end) = parse_quoted_span(s, 0)?;
        return Some((decoded, s.get(end + 1..)?));
    }
    extract_url_fn(s)
}

pub(super) fn extract_url_fn(s: &str) -> Option<(String, &str)> {
    if s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("url(")) {
        let close = find_matching_paren(s, 3)?;
        let inner = s.get(4..close)?.trim();
        let url = if inner.starts_with('"') || inner.starts_with('\'') {
            let (decoded, q_end) = parse_quoted_span(inner, 0)?;
            if !inner.get(q_end + 1..).unwrap_or("").trim().is_empty() {
                return None;
            }
            decoded
        } else if inner.is_empty() || inner.bytes().any(|b| b.is_ascii_whitespace()) {
            return None;
        } else {
            inner.to_owned()
        };
        return Some((url, s.get(close + 1..)?));
    }
    None
}

#[inline]
fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn strip_ci_word<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    if !starts_with_ci(s, kw) {
        return None;
    }
    let rest = s.get(kw.len()..)?;
    if rest.is_empty() || rest.as_bytes()[0].is_ascii_whitespace() {
        Some(rest)
    } else {
        None
    }
}

fn is_valid_import_media_tail(media: &str) -> bool {
    let bytes = media.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(media, bytes, i);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += if b >= 0x80 {
                utf8_char_len(media, i)
            } else {
                1
            };
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ if depth == 0
                && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b',') =>
            {
                let tail = media.get(i..).unwrap_or("");
                if starts_with_ci(tail, "layer(")
                    || starts_with_ci(tail, "supports(")
                    || strip_ci_word(tail, "layer").is_some_and(|r| {
                        r.trim_start().is_empty() || r.trim_start().starts_with(',')
                    })
                {
                    return false;
                }
            }
            _ => {}
        }
        i += if b >= 0x80 {
            utf8_char_len(media, i)
        } else {
            1
        };
    }
    depth == 0 && in_quote.is_none()
}

pub(super) fn parse_optional_fn<'a>(s: &'a str, prefix: &str) -> Option<(String, &'a str)> {
    if s.len() < prefix.len() || !s.get(..prefix.len())?.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let close = find_matching_paren(s, prefix.len() - 1)?;
    let inner = s.get(prefix.len()..close)?.trim().to_owned();
    Some((inner, s.get(close + 1..)?))
}

pub(super) fn parse_quoted_span(s: &str, start: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = decode_css_escape(s, bytes, i, &mut out);
            continue;
        }
        if b == quote {
            return Some((out, i));
        }
        let ch = s.get(i..).and_then(|sub| sub.chars().next())?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(open_idx) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = open_idx;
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
        } else if b == b'"' || b == b'\'' {
            in_quote = Some(b);
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

impl Stylesheet {
    /// Parses bare declarations directly inside `@scope (...) { ... }` into an implicit
    /// `:where(:scope)` rule (W3C CSS Cascading 6 §2.5.4 zero-specificity scoping root).
    #[expect(clippy::too_many_arguments)]
    pub(super) fn parse_scope_bare_decls(
        &mut self,
        src: &str,
        bytes: &[u8],
        mut pos: usize,
        end: usize,
        origin: CascadeOrigin,
        layer_order: u16,
        media_idx: Option<u16>,
        container_idx: Option<u16>,
        scope_idx: Option<u16>,
        tok_buf: &mut Vec<Token>,
        staging: &mut StagingBuckets,
    ) -> usize {
        let selectors =
            parse_selector_list_into(":where(:scope)", &mut self.atoms, &mut self.selector_pool);
        let has_valid_selector = selectors.iter().any(|s| s.valid);
        let word_start = self.pool.words.len();
        let custom_start = self.custom_decls.len();

        while pos < end {
            let start_pos = pos;
            pos = skip_ws(bytes, pos, end);
            if pos >= end {
                break;
            }
            let Some(b) = bytes.get(pos).copied() else {
                break;
            };
            if b == b';' {
                pos += 1;
                continue;
            }
            if b == b'@' || b == b'}' {
                break;
            }
            if let Some((is_nested, end_idx)) = scan_decl_or_nested(src, bytes, pos, end) {
                if is_nested {
                    break;
                }
                let decl_str = src.get(pos..end_idx).unwrap_or("");
                self.parse_single_declaration(decl_str, tok_buf);
                pos = (end_idx + 1).min(end);
            } else {
                let decl_str = src.get(pos..end).unwrap_or("");
                self.parse_single_declaration(decl_str, tok_buf);
                pos = end;
                break;
            }
            if pos == start_pos {
                pos = (pos + 1).min(end);
            }
        }

        self.flush_qualified_decls(
            &selectors,
            has_valid_selector,
            word_start,
            custom_start,
            origin,
            layer_order,
            media_idx,
            container_idx,
            scope_idx,
            staging,
        );
        pos
    }
}
