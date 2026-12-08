use core::fmt::Write as _;

use crate::calc::{CalcContext, eval_angle_math_deg, eval_pure_number_math};
use crate::tokenizer::{ascii_lower_buf, is_css_ident_byte, split_top_level_ws};

use super::parse::{is_math_fn_call, parse_css_color_inner, parse_hue_deg_unwrapped};
use super::spaces::{
    U8_MAX_F32, clamp_u8, hsl_to_srgb, hwb_to_srgb, lab_to_linear_srgb, linear_srgb_to_a98_rgb,
    linear_srgb_to_display_p3, linear_srgb_to_prophoto_rgb, linear_srgb_to_rec2020,
    linear_srgb_to_xyz_d50, linear_srgb_to_xyz_d65, linear_to_rgba8, oklab_to_linear_srgb,
    rgba8_to_lab, rgba8_to_oklab, srgb_comp_to_linear, srgb_to_hsl, srgb_to_hwb,
};
use super::{ColorEvalContext, CssColor, Rgba8, split_color_slash};

const PCT_TO_FRACTION: f32 = 0.01;
const PCT_SCALE_FULL: f32 = 100.0;
const RGB_CHANNEL_SCALE: f32 = 255.0;
const LAB_AB_PCT_SCALE: f32 = 125.0;
const LCH_C_PCT_SCALE: f32 = 150.0;
const OKLAB_AB_PCT_SCALE: f32 = 0.4;
const FULL_CIRCLE_DEG: f32 = 360.0;
const ACHROMATIC_LCH_CHROMA_EPS: f32 = 1e-4;
const ACHROMATIC_OKLCH_CHROMA_EPS: f32 = 1e-5;

#[derive(Clone, Copy)]
pub(super) enum RelativeSpace {
    Rgb,
    Hsl,
    Hwb,
    Lab,
    Lch,
    Oklab,
    Oklch,
    ColorFn,
}

/// Checks if `inner` starts with the CSS Color 5 `from ` keyword (ASCII case-insensitive).
#[inline]
pub(super) fn strip_from_prefix(inner: &str) -> Option<&str> {
    let trimmed = inner.trim_start();
    if trimmed.len() <= 5 {
        return None;
    }
    let head = trimmed.get(..4)?;
    let sep = *trimmed.as_bytes().get(4)?;
    if head.eq_ignore_ascii_case("from") && sep.is_ascii_whitespace() {
        Some(trimmed.get(5..)?.trim())
    } else {
        None
    }
}

/// Evaluates CSS Color 5 relative color syntax (`<fn>(from <origin> c1 c2 c3 [/ alpha])`).
pub(super) fn parse_relative_color(
    space: RelativeSpace,
    after_from: &str,
    ctx: ColorEvalContext,
    depth: usize,
) -> Option<Rgba8> {
    let (origin_raw, rest_after_origin) = split_first_top_token(after_from)?;
    let origin = resolve_origin_rgba(origin_raw, ctx, depth + 1)?;
    let origin_alpha = (origin.a() as f32) / U8_MAX_F32;

    if matches!(space, RelativeSpace::ColorFn) {
        let (cs_raw, ch_and_alpha) = split_first_top_token(rest_after_origin)?;
        return eval_relative_color_fn(origin, origin_alpha, cs_raw, ch_and_alpha);
    }

    let (channels_raw, slash_alpha) = split_color_slash(rest_after_origin)?;
    let ch_parts = split_top_level_ws(channels_raw.trim());
    if ch_parts.len() != 3 {
        return None;
    }

    let [r_f, g_f, b_f, _] = origin.to_f32_rgba();
    match space {
        RelativeSpace::Rgb => {
            let vars = [
                ("r", origin.r() as f32),
                ("g", origin.g() as f32),
                ("b", origin.b() as f32),
                ("alpha", origin_alpha),
            ];
            let r = eval_channel_expr(ch_parts[0], &vars, RGB_CHANNEL_SCALE, false)?;
            let g = eval_channel_expr(ch_parts[1], &vars, RGB_CHANNEL_SCALE, false)?;
            let b = eval_channel_expr(ch_parts[2], &vars, RGB_CHANNEL_SCALE, false)?;
            let a = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            Some(Rgba8::from_rgba(clamp_u8(r), clamp_u8(g), clamp_u8(b), a))
        }
        RelativeSpace::Hsl => {
            let [h0, s0, l0] = srgb_to_hsl(r_f, g_f, b_f);
            let vars = [
                ("h", h0),
                ("s", s0 * PCT_SCALE_FULL),
                ("l", l0 * PCT_SCALE_FULL),
                ("alpha", origin_alpha),
            ];
            let h = eval_channel_expr(ch_parts[0], &vars, 1.0, true)?;
            let s = (eval_channel_expr(ch_parts[1], &vars, PCT_SCALE_FULL, false)? * PCT_TO_FRACTION)
                .clamp(0.0, 1.0);
            let l = (eval_channel_expr(ch_parts[2], &vars, PCT_SCALE_FULL, false)? * PCT_TO_FRACTION)
                .clamp(0.0, 1.0);
            let a = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            let [sr, sg, sb] = hsl_to_srgb(h, s, l);
            Some(Rgba8::from_rgba(
                clamp_u8(sr * U8_MAX_F32),
                clamp_u8(sg * U8_MAX_F32),
                clamp_u8(sb * U8_MAX_F32),
                a,
            ))
        }
        RelativeSpace::Hwb => {
            let [h0, w0, b0] = srgb_to_hwb(r_f, g_f, b_f);
            let vars = [
                ("h", h0),
                ("w", w0 * PCT_SCALE_FULL),
                ("b", b0 * PCT_SCALE_FULL),
                ("alpha", origin_alpha),
            ];
            let h = eval_channel_expr(ch_parts[0], &vars, 1.0, true)?;
            let w = eval_channel_expr(ch_parts[1], &vars, PCT_SCALE_FULL, false)? * PCT_TO_FRACTION;
            let b = eval_channel_expr(ch_parts[2], &vars, PCT_SCALE_FULL, false)? * PCT_TO_FRACTION;
            let a = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            let [sr, sg, sb] = hwb_to_srgb(h, w, b);
            Some(Rgba8::from_rgba(
                clamp_u8(sr * U8_MAX_F32),
                clamp_u8(sg * U8_MAX_F32),
                clamp_u8(sb * U8_MAX_F32),
                a,
            ))
        }
        RelativeSpace::Lab => {
            let [l0, a0, b0] = rgba8_to_lab(origin);
            let vars = [
                ("l", l0),
                ("a", a0),
                ("b", b0),
                ("alpha", origin_alpha),
            ];
            let l = eval_channel_expr(ch_parts[0], &vars, PCT_SCALE_FULL, false)?.clamp(0.0, 100.0);
            let a_v = eval_channel_expr(ch_parts[1], &vars, LAB_AB_PCT_SCALE, false)?;
            let b_v = eval_channel_expr(ch_parts[2], &vars, LAB_AB_PCT_SCALE, false)?;
            let alpha = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            let [lr, lg, lb] = lab_to_linear_srgb(l, a_v, b_v);
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        RelativeSpace::Lch => {
            let [l0, a0, b0] = rgba8_to_lab(origin);
            let c0 = a0.hypot(b0);
            let h0 = if c0 <= ACHROMATIC_LCH_CHROMA_EPS {
                0.0
            } else {
                b0.atan2(a0).to_degrees().rem_euclid(FULL_CIRCLE_DEG)
            };
            let vars = [
                ("l", l0),
                ("c", c0),
                ("h", h0),
                ("alpha", origin_alpha),
            ];
            let l = eval_channel_expr(ch_parts[0], &vars, PCT_SCALE_FULL, false)?.clamp(0.0, 100.0);
            let c = eval_channel_expr(ch_parts[1], &vars, LCH_C_PCT_SCALE, false)?.max(0.0);
            let h_rad = eval_channel_expr(ch_parts[2], &vars, 1.0, true)?.to_radians();
            let alpha = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            let [lr, lg, lb] = lab_to_linear_srgb(l, c * h_rad.cos(), c * h_rad.sin());
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        RelativeSpace::Oklab => {
            let [l0, a0, b0] = rgba8_to_oklab(origin);
            let vars = [
                ("l", l0),
                ("a", a0),
                ("b", b0),
                ("alpha", origin_alpha),
            ];
            let l = eval_channel_expr(ch_parts[0], &vars, 1.0, false)?.clamp(0.0, 1.0);
            let a_v = eval_channel_expr(ch_parts[1], &vars, OKLAB_AB_PCT_SCALE, false)?;
            let b_v = eval_channel_expr(ch_parts[2], &vars, OKLAB_AB_PCT_SCALE, false)?;
            let alpha = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            let [lr, lg, lb] = oklab_to_linear_srgb(l, a_v, b_v);
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        RelativeSpace::Oklch => {
            let [l0, a0, b0] = rgba8_to_oklab(origin);
            let c0 = a0.hypot(b0);
            let h0 = if c0 <= ACHROMATIC_OKLCH_CHROMA_EPS {
                0.0
            } else {
                b0.atan2(a0).to_degrees().rem_euclid(FULL_CIRCLE_DEG)
            };
            let vars = [
                ("l", l0),
                ("c", c0),
                ("h", h0),
                ("alpha", origin_alpha),
            ];
            let l = eval_channel_expr(ch_parts[0], &vars, 1.0, false)?.clamp(0.0, 1.0);
            let c = eval_channel_expr(ch_parts[1], &vars, OKLAB_AB_PCT_SCALE, false)?.max(0.0);
            let h_rad = eval_channel_expr(ch_parts[2], &vars, 1.0, true)?.to_radians();
            let alpha = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;
            let [lr, lg, lb] = oklab_to_linear_srgb(l, c * h_rad.cos(), c * h_rad.sin());
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        RelativeSpace::ColorFn => None,
    }
}

fn eval_relative_color_fn(
    origin: Rgba8,
    origin_alpha: f32,
    space_name: &str,
    ch_and_alpha: &str,
) -> Option<Rgba8> {
    let (channels_raw, slash_alpha) = split_color_slash(ch_and_alpha)?;
    let ch_parts = split_top_level_ws(channels_raw.trim());
    if ch_parts.len() != 3 {
        return None;
    }

    let [r, g, b, _] = origin.to_f32_rgba();
    let lr = srgb_comp_to_linear(r);
    let lg = srgb_comp_to_linear(g);
    let lb = srgb_comp_to_linear(b);
    let mut sbuf = [0u8; 16];
    let space = ascii_lower_buf(space_name, &mut sbuf)?;

    let (src_vals, is_xyz) = match space {
        "srgb" => ([r, g, b], false),
        "srgb-linear" => ([lr, lg, lb], false),
        "display-p3" => (linear_srgb_to_display_p3(lr, lg, lb), false),
        "a98-rgb" => (linear_srgb_to_a98_rgb(lr, lg, lb), false),
        "prophoto-rgb" => (linear_srgb_to_prophoto_rgb(lr, lg, lb), false),
        "rec2020" => (linear_srgb_to_rec2020(lr, lg, lb), false),
        "xyz" | "xyz-d65" => (linear_srgb_to_xyz_d65(lr, lg, lb), true),
        "xyz-d50" => (linear_srgb_to_xyz_d50(lr, lg, lb), true),
        _ => return None,
    };

    let vars = if is_xyz {
        [
            ("x", src_vals[0]),
            ("y", src_vals[1]),
            ("z", src_vals[2]),
            ("alpha", origin_alpha),
        ]
    } else {
        [
            ("r", src_vals[0]),
            ("g", src_vals[1]),
            ("b", src_vals[2]),
            ("alpha", origin_alpha),
        ]
    };

    let c0 = eval_channel_expr(ch_parts[0], &vars, 1.0, false)?;
    let c1 = eval_channel_expr(ch_parts[1], &vars, 1.0, false)?;
    let c2 = eval_channel_expr(ch_parts[2], &vars, 1.0, false)?;
    let alpha = resolve_rel_alpha(slash_alpha, origin_alpha, &vars)?;

    super::parse::convert_color_space_to_rgba(space, c0, c1, c2, alpha)
}

fn resolve_origin_rgba(origin_raw: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    match parse_css_color_inner(origin_raw, ctx, depth)? {
        CssColor::Rgba(c) => Some(c),
        CssColor::CurrentColor => ctx.current_color,
    }
}

fn resolve_rel_alpha(
    slash_alpha: Option<&str>,
    origin_alpha: f32,
    vars: &[(&str, f32)],
) -> Option<u8> {
    let alpha_f = match slash_alpha {
        Some(expr) => eval_channel_expr(expr, vars, 1.0, false)?.clamp(0.0, 1.0),
        None => origin_alpha,
    };
    Some(clamp_u8(alpha_f * U8_MAX_F32))
}

fn split_first_top_token(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                _ if b.is_ascii_whitespace() && depth == 0 => {
                    let first = trimmed.get(..i)?.trim();
                    let rest = trimmed.get(i..)?.trim();
                    return (!first.is_empty() && !rest.is_empty()).then_some((first, rest));
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn eval_channel_expr(
    tok: &str,
    vars: &[(&str, f32)],
    pct_scale: f32,
    is_hue: bool,
) -> Option<f32> {
    let t = tok.trim();
    if t.is_empty() {
        return None;
    }
    if t.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    if let Some(&(_, v)) = vars.iter().find(|&&(k, _)| k.eq_ignore_ascii_case(t)) {
        return Some(v);
    }
    if !is_hue
        && let Some(p) = t.strip_suffix('%')
        && let Ok(v) = p.parse::<f32>()
    {
        return v.is_finite().then_some(v * PCT_TO_FRACTION * pct_scale);
    }
    if is_hue && let Some(deg) = parse_hue_deg_unwrapped(t, false) {
        return Some(deg);
    }
    if let Ok(v) = t.parse::<f32>() {
        return v.is_finite().then_some(v);
    }
    if !is_math_fn_call(t) {
        return None;
    }
    let cctx = CalcContext::default();
    if is_hue {
        if let Some(exp_deg) = expand_channel_math_expr(t, vars, pct_scale, true, true)
            && let Some(deg) = eval_angle_math_deg(&exp_deg, &cctx)
        {
            return Some(deg);
        }
        let exp_num = expand_channel_math_expr(t, vars, pct_scale, true, false)?;
        return eval_pure_number_math(&exp_num, &cctx);
    }
    let expanded = expand_channel_math_expr(t, vars, pct_scale, false, false)?;
    eval_pure_number_math(&expanded, &cctx)
}

fn expand_channel_math_expr(
    expr: &str,
    vars: &[(&str, f32)],
    pct_scale: f32,
    is_hue: bool,
    hue_as_deg: bool,
) -> Option<String> {
    let bytes = expr.as_bytes();
    let mut out = String::with_capacity(expr.len() + 16);
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        let prev_is_ident = i > 0 && is_css_ident_byte(bytes[i - 1]);
        if !prev_is_ident && b.is_ascii_alphabetic() {
            let st = i;
            while i < bytes.len() && is_css_ident_byte(bytes[i]) {
                i += 1;
            }
            let ident = expr.get(st..i)?;
            let followed_by_paren = bytes.get(i) == Some(&b'(');
            if !followed_by_paren
                && let Some(&(k, v)) = vars.iter().find(|&&(k, _)| k.eq_ignore_ascii_case(ident))
            {
                if hue_as_deg && k == "h" {
                    let _ = write!(out, "({v}deg)");
                } else {
                    let _ = write!(out, "({v})");
                }
                continue;
            }
            out.push_str(ident);
            continue;
        }
        let prev_blocks_num = i > 0
            && (bytes[i - 1].is_ascii_alphanumeric()
                || bytes[i - 1] == b'_'
                || bytes[i - 1] >= 0x80
                || bytes[i - 1] == b'.'
                || (bytes[i - 1] == b'-'
                    && i >= 2
                    && (bytes[i - 2].is_ascii_alphanumeric()
                        || bytes[i - 2] == b'_'
                        || bytes[i - 2] >= 0x80)));
        if !prev_blocks_num
            && (b.is_ascii_digit()
                || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)))
        {
            let st = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i + 1 < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                let mut ep = i + 1;
                if ep < bytes.len() && (bytes[ep] == b'+' || bytes[ep] == b'-') {
                    ep += 1;
                }
                if ep < bytes.len() && bytes[ep].is_ascii_digit() {
                    i = ep;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let num_str = expr.get(st..i)?;
            if bytes.get(i) == Some(&b'%') {
                if is_hue {
                    return None;
                }
                if let Ok(n) = num_str.parse::<f32>()
                    && n.is_finite()
                {
                    let scaled = n * PCT_TO_FRACTION * pct_scale;
                    let _ = write!(out, "({scaled})");
                    i += 1;
                    continue;
                }
            }
            out.push_str(num_str);
            continue;
        }
        let ch = expr.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}
