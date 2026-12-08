mod grammar_parse;
mod serialize;
mod shorthand;
mod shorthand_visual;
mod validators;

use crate::bytecode::{DeclarationPool, RelLengthUnit, ValueTag};
use crate::calc::{
    CalcContext, MathEval, convert_length_unit, eval_length_math_outcome, eval_number_math,
    resolve_rel_length_unit,
};
use crate::color::{
    CssColor, Rgba8, parse_css_color, parse_css_color_with_current, uses_current_color,
};
use crate::error::CssError;
use crate::registry::{
    GrammarId, PropertyDescriptor, PropertyId, ResolvedProperty, descriptor, find_keyword,
    property_name, resolve_property_name,
};
use crate::var_eval::is_css_ident_byte;

pub use grammar_parse::{
    ShadowLayer, parse_shadow_layer, parse_shadow_layers, parse_shadow_layers_with_current,
    split_number_unit, split_top_level_ws,
};
pub use serialize::serialize_computed_value;
pub(crate) use grammar_parse::{
    for_each_top_level_comma, for_each_top_level_ws, parse_shadow_layers_with_current_into,
    split_top_level_comma,
};
pub(crate) use serialize::serialize_computed_value_with_shadows;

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

pub(crate) fn parse_font_family_list_into_spans(
    raw: &str,
    buf: &mut String,
    spans_out: &mut [(usize, usize); 32],
) -> usize {
    buf.clear();
    let mut count = 0usize;
    let _ = for_each_top_level_comma(raw, |item| {
        if count >= spans_out.len() {
            return false;
        }
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return true;
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[0] == bytes[bytes.len() - 1] {
            let unquoted = trimmed.get(1..bytes.len() - 1).unwrap_or("");
            if !unquoted.is_empty() {
                let start = buf.len();
                buf.push_str(unquoted);
                spans_out[count] = (start, buf.len());
                count += 1;
            }
            return true;
        }
        let start = buf.len();
        let mut word_cnt = 0usize;
        let _ = for_each_top_level_ws(trimmed, |part| {
            if word_cnt > 0 {
                buf.push(' ');
            }
            buf.push_str(part);
            word_cnt += 1;
            true
        });
        if word_cnt == 0 {
            return true;
        }
        if word_cnt == 1 {
            let single = buf.get(start..).unwrap_or("");
            if single.eq_ignore_ascii_case("serif")
                || single.eq_ignore_ascii_case("sans-serif")
                || single.eq_ignore_ascii_case("monospace")
                || single.eq_ignore_ascii_case("cursive")
                || single.eq_ignore_ascii_case("fantasy")
                || single.eq_ignore_ascii_case("system-ui")
                || single.eq_ignore_ascii_case("ui-serif")
                || single.eq_ignore_ascii_case("ui-sans-serif")
                || single.eq_ignore_ascii_case("ui-monospace")
                || single.eq_ignore_ascii_case("ui-rounded")
                || single.eq_ignore_ascii_case("emoji")
                || single.eq_ignore_ascii_case("math")
                || single.eq_ignore_ascii_case("fangsong")
            {
                buf[start..].make_ascii_lowercase();
            }
        }
        spans_out[count] = (start, buf.len());
        count += 1;
        true
    });
    count
}

/// Parses CSS Fonts Level 4 `font-family` list normalizing unquoted multi-word (including non-ASCII)
/// family names while preserving quoted string contents.
pub(crate) fn parse_font_family_list(raw: &str) -> Vec<String> {
    let mut buf = String::with_capacity(raw.len());
    let mut spans = [(0usize, 0usize); 32];
    let cnt = parse_font_family_list_into_spans(raw, &mut buf, &mut spans);
    spans[..cnt]
        .iter()
        .map(|&(s, e)| buf[s..e].to_owned())
        .collect()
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
        | GrammarId::LineHeight => {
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
                if eval_length_math_outcome(v, &CalcContext::default()).is_some() {
                    pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                    return Ok(());
                }
            }
            if matches!(grammar, GrammarId::CornerRadius) && grammar_parse::is_valid_corner_radius(v) {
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
        GrammarId::Number | GrammarId::NumberAuto | GrammarId::NumberNone | GrammarId::FontWeight => {
            if let Ok(num) = v.parse::<f32>()
                && num.is_finite()
            {
                if matches!(grammar, GrammarId::FontWeight)
                    && !grammar_parse::is_valid_font_weight_num(num)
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
                && eval_number_math(v, &CalcContext::default()).is_some()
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
            if uses_current_color(v)
                && !v.eq_ignore_ascii_case("currentcolor")
                && parse_css_color_with_current(v, Rgba8::BLACK).is_some()
            {
                pool.push_text_ref(pid, important, ValueTag::RawSlice, v);
                return Ok(());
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
        GrammarId::Angle => {
            if let Some(deg) = grammar_parse::parse_angle_deg(v) {
                pool.push_f32(pid, important, ValueTag::AngleDeg, 0, deg);
                return Ok(());
            }
        }
        GrammarId::Time => {
            if let Some(ms) = grammar_parse::parse_time_ms(v) {
                pool.push_f32(pid, important, ValueTag::TimeMs, 0, ms);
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
    parse_computed_value_with_trust(desc, raw, ctx, current_color, text_intern, false)
}

fn parse_computed_value_with_trust(
    desc: &PropertyDescriptor,
    raw: &str,
    ctx: &CalcContext,
    current_color: Rgba8,
    text_intern: &mut dyn FnMut(&str) -> u32,
    trust_extended_grammar: bool,
) -> Option<ComputedValue> {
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
        | GrammarId::LineHeight => {
            if let Some((num, unit)) = split_number_unit(v) {
                if unit == "%" {
                    return Some(resolve_computed_pct_if_known(
                        grammar,
                        ComputedValue::Percentage(num),
                        ctx,
                    ));
                }
                if unit.is_empty() && matches!(grammar, GrammarId::LineHeight) {
                    return Some(ComputedValue::Number(num));
                }
                if let Some(px) = convert_length_unit(num, unit, ctx) {
                    return Some(ComputedValue::LengthPx(px));
                }
            }
            if grammar_parse::contains_math_fn(v)
                && let Some(outcome) = eval_length_math_outcome(v, ctx)
            {
                return Some(match outcome {
                    MathEval::Resolved(cv) => {
                        let out = if cv.is_pct_only {
                            ComputedValue::Percentage(cv.pct)
                        } else if cv.pct.abs() <= f32::EPSILON {
                            ComputedValue::LengthPx(cv.px)
                        } else {
                            ComputedValue::LengthPct {
                                px: cv.px,
                                pct: cv.pct,
                            }
                        };
                        resolve_computed_pct_if_known(grammar, out, ctx)
                    }
                    MathEval::DeferredPercent => ComputedValue::InternedText(text_intern(v)),
                });
            }
            if matches!(grammar, GrammarId::CornerRadius) && grammar_parse::is_valid_corner_radius(v) {
                let mut first = None;
                let _ = grammar_parse::for_each_top_level_ws(v, |tok| {
                    first = Some(tok);
                    false
                });
                let first = first?;
                if let Some((num, unit)) = split_number_unit(first) {
                    if unit == "%" {
                        return Some(ComputedValue::Percentage(num));
                    }
                    if let Some(px) = convert_length_unit(num, unit, ctx) {
                        return Some(ComputedValue::LengthPx(px));
                    }
                }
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
        GrammarId::Number | GrammarId::NumberAuto | GrammarId::NumberNone | GrammarId::FontWeight => {
            if let Ok(n) = v.parse::<f32>()
                && n.is_finite()
            {
                return Some(ComputedValue::Number(n));
            }
            if grammar_parse::contains_math_fn(v) {
                return eval_number_math(v, ctx).map(ComputedValue::Number);
            }
            None
        }
        GrammarId::Integer | GrammarId::IntegerAuto => v.parse::<i32>().ok().map(ComputedValue::Integer),
        GrammarId::Color | GrammarId::ColorCurrent | GrammarId::Paint => {
            let c = if !v.eq_ignore_ascii_case("currentcolor") && uses_current_color(v) {
                parse_css_color_with_current(v, current_color)?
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
        GrammarId::Time => grammar_parse::parse_time_ms(v).map(ComputedValue::TimeMs),
        GrammarId::Ratio => grammar_parse::parse_ratio(v).map(|(a, b)| ComputedValue::Ratio(a, b)),
        GrammarId::ShadowList => {
            let layers = parse_shadow_layers_with_current(v, ctx, current_color)?;
            if layers.len() == 1 {
                Some(ComputedValue::Shadow(layers[0]))
            } else if layers.is_empty() {
                Some(ComputedValue::NoneVal)
            } else {
                Some(ComputedValue::InternedText(text_intern(v)))
            }
        }
        _ => (trust_extended_grammar || validators::validate_extended_grammar(desc, v))
            .then(|| ComputedValue::InternedText(text_intern(v))),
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
        ValueTag::Percentage => Some(resolve_computed_pct_if_known(
            GrammarId::from_u8(desc.grammar_id),
            ComputedValue::Percentage(f32::from_bits(*extra.first()?)),
            ctx,
        )),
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
            let out = if cv.is_pct_only {
                ComputedValue::Percentage(cv.pct)
            } else if cv.pct.abs() <= f32::EPSILON {
                ComputedValue::LengthPx(cv.px)
            } else {
                ComputedValue::LengthPct {
                    px: cv.px,
                    pct: cv.pct,
                }
            };
            Some(resolve_computed_pct_if_known(
                GrammarId::from_u8(desc.grammar_id),
                out,
                ctx,
            ))
        }
        ValueTag::RawSlice => {
            let off = *extra.first()?;
            let s = decl_pool.text_slice(off, payload);
            parse_computed_value_with_trust(desc, s, ctx, current_color, text_intern, true)
        }
        ValueTag::CssWide | ValueTag::VarSlice => None,
    }
}

#[inline]
fn resolve_computed_pct_if_known(
    grammar: GrammarId,
    cv: ComputedValue,
    ctx: &CalcContext,
) -> ComputedValue {
    if matches!(grammar, GrammarId::FontSize | GrammarId::LineHeight)
        && let Some(base) = ctx.pct_base_px
    {
        match cv {
            ComputedValue::Percentage(pct) => {
                return ComputedValue::LengthPx(base * (pct * 0.01));
            }
            ComputedValue::LengthPct { px, pct } => {
                return ComputedValue::LengthPx(px + base * (pct * 0.01));
            }
            _ => {}
        }
    }
    cv
}
