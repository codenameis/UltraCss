use super::{grammar_parse, shorthand, validators};
use crate::bytecode::{DeclarationPool, RelLengthUnit, ValueTag};
use crate::calc::{
    CalcContext, CalcValue, convert_length_unit, eval_length_math, eval_pure_number_math,
};
use crate::color::{
    ColorEvalContext, CssColor, Rgba8, parse_css_color, parse_css_color_with_ctx,
    uses_deferred_color,
};
use crate::error::CssError;
use crate::registry::{
    GrammarId, PropertyDescriptor, PropertyId, ResolvedProperty, descriptor, find_keyword,
    property_name, resolve_property_name,
};
use crate::tokenizer::{ascii_lower_buf, is_css_ident_byte};
use grammar_parse::{split_number_unit, split_top_level_comma, split_top_level_ws};

/// Returns `true` if `grammar` accepts percentage lengths (`<length-percentage>`).
#[inline(always)]
pub(super) const fn allows_percentage(g: GrammarId) -> bool {
    !matches!(
        g,
        GrammarId::Length | GrammarId::LengthAuto | GrammarId::LineWidth
    )
}

/// Returns `true` if `grammar` forbids negative lengths or negative unitless values.
#[inline(always)]
pub(super) const fn forbids_negative(g: GrammarId) -> bool {
    matches!(
        g,
        GrammarId::CornerRadius | GrammarId::LineHeight | GrammarId::LineWidth | GrammarId::FontSize
    )
}

/// Validates a resolved `CalcValue` against percentage and sign constraints for `grammar`.
#[inline]
pub(super) fn is_valid_length_calc_for_grammar(
    g: GrammarId,
    cv: CalcValue,
    has_pct_component: bool,
) -> bool {
    if !allows_percentage(g) && (has_pct_component || cv.is_pct_only || cv.pct != 0.0) {
        return false;
    }
    if forbids_negative(g) {
        if cv.is_pct_only && cv.pct < 0.0 {
            return false;
        }
        if !has_pct_component && !cv.is_pct_only && cv.pct == 0.0 && cv.px < 0.0 {
            return false;
        }
    }
    true
}

/// Validates any CSS Color 4/5 token including relative colors referencing `currentcolor`.
pub(crate) fn is_valid_color_token(tok: &str) -> bool {
    if uses_deferred_color(tok) && !tok.eq_ignore_ascii_case("currentcolor") {
        let light_ctx = ColorEvalContext {
            current_color: Some(Rgba8::BLACK),
            is_dark: false,
        };
        let dark_ctx = ColorEvalContext {
            current_color: Some(Rgba8::BLACK),
            is_dark: true,
        };
        parse_css_color_with_ctx(tok, light_ctx).is_some()
            && parse_css_color_with_ctx(tok, dark_ctx).is_some()
    } else {
        parse_css_color(tok).is_some()
    }
}

/// Compiles one CSS declaration (`name: value [!important]`) into `pool`, expanding shorthands
/// and mapping vendor prefixes cleanly with atomic rollback on error.
pub fn compile_declaration(
    raw_name: &str,
    raw_value: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<usize, CssError> {
    let name = raw_name.trim();
    let val = raw_value.trim();
    if name.is_empty() || val.is_empty() {
        return Err(CssError::InvalidValue {
            property: name.to_owned(),
            value: val.to_owned(),
        });
    }
    let Some(resolved) = resolve_property_name(name) else {
        return Err(CssError::UnknownProperty(name.to_owned()));
    };
    let cp = pool.checkpoint();
    let res = match resolved {
        ResolvedProperty::Custom => return Ok(0),
        ResolvedProperty::Longhand(pid) => compile_longhand(pid, val, important, pool),
        ResolvedProperty::Shorthand(sid) => {
            shorthand::compile_shorthand(sid, val, important, pool)
        }
    };
    if let Err(err) = res {
        pool.rollback(cp);
        return Err(err);
    }
    Ok(pool.words.len().saturating_sub(cp.words))
}

/// Returns `true` if `s` contains an unquoted CSS `var(...)` function token with valid ident boundary.
pub(crate) fn contains_var_call(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut in_quote: Option<u8> = None;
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
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        let prev_is_ident = i > 0 && is_css_ident_byte(bytes[i - 1]);
        if !prev_is_ident
            && i + 4 <= bytes.len()
            && bytes[i].eq_ignore_ascii_case(&b'v')
            && bytes[i + 1].eq_ignore_ascii_case(&b'a')
            && bytes[i + 2].eq_ignore_ascii_case(&b'r')
            && bytes[i + 3] == b'('
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Parses CSS Fonts Level 4 `font-family` list normalizing unquoted multi-word (including non-ASCII)
/// family names while preserving quoted string contents.
pub(crate) fn parse_font_family_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for item in split_top_level_comma(raw) {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[0] == bytes[bytes.len() - 1]
        {
            let unquoted = trimmed.get(1..bytes.len() - 1).unwrap_or("");
            if !unquoted.is_empty() {
                out.push(unquoted.to_owned());
            }
            continue;
        }
        let parts = split_top_level_ws(trimmed);
        if parts.is_empty() {
            continue;
        }
        if parts.len() == 1 {
            let mut fbuf = [0u8; 16];
            let normalized = match ascii_lower_buf(parts[0], &mut fbuf).unwrap_or("") {
                s @ ("serif"
                | "sans-serif"
                | "monospace"
                | "cursive"
                | "fantasy"
                | "system-ui"
                | "ui-serif"
                | "ui-sans-serif"
                | "ui-monospace"
                | "ui-rounded"
                | "emoji"
                | "math"
                | "fangsong") => s.to_owned(),
                _ => parts[0].to_owned(),
            };
            out.push(normalized);
        } else {
            out.push(parts.join(" "));
        }
    }
    out
}

pub(crate) fn parse_css_wide_code(val: &str) -> Option<u16> {
    if val.eq_ignore_ascii_case("inherit") {
        Some(0)
    } else if val.eq_ignore_ascii_case("initial") {
        Some(1)
    } else if val.eq_ignore_ascii_case("unset") {
        Some(2)
    } else if val.eq_ignore_ascii_case("revert") {
        Some(3)
    } else if val.eq_ignore_ascii_case("revert-layer") {
        Some(4)
    } else {
        None
    }
}

pub(crate) fn compile_longhand(
    pid: PropertyId,
    val: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    compile_longhand_inner(pid, val, important, pool, true)
}

/// Compiles a shorthand sub-token longhand while rejecting CSS-wide keywords (`inherit`, `initial`,
/// `unset`, `revert`, `revert-layer`).
pub(crate) fn compile_longhand_subtoken(
    pid: PropertyId,
    val: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    compile_longhand_inner(pid, val, important, pool, false)
}

fn compile_longhand_inner(
    pid: PropertyId,
    val: &str,
    important: bool,
    pool: &mut DeclarationPool,
    allow_css_wide: bool,
) -> Result<(), CssError> {
    let v = val.trim();
    if v.is_empty() {
        return Err(CssError::InvalidValue {
            property: property_name(pid).to_owned(),
            value: v.to_owned(),
        });
    }
    if let Some(wide) = parse_css_wide_code(v) {
        if allow_css_wide {
            pool.push_simple(pid, important, ValueTag::CssWide, wide);
            return Ok(());
        }
        return Err(CssError::InvalidValue {
            property: property_name(pid).to_owned(),
            value: v.to_owned(),
        });
    }
    if contains_var_call(v) {
        pool.push_text_ref(pid, important, ValueTag::VarSlice, v);
        return Ok(());
    }
    let Some(desc) = descriptor(pid) else {
        return Err(CssError::UnknownProperty(property_name(pid).to_owned()));
    };
    encode_literal_to_pool(pid, desc, v, important, pool)
}

fn encode_literal_to_pool(
    pid: PropertyId,
    desc: &PropertyDescriptor,
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if let Some(kw_idx) = find_keyword(desc, v) {
        pool.push_simple(pid, important, ValueTag::Keyword, kw_idx);
        return Ok(());
    }

    let grammar = GrammarId::from_u8(desc.grammar_id);
    match grammar {
        GrammarId::Keyword => {}
        GrammarId::Length
        | GrammarId::LengthAuto
        | GrammarId::LengthPct
        | GrammarId::LengthPctAuto
        | GrammarId::LengthPctNone
        | GrammarId::LineWidth
        | GrammarId::CornerRadius
        | GrammarId::FontSize
        | GrammarId::LineHeight
        | GrammarId::LengthPctList => {
            if let Some((num, unit)) = split_number_unit(v) {
                if forbids_negative(grammar) && num < 0.0 {
                    return Err(CssError::InvalidValue {
                        property: property_name(pid).to_owned(),
                        value: v.to_owned(),
                    });
                }
                if unit == "%" {
                    if !allows_percentage(grammar) {
                        return Err(CssError::InvalidValue {
                            property: property_name(pid).to_owned(),
                            value: v.to_owned(),
                        });
                    }
                    pool.push_f32(pid, important, ValueTag::Percentage, 0, num);
                    return Ok(());
                }
                if let Some(rel) = RelLengthUnit::from_str_unit(unit) {
                    pool.push_f32(pid, important, ValueTag::LengthUnit, rel as u16, num);
                    return Ok(());
                }
                if unit.is_empty() && matches!(grammar, GrammarId::LineHeight) {
                    pool.push_f32(pid, important, ValueTag::Number, 0, num);
                    return Ok(());
                }
                if let Some(px) = convert_length_unit(num, unit, &CalcContext::default()) {
                    pool.push_px(pid, important, px);
                    return Ok(());
                }
            }
            if grammar_parse::contains_math_fn(v) {
                let cctx = CalcContext::default();
                if let Some(lc) = crate::calc_linear::try_normalize_linear_calc(v) {
                    let cv = lc.eval(&cctx);
                    if !is_valid_length_calc_for_grammar(grammar, cv, lc.has_pct) {
                        return Err(CssError::InvalidValue {
                            property: property_name(pid).to_owned(),
                            value: v.to_owned(),
                        });
                    }
                    pool.push_linear_calc(pid, important, lc);
                    return Ok(());
                }
                if let Some(cv) = eval_length_math(v, &cctx) {
                    if !is_valid_length_calc_for_grammar(grammar, cv, cv.pct != 0.0 || cv.is_pct_only) {
                        return Err(CssError::InvalidValue {
                            property: property_name(pid).to_owned(),
                            value: v.to_owned(),
                        });
                    }
                    pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                    return Ok(());
                }
            }
            if matches!(grammar, GrammarId::CornerRadius) && grammar_parse::is_valid_corner_radius(v) {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
            if matches!(grammar, GrammarId::LengthPctList)
                && validators::validate_length_pct_list(desc, v)
            {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
        GrammarId::Percentage => {
            if let Some(pct_str) = v.strip_suffix('%')
                && let Ok(p) = pct_str.trim().parse::<f32>()
                && p.is_finite()
            {
                pool.push_f32(pid, important, ValueTag::Percentage, 0, p);
                return Ok(());
            }
        }
        GrammarId::Number
        | GrammarId::NumberAuto
        | GrammarId::NumberNone
        | GrammarId::FontWeight
        | GrammarId::NumberOrKwList => {
            if let Ok(num) = v.parse::<f32>()
                && num.is_finite()
            {
                if (matches!(grammar, GrammarId::FontWeight)
                    && !grammar_parse::is_valid_font_weight_num(num))
                    || (matches!(grammar, GrammarId::NumberOrKwList) && num < 0.0)
                {
                    return Err(CssError::InvalidValue {
                        property: property_name(pid).to_owned(),
                        value: v.to_owned(),
                    });
                }
                pool.push_f32(pid, important, ValueTag::Number, 0, num);
                return Ok(());
            }
            if grammar_parse::contains_math_fn(v)
                && let Some(num) = eval_pure_number_math(v, &CalcContext::default())
            {
                let valid = match grammar {
                    GrammarId::FontWeight => grammar_parse::is_valid_font_weight_num(num),
                    GrammarId::NumberOrKwList => num >= 0.0,
                    _ => true,
                };
                if !valid {
                    return Err(CssError::InvalidValue {
                        property: property_name(pid).to_owned(),
                        value: v.to_owned(),
                    });
                }
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
            if matches!(grammar, GrammarId::NumberOrKwList)
                && validators::validate_number_or_kw_list(desc, v)
            {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
        GrammarId::Integer | GrammarId::IntegerAuto => {
            if let Ok(iv) = v.parse::<i32>() {
                pool.push_i32(pid, important, iv);
                return Ok(());
            }
        }
        GrammarId::Color | GrammarId::ColorCurrent | GrammarId::Paint => {
            if uses_deferred_color(v) && !v.eq_ignore_ascii_case("currentcolor") {
                if is_valid_color_token(v) {
                    pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                    return Ok(());
                }
            } else if let Some(c) = parse_css_color(v) {
                match c {
                    CssColor::CurrentColor => {
                        pool.push_simple(pid, important, ValueTag::CurrentColor, 0)
                    }
                    CssColor::Rgba(rgba) => pool.push_color(pid, important, rgba),
                }
                return Ok(());
            }
            if matches!(grammar, GrammarId::Paint) && validators::validate_url_or_none(v) {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
        GrammarId::ColorScheme => {
            if validators::parse_color_scheme_flags(v).is_some() {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
        GrammarId::Angle => {
            if let Some(deg) = grammar_parse::parse_angle_deg(v) {
                pool.push_f32(pid, important, ValueTag::AngleDeg, 0, deg);
                return Ok(());
            }
        }
        GrammarId::Time | GrammarId::TimeList => {
            if !v.contains(',')
                && let Some(ms) = grammar_parse::parse_time_ms(v)
            {
                pool.push_f32(pid, important, ValueTag::TimeMs, 0, ms);
                return Ok(());
            }
            if matches!(grammar, GrammarId::TimeList) && validators::validate_time_list(v) {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
        GrammarId::ColorPair => {
            let light_ctx = ColorEvalContext {
                current_color: Some(Rgba8::BLACK),
                is_dark: false,
            };
            let dark_ctx = ColorEvalContext {
                current_color: Some(Rgba8::BLACK),
                is_dark: true,
            };
            if validators::parse_color_pair_with_ctx(v, light_ctx).is_some()
                && validators::parse_color_pair_with_ctx(v, dark_ctx).is_some()
            {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
        GrammarId::Ratio => {
            if let Some((a, b)) = grammar_parse::parse_ratio(v) {
                pool.push_ratio(pid, important, a, b);
                return Ok(());
            }
        }
        _ => {
            if validators::validate_extended_grammar(desc, v) {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
            }
        }
    }

    Err(CssError::InvalidValue {
        property: property_name(pid).to_owned(),
        value: v.to_owned(),
    })
}
