use crate::calc::CalcContext;
use crate::color::{ColorEvalContext, parse_css_color_with_ctx};
use crate::tokenizer::ascii_lower_buf;

use super::complex_parse::{
    ColorStop, CssLengthPct, GradientColorSpace, GradientHueMethod, GradientInterpolation,
    GradientSpec, ParsedGradient, parse_angle_strict_deg, parse_len_pct, parse_pct_only,
};
use super::grammar_parse::{fn_name_and_inner, split_top_level_comma, split_top_level_ws};
use super::shorthand_visual::parse_bg_position_layer;

const CIRCLE_TURN_DEG: f32 = 360.0;

/// Parses a single CSS gradient expression into [`GradientSpec`].
pub fn parse_gradient(
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<GradientSpec> {
    parse_gradient_with_interpolation(raw, ctx, color_ctx).map(|parsed| parsed.spec)
}

/// Parses a single CSS gradient expression into [`ParsedGradient`], retaining any CSS Color 4
/// interpolation color space and hue method without breaking [`GradientSpec`] callers.
pub fn parse_gradient_with_interpolation(
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<ParsedGradient> {
    let (fname, inner) = fn_name_and_inner(raw.trim())?;
    let args = split_top_level_comma(inner);
    if args.is_empty() || args.iter().any(|a| a.is_empty()) {
        return None;
    }
    let mut fbuf = [0u8; 32];
    let low = ascii_lower_buf(fname, &mut fbuf)?;
    let repeating = low.starts_with("repeating-");
    match low {
        "linear-gradient" | "repeating-linear-gradient" => {
            let (angle_deg, interpolation, stop_start) =
                if let Some((deg, interp)) = parse_linear_prelude(args[0], ctx)? {
                    (deg, interp, 1usize)
                } else {
                    (180.0, None, 0usize)
                };
            let stops = parse_color_stops(&args[stop_start..], ctx, color_ctx, false)?;
            Some(ParsedGradient {
                spec: GradientSpec::Linear {
                    angle_deg,
                    repeating,
                    stops,
                },
                interpolation,
            })
        }
        "radial-gradient" | "repeating-radial-gradient" => {
            let first_toks = split_top_level_ws(args[0]);
            let first_is_color = first_toks
                .first()
                .is_some_and(|t| parse_css_color_with_ctx(t, color_ctx).is_some());
            let (shape_or_size, position, interpolation, stop_start) = if first_is_color {
                ("ellipse".to_owned(), "center".to_owned(), None, 0usize)
            } else {
                let (sh, pos, interp) = parse_radial_prelude(args[0], ctx)?;
                (sh, pos, interp, 1usize)
            };
            let stops = parse_color_stops(&args[stop_start..], ctx, color_ctx, false)?;
            Some(ParsedGradient {
                spec: GradientSpec::Radial {
                    repeating,
                    shape_or_size,
                    position,
                    stops,
                },
                interpolation,
            })
        }
        "conic-gradient" | "repeating-conic-gradient" => {
            let first_toks = split_top_level_ws(args[0]);
            let first_is_color = first_toks
                .first()
                .is_some_and(|t| parse_css_color_with_ctx(t, color_ctx).is_some());
            let (from_angle_deg, position, interpolation, stop_start) = if first_is_color {
                (0.0, "center".to_owned(), None, 0usize)
            } else {
                let (ang, pos, interp) = parse_conic_prelude(args[0], ctx)?;
                (ang, pos, interp, 1usize)
            };
            let stops = parse_color_stops(&args[stop_start..], ctx, color_ctx, true)?;
            Some(ParsedGradient {
                spec: GradientSpec::Conic {
                    from_angle_deg,
                    position,
                    repeating,
                    stops,
                },
                interpolation,
            })
        }
        _ => None,
    }
}

fn parse_interpolation_method(tokens: &[&str]) -> Option<(usize, GradientInterpolation)> {
    if !tokens.first().is_some_and(|t| t.eq_ignore_ascii_case("in")) {
        return None;
    }
    let space = *tokens.get(1)?;
    let mut sbuf = [0u8; 16];
    let low = ascii_lower_buf(space, &mut sbuf)?;
    let rect_space = match low {
        "srgb" => Some(GradientColorSpace::Srgb),
        "srgb-linear" => Some(GradientColorSpace::SrgbLinear),
        "display-p3" => Some(GradientColorSpace::DisplayP3),
        "a98-rgb" => Some(GradientColorSpace::A98Rgb),
        "prophoto-rgb" => Some(GradientColorSpace::ProphotoRgb),
        "rec2020" => Some(GradientColorSpace::Rec2020),
        "lab" => Some(GradientColorSpace::Lab),
        "oklab" => Some(GradientColorSpace::Oklab),
        "xyz" => Some(GradientColorSpace::Xyz),
        "xyz-d50" => Some(GradientColorSpace::XyzD50),
        "xyz-d65" => Some(GradientColorSpace::XyzD65),
        _ => None,
    };
    if let Some(color_space) = rect_space {
        return Some((
            2,
            GradientInterpolation {
                color_space,
                hue_method: None,
            },
        ));
    }
    let color_space = match low {
        "hsl" => GradientColorSpace::Hsl,
        "hwb" => GradientColorSpace::Hwb,
        "lch" => GradientColorSpace::Lch,
        "oklch" => GradientColorSpace::Oklch,
        _ => return None,
    };
    if let Some(&hue_method_tok) = tokens.get(2)
        && let Some(&hue_kw) = tokens.get(3)
        && hue_kw.eq_ignore_ascii_case("hue")
    {
        let mut hbuf = [0u8; 16];
        let hue_method = match ascii_lower_buf(hue_method_tok, &mut hbuf).unwrap_or("") {
            "shorter" => GradientHueMethod::Shorter,
            "longer" => GradientHueMethod::Longer,
            "increasing" => GradientHueMethod::Increasing,
            "decreasing" => GradientHueMethod::Decreasing,
            _ => return None,
        };
        return Some((
            4,
            GradientInterpolation {
                color_space,
                hue_method: Some(hue_method),
            },
        ));
    }
    Some((
        2,
        GradientInterpolation {
            color_space,
            hue_method: None,
        },
    ))
}

fn strip_interpolation_method<'a>(
    tokens: &[&'a str],
) -> Option<(Vec<&'a str>, Option<GradientInterpolation>)> {
    let positions: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter_map(|(i, t)| t.eq_ignore_ascii_case("in").then_some(i))
        .collect();
    match positions.as_slice() {
        [] => Some((tokens.to_vec(), None)),
        &[idx] => {
            let (consumed, interp) = parse_interpolation_method(&tokens[idx..])?;
            if idx != 0 && idx + consumed != tokens.len() {
                return None;
            }
            let mut rem = Vec::with_capacity(tokens.len() - consumed);
            rem.extend_from_slice(&tokens[..idx]);
            rem.extend_from_slice(&tokens[idx + consumed..]);
            Some((rem, Some(interp)))
        }
        _ => None,
    }
}

fn parse_linear_prelude(
    first_arg: &str,
    ctx: &CalcContext,
) -> Option<Option<(f32, Option<GradientInterpolation>)>> {
    let parts = split_top_level_ws(first_arg);
    let (rem, interp) = strip_interpolation_method(&parts)?;
    let saw_in = interp.is_some();
    if rem.is_empty() {
        return Some(saw_in.then_some((180.0, interp)));
    }
    if rem.len() == 1 {
        if let Some(deg) = parse_angle_strict_deg(rem[0], ctx) {
            return Some(Some((deg, interp)));
        }
        return if saw_in { None } else { Some(None) };
    }
    if !rem[0].eq_ignore_ascii_case("to") {
        return if saw_in { None } else { Some(None) };
    }
    let mut horiz = 0i8;
    let mut vert = 0i8;
    for p in &rem[1..] {
        let mut pbuf = [0u8; 8];
        match ascii_lower_buf(p, &mut pbuf).unwrap_or("") {
            "left" if horiz == 0 => horiz = -1,
            "right" if horiz == 0 => horiz = 1,
            "top" if vert == 0 => vert = -1,
            "bottom" if vert == 0 => vert = 1,
            _ => return None,
        }
    }
    let deg = match (horiz, vert) {
        (0, -1) => 0.0,
        (1, -1) => 45.0,
        (1, 0) => 90.0,
        (1, 1) => 135.0,
        (0, 1) => 180.0,
        (-1, 1) => 225.0,
        (-1, 0) => 270.0,
        (-1, -1) => 315.0,
        _ => return None,
    };
    Some(Some((deg, interp)))
}

fn is_non_neg_len_pct(lp: CssLengthPct) -> bool {
    match lp {
        CssLengthPct::Px(v) | CssLengthPct::Pct(v) => v >= 0.0,
        CssLengthPct::Calc { px, pct } => !(pct == 0.0 && px < 0.0),
    }
}

fn parse_radial_prelude(
    first_arg: &str,
    ctx: &CalcContext,
) -> Option<(String, String, Option<GradientInterpolation>)> {
    let parts = split_top_level_ws(first_arg);
    let (rem, interp) = strip_interpolation_method(&parts)?;
    let saw_in = interp.is_some();
    let at_positions: Vec<usize> = rem
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.eq_ignore_ascii_case("at").then_some(i))
        .collect();
    if at_positions.len() > 1 {
        return None;
    }
    let (shape_slice, pos) = if let Some(&at_pos) = at_positions.first() {
        let pos_toks = rem.get(at_pos + 1..)?;
        if pos_toks.is_empty() || parse_bg_position_layer(pos_toks).is_none() {
            return None;
        }
        (&rem[..at_pos], pos_toks.join(" "))
    } else {
        if rem.is_empty() && !saw_in {
            return None;
        }
        (rem.as_slice(), "center".to_owned())
    };

    if shape_slice.is_empty() {
        return Some(("ellipse".to_owned(), pos, interp));
    }

    let mut shape: Option<&str> = None;
    let mut seen_extent = false;
    let mut radii: Vec<CssLengthPct> = Vec::with_capacity(2);
    for tok in shape_slice {
        let mut tbuf = [0u8; 20];
        let low = ascii_lower_buf(tok, &mut tbuf).unwrap_or("");
        if matches!(low, "circle" | "ellipse") {
            if shape.is_some() {
                return None;
            }
            shape = Some(if low == "circle" { "circle" } else { "ellipse" });
        } else if matches!(
            low,
            "closest-side" | "closest-corner" | "farthest-side" | "farthest-corner"
        ) {
            if seen_extent || !radii.is_empty() {
                return None;
            }
            seen_extent = true;
        } else {
            let lp = parse_len_pct(tok, ctx).filter(|&v| is_non_neg_len_pct(v))?;
            if seen_extent || radii.len() >= 2 {
                return None;
            }
            radii.push(lp);
        }
    }

    match shape {
        Some("circle") => {
            if radii.len() > 1
                || radii
                    .first()
                    .is_some_and(|r| matches!(r, CssLengthPct::Pct(_)))
            {
                return None;
            }
        }
        Some("ellipse") => {
            if radii.len() == 1 {
                return None;
            }
        }
        _ => {
            if radii.len() == 1 && matches!(radii[0], CssLengthPct::Pct(_)) {
                return None;
            }
        }
    }

    Some((shape_slice.join(" "), pos, interp))
}

fn parse_conic_prelude(
    first_arg: &str,
    ctx: &CalcContext,
) -> Option<(f32, String, Option<GradientInterpolation>)> {
    let parts = split_top_level_ws(first_arg);
    let (rem, interp) = strip_interpolation_method(&parts)?;
    let saw_in = interp.is_some();
    let mut i = 0usize;
    let mut from_deg = 0.0f32;
    let mut saw_kw = saw_in;
    if rem.get(i).is_some_and(|p| p.eq_ignore_ascii_case("from")) {
        let ang_tok = rem.get(i + 1)?;
        from_deg = parse_angle_strict_deg(ang_tok, ctx)?;
        i += 2;
        saw_kw = true;
    }
    let pos = if rem.get(i).is_some_and(|p| p.eq_ignore_ascii_case("at")) {
        saw_kw = true;
        let pos_toks = rem.get(i + 1..)?;
        if pos_toks.is_empty() || parse_bg_position_layer(pos_toks).is_none() {
            return None;
        }
        pos_toks.join(" ")
    } else if i < rem.len() {
        return None;
    } else {
        "center".to_owned()
    };
    saw_kw.then_some((from_deg, pos, interp))
}

fn parse_color_stops(
    args: &[&str],
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    allow_angles: bool,
) -> Option<Vec<ColorStop>> {
    if args.len() < 2 {
        return None;
    }
    let parse_stop_pos = |t: &str| -> Option<CssLengthPct> {
        if allow_angles {
            if let Some(pct) = parse_pct_only(t, ctx) {
                return Some(CssLengthPct::Pct(pct));
            }
            return parse_angle_strict_deg(t, ctx)
                .map(|deg| CssLengthPct::Pct((deg / CIRCLE_TURN_DEG) * 100.0));
        }
        parse_len_pct(t, ctx)
    };

    let mut stops = Vec::with_capacity(args.len());
    let mut last_was_hint = false;
    for (idx, arg) in args.iter().enumerate() {
        let toks = split_top_level_ws(arg);
        if toks.is_empty() || toks.len() > 3 {
            return None;
        }
        if toks.len() == 1
            && !stops.is_empty()
            && !last_was_hint
            && idx + 1 < args.len()
            && parse_stop_pos(toks[0]).is_some()
        {
            last_was_hint = true;
            continue;
        }
        let color = parse_css_color_with_ctx(toks[0], color_ctx)?;
        let pos = match toks.get(1) {
            Some(t) => Some(parse_stop_pos(t)?),
            None => None,
        };
        let pos_end = match toks.get(2) {
            Some(t) => Some(parse_stop_pos(t)?),
            None => None,
        };
        last_was_hint = false;
        stops.push(ColorStop {
            color,
            pos,
            pos_end,
        });
    }
    (!last_was_hint && stops.len() >= 2).then_some(stops)
}
