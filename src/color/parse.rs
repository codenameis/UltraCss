use super::mix::parse_color_mix;
use super::relative::{RelativeSpace, parse_relative_color, strip_from_prefix};
use super::spaces::{
    U8_MAX_F32, clamp_u8, hue_to_rgb, hwb_to_srgb, lab_to_linear_srgb, linear_to_rgba8,
    oklab_to_linear_srgb, srgb_comp_to_linear, xyz_d65_to_linear_srgb,
};
use super::{
    ColorEvalContext, CssColor, MAX_COLOR_DEPTH, Rgba8, lookup_named_color, split_color_slash,
    split_top_level_commas,
};
use crate::calc::{
    CalcContext, eval_angle_math_deg, eval_number_or_pct_math, eval_pure_number_math,
};
use crate::tokenizer::{ascii_lower_buf, is_css_math_fn_name, split_top_level_ws};

pub(super) fn is_math_fn_call(t: &str) -> bool {
    let Some(open) = t.find('(') else {
        return false;
    };
    t.get(..open).is_some_and(is_css_math_fn_name)
}

pub(super) fn parse_css_color_inner(
    raw: &str,
    ctx: ColorEvalContext,
    depth: usize,
) -> Option<CssColor> {
    if depth >= MAX_COLOR_DEPTH {
        return None;
    }
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("currentcolor") {
        return Some(match ctx.current_color {
            Some(c) => CssColor::Rgba(c),
            None => CssColor::CurrentColor,
        });
    }
    if s.eq_ignore_ascii_case("transparent") {
        return Some(CssColor::Rgba(Rgba8::TRANSPARENT));
    }
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex(hex).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "light-dark(") {
        return parse_light_dark(inner, ctx, depth);
    }
    if let Some(inner) = strip_fn(s, "rgb(").or_else(|| strip_fn(s, "rgba(")) {
        return parse_rgb_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "hsl(").or_else(|| strip_fn(s, "hsla(")) {
        return parse_hsl_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "hwb(") {
        return parse_hwb_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "lab(") {
        return parse_lab_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "lch(") {
        return parse_lch_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "oklab(") {
        return parse_oklab_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "oklch(") {
        return parse_oklch_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "color(") {
        return parse_color_fn_inner(inner, ctx, depth).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "color-mix(") {
        return parse_color_mix(inner, ctx, depth);
    }
    lookup_named_color(s).map(CssColor::Rgba)
}

fn parse_light_dark(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<CssColor> {
    let args = split_top_level_commas(inner);
    if args.len() != 2 {
        return None;
    }
    let light = parse_css_color_inner(args[0], ctx, depth + 1)?;
    let dark = parse_css_color_inner(args[1], ctx, depth + 1)?;
    Some(if ctx.is_dark { dark } else { light })
}

fn strip_fn<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() <= prefix.len() || !s.ends_with(')') {
        return None;
    }
    let head = s.get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let mut depth = 1usize;
    for (idx, b) in s.as_bytes()[prefix.len()..].iter().enumerate() {
        match *b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if prefix.len() + idx != s.len() - 1 {
                        return None;
                    }
                    return s.get(prefix.len()..s.len() - 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

fn parse_hex(hex: &str) -> Option<Rgba8> {
    let b = hex.as_bytes();
    match b.len() {
        3 => {
            let r = hex_nibble(b[0])? * 17;
            let g = hex_nibble(b[1])? * 17;
            let bl = hex_nibble(b[2])? * 17;
            Some(Rgba8::from_rgba(r, g, bl, u8::MAX))
        }
        4 => {
            let r = hex_nibble(b[0])? * 17;
            let g = hex_nibble(b[1])? * 17;
            let bl = hex_nibble(b[2])? * 17;
            let a = hex_nibble(b[3])? * 17;
            Some(Rgba8::from_rgba(r, g, bl, a))
        }
        6 => Some(Rgba8::from_rgba(
            hex_byte(b[0], b[1])?,
            hex_byte(b[2], b[3])?,
            hex_byte(b[4], b[5])?,
            u8::MAX,
        )),
        8 => Some(Rgba8::from_rgba(
            hex_byte(b[0], b[1])?,
            hex_byte(b[2], b[3])?,
            hex_byte(b[4], b[5])?,
            hex_byte(b[6], b[7])?,
        )),
        _ => None,
    }
}

fn parse_alpha(tok: &str, allow_none: bool) -> Option<u8> {
    let t = tok.trim();
    if allow_none && t.eq_ignore_ascii_case("none") {
        return Some(0);
    }
    if let Some(pct) = t.strip_suffix('%') {
        let v: f32 = pct.parse().ok()?;
        v.is_finite().then(|| clamp_u8((v * 0.01) * U8_MAX_F32))
    } else if let Ok(v) = t.parse::<f32>() {
        v.is_finite().then(|| clamp_u8(v * U8_MAX_F32))
    } else if is_math_fn_call(t) {
        eval_number_or_pct_math(t, &CalcContext::default(), 1.0)
            .map(|v| clamp_u8(v * U8_MAX_F32))
    } else {
        None
    }
}

fn parse_rgb_channel(tok: &str, allow_none: bool) -> Option<u8> {
    let t = tok.trim();
    if allow_none && t.eq_ignore_ascii_case("none") {
        return Some(0);
    }
    if let Some(pct) = t.strip_suffix('%') {
        let v: f32 = pct.parse().ok()?;
        v.is_finite().then(|| clamp_u8((v * 0.01) * U8_MAX_F32))
    } else if let Ok(v) = t.parse::<f32>() {
        v.is_finite().then(|| clamp_u8(v))
    } else if is_math_fn_call(t) {
        eval_number_or_pct_math(t, &CalcContext::default(), U8_MAX_F32).map(clamp_u8)
    } else {
        None
    }
}

fn parse_rgb_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Rgb, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let comma_parts = split_top_level_commas(color_part);
    let is_comma = comma_parts.len() > 1;
    let parts = if is_comma {
        if slash_alpha.is_some() || (comma_parts.len() != 3 && comma_parts.len() != 4) {
            return None;
        }
        comma_parts
    } else {
        let ws = split_top_level_ws(color_part.trim());
        if ws.len() != 3 {
            return None;
        }
        ws
    };
    let allow_none = !is_comma;
    let r = parse_rgb_channel(parts[0], allow_none)?;
    let g = parse_rgb_channel(parts[1], allow_none)?;
    let b = parse_rgb_channel(parts[2], allow_none)?;
    let a = if let Some(sa) = slash_alpha {
        parse_alpha(sa, true)?
    } else if let Some(a_str) = parts.get(3) {
        parse_alpha(a_str, false)?
    } else {
        u8::MAX
    };
    Some(Rgba8::from_rgba(r, g, b, a))
}

#[inline]
fn strip_suffix_ascii_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let split = s.len().checked_sub(suffix.len())?;
    let tail = s.get(split..)?;
    tail.eq_ignore_ascii_case(suffix)
        .then(|| s.get(..split))
        .flatten()
}

pub(super) fn parse_hue_deg_unwrapped(tok: &str, allow_none: bool) -> Option<f32> {
    let t = tok.trim();
    if allow_none && t.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    let deg = if let Some(v) = strip_suffix_ascii_ci(t, "deg") {
        v.parse::<f32>().ok()?
    } else if let Some(v) = strip_suffix_ascii_ci(t, "turn") {
        v.parse::<f32>().ok()? * 360.0
    } else if let Some(v) = strip_suffix_ascii_ci(t, "rad") {
        v.parse::<f32>().ok()? * (180.0 / core::f32::consts::PI)
    } else if let Some(v) = strip_suffix_ascii_ci(t, "grad") {
        v.parse::<f32>().ok()? * 0.9
    } else if let Ok(v) = t.parse::<f32>() {
        v
    } else if is_math_fn_call(t) {
        let cctx = CalcContext::default();
        eval_angle_math_deg(t, &cctx).or_else(|| eval_pure_number_math(t, &cctx))?
    } else {
        return None;
    };
    deg.is_finite().then_some(deg)
}

fn parse_hue_deg(tok: &str, allow_none: bool) -> Option<f32> {
    parse_hue_deg_unwrapped(tok, allow_none).map(|d| d.rem_euclid(360.0))
}

fn parse_hsl_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Hsl, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let comma_parts = split_top_level_commas(color_part);
    let is_comma = comma_parts.len() > 1;
    let parts = if is_comma {
        if slash_alpha.is_some() || (comma_parts.len() != 3 && comma_parts.len() != 4) {
            return None;
        }
        comma_parts
    } else {
        let ws = split_top_level_ws(color_part.trim());
        if ws.len() != 3 {
            return None;
        }
        ws
    };
    let allow_none = !is_comma;
    let h = parse_hue_deg(parts[0], allow_none)? / 360.0;
    let s = parse_pct_or_num(parts[1], 100.0, allow_none)?.clamp(0.0, 100.0) * 0.01;
    let l = parse_pct_or_num(parts[2], 100.0, allow_none)?.clamp(0.0, 100.0) * 0.01;
    let a = if let Some(sa) = slash_alpha {
        parse_alpha(sa, true)?
    } else if let Some(a_str) = parts.get(3) {
        parse_alpha(a_str, false)?
    } else {
        u8::MAX
    };

    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        (
            hue_to_rgb(p, q, h + 1.0 / 3.0),
            hue_to_rgb(p, q, h),
            hue_to_rgb(p, q, h - 1.0 / 3.0),
        )
    };
    Some(Rgba8::from_rgba(
        clamp_u8(r * U8_MAX_F32),
        clamp_u8(g * U8_MAX_F32),
        clamp_u8(b * U8_MAX_F32),
        a,
    ))
}

fn parse_pct_or_num(tok: &str, pct_scale: f32, allow_none: bool) -> Option<f32> {
    let t = tok.trim();
    if allow_none && t.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    if let Some(p) = t.strip_suffix('%') {
        p.parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 0.01 * pct_scale)
    } else if let Ok(v) = t.parse::<f32>() {
        v.is_finite().then_some(v)
    } else if is_math_fn_call(t) {
        eval_number_or_pct_math(t, &CalcContext::default(), pct_scale)
    } else {
        None
    }
}

fn parse_hwb_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Hwb, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let parts = split_top_level_ws(color_part.trim());
    if parts.len() != 3 {
        return None;
    }
    let h = parse_hue_deg(parts[0], true)?;
    let w = parse_pct_or_num(parts[1], 100.0, true)? * 0.01;
    let b = parse_pct_or_num(parts[2], 100.0, true)? * 0.01;
    let a = match slash_alpha {
        Some(sa) => parse_alpha(sa, true)?,
        None => u8::MAX,
    };
    let [r, g, bl] = hwb_to_srgb(h, w, b);
    Some(Rgba8::from_rgba(
        clamp_u8(r * U8_MAX_F32),
        clamp_u8(g * U8_MAX_F32),
        clamp_u8(bl * U8_MAX_F32),
        a,
    ))
}

fn parse_lab_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Lab, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let parts = split_top_level_ws(color_part.trim());
    if parts.len() != 3 {
        return None;
    }
    let l = parse_pct_or_num(parts[0], 100.0, true)?.clamp(0.0, 100.0);
    let a_val = parse_pct_or_num(parts[1], 125.0, true)?;
    let b_val = parse_pct_or_num(parts[2], 125.0, true)?;
    let alpha = slash_alpha.map_or(Some(u8::MAX), |sa| parse_alpha(sa, true))?;
    let [lr, lg, lb] = lab_to_linear_srgb(l, a_val, b_val);
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_lch_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Lch, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let parts = split_top_level_ws(color_part.trim());
    if parts.len() != 3 {
        return None;
    }
    let l = parse_pct_or_num(parts[0], 100.0, true)?.clamp(0.0, 100.0);
    let c = parse_pct_or_num(parts[1], 150.0, true)?.max(0.0);
    let h_rad = parse_hue_deg(parts[2], true)?.to_radians();
    let alpha = slash_alpha.map_or(Some(u8::MAX), |sa| parse_alpha(sa, true))?;
    let [lr, lg, lb] = lab_to_linear_srgb(l, c * h_rad.cos(), c * h_rad.sin());
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_oklab_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Oklab, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let parts = split_top_level_ws(color_part.trim());
    if parts.len() != 3 {
        return None;
    }
    let l = parse_pct_or_num(parts[0], 1.0, true)?.clamp(0.0, 1.0);
    let a_val = parse_pct_or_num(parts[1], 0.4, true)?;
    let b_val = parse_pct_or_num(parts[2], 0.4, true)?;
    let alpha = slash_alpha.map_or(Some(u8::MAX), |sa| parse_alpha(sa, true))?;
    let [lr, lg, lb] = oklab_to_linear_srgb(l, a_val, b_val);
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_oklch_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::Oklch, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let parts = split_top_level_ws(color_part.trim());
    if parts.len() != 3 {
        return None;
    }
    let l_val = parse_pct_or_num(parts[0], 1.0, true)?.clamp(0.0, 1.0);
    let c_val = parse_pct_or_num(parts[1], 0.4, true)?.max(0.0);
    let h_rad = parse_hue_deg(parts[2], true)?.to_radians();
    let alpha = slash_alpha.map_or(Some(u8::MAX), |sa| parse_alpha(sa, true))?;
    let [lr, lg, lb] = oklab_to_linear_srgb(l_val, c_val * h_rad.cos(), c_val * h_rad.sin());
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_color_fn_inner(inner: &str, ctx: ColorEvalContext, depth: usize) -> Option<Rgba8> {
    if let Some(after_from) = strip_from_prefix(inner) {
        return parse_relative_color(RelativeSpace::ColorFn, after_from, ctx, depth);
    }
    let (color_part, slash_alpha) = split_color_slash(inner)?;
    let parts = split_top_level_ws(color_part.trim());
    if parts.len() != 4 {
        return None;
    }
    let mut sbuf = [0u8; 16];
    let space = ascii_lower_buf(parts[0], &mut sbuf)?;
    let c0 = parse_pct_or_num(parts[1], 1.0, true)?;
    let c1 = parse_pct_or_num(parts[2], 1.0, true)?;
    let c2 = parse_pct_or_num(parts[3], 1.0, true)?;
    let alpha = slash_alpha.map_or(Some(u8::MAX), |sa| parse_alpha(sa, true))?;
    convert_color_space_to_rgba(space, c0, c1, c2, alpha)
}

pub(super) fn convert_color_space_to_rgba(
    space: &str,
    c0: f32,
    c1: f32,
    c2: f32,
    alpha: u8,
) -> Option<Rgba8> {
    match space {
        "srgb" => Some(Rgba8::from_rgba(
            clamp_u8(c0 * U8_MAX_F32),
            clamp_u8(c1 * U8_MAX_F32),
            clamp_u8(c2 * U8_MAX_F32),
            alpha,
        )),
        "srgb-linear" => Some(linear_to_rgba8(c0, c1, c2, alpha)),
        "display-p3" => {
            let r = srgb_comp_to_linear(c0);
            let g = srgb_comp_to_linear(c1);
            let b = srgb_comp_to_linear(c2);
            let lr = 1.224_940_2 * r - 0.224_940_18 * g;
            let lg = -0.042_056_95 * r + 1.042_057 * g;
            let lb = -0.019_637_55 * r - 0.078_636_04 * g + 1.098_273_6 * b;
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        "a98-rgb" => {
            let lin = |v: f32| v.abs().powf(563.0 / 256.0).copysign(v);
            let (r, g, b) = (lin(c0), lin(c1), lin(c2));
            let lr = 1.398_359_2 * r - 0.398_359_2 * g;
            let lg = g;
            let lb = 0.042_938_3 * g + 0.957_061_7 * b;
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        "prophoto-rgb" => {
            let [lr, lg, lb] = super::spaces::prophoto_rgb_to_linear_srgb(c0, c1, c2);
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        "rec2020" => {
            let lin = |v: f32| {
                const A: f32 = 1.099_296_8;
                const B: f32 = 0.018_053_97;
                if v.abs() < 4.5 * B {
                    v / 4.5
                } else {
                    ((v.abs() + (A - 1.0)) / A).powf(1.0 / 0.45).copysign(v)
                }
            };
            let (r, g, b) = (lin(c0), lin(c1), lin(c2));
            let lr = 1.660_491 * r - 0.587_641_1 * g - 0.072_849_86 * b;
            let lg = -0.124_550_47 * r + 1.132_899_9 * g - 0.008_349_42 * b;
            let lb = -0.018_150_76 * r - 0.100_578_9 * g + 1.118_729_7 * b;
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        "xyz" | "xyz-d65" => {
            let [lr, lg, lb] = xyz_d65_to_linear_srgb(c0, c1, c2);
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        "xyz-d50" => {
            let x65 = 0.955_473_4 * c0 - 0.023_098_54 * c1 + 0.063_259_31 * c2;
            let y65 = -0.028_369_71 * c0 + 1.009_995_5 * c1 + 0.021_041_4 * c2;
            let z65 = 0.012_314_01 * c0 - 0.020_507_696 * c1 + 1.330_365_9 * c2;
            let [lr, lg, lb] = xyz_d65_to_linear_srgb(x65, y65, z65);
            Some(linear_to_rgba8(lr, lg, lb, alpha))
        }
        _ => None,
    }
}
