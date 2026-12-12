use crate::calc::CalcContext;
use crate::color::ColorEvalContext;
use crate::tokenizer::{Token, advance_escape, ascii_lower_buf};
use crate::values::{contains_var_call, is_valid_ident, parse_css_wide_code};

use super::decls::{scan_decl_or_nested, skip_ws, split_declaration_with_tokens};
use super::property_eval::{
    eval_component, has_matching_length_unit, is_element_font_unit,
    uses_currentcolor_outside_literal, uses_light_dark_outside_literal,
};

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
        if let Some((desc_name, desc_val, important)) =
            split_declaration_with_tokens(decl_trimmed, tok_buf)
        {
            if important {
                continue;
            }
            let mut dbuf = [0u8; 16];
            match ascii_lower_buf(desc_name, &mut dbuf).unwrap_or("") {
                "syntax" => {
                    if let Some(parsed) = parse_syntax_descriptor(desc_val) {
                        syntax = Some(parsed);
                    }
                }
                "inherits" => {
                    let vt = desc_val.trim();
                    if vt.eq_ignore_ascii_case("true") {
                        inherits = Some(true);
                    } else if vt.eq_ignore_ascii_case("false") {
                        inherits = Some(false);
                    }
                }
                "initial-value" => {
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
            if raw.trim().is_empty() || !is_computationally_independent_for_syntax(&syntax, &raw) {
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

/// Returns `true` if `raw` requires element font metrics, non-standalone `currentcolor`,
/// or root font size.
pub(crate) fn needs_element_context_for_registered_value(raw: &str, is_root: bool) -> bool {
    let trimmed = raw.trim();
    if !trimmed.eq_ignore_ascii_case("currentcolor") && uses_currentcolor_outside_literal(raw) {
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
    if contains_var_call(raw)
        || uses_currentcolor_outside_literal(raw)
        || uses_light_dark_outside_literal(raw)
    {
        return false;
    }
    !has_matching_length_unit(raw, |_| true)
}

fn is_computationally_independent_for_syntax(syntax: &PropertySyntax, raw: &str) -> bool {
    if contains_var_call(raw) {
        return false;
    }
    let PropertySyntax::Components(components) = syntax else {
        return true;
    };
    let trimmed = raw.trim();
    let calc_ctx = CalcContext::default();
    let color_ctx = ColorEvalContext::default();
    let matched_kind = components
        .iter()
        .find_map(|comp| eval_component(comp, trimmed, &calc_ctx, color_ctx).map(|_| &comp.kind));
    match matched_kind {
        Some(
            SyntaxType::StringType
            | SyntaxType::Url
            | SyntaxType::CustomIdent
            | SyntaxType::Keyword(_),
        ) => true,
        _ => is_computationally_independent_value(raw),
    }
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
