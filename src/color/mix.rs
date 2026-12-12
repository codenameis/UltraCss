use super::parse::parse_css_color_inner;
use super::spaces::{
    U8_MAX_F32, a98_rgb_to_linear_srgb, clamp_u8, display_p3_to_linear_srgb, hsl_to_srgb,
    hwb_to_srgb, lab_to_linear_srgb, linear_srgb_to_a98_rgb, linear_srgb_to_display_p3,
    linear_srgb_to_prophoto_rgb, linear_srgb_to_rec2020, linear_srgb_to_xyz_d50,
    linear_srgb_to_xyz_d65, linear_to_rgba8, oklab_to_linear_srgb, prophoto_rgb_to_linear_srgb,
    rec2020_to_linear_srgb, rgba8_to_lab, rgba8_to_oklab, srgb_comp_to_linear, srgb_to_hsl,
    srgb_to_hwb, xyz_d50_to_linear_srgb, xyz_d65_to_linear_srgb,
};
use super::{ColorEvalContext, CssColor, Rgba8, split_top_level_commas};

const MIN_ALPHA_EPS: f32 = 1e-6;
const MIN_CHROMA_EPS: f32 = 1e-5;
const FULL_CIRCLE_DEG: f32 = 360.0;
const HALF_CIRCLE_DEG: f32 = 180.0;
const PCT_TO_FACTOR: f32 = 0.01;

#[derive(Clone, Copy)]
enum MixHueMethod {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

#[derive(Clone, Copy)]
enum MixSpace {
    Srgb,
    SrgbLinear,
    DisplayP3,
    A98Rgb,
    ProphotoRgb,
    Rec2020,
    XyzD50,
    XyzD65,
    Oklab,
    Oklch,
    Lab,
    Lch,
    Hsl,
    Hwb,
}

fn parse_mix_space(space_tok: &str) -> Option<MixSpace> {
    if space_tok.eq_ignore_ascii_case("srgb") {
        Some(MixSpace::Srgb)
    } else if space_tok.eq_ignore_ascii_case("srgb-linear") {
        Some(MixSpace::SrgbLinear)
    } else if space_tok.eq_ignore_ascii_case("display-p3") {
        Some(MixSpace::DisplayP3)
    } else if space_tok.eq_ignore_ascii_case("a98-rgb") {
        Some(MixSpace::A98Rgb)
    } else if space_tok.eq_ignore_ascii_case("prophoto-rgb") {
        Some(MixSpace::ProphotoRgb)
    } else if space_tok.eq_ignore_ascii_case("rec2020") {
        Some(MixSpace::Rec2020)
    } else if space_tok.eq_ignore_ascii_case("xyz-d50") {
        Some(MixSpace::XyzD50)
    } else if space_tok.eq_ignore_ascii_case("xyz") || space_tok.eq_ignore_ascii_case("xyz-d65") {
        Some(MixSpace::XyzD65)
    } else if space_tok.eq_ignore_ascii_case("oklab") {
        Some(MixSpace::Oklab)
    } else if space_tok.eq_ignore_ascii_case("oklch") {
        Some(MixSpace::Oklch)
    } else if space_tok.eq_ignore_ascii_case("lab") {
        Some(MixSpace::Lab)
    } else if space_tok.eq_ignore_ascii_case("lch") {
        Some(MixSpace::Lch)
    } else if space_tok.eq_ignore_ascii_case("hsl") {
        Some(MixSpace::Hsl)
    } else if space_tok.eq_ignore_ascii_case("hwb") {
        Some(MixSpace::Hwb)
    } else {
        None
    }
}

fn parse_hue_method(tok: Option<&str>) -> Option<MixHueMethod> {
    match tok {
        None => Some(MixHueMethod::Shorter),
        Some(m) if m.eq_ignore_ascii_case("shorter") => Some(MixHueMethod::Shorter),
        Some(m) if m.eq_ignore_ascii_case("longer") => Some(MixHueMethod::Longer),
        Some(m) if m.eq_ignore_ascii_case("increasing") => Some(MixHueMethod::Increasing),
        Some(m) if m.eq_ignore_ascii_case("decreasing") => Some(MixHueMethod::Decreasing),
        _ => None,
    }
}

fn interpolate_hue(h1: f32, h2: f32, w1: f32, w2: f32, method: MixHueMethod) -> f32 {
    let mut a = h1.rem_euclid(FULL_CIRCLE_DEG);
    let mut b = h2.rem_euclid(FULL_CIRCLE_DEG);
    let diff = b - a;
    match method {
        MixHueMethod::Shorter => {
            if diff > HALF_CIRCLE_DEG {
                a += FULL_CIRCLE_DEG;
            } else if diff < -HALF_CIRCLE_DEG {
                b += FULL_CIRCLE_DEG;
            }
        }
        MixHueMethod::Longer => {
            if diff > 0.0 && diff < HALF_CIRCLE_DEG {
                a += FULL_CIRCLE_DEG;
            } else if diff > -HALF_CIRCLE_DEG && diff <= 0.0 {
                b += FULL_CIRCLE_DEG;
            }
        }
        MixHueMethod::Increasing => {
            if b < a {
                b += FULL_CIRCLE_DEG;
            }
        }
        MixHueMethod::Decreasing => {
            if a < b {
                a += FULL_CIRCLE_DEG;
            }
        }
    }
    (a * w1 + b * w2).rem_euclid(FULL_CIRCLE_DEG)
}

#[inline]
fn interpolate_polar_hue(
    h1: f32,
    powerless1: bool,
    h2: f32,
    powerless2: bool,
    w1: f32,
    w2: f32,
    method: MixHueMethod,
) -> f32 {
    match (powerless1, powerless2) {
        (true, true) => 0.0,
        (true, false) => h2.rem_euclid(FULL_CIRCLE_DEG),
        (false, true) => h1.rem_euclid(FULL_CIRCLE_DEG),
        (false, false) => interpolate_hue(h1, h2, w1, w2, method),
    }
}

#[inline]
fn mix_premul_triplets(
    c1: [f32; 3],
    c2: [f32; 3],
    a1: f32,
    a2: f32,
    w1: f32,
    w2: f32,
    norm: f32,
) -> [f32; 3] {
    [
        (c1[0] * a1 * w1 + c2[0] * a2 * w2) * norm,
        (c1[1] * a1 * w1 + c2[1] * a2 * w2) * norm,
        (c1[2] * a1 * w1 + c2[2] * a2 * w2) * norm,
    ]
}

/// Evaluates `color-mix(in <space> [<hue-method>], c1 [p1], c2 [p2])` with premultiplied alpha.
pub(super) fn parse_color_mix(
    inner: &str,
    ctx: ColorEvalContext,
    depth: usize,
) -> Option<CssColor> {
    let args = split_top_level_commas(inner);
    if args.len() != 3 {
        return None;
    }
    let mut space_iter = args[0].split_whitespace();
    if !space_iter
        .next()
        .is_some_and(|kw| kw.eq_ignore_ascii_case("in"))
    {
        return None;
    }
    let space = parse_mix_space(space_iter.next()?)?;
    let hue_tok = space_iter.next();
    if hue_tok.is_some()
        && !matches!(
            space,
            MixSpace::Oklch | MixSpace::Lch | MixSpace::Hsl | MixSpace::Hwb
        )
    {
        return None;
    }
    let hue_method = parse_hue_method(hue_tok)?;
    if hue_tok.is_some()
        && !space_iter
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case("hue"))
    {
        return None;
    }
    if space_iter.next().is_some() {
        return None;
    }

    let (c1, p1) = parse_mix_stop(args[1], ctx, depth + 1)?;
    let (c2, p2) = parse_mix_stop(args[2], ctx, depth + 1)?;

    let (w1, w2, alpha_mult) = match (p1, p2) {
        (None, None) => (0.5, 0.5, 1.0),
        (Some(a), None) => (a, (1.0 - a).max(0.0), 1.0),
        (None, Some(b)) => ((1.0 - b).max(0.0), b, 1.0),
        (Some(a), Some(b)) => {
            let sum = a + b;
            if sum <= 0.0 {
                return None;
            }
            if sum < 1.0 {
                (a / sum, b / sum, sum)
            } else {
                (a / sum, b / sum, 1.0)
            }
        }
    };

    let col1 = c1.resolve(ctx.current_color.unwrap_or(Rgba8::BLACK));
    let col2 = c2.resolve(ctx.current_color.unwrap_or(Rgba8::BLACK));
    let [r1, g1, b1, a1] = col1.to_f32_rgba();
    let [r2, g2, b2, a2] = col2.to_f32_rgba();
    let out_a = (a1 * w1 + a2 * w2) * alpha_mult;
    if out_a <= MIN_ALPHA_EPS {
        return Some(CssColor::Rgba(Rgba8::TRANSPARENT));
    }
    let norm = alpha_mult / out_a;
    let out_a_u8 = clamp_u8(out_a * U8_MAX_F32);

    let lin1 = [
        srgb_comp_to_linear(r1),
        srgb_comp_to_linear(g1),
        srgb_comp_to_linear(b1),
    ];
    let lin2 = [
        srgb_comp_to_linear(r2),
        srgb_comp_to_linear(g2),
        srgb_comp_to_linear(b2),
    ];

    let mix_lin = match space {
        MixSpace::Srgb => {
            let s = mix_premul_triplets([r1, g1, b1], [r2, g2, b2], a1, a2, w1, w2, norm);
            return Some(CssColor::Rgba(Rgba8::from_rgba(
                clamp_u8(s[0] * U8_MAX_F32),
                clamp_u8(s[1] * U8_MAX_F32),
                clamp_u8(s[2] * U8_MAX_F32),
                out_a_u8,
            )));
        }
        MixSpace::SrgbLinear => mix_premul_triplets(lin1, lin2, a1, a2, w1, w2, norm),
        MixSpace::DisplayP3 => {
            let m = mix_premul_triplets(
                linear_srgb_to_display_p3(lin1[0], lin1[1], lin1[2]),
                linear_srgb_to_display_p3(lin2[0], lin2[1], lin2[2]),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            display_p3_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::A98Rgb => {
            let m = mix_premul_triplets(
                linear_srgb_to_a98_rgb(lin1[0], lin1[1], lin1[2]),
                linear_srgb_to_a98_rgb(lin2[0], lin2[1], lin2[2]),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            a98_rgb_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::ProphotoRgb => {
            let m = mix_premul_triplets(
                linear_srgb_to_prophoto_rgb(lin1[0], lin1[1], lin1[2]),
                linear_srgb_to_prophoto_rgb(lin2[0], lin2[1], lin2[2]),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            prophoto_rgb_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::Rec2020 => {
            let m = mix_premul_triplets(
                linear_srgb_to_rec2020(lin1[0], lin1[1], lin1[2]),
                linear_srgb_to_rec2020(lin2[0], lin2[1], lin2[2]),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            rec2020_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::XyzD50 => {
            let m = mix_premul_triplets(
                linear_srgb_to_xyz_d50(lin1[0], lin1[1], lin1[2]),
                linear_srgb_to_xyz_d50(lin2[0], lin2[1], lin2[2]),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            xyz_d50_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::XyzD65 => {
            let m = mix_premul_triplets(
                linear_srgb_to_xyz_d65(lin1[0], lin1[1], lin1[2]),
                linear_srgb_to_xyz_d65(lin2[0], lin2[1], lin2[2]),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            xyz_d65_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::Oklab => {
            let m = mix_premul_triplets(
                rgba8_to_oklab(col1),
                rgba8_to_oklab(col2),
                a1,
                a2,
                w1,
                w2,
                norm,
            );
            oklab_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::Oklch => {
            let o1 = rgba8_to_oklab(col1);
            let o2 = rgba8_to_oklab(col2);
            let c1 = (o1[1] * o1[1] + o1[2] * o1[2]).sqrt();
            let c2 = (o2[1] * o2[1] + o2[2] * o2[2]).sqrt();
            let h = interpolate_polar_hue(
                o1[2].atan2(o1[1]).to_degrees(),
                a1 <= MIN_ALPHA_EPS || c1 <= MIN_CHROMA_EPS,
                o2[2].atan2(o2[1]).to_degrees(),
                a2 <= MIN_ALPHA_EPS || c2 <= MIN_CHROMA_EPS,
                w1,
                w2,
                hue_method,
            )
            .to_radians();
            let l = (o1[0] * a1 * w1 + o2[0] * a2 * w2) * norm;
            let c = (c1 * a1 * w1 + c2 * a2 * w2) * norm;
            oklab_to_linear_srgb(l, c * h.cos(), c * h.sin())
        }
        MixSpace::Lab => {
            let m =
                mix_premul_triplets(rgba8_to_lab(col1), rgba8_to_lab(col2), a1, a2, w1, w2, norm);
            lab_to_linear_srgb(m[0], m[1], m[2])
        }
        MixSpace::Lch => {
            let l1 = rgba8_to_lab(col1);
            let l2 = rgba8_to_lab(col2);
            let c1 = (l1[1] * l1[1] + l1[2] * l1[2]).sqrt();
            let c2 = (l2[1] * l2[1] + l2[2] * l2[2]).sqrt();
            let h = interpolate_polar_hue(
                l1[2].atan2(l1[1]).to_degrees(),
                a1 <= MIN_ALPHA_EPS || c1 <= MIN_CHROMA_EPS,
                l2[2].atan2(l2[1]).to_degrees(),
                a2 <= MIN_ALPHA_EPS || c2 <= MIN_CHROMA_EPS,
                w1,
                w2,
                hue_method,
            )
            .to_radians();
            let l = (l1[0] * a1 * w1 + l2[0] * a2 * w2) * norm;
            let c = (c1 * a1 * w1 + c2 * a2 * w2) * norm;
            lab_to_linear_srgb(l, c * h.cos(), c * h.sin())
        }
        MixSpace::Hsl => {
            let hsl1 = srgb_to_hsl(r1, g1, b1);
            let hsl2 = srgb_to_hsl(r2, g2, b2);
            let h = interpolate_polar_hue(
                hsl1[0],
                a1 <= MIN_ALPHA_EPS || hsl1[1] <= MIN_CHROMA_EPS,
                hsl2[0],
                a2 <= MIN_ALPHA_EPS || hsl2[1] <= MIN_CHROMA_EPS,
                w1,
                w2,
                hue_method,
            );
            let s = (hsl1[1] * a1 * w1 + hsl2[1] * a2 * w2) * norm;
            let l = (hsl1[2] * a1 * w1 + hsl2[2] * a2 * w2) * norm;
            let [sr, sg, sb] = hsl_to_srgb(h, s, l);
            return Some(CssColor::Rgba(Rgba8::from_rgba(
                clamp_u8(sr * U8_MAX_F32),
                clamp_u8(sg * U8_MAX_F32),
                clamp_u8(sb * U8_MAX_F32),
                out_a_u8,
            )));
        }
        MixSpace::Hwb => {
            let hwb1 = srgb_to_hwb(r1, g1, b1);
            let hwb2 = srgb_to_hwb(r2, g2, b2);
            let h = interpolate_polar_hue(
                hwb1[0],
                a1 <= MIN_ALPHA_EPS || (hwb1[1] + hwb1[2]) >= 1.0 - MIN_CHROMA_EPS,
                hwb2[0],
                a2 <= MIN_ALPHA_EPS || (hwb2[1] + hwb2[2]) >= 1.0 - MIN_CHROMA_EPS,
                w1,
                w2,
                hue_method,
            );
            let w = (hwb1[1] * a1 * w1 + hwb2[1] * a2 * w2) * norm;
            let b = (hwb1[2] * a1 * w1 + hwb2[2] * a2 * w2) * norm;
            let [sr, sg, sb] = hwb_to_srgb(h, w, b);
            return Some(CssColor::Rgba(Rgba8::from_rgba(
                clamp_u8(sr * U8_MAX_F32),
                clamp_u8(sg * U8_MAX_F32),
                clamp_u8(sb * U8_MAX_F32),
                out_a_u8,
            )));
        }
    };

    Some(CssColor::Rgba(linear_to_rgba8(
        mix_lin[0], mix_lin[1], mix_lin[2], out_a_u8,
    )))
}

fn parse_stop_pct(tok: &str) -> Option<f32> {
    let pct_str = tok.strip_suffix('%')?;
    let pct: f32 = pct_str.parse().ok()?;
    (pct.is_finite() && (0.0..=100.0).contains(&pct)).then_some(pct * PCT_TO_FACTOR)
}

fn parse_mix_stop(
    stop: &str,
    ctx: ColorEvalContext,
    depth: usize,
) -> Option<(CssColor, Option<f32>)> {
    let trimmed = stop.trim();
    let mut depth_p = 0usize;
    let mut last_ws = None;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '(' => depth_p += 1,
            ')' => depth_p = depth_p.saturating_sub(1),
            c if c.is_ascii_whitespace() && depth_p == 0 => last_ws = Some(idx),
            _ => {}
        }
    }
    if let Some(ws) = last_ws {
        let head = trimmed.get(..ws)?.trim();
        let tail = trimmed.get(ws..)?.trim();
        if let Some(factor) = parse_stop_pct(tail) {
            return Some((parse_css_color_inner(head, ctx, depth)?, Some(factor)));
        }
        if let Some(factor) = parse_stop_pct(head) {
            return Some((parse_css_color_inner(tail, ctx, depth)?, Some(factor)));
        }
    }
    Some((parse_css_color_inner(trimmed, ctx, depth)?, None))
}
