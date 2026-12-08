use crate::calc::{
    CalcContext, convert_length_unit, eval_angle_math_deg, eval_length_math, eval_number_math,
    resolve_rel_length_unit,
};
use crate::calc_linear::try_normalize_linear_calc;
use crate::color::{
    ColorEvalContext, CssColor, parse_css_color_with_ctx, uses_current_color, uses_light_dark,
};
use crate::tokenizer::{
    RelLengthUnit, Token, advance_escape, ascii_lower_buf, is_css_ident_byte, split_top_level_ws,
};
use crate::values::{
    contains_math_fn, contains_var_call, fn_name_and_inner, format_trim_float, is_valid_ident,
    is_valid_quoted_string, parse_angle_deg, parse_css_wide_code, parse_time_ms,
    split_number_unit, split_top_level_comma, validate_bg_image,
};

use super::decls::{scan_decl_or_nested, skip_ws, split_declaration_with_tokens};

const FRACTION_TO_PCT: f32 = 100.0;
const FLOAT_ROUND_EPSILON: f32 = 1e-4;

/// Single CSS Properties and Values L1 syntax data type or literal keyword component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyntaxType {
    Length,
    Number,
    Percentage,
    LengthPercentage,
    Color,
    Image,
    Url,
    Integer,
    Angle,
    Time,
    Resolution,
    TransformFunction,
    TransformList,
    CustomIdent,
    StringType,
    Keyword(String),
}

/// Optional list multiplier attached to a [`SyntaxComponent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntaxMultiplier {
    None,
    SpaceList,
    CommaList,
}

/// One typed branch (`<type>[+|#]?`) in an `@property` syntax descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxComponent {
    pub kind: SyntaxType,
    pub multiplier: SyntaxMultiplier,
}

/// Parsed `@property` `syntax` descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertySyntax {
    Universal,
    Components(Vec<SyntaxComponent>),
}

/// Registered custom property declared via `@property --name { ... }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredProperty {
    pub name: String,
    pub(crate) name_atom: u32,
    pub(crate) media_idx: Option<u16>,
    pub syntax: PropertySyntax,
    pub inherits: bool,
    pub initial_value: Option<String>,
}

/// Parses a CSS `@property` `syntax` string literal descriptor (e.g. `"<color>"`, `"*"`).
pub fn parse_syntax_descriptor(raw: &str) -> Option<PropertySyntax> {
    let unquoted = parse_css_string_literal(raw.trim())?;
    let trimmed = unquoted.trim();
    if trimmed == "*" {
        return Some(PropertySyntax::Universal);
    }
    if trimmed.is_empty() {
        return None;
    }
    let mut components = Vec::new();
    for piece in trimmed.split('|') {
        let comp = piece.trim();
        if comp.is_empty() || comp == "*" {
            return None;
        }
        let (core, multiplier) = if let Some(prefix) = comp.strip_suffix('+') {
            if prefix.ends_with(char::is_whitespace) || prefix.is_empty() {
                return None;
            }
            (prefix, SyntaxMultiplier::SpaceList)
        } else if let Some(prefix) = comp.strip_suffix('#') {
            if prefix.ends_with(char::is_whitespace) || prefix.is_empty() {
                return None;
            }
            (prefix, SyntaxMultiplier::CommaList)
        } else {
            (comp, SyntaxMultiplier::None)
        };
        if core.contains(char::is_whitespace) {
            return None;
        }
        let kind = if core.starts_with('<') && core.ends_with('>') {
            let mut cbuf = [0u8; 24];
            match ascii_lower_buf(core, &mut cbuf).unwrap_or("") {
                "<length>" => SyntaxType::Length,
                "<number>" => SyntaxType::Number,
                "<percentage>" => SyntaxType::Percentage,
                "<length-percentage>" => SyntaxType::LengthPercentage,
                "<color>" => SyntaxType::Color,
                "<image>" => SyntaxType::Image,
                "<url>" => SyntaxType::Url,
                "<integer>" => SyntaxType::Integer,
                "<angle>" => SyntaxType::Angle,
                "<time>" => SyntaxType::Time,
                "<resolution>" => SyntaxType::Resolution,
                "<transform-function>" => SyntaxType::TransformFunction,
                "<transform-list>" => {
                    if multiplier != SyntaxMultiplier::None {
                        return None;
                    }
                    SyntaxType::TransformList
                }
                "<custom-ident>" => SyntaxType::CustomIdent,
                "<string>" => SyntaxType::StringType,
                _ => return None,
            }
        } else {
            if !is_valid_ident(core)
                || parse_css_wide_code(core).is_some()
                || core.eq_ignore_ascii_case("default")
            {
                return None;
            }
            SyntaxType::Keyword(core.to_owned())
        };
        components.push(SyntaxComponent { kind, multiplier });
    }
    (!components.is_empty()).then_some(PropertySyntax::Components(components))
}

/// Parses an `@property --custom-name { syntax: ...; inherits: ...; initial-value: ...; }` rule.
pub(crate) fn parse_property_rule(
    header: &str,
    body: &str,
    tok_buf: &mut Vec<Token>,
) -> Option<RegisteredProperty> {
    let rest = strip_at_property_header(header)?;
    let name = rest.trim();
    if !name.starts_with("--") || name.len() <= 2 || !is_valid_ident(name) {
        return None;
    }

    let bytes = body.as_bytes();
    let end = bytes.len();
    let mut pos = 0usize;
    let mut syntax: Option<PropertySyntax> = None;
    let mut inherits: Option<bool> = None;
    let mut initial_raw: Option<String> = None;

    while pos < end {
        pos = skip_ws(bytes, pos, end);
        if pos >= end {
            break;
        }
        let (decl_str, next_pos) = match scan_decl_or_nested(body, bytes, pos, end) {
            Some((true, b_pos)) => {
                let mut d_end = b_pos + 1;
                while d_end < end && bytes[d_end] != b'}' {
                    d_end += 1;
                }
                pos = (d_end + 1).min(end);
                continue;
            }
            Some((false, semi)) => (body.get(pos..semi).unwrap_or(""), (semi + 1).min(end)),
            None => (body.get(pos..end).unwrap_or(""), end),
        };
        pos = next_pos;

        let decl_trimmed = decl_str.trim();
        if decl_trimmed.is_empty() {
            continue;
        }
        if let Some((desc_name, desc_val, important)) = split_declaration_with_tokens(decl_trimmed, tok_buf)
        {
            let mut dbuf = [0u8; 16];
            match ascii_lower_buf(desc_name, &mut dbuf).unwrap_or("") {
                "syntax" => {
                    if important {
                        return None;
                    }
                    syntax = Some(parse_syntax_descriptor(desc_val)?);
                }
                "inherits" => {
                    if important {
                        return None;
                    }
                    let vt = desc_val.trim();
                    inherits = if vt.eq_ignore_ascii_case("true") {
                        Some(true)
                    } else if vt.eq_ignore_ascii_case("false") {
                        Some(false)
                    } else {
                        return None;
                    };
                }
                "initial-value" => {
                    if important {
                        return None;
                    }
                    initial_raw = Some(desc_val.trim().to_owned());
                }
                _ => {}
            }
        } else if let Some((desc_name, rest_val)) = split_top_level_colon(decl_trimmed)
            && desc_name.eq_ignore_ascii_case("initial-value")
            && rest_val.trim().is_empty()
        {
            initial_raw = Some(String::new());
        }
    }

    let syntax = syntax?;
    let inherits = inherits?;
    let initial_value = match &syntax {
        PropertySyntax::Universal => match initial_raw {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if contains_var_call(trimmed) || parse_css_wide_code(trimmed).is_some() {
                    return None;
                }
                Some(trimmed.to_owned())
            }
        },
        PropertySyntax::Components(_) => {
            let raw = initial_raw?;
            if raw.trim().is_empty() || !is_computationally_independent_value(&raw) {
                return None;
            }
            let computed = validate_and_compute_registered_value(
                &syntax,
                &raw,
                &CalcContext::default(),
                ColorEvalContext::default(),
            )?;
            Some(computed)
        }
    };

    Some(RegisteredProperty {
        name: name.to_owned(),
        name_atom: 0,
        media_idx: None,
        syntax,
        inherits,
        initial_value,
    })
}

/// Validates `raw` against `syntax` and resolves relative lengths / colors into computed CSS text.
pub fn validate_and_compute_registered_value(
    syntax: &PropertySyntax,
    raw: &str,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<String> {
    let trimmed = raw.trim();
    if parse_css_wide_code(trimmed).is_some() || contains_var_call(trimmed) {
        return None;
    }
    match syntax {
        PropertySyntax::Universal => Some(trimmed.to_owned()),
        PropertySyntax::Components(components) => {
            if trimmed.is_empty() {
                return None;
            }
            for comp in components {
                if let Some(resolved) = eval_component(comp, trimmed, calc_ctx, color_ctx) {
                    return Some(resolved);
                }
            }
            None
        }
    }
}

/// Returns `true` if `raw` requires element font metrics, `currentcolor`, or root font size.
pub(crate) fn needs_element_context_for_registered_value(raw: &str, is_root: bool) -> bool {
    if uses_current_color(raw) {
        return true;
    }
    has_matching_length_unit(raw, |unit| {
        if is_root {
            is_element_font_unit(unit) || unit.is_root_font_relative()
        } else {
            is_element_font_unit(unit)
        }
    })
}

/// Returns `true` when `raw` has no font/viewport/container-relative units, `currentcolor`,
/// `light-dark()`, or `var()` references (as required for `@property` `initial-value`).
pub(crate) fn is_computationally_independent_value(raw: &str) -> bool {
    if contains_var_call(raw) || uses_current_color(raw) || uses_light_dark(raw) {
        return false;
    }
    !has_matching_length_unit(raw, |_| true)
}

#[inline]
fn is_element_font_unit(unit: RelLengthUnit) -> bool {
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

fn eval_component(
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
        SyntaxType::TransformFunction => {
            is_single_transform_fn(tok).then(|| tok.to_owned())
        }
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
        && let Ok(p) = pct_s.trim().parse::<f32>()
        && p.is_finite()
    {
        return Some(format_trim_float(p, "%"));
    }
    if contains_math_fn(tok) && tok.contains('%') && !has_any_alpha_unit(tok) {
        return eval_number_math(tok, calc_ctx)
            .map(|frac| format_trim_float(frac * FRACTION_TO_PCT, "%"));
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
    if contains_math_fn(tok) && !tok.contains('%') && !has_any_alpha_unit(tok) {
        return eval_number_math(tok, calc_ctx).map(|n| format_trim_float(n, ""));
    }
    None
}

fn eval_integer_only(tok: &str, calc_ctx: &CalcContext) -> Option<String> {
    if is_css_integer_tok(tok)
        && let Ok(i) = tok.parse::<i32>()
    {
        return Some(i.to_string());
    }
    if contains_math_fn(tok) && !tok.contains('%') && !has_any_alpha_unit(tok) {
        return eval_number_math(tok, calc_ctx).map(|n| (n.round() as i32).to_string());
    }
    None
}

fn eval_color_only(tok: &str, color_ctx: ColorEvalContext) -> Option<String> {
    let color = parse_css_color_with_ctx(tok, color_ctx)?;
    let rgba = match color {
        CssColor::Rgba(c) => c,
        CssColor::CurrentColor => color_ctx.current_color?,
    };
    let mut out = String::new();
    rgba.write_css(&mut out);
    Some(out)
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

fn has_any_alpha_unit(expr: &str) -> bool {
    let bytes = expr.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i].is_ascii_alphabetic() && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.')
        {
            return true;
        }
    }
    false
}

fn has_matching_length_unit(raw: &str, pred: impl Fn(RelLengthUnit) -> bool) -> bool {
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
        if b.is_ascii_alphabetic() {
            let st = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let ident = raw.get(st..i).unwrap_or("");
            if st > 0
                && is_css_ident_byte(bytes[st - 1])
                && (bytes[st - 1].is_ascii_digit() || bytes[st - 1] == b'.')
                && let Some(unit) = RelLengthUnit::from_str_unit(ident)
                && pred(unit)
            {
                return true;
            }
            continue;
        }
        i += 1;
    }
    false
}

fn strip_at_property_header(header: &str) -> Option<&str> {
    let h = header.trim();
    let head = h.get(.."@property".len())?;
    if !head.eq_ignore_ascii_case("@property") {
        return None;
    }
    let rest = h.get("@property".len()..)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim())
}

fn split_top_level_colon(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut paren = 0usize;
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
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b':' if paren == 0 => {
                    return Some((s.get(..i)?.trim(), s.get(i + 1..)?));
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn parse_css_string_literal(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if (quote != b'"' && quote != b'\'') || bytes[bytes.len() - 1] != quote {
        return None;
    }
    let inner = raw.get(1..raw.len() - 1)?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let escaped = chars.next()?;
            out.push(escaped);
        } else if ch == char::from(quote) {
            return None;
        } else {
            out.push(ch);
        }
    }
    Some(out)
}
