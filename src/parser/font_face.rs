use super::decls::{scan_decl_or_nested, skip_ws, split_declaration_with_tokens};
use super::scope_import::{extract_url_fn, parse_optional_fn, parse_quoted_span};
use super::{FontFaceRule, FontFaceSrc};
use crate::tokenizer::{Token, ascii_lower_buf};
use crate::values::{parse_font_family_list, split_top_level_comma};

const NORMAL_FONT_WEIGHT: f32 = 400.0;
const BOLD_FONT_WEIGHT: f32 = 700.0;
const NORMAL_FONT_STRETCH_PCT: f32 = 100.0;
const DEFAULT_OBLIQUE_DEG: f32 = 14.0;
const MAX_UNICODE_CODEPOINT: u32 = 0x0010_FFFF;

pub(super) fn parse_font_face_body(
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
            let mut nbuf = [0u8; 24];
            match ascii_lower_buf(name, &mut nbuf).unwrap_or("") {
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
                "ascent-override" => {
                    if let Some(ov) = parse_metric_override(val) {
                        ff.ascent_override = ov;
                    }
                }
                "descent-override" => {
                    if let Some(ov) = parse_metric_override(val) {
                        ff.descent_override = ov;
                    }
                }
                "line-gap-override" => {
                    if let Some(ov) = parse_metric_override(val) {
                        ff.line_gap_override = ov;
                    }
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
        let Some(hex_body) = item.strip_prefix("U+").or_else(|| item.strip_prefix("u+")) else {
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
    if tok.eq_ignore_ascii_case("normal") {
        Some(NORMAL_FONT_WEIGHT)
    } else if tok.eq_ignore_ascii_case("bold") {
        Some(BOLD_FONT_WEIGHT)
    } else {
        tok.parse::<f32>()
            .ok()
            .filter(|w| w.is_finite() && *w >= 1.0 && *w <= 1000.0)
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
        return pct
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);
    }
    let mut sbuf = [0u8; 20];
    let val = match ascii_lower_buf(tok, &mut sbuf)? {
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
            .map_or((NORMAL_FONT_STRETCH_PCT, NORMAL_FONT_STRETCH_PCT), |s| {
                (s, s)
            }),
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

/// Parses a `@font-face` `src` descriptor string into structured [`FontFaceSrc`] components
/// (`url(...)` with optional `format(...)`/`tech(...)`, or `local(...)`).
pub fn parse_font_face_src(raw: &str) -> Vec<FontFaceSrc> {
    split_top_level_comma(raw)
        .into_iter()
        .filter_map(parse_font_face_src_item)
        .collect()
}

fn parse_font_face_src_item(item: &str) -> Option<FontFaceSrc> {
    let trimmed = item.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((inner, rest)) = parse_optional_fn(trimmed, "local(") {
        if !rest.trim().is_empty() {
            return None;
        }
        return decode_font_face_param_value(&inner, false).map(FontFaceSrc::Local);
    }
    let (url, mut rest) = extract_url_fn(trimmed)?;
    if url.is_empty() {
        return None;
    }
    let mut format: Option<String> = None;
    let mut tech: Vec<String> = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Some(FontFaceSrc::Url { url, format, tech });
        }
        if let Some((fmt_inner, next_rest)) = parse_optional_fn(rest, "format(") {
            if format.is_some() {
                return None;
            }
            format = Some(decode_font_face_param_value(&fmt_inner, true)?);
            rest = next_rest;
        } else if let Some((tech_inner, next_rest)) = parse_optional_fn(rest, "tech(") {
            if tech_inner.trim().is_empty() {
                return None;
            }
            for raw_tech in split_top_level_comma(&tech_inner) {
                tech.push(decode_font_face_param_value(raw_tech.trim(), true)?);
            }
            rest = next_rest;
        } else {
            return None;
        }
    }
}

fn parse_metric_override(val: &str) -> Option<Option<f32>> {
    let t = val.trim();
    if t.eq_ignore_ascii_case("normal") {
        return Some(None);
    }
    let num = t.strip_suffix('%')?.parse::<f32>().ok()?;
    (num.is_finite() && num >= 0.0).then_some(Some(num))
}

fn decode_font_face_param_value(raw: &str, single_ident: bool) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with('"') || t.starts_with('\'') {
        let (decoded, end) = parse_quoted_span(t, 0)?;
        if !t.get(end + 1..).unwrap_or("").trim().is_empty() || decoded.is_empty() {
            return None;
        }
        return Some(decoded);
    }
    if single_ident {
        if t.bytes().any(|b| b.is_ascii_whitespace()) {
            return None;
        }
        return Some(t.to_owned());
    }
    let normalized = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}
