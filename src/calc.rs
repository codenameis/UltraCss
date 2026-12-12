use crate::calc_funcs::clamp_calc_float;
use crate::i18n::FontMetrics;
use crate::tokenizer::{RelLengthUnit, ascii_lower_buf};

/// Maximum nested expression / function depth inside CSS math functions.
pub const MAX_CALC_DEPTH: usize = 32;

const PT_TO_PX: f32 = 96.0 / 72.0;
const PC_TO_PX: f32 = 16.0;
const IN_TO_PX: f32 = 96.0;
const CM_TO_PX: f32 = 96.0 / 2.54;
const MM_TO_PX: f32 = 96.0 / 25.4;
const Q_TO_PX: f32 = 96.0 / 101.6;
const DEFAULT_FONT_SIZE_PX: f32 = 16.0;
const PERCENT_DIVISOR: f32 = 100.0;
const CH_FALLBACK_RATIO: f32 = 0.5;
const EX_FALLBACK_RATIO: f32 = 0.5;
const CAP_FALLBACK_RATIO: f32 = 0.7;
const LH_FALLBACK_RATIO: f32 = 1.2;

/// Evaluation context for relative CSS lengths (`em`, `rem`, `vw`, `vh`, `%`, font & container units).
#[derive(Clone, Copy, Debug)]
pub struct CalcContext {
    pub root_font_px: f32,
    pub elem_font_px: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub root_metrics: FontMetrics,
    pub elem_metrics: FontMetrics,
    pub container_w_px: Option<f32>,
    pub container_h_px: Option<f32>,
    pub container_inline_px: Option<f32>,
    pub container_block_px: Option<f32>,
}

impl Default for CalcContext {
    fn default() -> Self {
        Self {
            root_font_px: DEFAULT_FONT_SIZE_PX,
            elem_font_px: DEFAULT_FONT_SIZE_PX,
            viewport_w: 1280.0,
            viewport_h: 800.0,
            root_metrics: FontMetrics::default(),
            elem_metrics: FontMetrics::default(),
            container_w_px: None,
            container_h_px: None,
            container_inline_px: None,
            container_block_px: None,
        }
    }
}

/// Linear combination of pixels, percentages, and raw numbers produced by CSS math functions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalcValue {
    pub px: f32,
    pub pct: f32,
    pub is_pct_only: bool,
}

impl CalcValue {
    #[inline(always)]
    pub const fn px(v: f32) -> Self {
        Self {
            px: v,
            pct: 0.0,
            is_pct_only: false,
        }
    }

    #[inline(always)]
    pub const fn pct(v: f32) -> Self {
        Self {
            px: 0.0,
            pct: v,
            is_pct_only: true,
        }
    }

    /// Resolves a possibly mixed `px + %` expression against a containing-block dimension.
    #[inline(always)]
    pub fn resolve_px(self, container_px: f32) -> f32 {
        if self.is_pct_only {
            container_px * (self.pct * 0.01)
        } else {
            self.px + container_px * (self.pct * 0.01)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CalcPair {
    pub(crate) px: f32,
    pub(crate) pct: f32,
    pub(crate) num: f32,
    pub(crate) has_dim: bool,
    pub(crate) has_pct: bool,
    pub(crate) has_angle: bool,
}

impl CalcPair {
    pub(crate) fn scalar(v: f32) -> Self {
        Self {
            px: 0.0,
            pct: 0.0,
            num: v,
            has_dim: false,
            has_pct: false,
            has_angle: false,
        }
    }

    pub(crate) fn px(v: f32) -> Self {
        Self {
            px: v,
            pct: 0.0,
            num: 0.0,
            has_dim: true,
            has_pct: false,
            has_angle: false,
        }
    }

    pub(crate) fn pct(v: f32) -> Self {
        Self {
            px: 0.0,
            pct: v,
            num: 0.0,
            has_dim: false,
            has_pct: true,
            has_angle: false,
        }
    }

    pub(crate) fn angle(rad: f32) -> Self {
        Self {
            px: 0.0,
            pct: 0.0,
            num: rad,
            has_dim: false,
            has_pct: false,
            has_angle: true,
        }
    }

    #[inline]
    pub(crate) fn same_domain(self, other: Self) -> bool {
        self.has_angle == other.has_angle
            && (self.has_dim || self.has_pct) == (other.has_dim || other.has_pct)
    }

    #[inline]
    pub(crate) fn is_scalar(self) -> bool {
        !self.has_dim && !self.has_pct && !self.has_angle
    }

    #[inline]
    pub(crate) fn is_pure_pct(self) -> bool {
        self.has_pct && !self.has_dim && !self.has_angle
    }

    pub(crate) fn domain_scalar(self, all_pct: bool, ctx: &CalcContext) -> f32 {
        if all_pct {
            self.pct
        } else {
            self.as_scalar_or_px(ctx)
        }
    }

    pub(crate) fn as_scalar_or_px(self, ctx: &CalcContext) -> f32 {
        if !self.has_dim && !self.has_pct {
            self.num
        } else {
            self.px + ctx.viewport_w * (self.pct * 0.01)
        }
    }
}

fn eval_parsed_expr(raw: &str, ctx: &CalcContext) -> Option<CalcPair> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let mut parser = Parser {
        bytes: s.as_bytes(),
        pos: 0,
        ctx,
    };
    let val = parser.parse_expr(0)?;
    parser.skip_ws();
    (parser.pos == parser.bytes.len()).then_some(val)
}

/// Evaluates `calc(...)`, `min(...)`, `max(...)`, `clamp(...)`, and CSS Values 4 math functions.
pub fn eval_length_math(raw: &str, ctx: &CalcContext) -> Option<CalcValue> {
    let val = eval_parsed_expr(raw, ctx)?;
    if !val.has_dim && !val.has_pct {
        return None;
    }
    if val.has_pct && !val.has_dim {
        return Some(CalcValue::pct(clamp_calc_float(val.pct)));
    }
    Some(CalcValue {
        px: clamp_calc_float(val.px),
        pct: clamp_calc_float(val.pct),
        is_pct_only: false,
    })
}

/// Evaluates a CSS math expression resolving strictly to an `<angle>` in degrees.
pub fn eval_angle_math_deg(raw: &str, ctx: &CalcContext) -> Option<f32> {
    let val = eval_parsed_expr(raw, ctx)?;
    if !val.has_angle || val.has_dim || val.has_pct {
        return None;
    }
    Some(clamp_calc_float(val.num.to_degrees()))
}

/// Evaluates a CSS math expression resolving strictly to a unitless scalar `<number>`.
pub fn eval_pure_number_math(raw: &str, ctx: &CalcContext) -> Option<f32> {
    let val = eval_parsed_expr(raw, ctx)?;
    if !val.is_scalar() {
        return None;
    }
    Some(clamp_calc_float(val.num))
}

/// Evaluates a CSS math expression resolving to `<number>` or `<percentage>` scaled by `pct_scale`,
/// rejecting length and angle dimensions.
pub fn eval_number_or_pct_math(raw: &str, ctx: &CalcContext, pct_scale: f32) -> Option<f32> {
    let val = eval_parsed_expr(raw, ctx)?;
    if val.has_dim || val.has_angle {
        return None;
    }
    let out = if val.has_pct {
        val.pct * 0.01 * pct_scale
    } else {
        val.num
    };
    Some(clamp_calc_float(out))
}

/// Evaluates a CSS math expression to a unitless scalar number.
pub fn eval_number_math(raw: &str, ctx: &CalcContext) -> Option<f32> {
    let s = raw.trim();
    if let Ok(v) = s.parse::<f32>()
        && v.is_finite()
    {
        return Some(v);
    }
    let val = eval_parsed_expr(s, ctx)?;
    let out = if val.has_dim {
        val.px
    } else if val.has_pct {
        val.pct * 0.01
    } else {
        val.num
    };
    Some(clamp_calc_float(out))
}

#[inline]
fn positive_or(val: f32, fallback: f32) -> f32 {
    if val.is_finite() && val > 0.0 {
        val
    } else {
        fallback
    }
}

#[inline]
fn non_neg_or(opt: Option<f32>, fallback: f32) -> f32 {
    opt.filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or_else(|| {
            if fallback.is_finite() && fallback >= 0.0 {
                fallback
            } else {
                0.0
            }
        })
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LinearBases {
    pub root_fs: f32,
    pub elem_fs: f32,
    pub vw: f32,
    pub vh: f32,
    pub vmin: f32,
    pub vmax: f32,
    pub cqw: f32,
    pub cqh: f32,
    pub cqi: f32,
    pub cqb: f32,
}

#[inline]
pub(crate) fn sanitize_linear_bases(ctx: &CalcContext) -> LinearBases {
    let root_fs = positive_or(ctx.root_font_px, DEFAULT_FONT_SIZE_PX);
    let elem_fs = positive_or(ctx.elem_font_px, DEFAULT_FONT_SIZE_PX);
    let vw = if ctx.viewport_w.is_finite() && ctx.viewport_w >= 0.0 {
        ctx.viewport_w
    } else {
        0.0
    };
    let vh = if ctx.viewport_h.is_finite() && ctx.viewport_h >= 0.0 {
        ctx.viewport_h
    } else {
        0.0
    };
    let cqw = non_neg_or(ctx.container_w_px, vw);
    let cqh = non_neg_or(ctx.container_h_px, vh);
    let cqi = non_neg_or(ctx.container_inline_px.or(ctx.container_w_px), vw);
    let cqb = non_neg_or(ctx.container_block_px.or(ctx.container_h_px), vh);
    LinearBases {
        root_fs,
        elem_fs,
        vw,
        vh,
        vmin: vw.min(vh),
        vmax: vw.max(vh),
        cqw,
        cqh,
        cqi,
        cqb,
    }
}

/// Resolves a compiled [`RelLengthUnit`] multiplier into CSS pixels using `ctx`.
#[inline]
pub fn resolve_rel_length_unit(num: f32, unit: RelLengthUnit, ctx: &CalcContext) -> Option<f32> {
    if !num.is_finite() {
        return None;
    }
    let b = sanitize_linear_bases(ctx);
    let root_fs = b.root_fs;
    let elem_fs = b.elem_fs;
    let vw = b.vw;
    let vh = b.vh;
    let ci = b.cqi;
    let cb = b.cqb;

    let px = match unit {
        RelLengthUnit::Rem => num * root_fs,
        RelLengthUnit::Em => num * elem_fs,
        RelLengthUnit::Vw => (num * vw) / PERCENT_DIVISOR,
        RelLengthUnit::Vh => (num * vh) / PERCENT_DIVISOR,
        RelLengthUnit::Vmin => (num * b.vmin) / PERCENT_DIVISOR,
        RelLengthUnit::Vmax => (num * b.vmax) / PERCENT_DIVISOR,
        RelLengthUnit::Ch => {
            num * positive_or(ctx.elem_metrics.ch_advance_px, elem_fs * CH_FALLBACK_RATIO)
        }
        RelLengthUnit::Rch => {
            num * positive_or(ctx.root_metrics.ch_advance_px, root_fs * CH_FALLBACK_RATIO)
        }
        RelLengthUnit::Ex => {
            num * positive_or(ctx.elem_metrics.x_height_px, elem_fs * EX_FALLBACK_RATIO)
        }
        RelLengthUnit::Rex => {
            num * positive_or(ctx.root_metrics.x_height_px, root_fs * EX_FALLBACK_RATIO)
        }
        RelLengthUnit::Ic => num * positive_or(ctx.elem_metrics.ic_advance_px, elem_fs),
        RelLengthUnit::Ric => num * positive_or(ctx.root_metrics.ic_advance_px, root_fs),
        RelLengthUnit::Cap => {
            num * positive_or(ctx.elem_metrics.cap_height_px, elem_fs * CAP_FALLBACK_RATIO)
        }
        RelLengthUnit::Rcap => {
            num * positive_or(ctx.root_metrics.cap_height_px, root_fs * CAP_FALLBACK_RATIO)
        }
        RelLengthUnit::Lh => {
            num * positive_or(ctx.elem_metrics.line_height_px, elem_fs * LH_FALLBACK_RATIO)
        }
        RelLengthUnit::Rlh => {
            num * positive_or(ctx.root_metrics.line_height_px, root_fs * LH_FALLBACK_RATIO)
        }
        RelLengthUnit::Cqw => (num * b.cqw) / PERCENT_DIVISOR,
        RelLengthUnit::Cqh => (num * b.cqh) / PERCENT_DIVISOR,
        RelLengthUnit::Cqi => (num * ci) / PERCENT_DIVISOR,
        RelLengthUnit::Cqb => (num * cb) / PERCENT_DIVISOR,
        RelLengthUnit::Cqmin => (num * ci.min(cb)) / PERCENT_DIVISOR,
        RelLengthUnit::Cqmax => (num * ci.max(cb)) / PERCENT_DIVISOR,
    };
    px.is_finite().then_some(px)
}

/// Converts a literal `<number><unit>` to CSS pixels using `ctx`.
pub fn convert_length_unit(num: f32, unit: &str, ctx: &CalcContext) -> Option<f32> {
    if !num.is_finite() {
        return None;
    }
    if let Some(rel) = RelLengthUnit::from_str_unit(unit) {
        return resolve_rel_length_unit(num, rel, ctx);
    }
    let px = if unit.is_empty() {
        if num == 0.0 {
            0.0
        } else {
            return None;
        }
    } else if unit.eq_ignore_ascii_case("px") {
        num
    } else if unit.eq_ignore_ascii_case("pt") {
        num * PT_TO_PX
    } else if unit.eq_ignore_ascii_case("pc") {
        num * PC_TO_PX
    } else if unit.eq_ignore_ascii_case("in") {
        num * IN_TO_PX
    } else if unit.eq_ignore_ascii_case("cm") {
        num * CM_TO_PX
    } else if unit.eq_ignore_ascii_case("mm") {
        num * MM_TO_PX
    } else if unit.eq_ignore_ascii_case("q") {
        num * Q_TO_PX
    } else {
        return None;
    };
    px.is_finite().then_some(px)
}

pub(crate) struct Parser<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) ctx: &'a CalcContext,
}

impl<'a> Parser<'a> {
    pub(crate) fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    pub(crate) fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    pub(crate) fn parse_expr(&mut self, depth: usize) -> Option<CalcPair> {
        if depth >= MAX_CALC_DEPTH {
            return None;
        }
        let mut lhs = self.parse_term(depth)?;
        loop {
            self.skip_ws();
            let op = match self.bytes.get(self.pos).copied() {
                Some(b'+') => {
                    self.pos += 1;
                    b'+'
                }
                Some(b'-') => {
                    self.pos += 1;
                    b'-'
                }
                _ => break,
            };
            let rhs = self.parse_term(depth)?;
            if !lhs.same_domain(rhs) {
                return None;
            }
            if op == b'+' {
                lhs.px += rhs.px;
                lhs.pct += rhs.pct;
                lhs.num += rhs.num;
            } else {
                lhs.px -= rhs.px;
                lhs.pct -= rhs.pct;
                lhs.num -= rhs.num;
            }
            lhs.has_dim |= rhs.has_dim;
            lhs.has_pct |= rhs.has_pct;
        }
        Some(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> Option<CalcPair> {
        let mut lhs = self.parse_factor(depth)?;
        loop {
            self.skip_ws();
            let op = match self.bytes.get(self.pos).copied() {
                Some(b'*') => {
                    self.pos += 1;
                    b'*'
                }
                Some(b'/') => {
                    self.pos += 1;
                    b'/'
                }
                _ => break,
            };
            let rhs = self.parse_factor(depth)?;
            if op == b'*' {
                if lhs.has_angle && rhs.has_angle {
                    return None;
                }
                if rhs.is_scalar() {
                    let s = rhs.num;
                    if lhs.has_dim {
                        lhs.px *= s;
                    }
                    if lhs.has_pct {
                        lhs.pct *= s;
                    }
                    if lhs.has_angle || lhs.is_scalar() {
                        lhs.num *= s;
                    }
                } else if lhs.is_scalar() {
                    let s = lhs.num;
                    lhs = CalcPair {
                        px: if rhs.has_dim { rhs.px * s } else { 0.0 },
                        pct: if rhs.has_pct { rhs.pct * s } else { 0.0 },
                        num: if rhs.has_angle || rhs.is_scalar() {
                            rhs.num * s
                        } else {
                            0.0
                        },
                        has_dim: rhs.has_dim,
                        has_pct: rhs.has_pct,
                        has_angle: rhs.has_angle,
                    };
                } else {
                    return None;
                }
            } else {
                if rhs.has_dim || rhs.has_pct {
                    return None;
                }
                if rhs.has_angle {
                    if lhs.has_angle {
                        lhs = CalcPair::scalar(lhs.num / rhs.num);
                        continue;
                    }
                    return None;
                }
                let s = rhs.num;
                if lhs.has_dim {
                    lhs.px /= s;
                }
                if lhs.has_pct {
                    lhs.pct /= s;
                }
                if lhs.has_angle || lhs.is_scalar() {
                    lhs.num /= s;
                }
            }
        }
        Some(lhs)
    }

    fn parse_factor(&mut self, depth: usize) -> Option<CalcPair> {
        if depth >= MAX_CALC_DEPTH {
            return None;
        }
        let b = self.peek()?;
        if b == b'(' {
            self.pos += 1;
            let inner = self.parse_expr(depth + 1)?;
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(inner);
        }
        if b.is_ascii_alphabetic() {
            let ident_start = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_alphanumeric() || self.bytes[self.pos] == b'-')
            {
                self.pos += 1;
            }
            let ident = core::str::from_utf8(&self.bytes[ident_start..self.pos]).ok()?;
            if self.bytes.get(self.pos) == Some(&b'(') {
                self.pos += 1;
                return self.parse_func(ident, depth + 1);
            }
            let mut lbuf = [0u8; 16];
            return match ascii_lower_buf(ident, &mut lbuf).unwrap_or("") {
                "pi" => Some(CalcPair::scalar(core::f32::consts::PI)),
                "e" => Some(CalcPair::scalar(core::f32::consts::E)),
                "infinity" => Some(CalcPair::scalar(f32::INFINITY)),
                "nan" => Some(CalcPair::scalar(f32::NAN)),
                _ => None,
            };
        }
        if (b == b'-' || b == b'+')
            && self
                .bytes
                .get(self.pos + 1)
                .is_some_and(|nb| nb.is_ascii_alphabetic() || *nb == b'(')
        {
            self.pos += 1;
            let val = self.parse_factor(depth + 1)?;
            if b == b'+' {
                return Some(val);
            }
            return Some(CalcPair {
                px: if val.has_dim { -val.px } else { 0.0 },
                pct: if val.has_pct { -val.pct } else { 0.0 },
                num: if val.has_angle || val.is_scalar() {
                    -val.num
                } else {
                    0.0
                },
                has_dim: val.has_dim,
                has_pct: val.has_pct,
                has_angle: val.has_angle,
            });
        }
        self.parse_atom()
    }

    fn parse_atom(&mut self) -> Option<CalcPair> {
        self.skip_ws();
        let start = self.pos;
        if self.pos < self.bytes.len()
            && (self.bytes[self.pos] == b'+' || self.bytes[self.pos] == b'-')
        {
            self.pos += 1;
        }
        let mut digits = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
            digits = true;
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
                digits = true;
            }
        }
        if digits
            && self.pos + 1 < self.bytes.len()
            && (self.bytes[self.pos] == b'e' || self.bytes[self.pos] == b'E')
        {
            let mut ep = self.pos + 1;
            if ep < self.bytes.len() && (self.bytes[ep] == b'+' || self.bytes[ep] == b'-') {
                ep += 1;
            }
            if ep < self.bytes.len() && self.bytes[ep].is_ascii_digit() {
                self.pos = ep;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
        }
        if !digits {
            return None;
        }
        let num_str = core::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        let num: f32 = num_str.parse().ok()?;
        if !num.is_finite() {
            return None;
        }
        if self.bytes.get(self.pos) == Some(&b'%') {
            self.pos += 1;
            return Some(CalcPair::pct(num));
        }
        let unit_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
            self.pos += 1;
        }
        let unit = core::str::from_utf8(&self.bytes[unit_start..self.pos]).ok()?;
        if unit.is_empty() {
            return Some(CalcPair::scalar(num));
        }
        let mut ubuf = [0u8; 8];
        match ascii_lower_buf(unit, &mut ubuf).unwrap_or("") {
            "deg" => return Some(CalcPair::angle(num.to_radians())),
            "rad" => return Some(CalcPair::angle(num)),
            "turn" => return Some(CalcPair::angle(num * core::f32::consts::TAU)),
            "grad" => return Some(CalcPair::angle((num * 0.9).to_radians())),
            _ => {}
        }
        let px = convert_length_unit(num, unit, self.ctx)?;
        Some(CalcPair::px(px))
    }
}
