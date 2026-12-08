use super::parse::parse_css_color_inner;
use super::spaces::{
    U8_MAX_F32, clamp_u8, hsl_to_srgb, lab_to_linear_srgb, linear_to_rgba8, oklab_to_linear_srgb,
    rgba8_to_lab, rgba8_to_oklab, srgb_comp_to_linear, srgb_to_hsl,
};
use super::{CssColor, Rgba8};

#[derive(Clone, Copy)]
enum MixHueMethod {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

fn interpolate_hue(h1: f32, h2: f32, w1: f32, w2: f32, method: MixHueMethod) -> f32 {
    let mut a = h1.rem_euclid(360.0);
    let mut b = h2.rem_euclid(360.0);
    let diff = b - a;
    match method {
        MixHueMethod::Shorter => {
            if diff > 180.0 {
                a += 360.0;
            } else if diff < -180.0 {
                b += 360.0;
            }
        }
        MixHueMethod::Longer => {
            if diff > 0.0 && diff < 180.0 {
                a += 360.0;
            } else if diff > -180.0 && diff <= 0.0 {
                b += 360.0;
            }
        }
        MixHueMethod::Increasing => {
            if b < a {
                b += 360.0;
            }
        }
        MixHueMethod::Decreasing => {
            if a < b {
                a += 360.0;
            }
        }
    }
    (a * w1 + b * w2).rem_euclid(360.0)
}

fn split_mix_args(s: &str) -> Option<[&str; 3]> {
    let mut out = [""; 3];
    let mut len = 0usize;
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                if len >= 3 {
                    return None;
                }
                out[len] = s.get(start..idx)?.trim();
                len += 1;
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = s.get(start..)?.trim();
    if !tail.is_empty() {
        if len >= 3 {
            return None;
        }
        out[len] = tail;
        len += 1;
    }
    (len == 3).then_some(out)
}

/// Evaluates `color-mix(in <space> [<hue-method>], c1 [p1], c2 [p2])`.
pub(super) fn parse_color_mix(inner: &str, current_color: Option<Rgba8>) -> Option<CssColor> {
    let args = split_mix_args(inner)?;
    let mut space_iter = args[0].split_whitespace();
    let in_kw = space_iter.next()?;
    if !in_kw.eq_ignore_ascii_case("in") {
        return None;
    }
    let space = space_iter.next()?;
    let hue_method = match space_iter.next() {
        None => MixHueMethod::Shorter,
        Some(h) if h.eq_ignore_ascii_case("shorter") => MixHueMethod::Shorter,
        Some(h) if h.eq_ignore_ascii_case("longer") => MixHueMethod::Longer,
        Some(h) if h.eq_ignore_ascii_case("increasing") => MixHueMethod::Increasing,
        Some(h) if h.eq_ignore_ascii_case("decreasing") => MixHueMethod::Decreasing,
        _ => return None,
    };
    let (c1, p1) = parse_mix_stop(args[1], current_color)?;
    let (c2, p2) = parse_mix_stop(args[2], current_color)?;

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

    let col1 = c1.resolve(current_color.unwrap_or(Rgba8::BLACK));
    let col2 = c2.resolve(current_color.unwrap_or(Rgba8::BLACK));

    let [r1, g1, b1, a1] = col1.to_f32_rgba();
    let [r2, g2, b2, a2] = col2.to_f32_rgba();
    let out_a = (a1 * w1 + a2 * w2) * alpha_mult;
    if out_a <= 1e-6 {
        return Some(CssColor::Rgba(Rgba8::TRANSPARENT));
    }

    let mix_lin = if space.eq_ignore_ascii_case("srgb") {
        let norm = alpha_mult / out_a;
        let sr = (r1 * a1 * w1 + r2 * a2 * w2) * norm;
        let sg = (g1 * a1 * w1 + g2 * a2 * w2) * norm;
        let sb = (b1 * a1 * w1 + b2 * a2 * w2) * norm;
        return Some(CssColor::Rgba(Rgba8::from_rgba(
            clamp_u8(sr * U8_MAX_F32),
            clamp_u8(sg * U8_MAX_F32),
            clamp_u8(sb * U8_MAX_F32),
            clamp_u8(out_a * U8_MAX_F32),
        )));
    } else if space.eq_ignore_ascii_case("srgb-linear")
        || space.eq_ignore_ascii_case("display-p3")
        || space.eq_ignore_ascii_case("a98-rgb")
        || space.eq_ignore_ascii_case("prophoto-rgb")
        || space.eq_ignore_ascii_case("rec2020")
        || space.eq_ignore_ascii_case("xyz")
        || space.eq_ignore_ascii_case("xyz-d50")
        || space.eq_ignore_ascii_case("xyz-d65")
    {
        let norm = alpha_mult / out_a;
        let lr = (srgb_comp_to_linear(r1) * a1 * w1 + srgb_comp_to_linear(r2) * a2 * w2) * norm;
        let lg = (srgb_comp_to_linear(g1) * a1 * w1 + srgb_comp_to_linear(g2) * a2 * w2) * norm;
        let lb = (srgb_comp_to_linear(b1) * a1 * w1 + srgb_comp_to_linear(b2) * a2 * w2) * norm;
        [lr, lg, lb]
    } else if space.eq_ignore_ascii_case("oklab") {
        let o1 = rgba8_to_oklab(col1);
        let o2 = rgba8_to_oklab(col2);
        let l = o1[0] * w1 + o2[0] * w2;
        let a = o1[1] * w1 + o2[1] * w2;
        let b = o1[2] * w1 + o2[2] * w2;
        oklab_to_linear_srgb(l, a, b)
    } else if space.eq_ignore_ascii_case("oklch") {
        let o1 = rgba8_to_oklab(col1);
        let o2 = rgba8_to_oklab(col2);
        let c1 = (o1[1] * o1[1] + o1[2] * o1[2]).sqrt();
        let c2 = (o2[1] * o2[1] + o2[2] * o2[2]).sqrt();
        let h1 = o1[2].atan2(o1[1]).to_degrees();
        let h2 = o2[2].atan2(o2[1]).to_degrees();
        let l = o1[0] * w1 + o2[0] * w2;
        let c = c1 * w1 + c2 * w2;
        let h = interpolate_hue(h1, h2, w1, w2, hue_method).to_radians();
        oklab_to_linear_srgb(l, c * h.cos(), c * h.sin())
    } else if space.eq_ignore_ascii_case("lab") {
        let l1 = rgba8_to_lab(col1);
        let l2 = rgba8_to_lab(col2);
        lab_to_linear_srgb(
            l1[0] * w1 + l2[0] * w2,
            l1[1] * w1 + l2[1] * w2,
            l1[2] * w1 + l2[2] * w2,
        )
    } else if space.eq_ignore_ascii_case("lch") {
        let l1 = rgba8_to_lab(col1);
        let l2 = rgba8_to_lab(col2);
        let c1 = (l1[1] * l1[1] + l1[2] * l1[2]).sqrt();
        let c2 = (l2[1] * l2[1] + l2[2] * l2[2]).sqrt();
        let h = interpolate_hue(
            l1[2].atan2(l1[1]).to_degrees(),
            l2[2].atan2(l2[1]).to_degrees(),
            w1,
            w2,
            hue_method,
        )
        .to_radians();
        let c = c1 * w1 + c2 * w2;
        lab_to_linear_srgb(l1[0] * w1 + l2[0] * w2, c * h.cos(), c * h.sin())
    } else if space.eq_ignore_ascii_case("hsl") || space.eq_ignore_ascii_case("hwb") {
        let hsl1 = srgb_to_hsl(r1, g1, b1);
        let hsl2 = srgb_to_hsl(r2, g2, b2);
        let h = interpolate_hue(hsl1[0], hsl2[0], w1, w2, hue_method);
        let s = hsl1[1] * w1 + hsl2[1] * w2;
        let l = hsl1[2] * w1 + hsl2[2] * w2;
        let [sr, sg, sb] = hsl_to_srgb(h, s, l);
        return Some(CssColor::Rgba(Rgba8::from_rgba(
            clamp_u8(sr * U8_MAX_F32),
            clamp_u8(sg * U8_MAX_F32),
            clamp_u8(sb * U8_MAX_F32),
            clamp_u8(out_a * U8_MAX_F32),
        )));
    } else {
        return None;
    };

    Some(CssColor::Rgba(linear_to_rgba8(
        mix_lin[0],
        mix_lin[1],
        mix_lin[2],
        clamp_u8(out_a * U8_MAX_F32),
    )))
}

fn parse_mix_stop(stop: &str, current_color: Option<Rgba8>) -> Option<(CssColor, Option<f32>)> {
    let trimmed = stop.trim();
    let mut depth = 0usize;
    let mut last_ws = None;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c.is_ascii_whitespace() && depth == 0 => last_ws = Some(idx),
            _ => {}
        }
    }
    if let Some(ws) = last_ws {
        let tail = trimmed.get(ws..)?.trim();
        if let Some(pct_str) = tail.strip_suffix('%')
            && let Ok(pct) = pct_str.trim().parse::<f32>()
        {
            let head = trimmed.get(..ws)?.trim();
            return Some((
                parse_css_color_inner(head, current_color)?,
                Some((pct * 0.01).clamp(0.0, 1.0)),
            ));
        }
    }
    Some((parse_css_color_inner(trimmed, current_color)?, None))
}
