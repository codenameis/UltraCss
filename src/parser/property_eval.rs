use crate::calc::{
    CalcContext, convert_length_unit, eval_angle_math_deg, eval_length_math, eval_pure_number_math,
    resolve_rel_length_unit,
};
use crate::calc_linear::try_normalize_linear_calc;
use crate::color::{ColorEvalContext, CssColor, parse_css_color_with_ctx};
use crate::tokenizer::{
    RelLengthUnit, advance_escape, ascii_lower_buf, contains_ascii_ci, is_css_ident_byte,
    split_top_level_ws, utf8_char_len,
};
use crate::values::{
    contains_math_fn, fn_name_and_inner, format_trim_float, is_valid_ident, is_valid_quoted_string,
    parse_angle_deg, parse_css_wide_code, parse_time_ms, split_number_unit, split_top_level_comma,
    validate_bg_image,
};

use super::property_rule::{SyntaxComponent, SyntaxMultiplier, SyntaxType};

const INTEGER_ROUND_HALF: f32 = 0.5;
const FLOAT_ROUND_EPSILON: f32 = 1e-4;

#[inline]
pub(super) fn is_element_font_unit(unit: RelLengthUnit) -> bool {
    matches!(
        unit,
        RelLengthUnit::Em
            | RelLengthUnit::Ex
            | RelLengthUnit::Cap
            | RelLengthUnit::Ch
            | RelLengthUnit::Ic
            | RelLengthUnit::Lh
    )
}

pub(super) fn eval_component(
    comp: &SyntaxComponent,
    trimmed: &str,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<String> {
    match comp.multiplier {
        SyntaxMultiplier::None => eval_single_syntax_type(&comp.kind, trimmed, calc_ctx, color_ctx),
        SyntaxMultiplier::SpaceList => {
            let parts = split_top_level_ws(trimmed);
            if parts.is_empty() {
                return None;
            }
            let mut out = String::new();
            for (idx, part) in parts.iter().enumerate() {
                let item = eval_single_syntax_type(&comp.kind, part, calc_ctx, color_ctx)?;
                if idx > 0 {
                    out.push(' ');
                }
                out.push_str(&item);
            }
            Some(out)
        }
        SyntaxMultiplier::CommaList => {
            let parts = split_top_level_comma(trimmed);
            if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
                return None;
            }
            let mut out = String::new();
            for (idx, part) in parts.iter().enumerate() {
                let item = eval_single_syntax_type(&comp.kind, part, calc_ctx, color_ctx)?;
                if idx > 0 {
                    out.push_str(", ");
                }
                out.push_str(&item);
            }
            Some(out)
        }
    }
}

fn eval_single_syntax_type(
    kind: &SyntaxType,
    tok: &str,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<String> {
    match kind {
        SyntaxType::Length => eval_length_only(tok, calc_ctx),
        SyntaxType::Percentage => eval_percentage_only(tok, calc_ctx),
        SyntaxType::LengthPercentage => eval_length_or_pct(tok, calc_ctx),
        SyntaxType::Number => eval_number_only(tok, calc_ctx),
        SyntaxType::Integer => eval_integer_only(tok, calc_ctx),
        SyntaxType::Color => eval_color_only(tok, color_ctx),
        SyntaxType::Angle => eval_angle_only(tok, calc_ctx),
        SyntaxType::Time => parse_time_ms(tok).map(|ms| format_trim_float(ms, "ms")),
        SyntaxType::Resolution => eval_resolution_only(tok),
        SyntaxType::Url => fn_name_and_inner(tok)
            .filter(|(f, inner)| f.eq_ignore_ascii_case("url") && !inner.is_empty())
            .map(|_| tok.to_owned()),
        SyntaxType::Image => {
            (!tok.eq_ignore_ascii_case("none") && validate_bg_image(tok)).then(|| tok.to_owned())
        }
        SyntaxType::StringType => is_valid_quoted_string(tok).then(|| tok.to_owned()),
        SyntaxType::CustomIdent => (is_valid_ident(tok)
            && parse_css_wide_code(tok).is_none()
            && !tok.eq_ignore_ascii_case("default"))
        .then(|| tok.to_owned()),
        SyntaxType::TransformFunction => is_single_transform_fn(tok).then(|| tok.to_owned()),
        SyntaxType::TransformList => {
            let parts = split_top_level_ws(tok);
            (!parts.is_empty() && parts.iter().all(|p| is_single_transform_fn(p)))
                .then(|| tok.to_owned())
        }
        SyntaxType::Keyword(kw) => (tok == kw).then(|| tok.to_owned()),
    }
}

fn eval_length_only(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if tok.parse::<f32>().is_ok_and(|n| n == 0.0) {
        return Some("0px".to_owned());
    }
    if let Some((num, unit)) = split_number_unit(tok) {
        if unit.is_empty() || unit == "%" {
            return None;
        }
        if let Some(rel) = RelLengthUnit::from_str_unit(unit) {
            return resolve_rel_length_unit(num, rel, calc_ctx)
                .map(|px| format_trim_float(px, "px"));
        }
        return convert_length_unit(num, unit, calc_ctx).map(|px| format_trim_float(px, "px"));
    }
    if contains_math_fn(tok) && !tok.contains('%') {
        return eval_length_math(tok, calc_ctx).and_then(|cv| {
            (!cv.is_pct_only && cv.pct.abs() <= FLOAT_ROUND_EPSILON)
                .then(|| format_trim_float(cv.px, "px"))
        });
    }
    None
}

fn eval_percentage_only(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if let Some(pct_s) = tok.strip_suffix('%')
        && pct_s.trim() == pct_s
        && let Ok(p) = pct_s.parse::<f32>()
        && p.is_finite()
    {
        return Some(format_trim_float(p, "%"));
    }
    if contains_math_fn(tok) {
        let cv = eval_length_math(tok, calc_ctx)?;
        if cv.is_pct_only {
            return Some(format_trim_float(cv.pct, "%"));
        }
    }
    None
}

fn eval_length_or_pct(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if let Some(len_px) = eval_length_only(tok, calc_ctx) {
        return Some(len_px);
    }
    if let Some(pct) = eval_percentage_only(tok, calc_ctx) {
        return Some(pct);
    }
    if contains_math_fn(tok) {
        if let Some(lc) = try_normalize_linear_calc(tok) {
            let cv = lc.eval(calc_ctx);
            if cv.is_pct_only {
                return Some(format_trim_float(cv.pct, "%"));
            }
            if cv.pct.abs() <= FLOAT_ROUND_EPSILON {
                return Some(format_trim_float(cv.px, "px"));
            }
            return Some(format!(
                "calc({} + {})",
                format_trim_float(cv.px, "px"),
                format_trim_float(cv.pct, "%")
            ));
        }
        if let Some(cv) = eval_length_math(tok, calc_ctx) {
            if cv.is_pct_only {
                return Some(format_trim_float(cv.pct, "%"));
            }
            if cv.pct.abs() <= FLOAT_ROUND_EPSILON {
                return Some(format_trim_float(cv.px, "px"));
            }
            return Some(format!(
                "calc({} + {})",
                format_trim_float(cv.px, "px"),
                format_trim_float(cv.pct, "%")
            ));
        }
    }
    None
}

fn eval_number_only(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if let Ok(n) = tok.parse::<f32>()
        && n.is_finite()
    {
        return Some(format_trim_float(n, ""));
    }
    if contains_math_fn(tok) && !tok.contains('%') {
        return eval_pure_number_math(tok, calc_ctx).map(|n| format_trim_float(n, ""));
    }
    None
}

fn eval_integer_only(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if is_css_integer_tok(tok)
        && let Ok(i) = tok.parse::<i32>()
    {
        return Some(i.to_string());
    }
    if contains_math_fn(tok) && !tok.contains('%') {
        return eval_pure_number_math(tok, calc_ctx).map(|n| {
            let rounded = (n + INTEGER_ROUND_HALF)
                .floor()
                .clamp(i32::MIN as f32, i32::MAX as f32);
            (rounded as i32).to_string()
        });
    }
    None
}

fn eval_color_only(tok: &str, color_ctx: ColorEvalContext) -> Option<String> {
    if tok.trim().eq_ignore_ascii_case("currentcolor") {
        return Some("currentcolor".to_owned());
    }
    let color = parse_css_color_with_ctx(tok, color_ctx)?;
    match color {
        CssColor::Rgba(c) => {
            let mut out = String::new();
            c.write_css(&mut out);
            Some(out)
        }
        CssColor::CurrentColor => Some("currentcolor".to_owned()),
    }
}

fn eval_angle_only(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if tok.parse::<f32>().is_ok_and(|n| n == 0.0) {
        return Some("0deg".to_owned());
    }
    if contains_math_fn(tok) {
        return eval_angle_math_deg(tok, calc_ctx).map(|deg| format_trim_float(deg, "deg"));
    }
    let (_, unit) = split_number_unit(tok)?;
    if unit.is_empty() {
        return None;
    }
    parse_angle_deg(tok).map(|deg| format_trim_float(deg, "deg"))
}

fn eval_resolution_only(tok: &str) -> Option<String> {
    let (n, unit) = split_number_unit(tok)?;
    if !n.is_finite() || n < 0.0 {
        return None;
    }
    let mut ubuf = [0u8; 8];
    matches!(
        ascii_lower_buf(unit, &mut ubuf).unwrap_or(""),
        "dpi" | "dpcm" | "dppx" | "x"
    )
    .then(|| tok.to_owned())
}

fn is_single_transform_fn(tok: &str) -> bool {
    let Some((fname, inner)) = fn_name_and_inner(tok) else {
        return false;
    };
    if inner.is_empty() {
        return false;
    }
    let mut fbuf = [0u8; 16];
    matches!(
        ascii_lower_buf(fname, &mut fbuf).unwrap_or(""),
        "translate"
            | "translatex"
            | "translatey"
            | "translatez"
            | "translate3d"
            | "scale"
            | "scalex"
            | "scaley"
            | "scalez"
            | "scale3d"
            | "rotate"
            | "rotatex"
            | "rotatey"
            | "rotatez"
            | "rotate3d"
            | "skew"
            | "skewx"
            | "skewy"
            | "matrix"
            | "matrix3d"
            | "perspective"
    )
}

fn is_css_integer_tok(tok: &str) -> bool {
    let rest = tok.strip_prefix(['+', '-']).unwrap_or(tok);
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn uses_currentcolor_outside_literal(raw: &str) -> bool {
    scan_unquoted_non_url(raw, |seg| {
        contains_ascii_ci(seg.as_bytes(), b"currentcolor")
    })
}

pub(super) fn uses_light_dark_outside_literal(raw: &str) -> bool {
    scan_unquoted_non_url(raw, |seg| contains_ascii_ci(seg.as_bytes(), b"light-dark("))
}

fn scan_unquoted_non_url(raw: &str, pred: impl Fn(&str) -> bool) -> bool {
    let bytes = raw.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut seg_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(raw, bytes, i);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
                seg_start = i + 1;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            if let Some(seg) = raw.get(seg_start..i)
                && pred(seg)
            {
                return true;
            }
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if let Some(next_i) = skip_url_call_span(raw, bytes, i) {
            if let Some(seg) = raw.get(seg_start..i)
                && pred(seg)
            {
                return true;
            }
            i = next_i;
            seg_start = i;
            continue;
        }
        i += if b >= 0x80 { utf8_char_len(raw, i) } else { 1 };
    }
    raw.get(seg_start..).is_some_and(pred)
}

fn skip_url_call_span(raw: &str, bytes: &[u8], start: usize) -> Option<usize> {
    let left_ok = start == 0 || !is_css_ident_byte(bytes[start - 1]);
    if !left_ok
        || !raw
            .get(start..start + 4)
            .is_some_and(|p| p.eq_ignore_ascii_case("url("))
    {
        return None;
    }
    let mut i = start + 4;
    let mut in_quote: Option<u8> = None;
    let mut depth = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(raw, bytes, i);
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
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += if b >= 0x80 { utf8_char_len(raw, i) } else { 1 };
    }
    Some(bytes.len())
}

pub(super) fn has_matching_length_unit(raw: &str, pred: impl Fn(RelLengthUnit) -> bool) -> bool {
    let bytes = raw.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(raw, bytes, i);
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
            i += 1;
            continue;
        }
        if let Some(next_i) = skip_url_call_span(raw, bytes, i) {
            i = next_i;
            continue;
        }
        let is_num_start =
            b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit));
        if is_num_start && (i == 0 || !is_css_ident_byte(bytes[i - 1])) {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if matches!(bytes.get(i), Some(b'e' | b'E'))
                && (bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                    || (matches!(bytes.get(i + 1), Some(b'+' | b'-'))
                        && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)))
            {
                i += if matches!(bytes.get(i + 1), Some(b'+' | b'-')) {
                    2
                } else {
                    1
                };
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let unit_start = i;
            while i < bytes.len() && (is_css_ident_byte(bytes[i]) || bytes[i] >= 0x80) {
                i += if bytes[i] >= 0x80 {
                    utf8_char_len(raw, i)
                } else {
                    1
                };
            }
            if unit_start < i
                && let Some(unit_str) = raw.get(unit_start..i)
                && let Some(unit) = RelLengthUnit::from_str_unit(unit_str)
                && pred(unit)
            {
                return true;
            }
            continue;
        }
        if is_css_ident_byte(b) || b >= 0x80 {
            while i < bytes.len() && (is_css_ident_byte(bytes[i]) || bytes[i] >= 0x80) {
                i += if bytes[i] >= 0x80 {
                    utf8_char_len(raw, i)
                } else {
                    1
                };
            }
            continue;
        }
        i += if b >= 0x80 { utf8_char_len(raw, i) } else { 1 };
    }
    false
}
