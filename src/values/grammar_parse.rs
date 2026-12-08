use crate::calc::{CalcContext, convert_length_unit, eval_length_math};
use crate::color::{Rgba8, parse_css_color, parse_css_color_with_current, uses_current_color};

const CSS_PI: f32 = core::f32::consts::PI;
const GRAD_TO_DEG: f32 = 0.9;
const TURN_TO_DEG: f32 = 360.0;
const MS_PER_SECOND: f32 = 1000.0;
const MIN_FONT_WEIGHT: f32 = 1.0;
const MAX_FONT_WEIGHT: f32 = 1000.0;
const MIN_SHADOW_LENGTHS: usize = 2;
const MAX_SHADOW_LENGTHS: usize = 4;
const DEFAULT_SHADOW_ALPHA: u8 = 64;

/// Single shadow layer decoded for M3 elevation and SDF rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Rgba8,
    pub inset: bool,
}

impl Default for ShadowLayer {
    fn default() -> Self {
        Self {
            offset_x: 0.0,
            offset_y: 0.0,
            blur: 0.0,
            spread: 0.0,
            color: Rgba8::TRANSPARENT,
            inset: false,
        }
    }
}

pub(crate) fn has_balanced_tokens(v: &str) -> bool {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut in_quote: Option<u8> = None;
    let bytes = v.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = crate::tokenizer::advance_escape(v, bytes, i);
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
                b')' => {
                    let Some(next) = paren.checked_sub(1) else {
                        return false;
                    };
                    paren = next;
                }
                b'[' => bracket += 1,
                b']' => {
                    let Some(next) = bracket.checked_sub(1) else {
                        return false;
                    };
                    bracket = next;
                }
                b'{' | b'}' | b'@' => return false,
                _ if b < 0x20 && !b.is_ascii_whitespace() => return false,
                _ => {}
            }
        }
        i += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(v, i)
        } else {
            1
        };
    }
    in_quote.is_none() && paren == 0 && bracket == 0
}

pub fn split_top_level_ws(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut start: Option<usize> = None;
    let mut in_quote: Option<u8> = None;
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b == b'\\' {
            if start.is_none() {
                start = Some(idx);
            }
            idx = crate::tokenizer::advance_escape(s, bytes, idx);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                    in_quote = Some(b);
                }
                b'(' => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                    depth_paren += 1;
                }
                b')' => depth_paren = depth_paren.saturating_sub(1),
                b'[' => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                    depth_bracket += 1;
                }
                b']' => depth_bracket = depth_bracket.saturating_sub(1),
                b if b.is_ascii_whitespace() && depth_paren == 0 && depth_bracket == 0 => {
                    if let Some(st) = start.take()
                        && let Some(slice) = s.get(st..idx)
                    {
                        out.push(slice);
                    }
                }
                _ => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                }
            }
        }
        idx += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(s, idx)
        } else {
            1
        };
    }
    if let Some(st) = start
        && let Some(tail) = s.get(st..)
    {
        out.push(tail);
    }
    out
}

pub(crate) fn split_top_level_comma(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut start = 0usize;
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = crate::tokenizer::advance_escape(s, bytes, i);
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
                b',' if depth_paren == 0 && depth_bracket == 0 => {
                    if let Some(seg) = s.get(start..i) {
                        out.push(seg.trim());
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(s, i)
        } else {
            1
        };
    }
    if let Some(tail) = s.get(start..) {
        out.push(tail.trim());
    }
    out
}

pub fn split_number_unit(s: &str) -> Option<(f32, &str)> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let bytes = t.as_bytes();
    let mut i = 0usize;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let mut digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits = true;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits = true;
        }
    }
    if digits && i + 1 < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut e_pos = i + 1;
        if e_pos < bytes.len() && (bytes[e_pos] == b'+' || bytes[e_pos] == b'-') {
            e_pos += 1;
        }
        if e_pos < bytes.len() && bytes[e_pos].is_ascii_digit() {
            i = e_pos;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    if !digits {
        return None;
    }
    let num: f32 = t.get(..i)?.parse().ok()?;
    let unit = t.get(i..)?.trim();
    (num.is_finite()).then_some((num, unit))
}

pub(crate) fn contains_math_fn(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    for prefix in [
        "calc(", "min(", "max(", "clamp(", "abs(", "sign(", "round(", "mod(", "rem(", "sin(",
        "cos(", "tan(", "asin(", "acos(", "atan(", "atan2(", "pow(", "sqrt(", "hypot(", "log(",
        "exp(",
    ] {
        if low.starts_with(prefix) {
            return true;
        }
    }
    false
}

pub(crate) fn is_border_style_kw(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "none"
            | "hidden"
            | "dotted"
            | "dashed"
            | "solid"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
}

pub(crate) fn is_timing_kw(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "ease" | "linear" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end"
    )
}

pub(crate) fn is_valid_font_weight_num(n: f32) -> bool {
    n.is_finite() && (MIN_FONT_WEIGHT..=MAX_FONT_WEIGHT).contains(&n)
}

pub(crate) fn parse_angle_deg(v: &str) -> Option<f32> {
    let (n, unit) = split_number_unit(v)?;
    match unit.to_ascii_lowercase().as_str() {
        "" | "deg" => Some(n),
        "rad" => Some(n * (180.0 / CSS_PI)),
        "turn" => Some(n * TURN_TO_DEG),
        "grad" => Some(n * GRAD_TO_DEG),
        _ => None,
    }
}

pub(crate) fn parse_time_ms(v: &str) -> Option<f32> {
    let (n, unit) = split_number_unit(v)?;
    match unit.to_ascii_lowercase().as_str() {
        "ms" => Some(n),
        "s" => Some(n * MS_PER_SECOND),
        _ => None,
    }
}

pub(crate) fn parse_ratio(v: &str) -> Option<(f32, f32)> {
    if let Some((a, b)) = v.split_once('/') {
        let na: f32 = a.trim().parse().ok()?;
        let nb: f32 = b.trim().parse().ok()?;
        if na.is_finite() && nb.is_finite() && na >= 0.0 && nb > f32::EPSILON {
            return Some((na, nb));
        }
        return None;
    }
    let na: f32 = v.parse().ok()?;
    (na.is_finite() && na >= 0.0).then_some((na, 1.0))
}

pub(super) fn is_valid_len_or_pct_tok(tok: &str) -> bool {
    let ctx = CalcContext::default();
    if let Some((num, unit)) = split_number_unit(tok) {
        return unit == "%" || convert_length_unit(num, unit, &ctx).is_some();
    }
    contains_math_fn(tok) && eval_length_math(tok, &ctx).is_some()
}

pub(crate) fn is_valid_corner_radius(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 2 {
        return false;
    }
    parts.iter().all(|tok| {
        if let Some((n, u)) = split_number_unit(tok) {
            n >= 0.0 && (u == "%" || convert_length_unit(n, u, &CalcContext::default()).is_some())
        } else {
            contains_math_fn(tok) && eval_length_math(tok, &CalcContext::default()).is_some()
        }
    })
}

fn parse_single_shadow_layer(
    layer_str: &str,
    ctx: &CalcContext,
    current_color: Rgba8,
) -> Option<ShadowLayer> {
    let parts = split_top_level_ws(layer_str);
    if parts.is_empty() {
        return None;
    }
    let mut lengths = [0.0f32; MAX_SHADOW_LENGTHS];
    let mut len_count = 0usize;
    let mut color = Rgba8::from_rgba(0, 0, 0, DEFAULT_SHADOW_ALPHA);
    let mut has_color = false;
    let mut inset = false;

    for tok in parts {
        if tok.eq_ignore_ascii_case("inset") {
            if inset {
                return None;
            }
            inset = true;
        } else if let Some(c) = if uses_current_color(tok) {
            parse_css_color_with_current(tok, current_color)
        } else {
            parse_css_color(tok)
        } {
            if has_color {
                return None;
            }
            color = c.resolve(current_color);
            has_color = true;
        } else if let Some((num, unit)) = split_number_unit(tok)
            && !unit.eq_ignore_ascii_case("%")
            && let Some(px) = convert_length_unit(num, unit, ctx)
            && len_count < MAX_SHADOW_LENGTHS
        {
            if (len_count == 2) && px < 0.0 {
                return None;
            }
            lengths[len_count] = px;
            len_count += 1;
        } else if contains_math_fn(tok)
            && let Some(cv) = eval_length_math(tok, ctx)
            && !cv.is_pct_only
            && len_count < MAX_SHADOW_LENGTHS
        {
            lengths[len_count] = cv.px;
            len_count += 1;
        } else {
            return None;
        }
    }
    if len_count < MIN_SHADOW_LENGTHS {
        return None;
    }
    Some(ShadowLayer {
        offset_x: lengths[0],
        offset_y: lengths[1],
        blur: lengths[2],
        spread: lengths[3],
        color,
        inset,
    })
}

/// Parses all CSS comma-separated shadow layers resolving `currentColor`, returning `None` if malformed.
pub fn parse_shadow_layers_with_current(
    v: &str,
    ctx: &CalcContext,
    current_color: Rgba8,
) -> Option<Vec<ShadowLayer>> {
    let trimmed = v.trim();
    if trimmed.is_empty() || !has_balanced_tokens(trimmed) {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let layers = split_top_level_comma(trimmed);
    if layers.is_empty() || layers.iter().any(|l| l.is_empty()) {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        out.push(parse_single_shadow_layer(layer, ctx, current_color)?);
    }
    Some(out)
}

/// Parses all CSS comma-separated shadow layers strictly, returning `None` if malformed.
pub fn parse_shadow_layers(v: &str, ctx: &CalcContext) -> Option<Vec<ShadowLayer>> {
    parse_shadow_layers_with_current(v, ctx, Rgba8::BLACK)
}

/// Parses the first CSS `box-shadow` / `text-shadow` layer into [`ShadowLayer`].
pub fn parse_shadow_layer(v: &str, ctx: &CalcContext) -> Option<ShadowLayer> {
    parse_shadow_layers(v, ctx).and_then(|mut l| (!l.is_empty()).then(|| l.swap_remove(0)))
}

pub(super) fn fn_name_and_inner(tok: &str) -> Option<(&str, &str)> {
    let open = tok.find('(')?;
    let close = tok.rfind(')')?;
    if close != tok.len() - 1 || close <= open + 1 {
        return None;
    }
    Some((tok.get(..open)?.trim(), tok.get(open + 1..close)?.trim()))
}

pub(crate) fn is_valid_ident(tok: &str) -> bool {
    let t = tok.trim();
    let Some(first) = t.as_bytes().first().copied() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_' || first == b'-' || first >= 0x80) {
        return false;
    }
    !t.bytes().any(|b| {
        !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'\\' || b >= 0x80)
    })
}

pub(super) fn is_valid_quoted_string(tok: &str) -> bool {
    let b = tok.as_bytes();
    b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[0] == b[b.len() - 1]
}
