use crate::tokenizer::{advance_escape, utf8_char_len};
use crate::values::split_top_level_comma;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParentComplexity {
    SimpleCompound,
    HasCombinators,
    HasCommaList,
}

fn classify_parent_selector(parent: &str) -> ParentComplexity {
    let trimmed = parent.trim();
    if trimmed.is_empty() || is_single_is_call(trimmed) {
        return ParentComplexity::SimpleCompound;
    }
    let bytes = trimmed.as_bytes();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = 0usize;
    let mut has_comb = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(trimmed, bytes, i);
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
                b'[' => bracket += 1,
                b']' => bracket = bracket.saturating_sub(1),
                b',' if paren == 0 && bracket == 0 => return ParentComplexity::HasCommaList,
                b'>' | b'+' | b'~' if paren == 0 && bracket == 0 => has_comb = true,
                _ if b.is_ascii_whitespace() && paren == 0 && bracket == 0 => has_comb = true,
                _ => {}
            }
        }
        i += if b >= 0x80 {
            utf8_char_len(trimmed, i)
        } else {
            1
        };
    }
    if has_comb {
        ParentComplexity::HasCombinators
    } else {
        ParentComplexity::SimpleCompound
    }
}

fn is_single_is_call(s: &str) -> bool {
    if !s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(":is(")) || !s.ends_with(')') {
        return false;
    }
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = 3usize;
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
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return i + 1 == bytes.len();
                    }
                }
                _ => {}
            }
        }
        i += if b >= 0x80 { utf8_char_len(s, i) } else { 1 };
    }
    false
}

fn replace_unquoted_ampersand(
    branch: &str,
    raw_parent: Option<&str>,
    wrapped_parent: &str,
) -> (String, bool) {
    let mut out = String::with_capacity(branch.len() + wrapped_parent.len());
    let mut found = false;
    let bytes = branch.as_bytes();
    let parent_non_type = raw_parent.is_some_and(|p| {
        matches!(
            p.as_bytes().first().copied(),
            Some(b'.' | b'#' | b':' | b'[')
        )
    });
    let mut in_quote: Option<u8> = None;
    let mut bracket = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            let next = advance_escape(branch, bytes, i);
            if let Some(seg) = branch.get(i..next) {
                out.push_str(seg);
            }
            i = next;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            let ch = branch
                .get(i..)
                .and_then(|s| s.chars().next())
                .unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        match b {
            b'"' | b'\'' => {
                in_quote = Some(b);
                out.push(char::from(b));
                i += 1;
            }
            b'[' => {
                bracket += 1;
                out.push('[');
                i += 1;
            }
            b']' => {
                bracket = bracket.saturating_sub(1);
                out.push(']');
                i += 1;
            }
            b'&' if bracket == 0 => {
                found = true;
                let left_ok = i == 0
                    || matches!(
                        bytes[i - 1],
                        b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'+' | b'~' | b'(' | b','
                    )
                    || (parent_non_type && bytes[i - 1] != b'\\' && bytes[i - 1] != b'&');
                let right_ok = i + 1 == bytes.len()
                    || matches!(
                        bytes[i + 1],
                        b' ' | b'\t'
                            | b'\n'
                            | b'\r'
                            | b'>'
                            | b'+'
                            | b'~'
                            | b')'
                            | b','
                            | b'.'
                            | b'#'
                            | b':'
                            | b'['
                    );
                if let Some(raw) = raw_parent
                    && left_ok
                    && right_ok
                {
                    out.push_str(raw);
                } else {
                    out.push_str(wrapped_parent);
                }
                i += 1;
            }
            _ => {
                let ch = branch
                    .get(i..)
                    .and_then(|s| s.chars().next())
                    .unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    (out, found)
}

pub(super) fn contains_unquoted_ampersand(branch: &str) -> bool {
    let bytes = branch.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut bracket = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(branch, bytes, i);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'[' => bracket += 1,
                b']' => bracket = bracket.saturating_sub(1),
                b'&' if bracket == 0 => return true,
                _ => {}
            }
        }
        i += if b >= 0x80 {
            utf8_char_len(branch, i)
        } else {
            1
        };
    }
    false
}

pub(super) fn qualify_scope_relative_parent(parent_selector: &str) -> String {
    let branches = split_top_level_comma(parent_selector);
    if branches.is_empty() {
        return parent_selector.trim().to_owned();
    }
    let mut out = Vec::with_capacity(branches.len());
    for branch in branches {
        let trimmed = branch.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed.as_bytes().first(), Some(b'>' | b'+' | b'~')) {
            out.push(format!(":scope {trimmed}"));
        } else {
            out.push(trimmed.to_owned());
        }
    }
    out.join(", ")
}

pub(super) fn resolve_nested_selector(parent_selector: &str, prelude: &str) -> String {
    let parent_trimmed = parent_selector.trim();
    let complexity = classify_parent_selector(parent_trimmed);
    let branches = split_top_level_comma(prelude);
    if branches.is_empty() {
        return prelude.to_owned();
    }
    let mut resolved = Vec::with_capacity(branches.len());
    for branch in branches {
        let b = branch.trim();
        if b.is_empty() {
            continue;
        }
        let has_amp = contains_unquoted_ampersand(b);
        let needs_wrap = match complexity {
            ParentComplexity::HasCommaList => true,
            ParentComplexity::HasCombinators => has_amp,
            ParentComplexity::SimpleCompound => false,
        };
        if has_amp {
            let wrapped = format!(":is({parent_trimmed})");
            let raw_opt = (!needs_wrap).then_some(parent_trimmed);
            let (replaced, _) = replace_unquoted_ampersand(b, raw_opt, &wrapped);
            resolved.push(replaced);
        } else if needs_wrap {
            resolved.push(format!(":is({parent_trimmed}) {b}"));
        } else {
            resolved.push(format!("{parent_trimmed} {b}"));
        }
    }
    resolved.join(", ")
}
