use crate::calc::{CalcContext, convert_length_unit};
use crate::values::split_number_unit;

const DPI_PER_INCH: f32 = 96.0;
const CM_PER_INCH: f32 = 2.54;

/// CSS Media Level 5 `prefers-contrast` user preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum PrefersContrast {
    #[default]
    NoPreference = 0,
    More = 1,
    Less = 2,
    Custom = 3,
}

/// CSS Media Level 4 `color-gamut` capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ColorGamut {
    #[default]
    Srgb = 0,
    P3 = 1,
    Rec2020 = 2,
}

/// CSS Media Type targeted by a rendering environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MediaType {
    #[default]
    Screen = 0,
    Print = 1,
    All = 2,
}

/// Viewport & environment preferences used to evaluate Media Queries Level 4 rules.
#[derive(Clone, Copy, Debug)]
pub struct MediaEnv {
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub prefers_dark: bool,
    pub prefers_reduced_motion: bool,
    pub media_type: MediaType,
    pub device_pixel_ratio: f32,
    pub hover_capable: bool,
    pub pointer_fine: bool,
    pub prefers_contrast: PrefersContrast,
    pub forced_colors: bool,
    pub color_gamut: ColorGamut,
}

impl Default for MediaEnv {
    fn default() -> Self {
        Self {
            viewport_w: 1280.0,
            viewport_h: 800.0,
            prefers_dark: false,
            prefers_reduced_motion: false,
            media_type: MediaType::Screen,
            device_pixel_ratio: 1.0,
            hover_capable: true,
            pointer_fine: true,
            prefers_contrast: PrefersContrast::NoPreference,
            forced_colors: false,
            color_gamut: ColorGamut::Srgb,
        }
    }
}

impl MediaEnv {
    /// Convenience constructor setting viewport size and dark-mode preference with desktop defaults.
    pub fn with_dark(viewport_w: f32, viewport_h: f32, prefers_dark: bool) -> Self {
        Self {
            viewport_w,
            viewport_h,
            prefers_dark,
            ..Self::default()
        }
    }
}

const INLINE_MEDIA_WORDS: usize = 4;
const INLINE_MEDIA_CAP: usize = INLINE_MEDIA_WORDS * 64;

/// Single `@media` query entry optionally chained to an enclosing `@media` parent for AND composition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaQueryEntry {
    pub query: String,
    pub parent: Option<u16>,
}

/// Pre-evaluated per-query truth table for O(1) `@media` checks inside a cascade pass.
/// Stores up to 256 media queries inline with zero heap allocations.
#[derive(Clone, Debug, Default)]
pub struct MediaActiveMask {
    inline_bits: [u64; INLINE_MEDIA_WORDS],
    overflow: Vec<u64>,
    len: usize,
}

impl MediaActiveMask {
    /// Evaluates every stored media query string once against `env`.
    pub fn evaluate(queries: &[String], env: &MediaEnv) -> Self {
        let len = queries.len();
        let mut mask = Self::with_len(len);
        for (i, q) in queries.iter().enumerate() {
            if eval_media_query(q, env) {
                mask.set_bit(i);
            }
        }
        mask
    }

    /// Evaluates chained [`MediaQueryEntry`] items in topological parent-first order with exact AND semantics.
    pub fn evaluate_entries(entries: &[MediaQueryEntry], env: &MediaEnv) -> Self {
        let len = entries.len();
        let mut mask = Self::with_len(len);
        for (i, entry) in entries.iter().enumerate() {
            let parent_ok = entry.parent.is_none_or(|p| mask.is_active(Some(p)));
            if parent_ok && eval_media_query(&entry.query, env) {
                mask.set_bit(i);
            }
        }
        mask
    }

    fn with_len(len: usize) -> Self {
        let overflow_words = len.saturating_sub(INLINE_MEDIA_CAP).div_ceil(64);
        let overflow = if overflow_words > 0 {
            vec![0u64; overflow_words]
        } else {
            Vec::new()
        };
        Self {
            inline_bits: [0u64; INLINE_MEDIA_WORDS],
            overflow,
            len,
        }
    }

    #[inline]
    fn set_bit(&mut self, i: usize) {
        let word = i >> 6;
        let bit = 1u64 << (i & 63);
        if word < INLINE_MEDIA_WORDS {
            self.inline_bits[word] |= bit;
        } else if let Some(slot) = self.overflow.get_mut(word - INLINE_MEDIA_WORDS) {
            *slot |= bit;
        }
    }

    #[inline(always)]
    pub fn is_active(&self, media_idx: Option<u16>) -> bool {
        let Some(idx) = media_idx else {
            return true;
        };
        let i = idx as usize;
        if i >= self.len {
            return true;
        }
        let word = i >> 6;
        let bit = 1u64 << (i & 63);
        if word < INLINE_MEDIA_WORDS {
            (self.inline_bits[word] & bit) != 0
        } else {
            self.overflow
                .get(word - INLINE_MEDIA_WORDS)
                .is_none_or(|w| (*w & bit) != 0)
        }
    }
}

/// Evaluates CSS Media Queries Level 4 query lists (comma OR, `not`/`only`/`and`, range syntax)
/// with zero heap allocations.
pub fn eval_media_query(query: &str, env: &MediaEnv) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let bytes = trimmed.as_bytes();
    let mut depth = 0usize;
    let mut quote = 0u8;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == quote {
                quote = 0;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = b,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    if let Some(chunk) = trimmed.get(start..i)
                        && eval_single_media_query(chunk, env)
                    {
                        return true;
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(trimmed, i)
        } else {
            1
        };
    }
    trimmed
        .get(start..)
        .is_some_and(|chunk| eval_single_media_query(chunk, env))
}

fn eval_single_media_query(raw: &str, env: &MediaEnv) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return true;
    }
    let (first, mut rest) = next_and_term(s);
    if first.is_empty() {
        return false;
    }
    let mut negate = false;
    let media_part_consumed = if let Some(after_not) = strip_leading_kw_ci(first, "not") {
        negate = true;
        let t = after_not.trim();
        if t.starts_with('(') {
            eval_media_feature(t, env)
        } else {
            check_media_type(t, env.media_type)
        }
    } else if let Some(after_only) = strip_leading_kw_ci(first, "only") {
        check_media_type(after_only.trim(), env.media_type)
    } else if !first.starts_with('(') {
        check_media_type(first, env.media_type)
    } else {
        if !eval_media_feature(first, env) {
            return negate;
        }
        while !rest.is_empty() {
            let (cond, next) = next_and_term(rest);
            rest = next;
            if !cond.is_empty() && !eval_media_feature(cond, env) {
                return negate;
            }
        }
        return !negate;
    };

    if !media_part_consumed {
        return negate;
    }
    while !rest.is_empty() {
        let (cond, next) = next_and_term(rest);
        rest = next;
        if !cond.is_empty() && !eval_media_feature(cond, env) {
            return negate;
        }
    }
    !negate
}

#[inline]
fn strip_leading_kw_ci<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let trimmed = s.trim();
    if trimmed.len() <= kw.len() {
        return None;
    }
    let prefix = trimmed.get(..kw.len())?;
    let next = trimmed.as_bytes()[kw.len()];
    if prefix.eq_ignore_ascii_case(kw) && next.is_ascii_whitespace() {
        trimmed.get(kw.len()..)
    } else {
        None
    }
}

fn check_media_type(tok: &str, active: MediaType) -> bool {
    let t = tok.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("all") {
        true
    } else if t.eq_ignore_ascii_case("screen") {
        matches!(active, MediaType::Screen | MediaType::All)
    } else if t.eq_ignore_ascii_case("print") {
        matches!(active, MediaType::Print | MediaType::All)
    } else {
        false
    }
}

fn next_and_term(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && i + 4 <= bytes.len() => {
                let is_and_before =
                    i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')';
                let seg = bytes.get(i..i + 3).unwrap_or(&[]);
                let after = bytes.get(i + 3).copied().unwrap_or(0);
                if is_and_before
                    && seg.eq_ignore_ascii_case(b"and")
                    && (after.is_ascii_whitespace() || after == b'(')
                {
                    let head = s.get(..i).unwrap_or("").trim();
                    let tail = s.get(i + 3..).unwrap_or("").trim();
                    if !head.is_empty() {
                        return (head, tail);
                    }
                    return next_and_term(tail);
                }
            }
            _ => {}
        }
        i += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(s, i)
        } else {
            1
        };
    }
    (s.trim(), "")
}

fn eval_media_feature(raw: &str, env: &MediaEnv) -> bool {
    let mut inner = raw.trim();
    if let Some(stripped) = inner.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        inner = stripped.trim();
    }
    if let Some(rest) = strip_leading_kw_ci(inner, "not") {
        return !eval_media_feature(rest, env);
    }
    if let Some((feat, val)) = inner.split_once(':') {
        return eval_colon_feature(feat.trim(), val.trim(), env);
    }
    if inner.contains('<') || inner.contains('>') || inner.contains('=') {
        return eval_range_feature(inner, env);
    }
    if inner.eq_ignore_ascii_case("hover") {
        env.hover_capable
    } else if inner.eq_ignore_ascii_case("pointer") {
        env.pointer_fine
    } else if inner.eq_ignore_ascii_case("prefers-contrast") {
        env.prefers_contrast != PrefersContrast::NoPreference
    } else if inner.eq_ignore_ascii_case("forced-colors") {
        env.forced_colors
    } else {
        inner.eq_ignore_ascii_case("prefers-color-scheme")
            || inner.eq_ignore_ascii_case("color")
            || inner.eq_ignore_ascii_case("color-gamut")
    }
}

fn eval_colon_feature(feat_raw: &str, val_raw: &str, env: &MediaEnv) -> bool {
    let feat = feat_raw.trim();
    let val = val_raw.trim();
    let ctx = CalcContext {
        viewport_w: env.viewport_w,
        viewport_h: env.viewport_h,
        ..CalcContext::default()
    };
    if feat.eq_ignore_ascii_case("min-width") {
        parse_len_px(val, &ctx).is_some_and(|px| env.viewport_w >= px)
    } else if feat.eq_ignore_ascii_case("max-width") {
        parse_len_px(val, &ctx).is_some_and(|px| env.viewport_w <= px)
    } else if feat.eq_ignore_ascii_case("width") {
        parse_len_px(val, &ctx).is_some_and(|px| (env.viewport_w - px).abs() < 0.5)
    } else if feat.eq_ignore_ascii_case("min-height") {
        parse_len_px(val, &ctx).is_some_and(|px| env.viewport_h >= px)
    } else if feat.eq_ignore_ascii_case("max-height") {
        parse_len_px(val, &ctx).is_some_and(|px| env.viewport_h <= px)
    } else if feat.eq_ignore_ascii_case("height") {
        parse_len_px(val, &ctx).is_some_and(|px| (env.viewport_h - px).abs() < 0.5)
    } else if feat.eq_ignore_ascii_case("prefers-color-scheme") {
        if val.eq_ignore_ascii_case("dark") {
            env.prefers_dark
        } else if val.eq_ignore_ascii_case("light") {
            !env.prefers_dark
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("prefers-reduced-motion") {
        if val.eq_ignore_ascii_case("reduce") {
            env.prefers_reduced_motion
        } else if val.eq_ignore_ascii_case("no-preference") {
            !env.prefers_reduced_motion
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("orientation") {
        if val.eq_ignore_ascii_case("portrait") {
            env.viewport_h >= env.viewport_w
        } else if val.eq_ignore_ascii_case("landscape") {
            env.viewport_w > env.viewport_h
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("aspect-ratio") {
        parse_aspect(val).is_some_and(|r| (viewport_aspect(env) - r).abs() <= 1e-3)
    } else if feat.eq_ignore_ascii_case("min-aspect-ratio") {
        parse_aspect(val).is_some_and(|r| viewport_aspect(env) >= r)
    } else if feat.eq_ignore_ascii_case("max-aspect-ratio") {
        parse_aspect(val).is_some_and(|r| viewport_aspect(env) <= r)
    } else if feat.eq_ignore_ascii_case("hover") {
        if val.eq_ignore_ascii_case("hover") {
            env.hover_capable
        } else if val.eq_ignore_ascii_case("none") {
            !env.hover_capable
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("pointer") {
        if val.eq_ignore_ascii_case("fine") {
            env.pointer_fine
        } else if val.eq_ignore_ascii_case("coarse") {
            !env.pointer_fine && env.hover_capable
        } else if val.eq_ignore_ascii_case("none") {
            !env.pointer_fine && !env.hover_capable
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("resolution") {
        parse_dppx(val).is_some_and(|d| (env.device_pixel_ratio - d).abs() < 1e-2)
    } else if feat.eq_ignore_ascii_case("min-resolution") {
        parse_dppx(val).is_some_and(|d| env.device_pixel_ratio >= d)
    } else if feat.eq_ignore_ascii_case("max-resolution") {
        parse_dppx(val).is_some_and(|d| env.device_pixel_ratio <= d)
    } else if feat.eq_ignore_ascii_case("prefers-contrast") {
        if val.eq_ignore_ascii_case("no-preference") {
            env.prefers_contrast == PrefersContrast::NoPreference
        } else if val.eq_ignore_ascii_case("more") || val.eq_ignore_ascii_case("high") {
            env.prefers_contrast == PrefersContrast::More
        } else if val.eq_ignore_ascii_case("less") || val.eq_ignore_ascii_case("low") {
            env.prefers_contrast == PrefersContrast::Less
        } else if val.eq_ignore_ascii_case("custom") || val.eq_ignore_ascii_case("forced") {
            env.prefers_contrast == PrefersContrast::Custom
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("forced-colors") {
        if val.eq_ignore_ascii_case("active") {
            env.forced_colors
        } else if val.eq_ignore_ascii_case("none") {
            !env.forced_colors
        } else {
            false
        }
    } else if feat.eq_ignore_ascii_case("color-gamut") {
        if val.eq_ignore_ascii_case("srgb") {
            true
        } else if val.eq_ignore_ascii_case("p3") {
            matches!(env.color_gamut, ColorGamut::P3 | ColorGamut::Rec2020)
        } else if val.eq_ignore_ascii_case("rec2020") {
            env.color_gamut == ColorGamut::Rec2020
        } else {
            false
        }
    } else {
        false
    }
}

#[derive(Clone, Copy)]
enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

fn cmp_values(lhs: f32, op: CmpOp, rhs: f32) -> bool {
    match op {
        CmpOp::Lt => lhs < rhs,
        CmpOp::Le => lhs <= rhs,
        CmpOp::Gt => lhs > rhs,
        CmpOp::Ge => lhs >= rhs,
        CmpOp::Eq => (lhs - rhs).abs() < 0.5,
    }
}

fn eval_range_feature(expr: &str, env: &MediaEnv) -> bool {
    let mut ops = [(0usize, 0usize, CmpOp::Eq); 2];
    let mut op_count = 0usize;
    let b = expr.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        let two = b.get(i..i + 2);
        let (next_i, op) = if two == Some(b"<=") {
            (i + 2, Some(CmpOp::Le))
        } else if two == Some(b">=") {
            (i + 2, Some(CmpOp::Ge))
        } else if b[i] == b'<' {
            (i + 1, Some(CmpOp::Lt))
        } else if b[i] == b'>' {
            (i + 1, Some(CmpOp::Gt))
        } else if b[i] == b'=' {
            (i + 1, Some(CmpOp::Eq))
        } else {
            (i + 1, None)
        };
        if let Some(cmp_op) = op {
            if op_count >= 2 {
                return false;
            }
            ops[op_count] = (i, next_i, cmp_op);
            op_count += 1;
        }
        i = next_i;
    }

    let ctx = CalcContext {
        viewport_w: env.viewport_w,
        viewport_h: env.viewport_h,
        ..CalcContext::default()
    };

    if op_count == 1 {
        let (s0, e0, op) = ops[0];
        let lhs = expr.get(..s0).unwrap_or("").trim();
        let rhs = expr.get(e0..).unwrap_or("").trim();
        if let Some(fv) = resolve_range_feat(lhs, env)
            && let Some(rv) = resolve_range_bound(lhs, rhs, &ctx)
        {
            return cmp_values(fv, op, rv);
        }
        if let Some(fv) = resolve_range_feat(rhs, env)
            && let Some(lv) = resolve_range_bound(rhs, lhs, &ctx)
        {
            return cmp_values(lv, op, fv);
        }
        return false;
    }

    if op_count == 2 {
        let (s0, e0, op0) = ops[0];
        let (s1, e1, op1) = ops[1];
        let left = expr.get(..s0).unwrap_or("").trim();
        let mid = expr.get(e0..s1).unwrap_or("").trim();
        let right = expr.get(e1..).unwrap_or("").trim();
        let Some(fv) = resolve_range_feat(mid, env) else {
            return false;
        };
        let Some(lv) = resolve_range_bound(mid, left, &ctx) else {
            return false;
        };
        let Some(rv) = resolve_range_bound(mid, right, &ctx) else {
            return false;
        };
        return cmp_values(lv, op0, fv) && cmp_values(fv, op1, rv);
    }
    false
}

fn resolve_range_feat(name: &str, env: &MediaEnv) -> Option<f32> {
    if name.eq_ignore_ascii_case("width") {
        Some(env.viewport_w)
    } else if name.eq_ignore_ascii_case("height") {
        Some(env.viewport_h)
    } else if name.eq_ignore_ascii_case("aspect-ratio") {
        Some(viewport_aspect(env))
    } else if name.eq_ignore_ascii_case("resolution") {
        Some(env.device_pixel_ratio)
    } else {
        None
    }
}

fn resolve_range_bound(feat_name: &str, val: &str, ctx: &CalcContext) -> Option<f32> {
    if feat_name.eq_ignore_ascii_case("width") || feat_name.eq_ignore_ascii_case("height") {
        parse_len_px(val, ctx)
    } else if feat_name.eq_ignore_ascii_case("aspect-ratio") {
        parse_aspect(val)
    } else if feat_name.eq_ignore_ascii_case("resolution") {
        parse_dppx(val)
    } else {
        None
    }
}

fn viewport_aspect(env: &MediaEnv) -> f32 {
    if env.viewport_h <= 0.0 {
        1.0
    } else {
        env.viewport_w / env.viewport_h
    }
}

fn parse_len_px(v: &str, ctx: &CalcContext) -> Option<f32> {
    let (num, unit) = split_number_unit(v)?;
    convert_length_unit(num, unit, ctx)
}

fn parse_aspect(v: &str) -> Option<f32> {
    if let Some((a, b)) = v.split_once('/') {
        let na: f32 = a.trim().parse().ok()?;
        let nb: f32 = b.trim().parse().ok()?;
        (na.is_finite() && nb.is_finite() && nb > f32::EPSILON).then_some(na / nb)
    } else {
        v.trim().parse::<f32>().ok().filter(|n| n.is_finite())
    }
}

fn parse_dppx(v: &str) -> Option<f32> {
    let (n, unit) = split_number_unit(v)?;
    if unit.eq_ignore_ascii_case("dppx") || unit.eq_ignore_ascii_case("x") {
        Some(n)
    } else if unit.eq_ignore_ascii_case("dpi") {
        Some(n / DPI_PER_INCH)
    } else if unit.eq_ignore_ascii_case("dpcm") {
        Some(n * CM_PER_INCH / DPI_PER_INCH)
    } else {
        None
    }
}
