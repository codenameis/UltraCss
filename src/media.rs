use crate::calc::{CalcContext, convert_length_unit};
use crate::values::split_number_unit;

const DPI_PER_INCH: f32 = 96.0;
const CM_PER_INCH: f32 = 2.54;
const MAX_MEDIA_DEPTH: usize = 32;

/// CSS Media Level 4 `pointer` accuracy capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum PointerAccuracy {
    None = 0,
    Coarse = 1,
    #[default]
    Fine = 2,
}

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
    pub pointer: PointerAccuracy,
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
            pointer: PointerAccuracy::Fine,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogicOp {
    And,
    Or,
}

fn eval_single_media_query(raw: &str, env: &MediaEnv) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return false;
    }
    if s.starts_with('(') {
        return eval_media_condition(s, env, true, 0).unwrap_or(false);
    }
    let (negate, after_modifier) = if let Some(after_not) = strip_leading_kw_ci(s, "not") {
        let trimmed = after_not.trim_start();
        if trimmed.starts_with('(') {
            return eval_media_condition(s, env, true, 0).unwrap_or(false);
        }
        (true, trimmed)
    } else if let Some(after_only) = strip_leading_kw_ci(s, "only") {
        (false, after_only.trim_start())
    } else {
        (false, s)
    };

    let (type_tok, rest) = split_media_type_token(after_modifier);
    if !is_valid_media_type_token(type_tok) {
        return false;
    }
    let type_ok = check_media_type(type_tok, env.media_type);
    let rest_trimmed = rest.trim();
    if rest_trimmed.is_empty() {
        return type_ok ^ negate;
    }
    let Some(after_and) = strip_leading_kw_ci(rest_trimmed, "and") else {
        return false;
    };
    let Some(cond_ok) = eval_media_condition(after_and, env, false, 0) else {
        return false;
    };
    (type_ok && cond_ok) ^ negate
}

fn eval_media_condition(raw: &str, env: &MediaEnv, allow_or: bool, depth: usize) -> Option<bool> {
    if depth >= MAX_MEDIA_DEPTH {
        return None;
    }
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(after_not) = strip_leading_kw_ci(s, "not") {
        let (group, tail) = split_first_in_parens(after_not.trim_start())?;
        if !tail.trim().is_empty() {
            return None;
        }
        return eval_media_in_parens(group, env, depth + 1).map(|b| !b);
    }

    let (first_group, mut rest) = split_first_in_parens(s)?;
    let mut acc = eval_media_in_parens(first_group, env, depth + 1)?;
    let mut active_op: Option<LogicOp> = None;

    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Some(acc);
        }
        let (op, after_kw) = if let Some(after_and) = strip_leading_kw_ci(rest, "and") {
            (LogicOp::And, after_and.trim_start())
        } else {
            let after_or = strip_leading_kw_ci(rest, "or")?;
            if !allow_or {
                return None;
            }
            (LogicOp::Or, after_or.trim_start())
        };

        if let Some(prev) = active_op
            && prev != op
        {
            return None;
        }
        active_op = Some(op);

        let (next_group, next_rest) = split_first_in_parens(after_kw)?;
        let rhs = eval_media_in_parens(next_group, env, depth + 1)?;
        acc = match op {
            LogicOp::And => acc && rhs,
            LogicOp::Or => acc || rhs,
        };
        rest = next_rest;
    }
}

fn eval_media_in_parens(group: &str, env: &MediaEnv, depth: usize) -> Option<bool> {
    if depth >= MAX_MEDIA_DEPTH {
        return None;
    }
    let inner = group.get(1..group.len().checked_sub(1)?)?.trim();
    if inner.is_empty() {
        return Some(false);
    }
    if has_top_level_feature_op(inner) {
        return Some(eval_media_feature(inner, env));
    }
    if inner.starts_with('(') || strip_leading_kw_ci(inner, "not").is_some() {
        return eval_media_condition(inner, env, true, depth + 1);
    }
    Some(eval_media_feature(inner, env))
}

fn split_first_in_parens(s: &str) -> Option<(&str, &str)> {
    let t = s.trim_start();
    let bytes = t.as_bytes();
    if bytes.first().copied() != Some(b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut quote = 0u8;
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
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some((t.get(..=i)?, t.get(i + 1..)?));
                    }
                }
                _ => {}
            }
        }
        i += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(t, i)
        } else {
            1
        };
    }
    None
}

fn has_top_level_feature_op(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut quote = 0u8;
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
                b':' | b'<' | b'>' | b'=' if depth == 0 => return true,
                _ => {}
            }
        }
        i += if b >= 0x80 {
            crate::tokenizer::utf8_char_len(s, i)
        } else {
            1
        };
    }
    false
}

fn split_media_type_token(s: &str) -> (&str, &str) {
    let t = s.trim_start();
    let end = t
        .bytes()
        .position(|b| b.is_ascii_whitespace() || b == b'(')
        .unwrap_or(t.len());
    (&t[..end], &t[end..])
}

fn is_valid_media_type_token(tok: &str) -> bool {
    !tok.is_empty()
        && !tok.eq_ignore_ascii_case("and")
        && !tok.eq_ignore_ascii_case("or")
        && !tok.eq_ignore_ascii_case("not")
        && !tok.eq_ignore_ascii_case("only")
        && tok
            .bytes()
            .all(|b| b >= 0x80 || b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[inline]
fn strip_leading_kw_ci<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let trimmed = s.trim_start();
    if trimmed.len() <= kw.len() {
        return None;
    }
    let prefix = trimmed.get(..kw.len())?;
    let next = trimmed.as_bytes()[kw.len()];
    if prefix.eq_ignore_ascii_case(kw) && (next.is_ascii_whitespace() || next == b'(') {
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
        env.pointer != PointerAccuracy::None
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
            env.pointer == PointerAccuracy::Fine
        } else if val.eq_ignore_ascii_case("coarse") {
            env.pointer == PointerAccuracy::Coarse
        } else if val.eq_ignore_ascii_case("none") {
            env.pointer == PointerAccuracy::None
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
