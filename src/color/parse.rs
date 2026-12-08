use super::mix::parse_color_mix;
use super::spaces::{
    U8_MAX_F32, clamp_u8, hue_to_rgb, hwb_to_srgb, lab_to_linear_srgb, linear_to_rgba8,
    oklab_to_linear_srgb, srgb_comp_to_linear, xyz_d65_to_linear_srgb,
};
use super::{CssColor, Rgba8, lookup_named_color, split_once_top};

pub(super) fn parse_css_color_inner(raw: &str, current_color: Option<Rgba8>) -> Option<CssColor> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("currentcolor") {
        return Some(match current_color {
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
    if let Some(inner) = strip_fn(s, "rgb(").or_else(|| strip_fn(s, "rgba(")) {
        return parse_rgb_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "hsl(").or_else(|| strip_fn(s, "hsla(")) {
        return parse_hsl_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "hwb(") {
        return parse_hwb_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "lab(") {
        return parse_lab_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "lch(") {
        return parse_lch_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "oklab(") {
        return parse_oklab_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "oklch(") {
        return parse_oklch_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "color(") {
        return parse_color_fn_inner(inner).map(CssColor::Rgba);
    }
    if let Some(inner) = strip_fn(s, "color-mix(") {
        return parse_color_mix(inner, current_color);
    }
    lookup_named_color(s).map(CssColor::Rgba)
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

fn parse_alpha(tok: &str) -> Option<u8> {
    let t = tok.trim();
    if let Some(pct) = t.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        Some(clamp_u8((v * 0.01) * U8_MAX_F32))
    } else {
        let v: f32 = t.parse().ok()?;
        Some(clamp_u8(v * U8_MAX_F32))
    }
}

fn parse_rgb_channel(tok: &str) -> Option<u8> {
    let t = tok.trim();
    if let Some(pct) = t.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        Some(clamp_u8((v * 0.01) * U8_MAX_F32))
    } else {
        let v: f32 = t.parse().ok()?;
        Some(clamp_u8(v))
    }
}

fn split_comma_or_ws<const N: usize>(s: &str, comma: bool) -> ([&str; N], usize, bool) {
    let mut out = [""; N];
    let mut len = 0usize;
    if comma {
        for tok in s.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if len >= N {
                return (out, len, true);
            }
            out[len] = tok;
            len += 1;
        }
    } else {
        for tok in s.split_whitespace() {
            if len >= N {
                return (out, len, true);
            }
            out[len] = tok;
            len += 1;
        }
    }
    (out, len, false)
}

fn parse_rgb_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, _) = split_comma_or_ws::<4>(color_part, color_part.contains(','));
    if len < 3 {
        return None;
    }
    let r = parse_rgb_channel(parts[0])?;
    let g = parse_rgb_channel(parts[1])?;
    let b = parse_rgb_channel(parts[2])?;
    let a = if let Some(sa) = slash_alpha {
        parse_alpha(sa)?
    } else if len >= 4 {
        parse_alpha(parts[3])?
    } else {
        u8::MAX
    };
    Some(Rgba8::from_rgba(r, g, b, a))
}

fn parse_hue_deg(tok: &str) -> Option<f32> {
    let t = tok.trim();
    let deg = if let Some(v) = t.strip_suffix("deg") {
        v.trim().parse::<f32>().ok()?
    } else if let Some(v) = t.strip_suffix("turn") {
        v.trim().parse::<f32>().ok()? * 360.0
    } else if let Some(v) = t.strip_suffix("rad") {
        v.trim().parse::<f32>().ok()? * (180.0 / core::f32::consts::PI)
    } else if let Some(v) = t.strip_suffix("grad") {
        v.trim().parse::<f32>().ok()? * 0.9
    } else {
        t.parse::<f32>().ok()?
    };
    Some(deg.rem_euclid(360.0))
}

fn parse_hsl_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, _) = split_comma_or_ws::<4>(color_part, color_part.contains(','));
    if len < 3 {
        return None;
    }
    let h = parse_hue_deg(parts[0])? / 360.0;
    let s = (parts[1].trim_end_matches('%').parse::<f32>().ok()? * 0.01).clamp(0.0, 1.0);
    let l = (parts[2].trim_end_matches('%').parse::<f32>().ok()? * 0.01).clamp(0.0, 1.0);
    let a = if let Some(sa) = slash_alpha {
        parse_alpha(sa)?
    } else if len >= 4 {
        parse_alpha(parts[3])?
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

fn parse_pct_or_num(tok: &str, pct_scale: f32) -> Option<f32> {
    if tok.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    if let Some(p) = tok.strip_suffix('%') {
        p.parse::<f32>().ok().map(|v| v * 0.01 * pct_scale)
    } else {
        tok.parse::<f32>().ok()
    }
}

fn parse_hwb_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, overflow) = split_comma_or_ws::<3>(color_part, false);
    if overflow || len != 3 {
        return None;
    }
    let h = parse_hue_deg(parts[0])?;
    let w = parse_pct_or_num(parts[1], 1.0)?;
    let b = parse_pct_or_num(parts[2], 1.0)?;
    let a = match slash_alpha {
        Some(sa) => parse_alpha(sa)?,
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

fn parse_lab_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, overflow) = split_comma_or_ws::<3>(color_part, false);
    if overflow || len != 3 {
        return None;
    }
    let l = parse_pct_or_num(parts[0], 100.0)?;
    let a_val = parse_pct_or_num(parts[1], 125.0)?;
    let b_val = parse_pct_or_num(parts[2], 125.0)?;
    let alpha = slash_alpha.map_or(Some(u8::MAX), parse_alpha)?;
    let [lr, lg, lb] = lab_to_linear_srgb(l, a_val, b_val);
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_lch_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, overflow) = split_comma_or_ws::<3>(color_part, false);
    if overflow || len != 3 {
        return None;
    }
    let l = parse_pct_or_num(parts[0], 100.0)?;
    let c = parse_pct_or_num(parts[1], 150.0)?.max(0.0);
    let h_rad = parse_hue_deg(parts[2])?.to_radians();
    let alpha = slash_alpha.map_or(Some(u8::MAX), parse_alpha)?;
    let [lr, lg, lb] = lab_to_linear_srgb(l, c * h_rad.cos(), c * h_rad.sin());
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_oklab_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, overflow) = split_comma_or_ws::<3>(color_part, false);
    if overflow || len != 3 {
        return None;
    }
    let l = parse_pct_or_num(parts[0], 1.0)?;
    let a_val = parse_pct_or_num(parts[1], 0.4)?;
    let b_val = parse_pct_or_num(parts[2], 0.4)?;
    let alpha = slash_alpha.map_or(Some(u8::MAX), parse_alpha)?;
    let [lr, lg, lb] = oklab_to_linear_srgb(l, a_val, b_val);
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_oklch_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, overflow) = split_comma_or_ws::<3>(color_part, false);
    if overflow || len != 3 {
        return None;
    }
    let l_val = parse_pct_or_num(parts[0], 1.0)?;
    let c_val = parse_pct_or_num(parts[1], 0.4)?.max(0.0);
    let h_rad = parse_hue_deg(parts[2])?.to_radians();
    let alpha = slash_alpha.map_or(Some(u8::MAX), parse_alpha)?;
    let [lr, lg, lb] = oklab_to_linear_srgb(l_val, c_val * h_rad.cos(), c_val * h_rad.sin());
    Some(linear_to_rgba8(lr, lg, lb, alpha))
}

fn parse_color_fn_inner(inner: &str) -> Option<Rgba8> {
    let (color_part, slash_alpha) =
        split_once_top(inner, '/').map_or((inner, None), |(l, r)| (l, Some(r)));
    let (parts, len, overflow) = split_comma_or_ws::<4>(color_part, false);
    if overflow || len != 4 {
        return None;
    }
    let space = parts[0];
    let c0 = parse_pct_or_num(parts[1], 1.0)?;
    let c1 = parse_pct_or_num(parts[2], 1.0)?;
    let c2 = parse_pct_or_num(parts[3], 1.0)?;
    let alpha = slash_alpha.map_or(Some(u8::MAX), parse_alpha)?;
    if space.eq_ignore_ascii_case("srgb") {
        Some(Rgba8::from_rgba(
            clamp_u8(c0 * U8_MAX_F32),
            clamp_u8(c1 * U8_MAX_F32),
            clamp_u8(c2 * U8_MAX_F32),
            alpha,
        ))
    } else if space.eq_ignore_ascii_case("srgb-linear") {
        Some(linear_to_rgba8(c0, c1, c2, alpha))
    } else if space.eq_ignore_ascii_case("display-p3") {
        let r = srgb_comp_to_linear(c0);
        let g = srgb_comp_to_linear(c1);
        let b = srgb_comp_to_linear(c2);
        let lr = 1.224_940_2 * r - 0.224_940_18 * g;
        let lg = -0.042_056_95 * r + 1.042_057 * g;
        let lb = -0.019_637_55 * r - 0.078_636_04 * g + 1.098_273_6 * b;
        Some(linear_to_rgba8(lr, lg, lb, alpha))
    } else if space.eq_ignore_ascii_case("a98-rgb") {
        let lin = |v: f32| v.abs().powf(563.0 / 256.0).copysign(v);
        let (r, g, b) = (lin(c0), lin(c1), lin(c2));
        let lr = 1.398_359_2 * r - 0.398_359_2 * g;
        let lg = g;
        let lb = 0.042_938_3 * g + 0.957_061_7 * b;
        Some(linear_to_rgba8(lr, lg, lb, alpha))
    } else if space.eq_ignore_ascii_case("prophoto-rgb") {
        let lin = |v: f32| {
            if v.abs() <= 16.0 / 512.0 {
                v / 16.0
            } else {
                v.abs().powf(1.8).copysign(v)
            }
        };
        let (r, g, b) = (lin(c0), lin(c1), lin(c2));
        let lr = 2.034_369_5 * r - 0.727_634_67 * g - 0.306_734_83 * b;
        let lg = -0.228_827_3 * r + 1.231_729_8 * g - 0.002_902_5 * b;
        let lb = -0.008_558_4 * r - 0.015_327_3 * g + 1.023_885_7 * b;
        Some(linear_to_rgba8(lr, lg, lb, alpha))
    } else if space.eq_ignore_ascii_case("rec2020") {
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
    } else if space.eq_ignore_ascii_case("xyz") || space.eq_ignore_ascii_case("xyz-d65") {
        let [lr, lg, lb] = xyz_d65_to_linear_srgb(c0, c1, c2);
        Some(linear_to_rgba8(lr, lg, lb, alpha))
    } else if space.eq_ignore_ascii_case("xyz-d50") {
        let x65 = 0.955_473_4 * c0 - 0.023_098_54 * c1 + 0.063_259_31 * c2;
        let y65 = -0.028_369_71 * c0 + 1.009_995_5 * c1 + 0.021_041_4 * c2;
        let z65 = 0.012_314_01 * c0 - 0.020_507_696 * c1 + 1.330_365_9 * c2;
        let [lr, lg, lb] = xyz_d65_to_linear_srgb(x65, y65, z65);
        Some(linear_to_rgba8(lr, lg, lb, alpha))
    } else {
        None
    }
}
