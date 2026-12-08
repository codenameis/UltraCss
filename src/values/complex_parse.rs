use crate::calc::{
    CalcContext, convert_length_unit, eval_angle_math_deg, eval_length_math, eval_pure_number_math,
};
use crate::color::{ColorEvalContext, CssColor, parse_css_color_with_ctx};
use crate::tokenizer::{advance_escape, ascii_lower_buf};

use super::grammar_parse::{
    ShadowLayer, contains_math_fn, fn_name_and_inner, parse_angle_deg, parse_shadow_layers_with_ctx,
    split_number_unit, split_top_level_comma, split_top_level_ws,
};

const PCT_TO_FACTOR: f32 = 0.01;
const HALF_BOX_PCT: f32 = 50.0;
const CIRCLE_TURN_DEG: f32 = 360.0;

/// Resolved length or percentage (or mixed `calc(px + %)`) produced by typed AST parsers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CssLengthPct {
    Px(f32),
    Pct(f32),
    Calc { px: f32, pct: f32 },
}

/// Typed 2D/3D CSS `transform` function node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformOp {
    Translate(CssLengthPct, CssLengthPct),
    TranslateX(CssLengthPct),
    TranslateY(CssLengthPct),
    TranslateZ(f32),
    Translate3d(CssLengthPct, CssLengthPct, f32),
    Scale(f32, f32),
    ScaleX(f32),
    ScaleY(f32),
    ScaleZ(f32),
    Scale3d(f32, f32, f32),
    Rotate(f32),
    RotateX(f32),
    RotateY(f32),
    RotateZ(f32),
    Rotate3d(f32, f32, f32, f32),
    Skew(f32, f32),
    SkewX(f32),
    SkewY(f32),
    Matrix([f32; 6]),
    Matrix3d([f32; 16]),
    Perspective(Option<f32>),
}

/// Single gradient color stop `(color, optional start pos, optional end pos)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorStop {
    pub color: CssColor,
    pub pos: Option<CssLengthPct>,
    pub pos_end: Option<CssLengthPct>,
}

/// Parsed CSS gradient descriptor (`linear`, `radial`, or `conic`).
#[derive(Clone, Debug, PartialEq)]
pub enum GradientSpec {
    Linear {
        angle_deg: f32,
        repeating: bool,
        stops: Vec<ColorStop>,
    },
    Radial {
        repeating: bool,
        shape_or_size: String,
        position: String,
        stops: Vec<ColorStop>,
    },
    Conic {
        from_angle_deg: f32,
        position: String,
        repeating: bool,
        stops: Vec<ColorStop>,
    },
}

/// Single parsed `background-image` layer.
#[derive(Clone, Debug, PartialEq)]
pub enum BgImageLayer {
    None,
    Url(String),
    Gradient(GradientSpec),
}

/// Typed CSS `filter` / `backdrop-filter` operation.
#[derive(Clone, Debug, PartialEq)]
pub enum FilterOp {
    Blur(f32),
    Brightness(f32),
    Contrast(f32),
    DropShadow(ShadowLayer),
    Grayscale(f32),
    HueRotate(f32),
    Invert(f32),
    Opacity(f32),
    Saturate(f32),
    Sepia(f32),
    Url(String),
}

pub(super) fn parse_len_pct(tok: &str, ctx: &CalcContext) -> Option<CssLengthPct> {
    let t = tok.trim();
    if t.parse::<f32>().is_ok_and(|n| n == 0.0) {
        return Some(CssLengthPct::Px(0.0));
    }
    if let Some((n, unit)) = split_number_unit(t) {
        if unit == "%" {
            return Some(CssLengthPct::Pct(n));
        }
        return convert_length_unit(n, unit, ctx).map(CssLengthPct::Px);
    }
    if contains_math_fn(t)
        && let Some(cv) = eval_length_math(t, ctx)
    {
        if cv.is_pct_only {
            return Some(CssLengthPct::Pct(cv.pct));
        }
        if cv.pct.abs() <= 1e-4 {
            return Some(CssLengthPct::Px(cv.px));
        }
        return Some(CssLengthPct::Calc {
            px: cv.px,
            pct: cv.pct,
        });
    }
    None
}

pub(super) fn parse_length_only_px(tok: &str, ctx: &CalcContext) -> Option<f32> {
    match parse_len_pct(tok, ctx)? {
        CssLengthPct::Px(px) => Some(px),
        _ => None,
    }
}

pub(super) fn parse_pct_only(tok: &str, ctx: &CalcContext) -> Option<f32> {
    match parse_len_pct(tok, ctx)? {
        CssLengthPct::Pct(pct) => Some(pct),
        _ => None,
    }
}

pub(super) fn parse_num_or_pct_factor(tok: &str, ctx: &CalcContext) -> Option<f32> {
    let t = tok.trim();
    if let Some(p) = t.strip_suffix('%') {
        let val = p.trim().parse::<f32>().ok()?;
        return val.is_finite().then_some(val * PCT_TO_FACTOR);
    }
    if let Ok(n) = t.parse::<f32>()
        && n.is_finite()
    {
        return Some(n);
    }
    if contains_math_fn(t) {
        if let Some(cv) = eval_length_math(t, ctx) {
            return cv.is_pct_only.then_some(cv.pct * PCT_TO_FACTOR);
        }
        return eval_pure_number_math(t, ctx);
    }
    None
}

pub(super) fn parse_angle_strict_deg(tok: &str, ctx: &CalcContext) -> Option<f32> {
    let t = tok.trim();
    if t.parse::<f32>().is_ok_and(|n| n == 0.0) {
        return Some(0.0);
    }
    if contains_math_fn(t) {
        return eval_angle_math_deg(t, ctx);
    }
    let (_, unit) = split_number_unit(t)?;
    if unit.is_empty() {
        return None;
    }
    parse_angle_deg(t)
}

pub(super) fn unquote_css_string(tok: &str) -> String {
    let t = tok.trim();
    let bytes = t.as_bytes();
    if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[0] == bytes[bytes.len() - 1]
    {
        let inner = &t[1..t.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let ib = inner.as_bytes();
        let mut i = 0usize;
        while i < ib.len() {
            if ib[i] == b'\\' {
                let next = advance_escape(inner, ib, i);
                if let Some(seg) = inner.get(i + 1..next) {
                    out.push_str(seg);
                }
                i = next;
            } else {
                let ch = inner.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        return out;
    }
    t.to_owned()
}

/// Parses a CSS `transform` value (`none` -> empty `Vec`) into typed [`TransformOp`] nodes.
pub fn parse_transform_list(raw: &str, ctx: &CalcContext) -> Option<Vec<TransformOp>> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if v.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let parts = split_top_level_ws(v);
    let mut ops = Vec::with_capacity(parts.len());
    for tok in parts {
        let (name, inner) = fn_name_and_inner(tok)?;
        if inner.is_empty() {
            return None;
        }
        let args = split_top_level_comma(inner);
        let mut nbuf = [0u8; 16];
        let low = ascii_lower_buf(name, &mut nbuf)?;
        let op = match low {
            "translate" => match args.as_slice() {
                [x] => TransformOp::Translate(parse_len_pct(x, ctx)?, CssLengthPct::Px(0.0)),
                [x, y] => TransformOp::Translate(parse_len_pct(x, ctx)?, parse_len_pct(y, ctx)?),
                _ => return None,
            },
            "translatex" => {
                let [x] = args.as_slice() else { return None };
                TransformOp::TranslateX(parse_len_pct(x, ctx)?)
            }
            "translatey" => {
                let [y] = args.as_slice() else { return None };
                TransformOp::TranslateY(parse_len_pct(y, ctx)?)
            }
            "translatez" => {
                let [z] = args.as_slice() else { return None };
                TransformOp::TranslateZ(parse_length_only_px(z, ctx)?)
            }
            "translate3d" => {
                let [x, y, z] = args.as_slice() else { return None };
                TransformOp::Translate3d(
                    parse_len_pct(x, ctx)?,
                    parse_len_pct(y, ctx)?,
                    parse_length_only_px(z, ctx)?,
                )
            }
            "scale" => match args.as_slice() {
                [x] => {
                    let s = parse_num_or_pct_factor(x, ctx)?;
                    TransformOp::Scale(s, s)
                }
                [x, y] => TransformOp::Scale(
                    parse_num_or_pct_factor(x, ctx)?,
                    parse_num_or_pct_factor(y, ctx)?,
                ),
                _ => return None,
            },
            "scalex" => {
                let [x] = args.as_slice() else { return None };
                TransformOp::ScaleX(parse_num_or_pct_factor(x, ctx)?)
            }
            "scaley" => {
                let [y] = args.as_slice() else { return None };
                TransformOp::ScaleY(parse_num_or_pct_factor(y, ctx)?)
            }
            "scalez" => {
                let [z] = args.as_slice() else { return None };
                TransformOp::ScaleZ(parse_num_or_pct_factor(z, ctx)?)
            }
            "scale3d" => {
                let [x, y, z] = args.as_slice() else { return None };
                TransformOp::Scale3d(
                    parse_num_or_pct_factor(x, ctx)?,
                    parse_num_or_pct_factor(y, ctx)?,
                    parse_num_or_pct_factor(z, ctx)?,
                )
            }
            "rotate" => {
                let [a] = args.as_slice() else { return None };
                TransformOp::Rotate(parse_angle_strict_deg(a, ctx)?)
            }
            "rotatex" => {
                let [a] = args.as_slice() else { return None };
                TransformOp::RotateX(parse_angle_strict_deg(a, ctx)?)
            }
            "rotatey" => {
                let [a] = args.as_slice() else { return None };
                TransformOp::RotateY(parse_angle_strict_deg(a, ctx)?)
            }
            "rotatez" => {
                let [a] = args.as_slice() else { return None };
                TransformOp::RotateZ(parse_angle_strict_deg(a, ctx)?)
            }
            "rotate3d" => {
                let [x, y, z, a] = args.as_slice() else { return None };
                TransformOp::Rotate3d(
                    x.parse::<f32>().ok().filter(|n| n.is_finite())?,
                    y.parse::<f32>().ok().filter(|n| n.is_finite())?,
                    z.parse::<f32>().ok().filter(|n| n.is_finite())?,
                    parse_angle_strict_deg(a, ctx)?,
                )
            }
            "skew" => match args.as_slice() {
                [x] => TransformOp::Skew(parse_angle_strict_deg(x, ctx)?, 0.0),
                [x, y] => TransformOp::Skew(
                    parse_angle_strict_deg(x, ctx)?,
                    parse_angle_strict_deg(y, ctx)?,
                ),
                _ => return None,
            },
            "skewx" => {
                let [x] = args.as_slice() else { return None };
                TransformOp::SkewX(parse_angle_strict_deg(x, ctx)?)
            }
            "skewy" => {
                let [y] = args.as_slice() else { return None };
                TransformOp::SkewY(parse_angle_strict_deg(y, ctx)?)
            }
            "matrix" => {
                if args.len() != 6 {
                    return None;
                }
                let mut m = [0.0f32; 6];
                for (dst, s) in m.iter_mut().zip(args.iter()) {
                    *dst = s.parse::<f32>().ok().filter(|n| n.is_finite())?;
                }
                TransformOp::Matrix(m)
            }
            "matrix3d" => {
                if args.len() != 16 {
                    return None;
                }
                let mut m = [0.0f32; 16];
                for (dst, s) in m.iter_mut().zip(args.iter()) {
                    *dst = s.parse::<f32>().ok().filter(|n| n.is_finite())?;
                }
                TransformOp::Matrix3d(m)
            }
            "perspective" => {
                let [p] = args.as_slice() else { return None };
                if p.eq_ignore_ascii_case("none") {
                    TransformOp::Perspective(None)
                } else {
                    TransformOp::Perspective(Some(parse_length_only_px(p, ctx)?))
                }
            }
            _ => return None,
        };
        ops.push(op);
    }
    Some(ops)
}

/// Parses a single CSS gradient expression into [`GradientSpec`].
pub fn parse_gradient(
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<GradientSpec> {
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
            let (angle_deg, stop_start) = if let Some(deg) = parse_linear_direction(args[0], ctx) {
                (deg, 1usize)
            } else {
                (180.0, 0usize)
            };
            let stops = parse_color_stops(&args[stop_start..], ctx, color_ctx, false)?;
            Some(GradientSpec::Linear {
                angle_deg,
                repeating,
                stops,
            })
        }
        "radial-gradient" | "repeating-radial-gradient" => {
            let (shape_or_size, position, stop_start) =
                if is_radial_prelude(args[0], color_ctx) {
                    let (sh, pos) = split_at_position(args[0]);
                    (sh, pos, 1usize)
                } else {
                    ("ellipse".to_owned(), "center".to_owned(), 0usize)
                };
            let stops = parse_color_stops(&args[stop_start..], ctx, color_ctx, false)?;
            Some(GradientSpec::Radial {
                repeating,
                shape_or_size,
                position,
                stops,
            })
        }
        "conic-gradient" | "repeating-conic-gradient" => {
            let (from_angle_deg, position, stop_start) =
                if let Some((ang, pos)) = parse_conic_prelude(args[0], ctx) {
                    (ang, pos, 1usize)
                } else {
                    (0.0, "center".to_owned(), 0usize)
                };
            let stops = parse_color_stops(&args[stop_start..], ctx, color_ctx, true)?;
            Some(GradientSpec::Conic {
                from_angle_deg,
                position,
                repeating,
                stops,
            })
        }
        _ => None,
    }
}

/// Parses comma-separated `background-image` layers into [`BgImageLayer`] AST nodes.
pub fn parse_bg_images(
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<Vec<BgImageLayer>> {
    let layers = split_top_level_comma(raw.trim());
    if layers.is_empty() || layers.iter().any(|l| l.is_empty()) {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        if layer.eq_ignore_ascii_case("none") {
            out.push(BgImageLayer::None);
            continue;
        }
        let (fname, inner) = fn_name_and_inner(layer)?;
        if inner.is_empty() {
            return None;
        }
        if fname.eq_ignore_ascii_case("url") {
            out.push(BgImageLayer::Url(unquote_css_string(inner)));
        } else {
            let grad = parse_gradient(layer, ctx, color_ctx)?;
            out.push(BgImageLayer::Gradient(grad));
        }
    }
    Some(out)
}

/// Parses CSS `filter` / `backdrop-filter` list into typed [`FilterOp`] nodes.
pub fn parse_filter_list(
    raw: &str,
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
) -> Option<Vec<FilterOp>> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if v.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let parts = split_top_level_ws(v);
    let mut ops = Vec::with_capacity(parts.len());
    for tok in parts {
        let (fname, inner) = fn_name_and_inner(tok)?;
        let mut fbuf = [0u8; 16];
        let low = ascii_lower_buf(fname, &mut fbuf)?;
        let op = match low {
            "blur" => {
                if inner.is_empty() {
                    FilterOp::Blur(0.0)
                } else {
                    let px = parse_length_only_px(inner, ctx)?;
                    if px < 0.0 {
                        return None;
                    }
                    FilterOp::Blur(px)
                }
            }
            "brightness" => FilterOp::Brightness(parse_non_neg_factor(inner, 1.0, ctx)?),
            "contrast" => FilterOp::Contrast(parse_non_neg_factor(inner, 1.0, ctx)?),
            "grayscale" => FilterOp::Grayscale(parse_non_neg_factor(inner, 1.0, ctx)?),
            "invert" => FilterOp::Invert(parse_non_neg_factor(inner, 1.0, ctx)?),
            "opacity" => FilterOp::Opacity(parse_non_neg_factor(inner, 1.0, ctx)?),
            "saturate" => FilterOp::Saturate(parse_non_neg_factor(inner, 1.0, ctx)?),
            "sepia" => FilterOp::Sepia(parse_non_neg_factor(inner, 1.0, ctx)?),
            "hue-rotate" => {
                let deg = if inner.is_empty() {
                    0.0
                } else {
                    parse_angle_strict_deg(inner, ctx)?
                };
                FilterOp::HueRotate(deg)
            }
            "url" => {
                if inner.is_empty() {
                    return None;
                }
                FilterOp::Url(unquote_css_string(inner))
            }
            "drop-shadow" => {
                let mut layers = parse_shadow_layers_with_ctx(inner, ctx, color_ctx)?;
                if layers.len() != 1 || layers[0].inset {
                    return None;
                }
                FilterOp::DropShadow(layers.swap_remove(0))
            }
            _ => return None,
        };
        ops.push(op);
    }
    Some(ops)
}

fn parse_non_neg_factor(inner: &str, default_val: f32, ctx: &CalcContext) -> Option<f32> {
    if inner.is_empty() {
        return Some(default_val);
    }
    parse_num_or_pct_factor(inner, ctx).filter(|&v| v >= 0.0)
}

fn parse_linear_direction(s: &str, ctx: &CalcContext) -> Option<f32> {
    if let Some(deg) = parse_angle_strict_deg(s, ctx) {
        return Some(deg);
    }
    let parts = split_top_level_ws(s);
    if parts.len() < 2 || !parts[0].eq_ignore_ascii_case("to") {
        return None;
    }
    let mut horiz = 0i8;
    let mut vert = 0i8;
    for p in &parts[1..] {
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
    Some(deg)
}

fn is_radial_prelude(first_arg: &str, color_ctx: ColorEvalContext) -> bool {
    let parts = split_top_level_ws(first_arg);
    let Some(&first_tok) = parts.first() else {
        return false;
    };
    parse_css_color_with_ctx(first_tok, color_ctx).is_none()
}

fn parse_conic_prelude(first_arg: &str, ctx: &CalcContext) -> Option<(f32, String)> {
    let parts = split_top_level_ws(first_arg);
    let mut i = 0usize;
    let mut from_deg = 0.0f32;
    let mut saw_kw = false;
    if parts.get(i).is_some_and(|p| p.eq_ignore_ascii_case("from")) {
        let ang_tok = parts.get(i + 1)?;
        from_deg = parse_angle_strict_deg(ang_tok, ctx)?;
        i += 2;
        saw_kw = true;
    }
    let pos = if parts.get(i).is_some_and(|p| p.eq_ignore_ascii_case("at")) {
        saw_kw = true;
        if i + 1 >= parts.len() {
            return None;
        }
        parts[i + 1..].join(" ")
    } else if i < parts.len() {
        return None;
    } else {
        "center".to_owned()
    };
    saw_kw.then_some((from_deg, pos))
}

fn split_at_position(s: &str) -> (String, String) {
    let parts = split_top_level_ws(s);
    if let Some(at_pos) = parts.iter().position(|p| p.eq_ignore_ascii_case("at")) {
        let shape = if at_pos == 0 {
            "ellipse".to_owned()
        } else {
            parts[..at_pos].join(" ")
        };
        let pos = if at_pos + 1 < parts.len() {
            parts[at_pos + 1..].join(" ")
        } else {
            "center".to_owned()
        };
        (shape, pos)
    } else {
        (s.trim().to_owned(), "center".to_owned())
    }
}

fn parse_color_stops(
    args: &[&str],
    ctx: &CalcContext,
    color_ctx: ColorEvalContext,
    allow_angles: bool,
) -> Option<Vec<ColorStop>> {
    if args.is_empty() {
        return None;
    }
    let mut stops = Vec::with_capacity(args.len());
    for arg in args {
        let toks = split_top_level_ws(arg);
        if toks.is_empty() {
            return None;
        }
        let color_tok = toks[0];
        let color = parse_css_color_with_ctx(color_tok, color_ctx)?;
        let parse_stop_pos = |t: &str| -> Option<CssLengthPct> {
            if let Some(lp) = parse_len_pct(t, ctx) {
                return Some(lp);
            }
            if allow_angles && let Some(deg) = parse_angle_strict_deg(t, ctx) {
                return Some(CssLengthPct::Pct((deg / CIRCLE_TURN_DEG) * 100.0));
            }
            None
        };
        let pos = match toks.get(1) {
            Some(t) => Some(parse_stop_pos(t)?),
            None => None,
        };
        let pos_end = match toks.get(2) {
            Some(t) => Some(parse_stop_pos(t)?),
            None => None,
        };
        if toks.len() > 3 {
            return None;
        }
        stops.push(ColorStop {
            color,
            pos,
            pos_end,
        });
    }
    Some(stops)
}


pub(super) const fn default_box_center() -> CssLengthPct {
    CssLengthPct::Pct(HALF_BOX_PCT)
}
