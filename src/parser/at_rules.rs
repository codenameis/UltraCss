use super::decls::{
    find_matching_brace, scan_decl_or_nested, scan_prelude_end, skip_ws,
    split_declaration_with_tokens,
};
use super::index::StagingBuckets;
use super::{ContainerRule, FontFaceRule, KeyframeStop, KeyframesRule, Stylesheet};
use crate::bytecode::{DeclBlock, DeclarationPool};
use crate::selector::{AtomTable, CascadeOrigin, SelectorPool, parse_selector_list_into};
use crate::tokenizer::{Token, utf8_char_len};
use crate::values::{compile_declaration, parse_font_family_list};

const NORMAL_FONT_WEIGHT: f32 = 400.0;
const BOLD_FONT_WEIGHT: f32 = 700.0;
const NORMAL_FONT_STRETCH_PCT: f32 = 100.0;
const DEFAULT_OBLIQUE_DEG: f32 = 14.0;
const MAX_UNICODE_CODEPOINT: u32 = 0x0010_FFFF;

impl Stylesheet {
    #[expect(clippy::too_many_arguments)]
    pub(super) fn parse_at_rule(
        &mut self,
        src: &str,
        bytes: &[u8],
        pos: usize,
        end: usize,
        origin: CascadeOrigin,
        layer_order: u16,
        media_idx: Option<u16>,
        container_idx: Option<u16>,
        depth: usize,
        tok_buf: &mut Vec<Token>,
        staging: &mut StagingBuckets,
    ) -> usize {
        let (delim, next_pos) = scan_prelude_end(src, bytes, pos, end);
        let header = src.get(pos..next_pos).unwrap_or("").trim();
        let lower = header.to_ascii_lowercase();

        match delim {
            Some(b';') => {
                if let Some(rest) = lower.strip_prefix("@layer") {
                    for layer_name in rest.split(',') {
                        let _ = self.intern_layer(layer_name);
                    }
                }
                (next_pos + 1).min(end)
            }
            Some(b'{') => {
                let body_start = next_pos + 1;
                let body_end = find_matching_brace(src, bytes, body_start, end).unwrap_or(end);
                if let Some(rest) = header.strip_prefix("@layer").or_else(|| {
                    lower
                        .starts_with("@layer")
                        .then(|| header.get(6..).unwrap_or(""))
                }) {
                    let layer_name = rest.trim();
                    let new_layer = if layer_name.is_empty() {
                        layer_order
                    } else {
                        self.intern_layer(layer_name)
                    };
                    self.parse_block(
                        src,
                        bytes,
                        body_start,
                        body_end,
                        origin,
                        new_layer,
                        media_idx,
                        container_idx,
                        "",
                        depth + 1,
                        tok_buf,
                        staging,
                    );
                } else if lower.starts_with("@media") {
                    let q = header.get(6..).unwrap_or("").trim();
                    let new_media = Some(self.intern_media(q));
                    self.parse_block(
                        src,
                        bytes,
                        body_start,
                        body_end,
                        origin,
                        layer_order,
                        new_media,
                        container_idx,
                        "",
                        depth + 1,
                        tok_buf,
                        staging,
                    );
                } else if lower.starts_with("@supports") {
                    let cond = header.get(9..).unwrap_or("").trim();
                    if eval_supports_condition(cond, &mut self.atoms, tok_buf) {
                        self.parse_block(
                            src,
                            bytes,
                            body_start,
                            body_end,
                            origin,
                            layer_order,
                            media_idx,
                            container_idx,
                            "",
                            depth + 1,
                            tok_buf,
                            staging,
                        );
                    }
                } else if lower.starts_with("@keyframes") || lower.starts_with("@-webkit-keyframes")
                {
                    let name = header.split_whitespace().nth(1).unwrap_or("").to_owned();
                    if !name.is_empty() {
                        let kf_rule = self.parse_keyframes_body(
                            src,
                            bytes,
                            body_start,
                            body_end,
                            name.clone(),
                            tok_buf,
                        );
                        self.keyframes.push(name);
                        self.keyframe_rules.push(kf_rule);
                    }
                } else if lower.starts_with("@font-face") {
                    let ff = parse_font_face_body(src, bytes, body_start, body_end, tok_buf);
                    self.font_faces.push(ff);
                } else if lower.starts_with("@container") {
                    let raw_header = header.get(10..).unwrap_or("").trim();
                    let (name, query) = parse_container_header(raw_header);
                    let r0 = self.rules.len();
                    let next_c_idx = (self.container_rules.len() < u16::MAX as usize).then(|| {
                        let idx = self.container_rules.len() as u16;
                        self.container_rules.push(ContainerRule {
                            name,
                            query,
                            rule_range: (r0, r0),
                            parent_container: container_idx,
                        });
                        idx
                    });
                    self.parse_block(
                        src,
                        bytes,
                        body_start,
                        body_end,
                        origin,
                        layer_order,
                        media_idx,
                        next_c_idx.or(container_idx),
                        "",
                        depth + 1,
                        tok_buf,
                        staging,
                    );
                    if let Some(c_idx) = next_c_idx
                        && let Some(cr) = self.container_rules.get_mut(c_idx as usize)
                    {
                        cr.rule_range.1 = self.rules.len();
                    }
                }
                (body_end + 1).min(end)
            }
            _ => (next_pos + 1).min(end),
        }
    }

    pub(super) fn parse_keyframes_body(
        &mut self,
        src: &str,
        bytes: &[u8],
        mut p: usize,
        end: usize,
        name: String,
        tok_buf: &mut Vec<Token>,
    ) -> KeyframesRule {
        let mut stops = Vec::new();
        while p < end {
            p = skip_ws(bytes, p, end);
            if p >= end {
                break;
            }
            let (delim, next_pos) = scan_prelude_end(src, bytes, p, end);
            if delim != Some(b'{') {
                p = (next_pos + 1).min(end);
                continue;
            }
            let sel = src.get(p..next_pos).unwrap_or("").trim().to_owned();
            let b_start = next_pos + 1;
            let b_end = find_matching_brace(src, bytes, b_start, end).unwrap_or(end);
            let word_start = self.pool.words.len() as u32;
            let mut dp = b_start;
            while dp < b_end {
                dp = skip_ws(bytes, dp, b_end);
                if dp >= b_end {
                    break;
                }
                if let Some((false, d_end)) = scan_decl_or_nested(src, bytes, dp, b_end) {
                    let d_str = src.get(dp..d_end).unwrap_or("");
                    self.parse_single_declaration(d_str, tok_buf);
                    dp = (d_end + 1).min(b_end);
                } else {
                    let d_str = src.get(dp..b_end).unwrap_or("");
                    self.parse_single_declaration(d_str, tok_buf);
                    break;
                }
            }
            let word_len = self.pool.words.len().saturating_sub(word_start as usize) as u16;
            stops.push(KeyframeStop {
                selector: sel,
                decls: DeclBlock {
                    word_start,
                    word_len,
                },
            });
            p = (b_end + 1).min(end);
        }
        KeyframesRule { name, stops }
    }
}

fn parse_container_header(raw: &str) -> (Option<String>, String) {
    let t = raw.trim();
    if t.starts_with('(') || t.to_ascii_lowercase().starts_with("not ") || t.is_empty() {
        return (None, t.to_owned());
    }
    if let Some(paren_pos) = t.find('(') {
        let prefix = t[..paren_pos].trim();
        let rest = t[paren_pos..].trim();
        let mut parts = prefix.split_whitespace();
        if let Some(first) = parts.next()
            && !first.eq_ignore_ascii_case("not")
            && !first.eq_ignore_ascii_case("and")
            && !first.eq_ignore_ascii_case("or")
            && !first.to_ascii_lowercase().starts_with("style(")
        {
            return (Some(first.to_owned()), rest.to_owned());
        }
    }
    (None, t.to_owned())
}

fn parse_font_face_body(
    src: &str,
    bytes: &[u8],
    mut p: usize,
    end: usize,
    tok_buf: &mut Vec<Token>,
) -> FontFaceRule {
    let mut ff = FontFaceRule::default();
    while p < end {
        p = skip_ws(bytes, p, end);
        if p >= end {
            break;
        }
        let d_end = match scan_decl_or_nested(src, bytes, p, end) {
            Some((false, idx)) => idx,
            _ => end,
        };
        let decl_str = src.get(p..d_end).unwrap_or("");
        if let Some((name, val, _)) = split_declaration_with_tokens(decl_str, tok_buf) {
            match name.to_ascii_lowercase().as_str() {
                "font-family" => {
                    let parsed = parse_font_family_list(val);
                    ff.font_family = parsed
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| val.trim_matches('"').trim_matches('\'').to_owned());
                }
                "src" => ff.src = val.to_owned(),
                "font-weight" => {
                    ff.font_weight = val.to_owned();
                    ff.weight_range = parse_font_weight_range(val);
                }
                "font-stretch" | "font-width" => {
                    ff.stretch_range = parse_font_stretch_range(val);
                }
                "font-style" => {
                    ff.font_style = val.to_owned();
                    ff.style_oblique_deg = parse_font_style_oblique(val);
                }
                "font-display" => ff.font_display = val.to_owned(),
                "unicode-range" => {
                    parse_unicode_range_list(val, &mut ff.unicode_ranges);
                }
                _ => {}
            }
        }
        if d_end >= end {
            break;
        }
        p = (d_end + 1).min(end);
    }
    ff
}

fn parse_unicode_range_list(val: &str, out: &mut Vec<(u32, u32)>) {
    for raw_item in val.split(',') {
        let item = raw_item.trim();
        let Some(hex_body) = item
            .strip_prefix("U+")
            .or_else(|| item.strip_prefix("u+"))
        else {
            continue;
        };
        if let Some((lo_s, hi_s)) = hex_body.split_once('-') {
            if let (Ok(lo), Ok(hi)) = (
                u32::from_str_radix(lo_s.trim(), 16),
                u32::from_str_radix(hi_s.trim(), 16),
            ) && lo <= hi
                && hi <= MAX_UNICODE_CODEPOINT
            {
                out.push((lo, hi));
            }
        } else if hex_body.contains('?') {
            let mut lo_buf = [0u8; 8];
            let mut hi_buf = [0u8; 8];
            let b = hex_body.trim().as_bytes();
            if !b.is_empty() && b.len() <= 6 {
                for (i, &ch) in b.iter().enumerate() {
                    if ch == b'?' {
                        lo_buf[i] = b'0';
                        hi_buf[i] = b'F';
                    } else {
                        lo_buf[i] = ch;
                        hi_buf[i] = ch;
                    }
                }
                let lo_str = core::str::from_utf8(&lo_buf[..b.len()]).unwrap_or("");
                let hi_str = core::str::from_utf8(&hi_buf[..b.len()]).unwrap_or("");
                if let (Ok(lo), Ok(hi)) = (
                    u32::from_str_radix(lo_str, 16),
                    u32::from_str_radix(hi_str, 16),
                ) && lo <= hi
                    && hi <= MAX_UNICODE_CODEPOINT
                {
                    out.push((lo, hi));
                }
            }
        } else if let Ok(cp) = u32::from_str_radix(hex_body.trim(), 16)
            && cp <= MAX_UNICODE_CODEPOINT
        {
            out.push((cp, cp));
        }
    }
}

fn parse_single_weight(tok: &str) -> Option<f32> {
    match tok.to_ascii_lowercase().as_str() {
        "normal" => Some(NORMAL_FONT_WEIGHT),
        "bold" => Some(BOLD_FONT_WEIGHT),
        _ => tok.parse::<f32>().ok().filter(|w| w.is_finite() && *w >= 1.0 && *w <= 1000.0),
    }
}

fn parse_font_weight_range(val: &str) -> (f32, f32) {
    let parts: Vec<&str> = val.split_whitespace().collect();
    match parts.as_slice() {
        [a] => parse_single_weight(a).map_or((NORMAL_FONT_WEIGHT, NORMAL_FONT_WEIGHT), |w| (w, w)),
        [a, b] => match (parse_single_weight(a), parse_single_weight(b)) {
            (Some(w0), Some(w1)) => (w0.min(w1), w0.max(w1)),
            _ => (NORMAL_FONT_WEIGHT, NORMAL_FONT_WEIGHT),
        },
        _ => (NORMAL_FONT_WEIGHT, NORMAL_FONT_WEIGHT),
    }
}

fn parse_single_stretch(tok: &str) -> Option<f32> {
    if let Some(pct) = tok.strip_suffix('%') {
        return pct.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
    }
    let val = match tok.to_ascii_lowercase().as_str() {
        "ultra-condensed" => 50.0,
        "extra-condensed" => 62.5,
        "condensed" => 75.0,
        "semi-condensed" => 87.5,
        "normal" => 100.0,
        "semi-expanded" => 112.5,
        "expanded" => 125.0,
        "extra-expanded" => 150.0,
        "ultra-expanded" => 200.0,
        _ => return None,
    };
    Some(val)
}

fn parse_font_stretch_range(val: &str) -> (f32, f32) {
    let parts: Vec<&str> = val.split_whitespace().collect();
    match parts.as_slice() {
        [a] => parse_single_stretch(a)
            .map_or((NORMAL_FONT_STRETCH_PCT, NORMAL_FONT_STRETCH_PCT), |s| (s, s)),
        [a, b] => match (parse_single_stretch(a), parse_single_stretch(b)) {
            (Some(s0), Some(s1)) => (s0.min(s1), s0.max(s1)),
            _ => (NORMAL_FONT_STRETCH_PCT, NORMAL_FONT_STRETCH_PCT),
        },
        _ => (NORMAL_FONT_STRETCH_PCT, NORMAL_FONT_STRETCH_PCT),
    }
}

fn parse_single_deg(tok: &str) -> Option<f32> {
    let t = tok.trim();
    if let Some(v) = t.strip_suffix("deg") {
        v.trim().parse::<f32>().ok().filter(|d| d.is_finite())
    } else if let Some(v) = t.strip_suffix("turn") {
        v.trim().parse::<f32>().ok().map(|d| d * 360.0)
    } else if let Some(v) = t.strip_suffix("rad") {
        v.trim()
            .parse::<f32>()
            .ok()
            .map(|d| d * (180.0 / core::f32::consts::PI))
    } else if let Some(v) = t.strip_suffix("grad") {
        v.trim().parse::<f32>().ok().map(|d| d * 0.9)
    } else {
        None
    }
}

fn parse_font_style_oblique(val: &str) -> Option<(f32, f32)> {
    let parts: Vec<&str> = val.split_whitespace().collect();
    if parts.is_empty() || !parts[0].eq_ignore_ascii_case("oblique") {
        return None;
    }
    match parts.len() {
        1 => Some((DEFAULT_OBLIQUE_DEG, DEFAULT_OBLIQUE_DEG)),
        2 => parse_single_deg(parts[1]).map(|d| (d, d)),
        _ => match (parse_single_deg(parts[1]), parse_single_deg(parts[2])) {
            (Some(d0), Some(d1)) => Some((d0, d1)),
            _ => Some((DEFAULT_OBLIQUE_DEG, DEFAULT_OBLIQUE_DEG)),
        },
    }
}

/// Evaluates real `@supports` conditions (`not (...)`, `(...) and (...)`, `(...) or (...)`, `(prop: val)`, `selector(...)`).
pub fn eval_supports_condition(raw: &str, atoms: &mut AtomTable, tok_buf: &mut Vec<Token>) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(or_terms) = split_supports_keyword(s, "or") {
        return or_terms
            .iter()
            .any(|t| eval_supports_condition(t, atoms, tok_buf));
    }
    if let Some(and_terms) = split_supports_keyword(s, "and") {
        return and_terms
            .iter()
            .all(|t| eval_supports_condition(t, atoms, tok_buf));
    }
    if let Some(rest) = strip_leading_kw(s, "not") {
        return !eval_supports_condition(rest, atoms, tok_buf);
    }
    if let Some(inner) = s.strip_prefix("selector(").and_then(|r| r.strip_suffix(')')) {
        let mut scratch_sel = SelectorPool::new();
        let sels = parse_selector_list_into(inner.trim(), atoms, &mut scratch_sel);
        return !sels.is_empty() && sels.iter().all(|sel| sel.valid);
    }
    let inner = strip_outer_parens(s);
    if inner != s {
        if let Some((name, val, _)) = split_declaration_with_tokens(inner, tok_buf) {
            let mut scratch_pool = DeclarationPool::new();
            return compile_declaration(name, val, false, &mut scratch_pool).is_ok();
        }
        return eval_supports_condition(inner, atoms, tok_buf);
    }
    if let Some((name, val, _)) = split_declaration_with_tokens(s, tok_buf) {
        let mut scratch_pool = DeclarationPool::new();
        return compile_declaration(name, val, false, &mut scratch_pool).is_ok();
    }
    false
}

fn strip_leading_kw<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let head = s.get(..kw.len())?;
    if !head.eq_ignore_ascii_case(kw) {
        return None;
    }
    let rest = s.get(kw.len()..)?;
    if rest.starts_with(char::is_whitespace) || rest.starts_with('(') {
        Some(rest.trim())
    } else {
        None
    }
}

fn strip_outer_parens(s: &str) -> &str {
    let t = s.trim();
    if !(t.starts_with('(') && t.ends_with(')')) {
        return t;
    }
    let mut depth = 0usize;
    let b = t.as_bytes();
    for (idx, &ch) in b.iter().enumerate() {
        match ch {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + 1 < b.len() {
                    return t;
                }
            }
            _ => {}
        }
    }
    t.get(1..t.len().saturating_sub(1)).map_or(t, str::trim)
}

fn split_supports_keyword<'a>(s: &'a str, kw: &str) -> Option<Vec<&'a str>> {
    let mut parts = Vec::new();
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && i + kw.len() <= bytes.len() => {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')';
                let next_ok = bytes
                    .get(i + kw.len())
                    .is_some_and(|&c| c.is_ascii_whitespace() || c == b'(');
                if prev_ok
                    && next_ok
                    && s.get(i..i + kw.len())
                        .is_some_and(|w| w.eq_ignore_ascii_case(kw))
                {
                    parts.push(s.get(start..i).unwrap_or("").trim());
                    i += kw.len();
                    start = i;
                    continue;
                }
            }
            _ => {}
        }
        i += if bytes[i] >= 0x80 {
            utf8_char_len(s, i)
        } else {
            1
        };
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(s.get(start..).unwrap_or("").trim());
    Some(parts)
}
