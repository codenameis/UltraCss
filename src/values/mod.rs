mod compile;
mod complex_grid_shape;
mod complex_parse;
mod complex_resolve;
mod gradient_parse;
mod grammar_parse;
mod serialize;
mod shape_parse;
mod shorthand;
mod shorthand_visual;
mod validators;

use crate::bytecode::{DeclarationPool, RelLengthUnit, ValueTag};
use crate::calc::{
    CalcContext, CalcValue, convert_length_unit, eval_length_math, eval_pure_number_math,
    resolve_rel_length_unit,
};
use crate::color::{
    ColorEvalContext, CssColor, Rgba8, parse_css_color, parse_css_color_with_ctx,
    uses_deferred_color,
};
use crate::registry::{GrammarId, PropertyDescriptor, find_keyword};
use compile::{forbids_negative, is_valid_length_calc_for_grammar};

pub use crate::tokenizer::split_top_level_ws;
pub use compile::compile_declaration;
pub(crate) use compile::{
    compile_longhand_subtoken, contains_var_call, is_valid_color_token, parse_css_wide_code,
    parse_font_family_list,
};
pub use complex_grid_shape::{
    ContentItem, GridTrackItem, RepeatCount, StepPosition, TimingFunction, TrackSize,
    parse_content_list, parse_grid_track_list, parse_timing_functions,
};
pub use complex_parse::{
    BgImageLayer, ColorStop, CssLengthPct, FilterOp, GradientColorSpace, GradientHueMethod,
    GradientInterpolation, GradientSpec, ParsedGradient, TransformOp, parse_bg_images,
    parse_filter_list, parse_transform_list,
};
pub use gradient_parse::{parse_gradient, parse_gradient_with_interpolation};
pub use grammar_parse::{
    ShadowLayer, parse_shadow_layer, parse_shadow_layers, parse_shadow_layers_with_ctx,
    parse_shadow_layers_with_current, split_number_unit,
};
pub(crate) use grammar_parse::{
    contains_math_fn, fn_name_and_inner, format_trim_float, is_valid_ident, is_valid_quoted_string,
    parse_angle_deg, parse_time_ms, split_top_level_comma,
};
pub use serialize::{serialize_computed_value, serialize_computed_value_with_shadows};
pub use shape_parse::{BasicShape, parse_clip_path};
pub(crate) use shorthand::compile_shorthand;
pub(crate) use validators::{
    COLOR_SCHEME_HAS_DARK, COLOR_SCHEME_HAS_LIGHT, parse_color_scheme_flags, validate_bg_image,
};

const INLINE_PX_HALF_SCALE: f32 = 0.5;
const PERCENT_TO_FRACTION: f32 = 0.01;

#[inline]
fn calc_value_to_computed(
    grammar: GrammarId,
    cv: CalcValue,
    ctx: &CalcContext,
) -> Option<ComputedValue> {
    if matches!(grammar, GrammarId::LineHeight) {
        // CSS2 §10.8.1: percentage line-height computes to px on the specifying element so descendants inherit px.
        let px = (cv.px + ctx.elem_font_px * cv.pct * PERCENT_TO_FRACTION).max(0.0);
        return px.is_finite().then_some(ComputedValue::LengthPx(px));
    }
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
                if forbids_negative(grammar) && num < 0.0 {
                    return None;
                }
                if unit == "%" {
                    if matches!(grammar, GrammarId::LineHeight) {
                        let px = (ctx.elem_font_px * num * PERCENT_TO_FRACTION).max(0.0);
                        return px.is_finite().then_some(ComputedValue::LengthPx(px));
                    }
                    return compile::allows_percentage(grammar)
                        .then_some(ComputedValue::Percentage(num));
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
                if !is_valid_length_calc_for_grammar(grammar, cv, cv.pct != 0.0 || cv.is_pct_only) {
                    return None;
                }
                return calc_value_to_computed(grammar, cv, ctx);
            }
            if matches!(grammar, GrammarId::CornerRadius)
                && grammar_parse::is_valid_corner_radius(v)
            {
                let first = split_top_level_ws(v).into_iter().next()?;
                if first == "0" {
                    return Some(ComputedValue::LengthPx(0.0));
                }
                if let Some((num, unit)) = split_number_unit(first) {
                    if num < 0.0 {
                        return None;
                    }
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
                    if !is_valid_length_calc_for_grammar(
                        grammar,
                        cv,
                        cv.pct != 0.0 || cv.is_pct_only,
                    ) {
                        return None;
                    }
                    return calc_value_to_computed(grammar, cv, ctx);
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
                if (matches!(grammar, GrammarId::FontWeight)
                    && !grammar_parse::is_valid_font_weight_num(n))
                    || (matches!(grammar, GrammarId::NumberOrKwList) && n < 0.0)
                {
                    return None;
                }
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
        GrammarId::Integer | GrammarId::IntegerAuto => {
            v.parse::<i32>().ok().map(ComputedValue::Integer)
        }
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
        GrammarId::TextBoxEdge => {
            let canon = validators::canonical_text_box_edge(v)?;
            if canon == "auto" {
                find_keyword(desc, "auto").map(ComputedValue::Keyword)
            } else {
                Some(ComputedValue::InternedText(text_intern(&canon)))
            }
        }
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
            let resolved = complex_resolve::resolve_embedded_css_functions(desc, v, ctx, color_ctx);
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
            Some(ComputedValue::LengthPx(
                (fixed as f32) * INLINE_PX_HALF_SCALE,
            ))
        }
        ValueTag::LengthF32 => Some(ComputedValue::LengthPx(f32::from_bits(*extra.first()?))),
        ValueTag::LengthUnit => {
            let num = f32::from_bits(*extra.first()?);
            let px = resolve_rel_length_unit(num, RelLengthUnit::from_u16(payload), ctx)?;
            Some(ComputedValue::LengthPx(px))
        }
        ValueTag::Percentage => {
            let pct = f32::from_bits(*extra.first()?);
            if matches!(GrammarId::from_u8(desc.grammar_id), GrammarId::LineHeight) {
                let px = (ctx.elem_font_px * pct * PERCENT_TO_FRACTION).max(0.0);
                px.is_finite().then_some(ComputedValue::LengthPx(px))
            } else {
                Some(ComputedValue::Percentage(pct))
            }
        }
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
            calc_value_to_computed(GrammarId::from_u8(desc.grammar_id), cv, ctx)
        }
        ValueTag::RawSlice => {
            let off = *extra.first()?;
            let s = decl_pool.text_slice(off, payload);
            parse_computed_value_with_trust(desc, s, ctx, color_ctx, text_intern, true)
        }
        ValueTag::CssWide | ValueTag::VarSlice | ValueTag::PendingShorthand => None,
    }
}
