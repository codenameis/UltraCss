use super::Rgba8;

pub(super) const U8_MAX_F32: f32 = 255.0;

pub(super) fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, U8_MAX_F32) as u8
}

pub(super) fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

pub(super) fn srgb_comp_to_linear(c: f32) -> f32 {
    let sign = if c < 0.0 { -1.0 } else { 1.0 };
    let ac = c.abs();
    if ac <= 0.04045 {
        c / 12.92
    } else {
        sign * ((ac + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn linear_to_srgb_comp(x: f32) -> f32 {
    let xc = x.clamp(0.0, 1.0);
    if xc <= 0.0031308 {
        12.92 * xc
    } else {
        1.055 * xc.powf(1.0 / 2.4) - 0.055
    }
}

pub(super) fn linear_to_rgba8(lr: f32, lg: f32, lb: f32, a: u8) -> Rgba8 {
    Rgba8::from_rgba(
        clamp_u8(linear_to_srgb_comp(lr) * U8_MAX_F32),
        clamp_u8(linear_to_srgb_comp(lg) * U8_MAX_F32),
        clamp_u8(linear_to_srgb_comp(lb) * U8_MAX_F32),
        a,
    )
}

pub(super) fn oklab_to_linear_srgb(l_val: f32, a_ok: f32, b_ok: f32) -> [f32; 3] {
    let l_ = l_val + 0.396_337_78 * a_ok + 0.215_803_76 * b_ok;
    let m_ = l_val - 0.105_561_346 * a_ok - 0.063_854_17 * b_ok;
    let s_ = l_val - 0.089_484_18 * a_ok - 1.291_485_5 * b_ok;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

pub(super) fn rgba8_to_oklab(c: Rgba8) -> [f32; 3] {
    let [r, g, b, _] = c.to_f32_rgba();
    let lr = srgb_comp_to_linear(r);
    let lg = srgb_comp_to_linear(g);
    let lb = srgb_comp_to_linear(b);
    let l = (0.412_221_46 * lr + 0.536_332_55 * lg + 0.051_445_995 * lb).cbrt();
    let m = (0.211_903_5 * lr + 0.680_699_5 * lg + 0.107_396_96 * lb).cbrt();
    let s = (0.088_302_46 * lr + 0.281_718_85 * lg + 0.629_978_7 * lb).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub(super) fn xyz_d65_to_linear_srgb(x: f32, y: f32, z: f32) -> [f32; 3] {
    [
        3.240_97 * x - 1.537_383_2 * y - 0.498_610_76 * z,
        -0.969_243_65 * x + 1.875_967_5 * y + 0.041_555_06 * z,
        0.055_630_08 * x - 0.203_976_96 * y + 1.056_971_5 * z,
    ]
}

pub(super) fn linear_srgb_to_xyz_d65(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        0.412_390_8 * r + 0.357_584_33 * g + 0.180_480_8 * b,
        0.212_639 * r + 0.715_168_65 * g + 0.072_192_31 * b,
        0.019_330_818 * r + 0.119_194_78 * g + 0.950_532_14 * b,
    ]
}

pub(super) fn lab_to_linear_srgb(l_star: f32, a_star: f32, b_star: f32) -> [f32; 3] {
    const KAPPA: f32 = 24389.0 / 27.0;
    const EPSILON: f32 = 216.0 / 24389.0;
    let fy = (l_star + 16.0) / 116.0;
    let fx = a_star / 500.0 + fy;
    let fz = fy - b_star / 200.0;
    let xr = {
        let f3 = fx * fx * fx;
        if f3 > EPSILON {
            f3
        } else {
            (116.0 * fx - 16.0) / KAPPA
        }
    };
    let yr = if l_star > KAPPA * EPSILON {
        ((l_star + 16.0) / 116.0).powi(3)
    } else {
        l_star / KAPPA
    };
    let zr = {
        let f3 = fz * fz * fz;
        if f3 > EPSILON {
            f3
        } else {
            (116.0 * fz - 16.0) / KAPPA
        }
    };
    // D50 reference white -> Bradford D50->D65 XYZ
    let x_d50 = xr * 0.964_295_7;
    let y_d50 = yr * 1.0;
    let z_d50 = zr * 0.825_104_6;
    let x65 = 0.955_473_4 * x_d50 - 0.023_098_54 * y_d50 + 0.063_259_31 * z_d50;
    let y65 = -0.028_369_71 * x_d50 + 1.009_995_5 * y_d50 + 0.021_041_4 * z_d50;
    let z65 = 0.012_314_01 * x_d50 - 0.020_507_696 * y_d50 + 1.330_365_9 * z_d50;
    xyz_d65_to_linear_srgb(x65, y65, z65)
}

pub(super) fn rgba8_to_lab(c: Rgba8) -> [f32; 3] {
    const KAPPA: f32 = 24389.0 / 27.0;
    const EPSILON: f32 = 216.0 / 24389.0;
    let [r, g, b, _] = c.to_f32_rgba();
    let [x65, y65, z65] = linear_srgb_to_xyz_d65(
        srgb_comp_to_linear(r),
        srgb_comp_to_linear(g),
        srgb_comp_to_linear(b),
    );
    let x50 = 1.047_929_8 * x65 + 0.022_946_793 * y65 - 0.050_192_23 * z65;
    let y50 = 0.029_627_815 * x65 + 0.990_434_5 * y65 - 0.017_073_825 * z65;
    let z50 = -0.009_243_058 * x65 + 0.015_055_144 * y65 + 0.751_874_3 * z65;
    let f = |v: f32| {
        if v > EPSILON {
            v.cbrt()
        } else {
            (KAPPA * v + 16.0) / 116.0
        }
    };
    let fx = f(x50 / 0.964_295_7);
    let fy = f(y50);
    let fz = f(z50 / 0.825_104_6);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

pub(super) fn hsl_to_srgb(h_deg: f32, s_frac: f32, l_frac: f32) -> [f32; 3] {
    let h = h_deg.rem_euclid(360.0) / 360.0;
    if s_frac == 0.0 {
        return [l_frac, l_frac, l_frac];
    }
    let q = if l_frac < 0.5 {
        l_frac * (1.0 + s_frac)
    } else {
        l_frac + s_frac - l_frac * s_frac
    };
    let p = 2.0 * l_frac - q;
    [
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    ]
}

pub(super) fn srgb_to_hsl(r: f32, g: f32, b: f32) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() <= 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    [h, s, l]
}

pub(super) fn hwb_to_srgb(h_deg: f32, w_frac: f32, b_frac: f32) -> [f32; 3] {
    let w = w_frac.max(0.0);
    let b = b_frac.max(0.0);
    if w + b >= 1.0 {
        let gray = w / (w + b);
        return [gray, gray, gray];
    }
    let rgb = hsl_to_srgb(h_deg, 1.0, 0.5);
    let scale = 1.0 - w - b;
    [
        rgb[0] * scale + w,
        rgb[1] * scale + w,
        rgb[2] * scale + w,
    ]
}
