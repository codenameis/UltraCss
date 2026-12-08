use std::borrow::Cow;

use crate::calc::{CalcContext, eval_angle_math_deg, eval_length_math, eval_pure_number_math};
use crate::color::{
    ColorEvalContext, CssColor, Rgba8, parse_css_color_with_ctx, uses_deferred_color,
};
use crate::registry::{GrammarId, PropertyDescriptor};
use crate::tokenizer::{
    advance_escape, ascii_lower_buf, contains_any_math_fn, contains_ascii_ci, is_css_ident_byte,
    is_css_math_fn_name, utf8_char_len,
};
use super::format_trim_float;

const FLOAT_ROUND_EPSILON: f32 = 1e-4;
const MAX_RESOLVE_DEPTH: usize = 16;

/// Evaluates embedded CSS Color 4/5 (`light-dark()`, relative `from`, `color-mix()`, `currentcolor`)
/// and Math (`calc()`, `min()`, `max()`, `clamp()`) functions inside `InternedText` property strings.
///
/// Uses a zero-allocation ASCII pre-scan to return [`Cow::Borrowed`] immediately when no dynamic
/// CSS functions or `currentcolor` tokens are present.
pub(crate) fn resolve_embedded_css_functions<'a>(
    desc: &PropertyDescriptor,
    raw: &'a str,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Cow<'a, str> {
    let grammar = GrammarId::from_u8(desc.grammar_id);
    if matches!(
        grammar,
        GrammarId::ColorScheme | GrammarId::IdentList | GrammarId::FontFamily | GrammarId::Keyword
    ) {
        return Cow::Borrowed(raw);
    }
    if !may_contain_dynamic_expr(raw) {
        return Cow::Borrowed(raw);
    }
    let resolved = resolve_slice(raw, calc_ctx, color_ctx, 0);
    if resolved == raw {
        Cow::Borrowed(raw)
    } else {
        Cow::Owned(resolved)
    }
}

#[inline]
fn may_contain_dynamic_expr(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if contains_ascii_ci(bytes, b"currentcolor") {
        return true;
    }
    if !bytes.contains(&b'(') {
        return false;
    }
    contains_ascii_ci(bytes, b"light-dark(")
        || contains_ascii_ci(bytes, b"color-mix(")
        || contains_ascii_ci(bytes, b"from ")
        || contains_any_math_fn(bytes)
}

fn resolve_slice(
    raw: &str,
    calc_ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    depth: usize,
) -> String {
    if depth >= MAX_RESOLVE_DEPTH {
        return raw.to_owned();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            let next = advance_escape(raw, bytes, i);
            if let Some(seg) = raw.get(i..next) {
                out.push_str(seg);
            }
            i = next;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            let ch = raw.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            out.push(char::from(b));
            i += 1;
            continue;
        }

        if let Some(cc) = color_ctx.current_color
            && is_standalone_ident_at(bytes, i, b"currentcolor")
        {
            cc.write_css(&mut out);
            i += b"currentcolor".len();
            continue;
        }

        let prev_is_ident = i > 0 && is_css_ident_byte(bytes[i - 1]);
        if !prev_is_ident
            && b.is_ascii_alphabetic()
            && let Some((name, open_paren, close_paren)) = scan_fn_call(raw, bytes, i)
        {
            let fn_slice = raw.get(i..=close_paren).unwrap_or("");
            let inner = raw.get(open_paren + 1..close_paren).unwrap_or("");
            if is_color_fn_name(name)
                && (uses_deferred_color(fn_slice)
                    || contains_ascii_ci(fn_slice.as_bytes(), b"color-mix(")
                    || contains_ascii_ci(fn_slice.as_bytes(), b"from "))
                && let Some(c) = parse_css_color_with_ctx(fn_slice, color_ctx)
            {
                let rgba = match c {
                    CssColor::Rgba(rgba) => rgba,
                    CssColor::CurrentColor => color_ctx.current_color.unwrap_or(Rgba8::BLACK),
                };
                rgba.write_css(&mut out);
                i = close_paren + 1;
                continue;
            }
            if name.eq_ignore_ascii_case("url") {
                out.push_str(fn_slice);
                i = close_paren + 1;
                continue;
            }
            if is_css_math_fn_name(name)
                && let Some(resolved_math) = try_resolve_math_expr(fn_slice, calc_ctx)
            {
                out.push_str(&resolved_math);
                i = close_paren + 1;
                continue;
            }
            if may_contain_dynamic_expr(inner) {
                out.push_str(raw.get(i..=open_paren).unwrap_or(""));
                out.push_str(&resolve_slice(inner, calc_ctx, color_ctx, depth + 1));
                out.push(')');
                i = close_paren + 1;
                continue;
            }
            out.push_str(fn_slice);
            i = close_paren + 1;
            continue;
        }

        let ch = raw.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_standalone_ident_at(bytes: &[u8], i: usize, kw: &[u8]) -> bool {
    if i > 0 && is_css_ident_byte(bytes[i - 1]) {
        return false;
    }
    let Some(slice) = bytes.get(i..i + kw.len()) else {
        return false;
    };
    if !slice.eq_ignore_ascii_case(kw) {
        return false;
    }
    bytes
        .get(i + kw.len())
        .is_none_or(|&next| !is_css_ident_byte(next) && next != b'(')
}

fn scan_fn_call<'a>(src: &'a str, bytes: &[u8], start: usize) -> Option<(&'a str, usize, usize)> {
    let mut i = start;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'(') {
        return None;
    }
    let open = i;
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(src, bytes, i);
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
                return Some((src.get(start..open)?, open, i));
            }
        }
        i += if b >= 0x80 {
            utf8_char_len(src, i)
        } else {
            1
        };
    }
    None
}

fn is_color_fn_name(name: &str) -> bool {
    let mut cbuf = [0u8; 16];
    matches!(
        ascii_lower_buf(name, &mut cbuf).unwrap_or(""),
        "light-dark"
            | "color-mix"
            | "oklch"
            | "oklab"
            | "rgb"
            | "rgba"
            | "hsl"
            | "hsla"
            | "hwb"
            | "lab"
            | "lch"
            | "color"
    )
}

fn try_resolve_math_expr(expr: &str, ctx: &CalcContext) -> Option<String> {
    if contains_ascii_ci(expr.as_bytes(), b"fr") {
        return None;
    }
    if let Some(cv) = eval_length_math(expr, ctx) {
        if cv.is_pct_only {
            return Some(format_trim_float(cv.pct, "%"));
        }
        if cv.pct.abs() <= FLOAT_ROUND_EPSILON {
            return Some(format_trim_float(cv.px, "px"));
        }
        let mut out = String::from("calc(");
        out.push_str(&format_trim_float(cv.px, "px"));
        out.push_str(" + ");
        out.push_str(&format_trim_float(cv.pct, "%"));
        out.push(')');
        return Some(out);
    }
    if let Some(deg) = eval_angle_math_deg(expr, ctx) {
        return Some(format_trim_float(deg, "deg"));
    }
    if !expr.contains('%') {
        return eval_pure_number_math(expr, ctx).map(|n| format_trim_float(n, ""));
    }
    None
}
