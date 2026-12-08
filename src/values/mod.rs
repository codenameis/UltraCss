mod complex_grid_shape;
mod complex_parse;
mod complex_resolve;
mod grammar_parse;
mod serialize;
mod shorthand;
mod shorthand_visual;
mod validators;

use crate::bytecode::{DeclarationPool, RelLengthUnit, ValueTag};
use crate::calc::{
    CalcContext, convert_length_unit, eval_length_math, eval_pure_number_math,
    resolve_rel_length_unit,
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

pub use complex_grid_shape::{
    BasicShape, ContentItem, GridTrackItem, RepeatCount, StepPosition, TimingFunction, TrackSize,
    parse_clip_path, parse_content_list, parse_grid_track_list, parse_timing_functions,
};
pub use complex_parse::{
    BgImageLayer, ColorStop, CssLengthPct, FilterOp, GradientSpec, TransformOp, parse_bg_images,
    parse_filter_list, parse_gradient, parse_transform_list,
};
pub use crate::tokenizer::split_top_level_ws;
pub use grammar_parse::{
    ShadowLayer, parse_shadow_layer, parse_shadow_layers, parse_shadow_layers_with_ctx,
    parse_shadow_layers_with_current, split_number_unit,
};
pub use serialize::serialize_computed_value;
pub(crate) use grammar_parse::{
    contains_math_fn, fn_name_and_inner, format_trim_float, is_valid_ident, is_valid_quoted_string,
    parse_angle_deg, parse_time_ms, split_top_level_comma,
};
pub(crate) use serialize::serialize_computed_value_with_shadows;
pub(crate) use shorthand::compile_shorthand;
pub(crate) use validators::{
    COLOR_SCHEME_HAS_DARK, COLOR_SCHEME_HAS_LIGHT, parse_color_scheme_flags, validate_bg_image,
};

const INLINE_PX_HALF_SCALE: f32 = 0.5;

/// Compact runtime computed value across all 40 primitive grammars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComputedValue {
    Keyword(u16),
    Auto,
    NoneVal,
    Normal,
    LengthPx(f32),
    Percentage(f32),
    LengthPct { px: f32, pct: f32 },
    Number(f32),
    Integer(i32),
    Color(CssColor),
    AngleDeg(f32),
    TimeMs(f32),
    Ratio(f32, f32),
    Shadow(ShadowLayer),
    ShadowList(u32),
    InternedText(u32),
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
        if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[0] == bytes[bytes.len() - 1] {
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
    let v = val.trim();
    if v.is_empty() {
        return Err(CssError::InvalidValue {
            property: property_name(pid).to_owned(),
            value: v.to_owned(),
        });
    }
    if let Some(wide) = parse_css_wide_code(v) {
        pool.push_simple(pid, important, ValueTag::CssWide, wide);
        return Ok(());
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
                if matches!(grammar, GrammarId::CornerRadius | GrammarId::LineHeight) && num < 0.0 {
                    return Err(CssError::InvalidValue {
                        property: property_name(pid).to_owned(),
                        value: v.to_owned(),
                    });
                }
                if unit == "%" {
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
                if let Some(lc) = crate::calc_linear::try_normalize_linear_calc(v) {
                    pool.push_linear_calc(pid, important, lc);
                    return Ok(());
                }
                if eval_length_math(v, &CalcContext::default()).is_some() {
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
                let light_ctx = ColorEvalContext {
                    current_color: Some(Rgba8::BLACK),
                    is_dark: false,
                };
                let dark_ctx = ColorEvalContext {
                    current_color: Some(Rgba8::BLACK),
                    is_dark: true,
                };
                if parse_css_color_with_ctx(v, light_ctx).is_some()
                    && parse_css_color_with_ctx(v, dark_ctx).is_some()
                {
                    pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                    return Ok(());
                }
            }
            if let Some(c) = parse_css_color(v) {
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

/// Parses raw text into a [`ComputedValue`] according to `desc`'s primitive grammar.
pub fn parse_computed_value(
    desc: &PropertyDescriptor,
    raw: &str,
    ctx: &CalcContext,
    current_color: Rgba8,
    text_intern: &mut dyn FnMut(&str) -> u32,
) -> Option<ComputedValue> {
    parse_computed_value_with_ctx(
        desc,
        raw,
        ctx,
        ColorEvalContext {
            current_color: Some(current_color),
            is_dark: false,
        },
        text_intern,
    )
}

/// Parses raw text into a [`ComputedValue`] with explicit [`ColorEvalContext`] (`currentcolor` + `is_dark`).
pub fn parse_computed_value_with_ctx(
    desc: &PropertyDescriptor,
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    text_intern: &mut dyn FnMut(&str) -> u32,
) -> Option<ComputedValue> {
    parse_computed_value_with_trust(desc, raw, ctx, color_ctx, text_intern, false)
}

fn parse_computed_value_with_trust(
    desc: &PropertyDescriptor,
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    text_intern: &mut dyn FnMut(&str) -> u32,
    trust_extended_grammar: bool,
) -> Option<ComputedValue> {
    let current_color = color_ctx.current_color.unwrap_or(Rgba8::BLACK);
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if let Some(kw_idx) = find_keyword(desc, v) {
        return Some(ComputedValue::Keyword(kw_idx));
    }
    let grammar = GrammarId::from_u8(desc.grammar_id);
    match grammar {
        GrammarId::Keyword => None,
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
                if unit == "%" {
                    return Some(ComputedValue::Percentage(num));
                }
                if unit.is_empty() && matches!(grammar, GrammarId::LineHeight) {
                    return Some(ComputedValue::Number(num));
                }
                if let Some(px) = convert_length_unit(num, unit, ctx) {
                    return Some(ComputedValue::LengthPx(px));
                }
            }
            if grammar_parse::contains_math_fn(v)
                && let Some(cv) = eval_length_math(v, ctx)
            {
                if cv.is_pct_only {
                    return Some(ComputedValue::Percentage(cv.pct));
                }
                if cv.pct.abs() <= f32::EPSILON {
                    return Some(ComputedValue::LengthPx(cv.px));
                }
                return Some(ComputedValue::LengthPct {
                    px: cv.px,
                    pct: cv.pct,
                });
            }
            if matches!(grammar, GrammarId::CornerRadius) && grammar_parse::is_valid_corner_radius(v) {
                let first = split_top_level_ws(v).into_iter().next()?;
                if first == "0" {
                    return Some(ComputedValue::LengthPx(0.0));
                }
                if let Some((num, unit)) = split_number_unit(first) {
                    if unit == "%" {
                        return Some(ComputedValue::Percentage(num));
                    }
                    if let Some(px) = convert_length_unit(num, unit, ctx) {
                        return Some(ComputedValue::LengthPx(px));
                    }
                }
                if grammar_parse::contains_math_fn(first)
                    && let Some(cv) = eval_length_math(first, ctx)
                {
                    if cv.is_pct_only {
                        return Some(ComputedValue::Percentage(cv.pct));
                    }
                    if cv.pct.abs() <= f32::EPSILON {
                        return Some(ComputedValue::LengthPx(cv.px));
                    }
                    return Some(ComputedValue::LengthPct {
                        px: cv.px,
                        pct: cv.pct,
                    });
                }
            }
            if matches!(grammar, GrammarId::LengthPctList)
                && (trust_extended_grammar || validators::validate_length_pct_list(desc, v))
            {
                let resolved =
                    complex_resolve::resolve_embedded_css_functions(desc, v, ctx, color_ctx);
                return Some(ComputedValue::InternedText(text_intern(&resolved)));
            }
            None
        }
        GrammarId::Percentage => v
            .strip_suffix('%')?
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .map(ComputedValue::Percentage),
        GrammarId::Number
        | GrammarId::NumberAuto
        | GrammarId::NumberNone
        | GrammarId::FontWeight
        | GrammarId::NumberOrKwList => {
            if !v.contains(',')
                && let Ok(n) = v.parse::<f32>()
                && n.is_finite()
            {
                return Some(ComputedValue::Number(n));
            }
            if !v.contains(',') && grammar_parse::contains_math_fn(v) {
                let num = eval_pure_number_math(v, ctx)?;
                if (matches!(grammar, GrammarId::FontWeight)
                    && !grammar_parse::is_valid_font_weight_num(num))
                    || (matches!(grammar, GrammarId::NumberOrKwList) && num < 0.0)
                {
                    return None;
                }
                return Some(ComputedValue::Number(num));
            }
            if matches!(grammar, GrammarId::NumberOrKwList)
                && (trust_extended_grammar || validators::validate_number_or_kw_list(desc, v))
            {
                return Some(ComputedValue::InternedText(text_intern(v)));
            }
            None
        }
        GrammarId::Integer | GrammarId::IntegerAuto => v.parse::<i32>().ok().map(ComputedValue::Integer),
        GrammarId::Color | GrammarId::ColorCurrent | GrammarId::Paint => {
            let c = if !v.eq_ignore_ascii_case("currentcolor") && uses_deferred_color(v) {
                parse_css_color_with_ctx(v, color_ctx)?
            } else {
                parse_css_color(v).or_else(|| {
                    (matches!(grammar, GrammarId::Paint)
                        && (trust_extended_grammar || validators::validate_url_or_none(v)))
                        .then_some(CssColor::CurrentColor)
                })?
            };
            if c == CssColor::CurrentColor
                && matches!(grammar, GrammarId::Paint)
                && !v.eq_ignore_ascii_case("currentcolor")
            {
                return Some(ComputedValue::InternedText(text_intern(v)));
            }
            let resolved = match c {
                CssColor::Rgba(rgba) => CssColor::Rgba(rgba),
                CssColor::CurrentColor => {
                    if matches!(grammar, GrammarId::Color) {
                        CssColor::Rgba(current_color)
                    } else {
                        CssColor::CurrentColor
                    }
                }
            };
            Some(ComputedValue::Color(resolved))
        }
        GrammarId::Angle => grammar_parse::parse_angle_deg(v).map(ComputedValue::AngleDeg),
        GrammarId::Time | GrammarId::TimeList => {
            if !v.contains(',') {
                return grammar_parse::parse_time_ms(v).map(ComputedValue::TimeMs);
            }
            (matches!(grammar, GrammarId::TimeList)
                && (trust_extended_grammar || validators::validate_time_list(v)))
            .then(|| ComputedValue::InternedText(text_intern(v)))
        }
        GrammarId::ColorPair => {
            let (c0, c1) = validators::parse_color_pair_with_ctx(v, color_ctx)?;
            let mut out = String::new();
            c0.write_css(&mut out);
            out.push(' ');
            c1.write_css(&mut out);
            Some(ComputedValue::InternedText(text_intern(&out)))
        }
        GrammarId::Ratio => grammar_parse::parse_ratio(v).map(|(a, b)| ComputedValue::Ratio(a, b)),
        GrammarId::ShadowList => {
            let layers = parse_shadow_layers_with_ctx(v, ctx, color_ctx)?;
            if layers.len() == 1 {
                Some(ComputedValue::Shadow(layers[0]))
            } else if layers.is_empty() {
                Some(ComputedValue::NoneVal)
            } else {
                let mut resolved_str = String::new();
                serialize_computed_value_with_shadows(
                    desc,
                    ComputedValue::ShadowList(0),
                    |_| "",
                    |_| &layers,
                    &mut resolved_str,
                );
                Some(ComputedValue::InternedText(text_intern(&resolved_str)))
            }
        }
        _ => {
            if !trust_extended_grammar && !validators::validate_extended_grammar(desc, v) {
                return None;
            }
            let resolved =
                complex_resolve::resolve_embedded_css_functions(desc, v, ctx, color_ctx);
            Some(ComputedValue::InternedText(text_intern(&resolved)))
        }
    }
}

/// Evaluates a compiled bytecode instruction into a [`ComputedValue`].
#[expect(clippy::too_many_arguments)]
pub fn eval_bytecode_to_computed(
    desc: &PropertyDescriptor,
    tag: ValueTag,
    payload: u16,
    extra: &[u32],
    decl_pool: &DeclarationPool,
    ctx: &CalcContext,
    current_color: Rgba8,
    text_intern: &mut dyn FnMut(&str) -> u32,
) -> Option<ComputedValue> {
    eval_bytecode_to_computed_with_ctx(
        desc,
        tag,
        payload,
        extra,
        decl_pool,
        ctx,
        ColorEvalContext {
            current_color: Some(current_color),
            is_dark: false,
        },
        text_intern,
    )
}

/// Evaluates a compiled bytecode instruction into a [`ComputedValue`] with [`ColorEvalContext`].
#[expect(clippy::too_many_arguments)]
pub fn eval_bytecode_to_computed_with_ctx(
    desc: &PropertyDescriptor,
    tag: ValueTag,
    payload: u16,
    extra: &[u32],
    decl_pool: &DeclarationPool,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    text_intern: &mut dyn FnMut(&str) -> u32,
) -> Option<ComputedValue> {
    let current_color = color_ctx.current_color.unwrap_or(Rgba8::BLACK);
    match tag {
        ValueTag::Keyword => Some(ComputedValue::Keyword(payload)),
        ValueTag::Auto => Some(ComputedValue::Auto),
        ValueTag::NoneVal => Some(ComputedValue::NoneVal),
        ValueTag::Normal => Some(ComputedValue::Normal),
        ValueTag::InlinePxHalf => {
            let fixed = payload as i16;
            Some(ComputedValue::LengthPx((fixed as f32) * INLINE_PX_HALF_SCALE))
        }
        ValueTag::LengthF32 => Some(ComputedValue::LengthPx(f32::from_bits(*extra.first()?))),
        ValueTag::LengthUnit => {
            let num = f32::from_bits(*extra.first()?);
            let px = resolve_rel_length_unit(num, RelLengthUnit::from_u16(payload), ctx)?;
            Some(ComputedValue::LengthPx(px))
        }
        ValueTag::Percentage => Some(ComputedValue::Percentage(f32::from_bits(*extra.first()?))),
        ValueTag::Number => Some(ComputedValue::Number(f32::from_bits(*extra.first()?))),
        ValueTag::Integer => Some(ComputedValue::Integer(*extra.first()? as i32)),
        ValueTag::ColorRgba => Some(ComputedValue::Color(CssColor::Rgba(Rgba8(*extra.first()?)))),
        ValueTag::CurrentColor => {
            if matches!(GrammarId::from_u8(desc.grammar_id), GrammarId::Color) {
                Some(ComputedValue::Color(CssColor::Rgba(current_color)))
            } else {
                Some(ComputedValue::Color(CssColor::CurrentColor))
            }
        }
        ValueTag::AngleDeg => Some(ComputedValue::AngleDeg(f32::from_bits(*extra.first()?))),
        ValueTag::TimeMs => Some(ComputedValue::TimeMs(f32::from_bits(*extra.first()?))),
        ValueTag::Ratio => {
            let a = f32::from_bits(*extra.first()?);
            let b = f32::from_bits(*extra.get(1)?);
            Some(ComputedValue::Ratio(a, b))
        }
        ValueTag::LinearCalc => {
            let idx = *extra.first()?;
            let cv = decl_pool.linear_calc(idx)?.eval(ctx);
            if cv.is_pct_only {
                Some(ComputedValue::Percentage(cv.pct))
            } else if cv.pct.abs() <= f32::EPSILON {
                Some(ComputedValue::LengthPx(cv.px))
            } else {
                Some(ComputedValue::LengthPct {
                    px: cv.px,
                    pct: cv.pct,
                })
            }
        }
        ValueTag::RawSlice => {
            let off = *extra.first()?;
            let s = decl_pool.text_slice(off, payload);
            parse_computed_value_with_trust(desc, s, ctx, color_ctx, text_intern, true)
        }
        ValueTag::CssWide | ValueTag::VarSlice | ValueTag::PendingShorthand => None,
    }
}
