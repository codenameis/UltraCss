use crate::bytecode::RelLengthUnit;
use crate::i18n::FontMetrics;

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
        Self { px: v, pct: 0.0, is_pct_only: false }
    }

    #[inline(always)]
    pub const fn pct(v: f32) -> Self {
        Self { px: 0.0, pct: v, is_pct_only: true }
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
struct CalcPair {
    px: f32,
    pct: f32,
    num: f32,
    has_dim: bool,
    has_pct: bool,
}

impl CalcPair {
    fn scalar(v: f32) -> Self {
        Self { px: 0.0, pct: 0.0, num: v, has_dim: false, has_pct: false }
    }

    fn px(v: f32) -> Self {
        Self { px: v, pct: 0.0, num: 0.0, has_dim: true, has_pct: false }
    }

    fn pct(v: f32) -> Self {
        Self { px: 0.0, pct: v, num: 0.0, has_dim: false, has_pct: true }
    }

    fn as_scalar_or_px(self, ctx: &CalcContext) -> f32 {
        if !self.has_dim && !self.has_pct {
            self.num
        } else {
            self.px + ctx.viewport_w * (self.pct * 0.01)
        }
    }
}

/// Evaluates `calc(...)`, `min(...)`, `max(...)`, `clamp(...)`, and CSS Values 4 math functions.
pub fn eval_length_math(raw: &str, ctx: &CalcContext) -> Option<CalcValue> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let mut parser = Parser { bytes: s.as_bytes(), pos: 0, ctx };
    let val = parser.parse_expr(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return None;
    }
    if !val.has_dim && !val.has_pct {
        return val.num.is_finite().then_some(CalcValue::px(val.num));
    }
    if val.has_pct && !val.has_dim && val.px == 0.0 {
        return val.pct.is_finite().then_some(CalcValue::pct(val.pct));
    }
    (val.px.is_finite() && val.pct.is_finite()).then_some(CalcValue {
        px: val.px,
        pct: val.pct,
        is_pct_only: false,
    })
}

/// Evaluates a CSS math expression to a unitless scalar number.
pub fn eval_number_math(raw: &str, ctx: &CalcContext) -> Option<f32> {
    let s = raw.trim();
    if let Ok(v) = s.parse::<f32>()
        && v.is_finite()
    {
        return Some(v);
    }
    let mut parser = Parser { bytes: s.as_bytes(), pos: 0, ctx };
    let val = parser.parse_expr(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return None;
    }
    let out = if val.has_dim {
        val.px
    } else if val.has_pct {
        val.pct * 0.01
    } else {
        val.num
    };
    out.is_finite().then_some(out)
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
        .unwrap_or_else(|| if fallback.is_finite() && fallback >= 0.0 { fallback } else { 0.0 })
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
        RelLengthUnit::Ch => num * positive_or(ctx.elem_metrics.ch_advance_px, elem_fs * CH_FALLBACK_RATIO),
        RelLengthUnit::Rch => num * positive_or(ctx.root_metrics.ch_advance_px, root_fs * CH_FALLBACK_RATIO),
        RelLengthUnit::Ex => num * positive_or(ctx.elem_metrics.x_height_px, elem_fs * EX_FALLBACK_RATIO),
        RelLengthUnit::Rex => num * positive_or(ctx.root_metrics.x_height_px, root_fs * EX_FALLBACK_RATIO),
        RelLengthUnit::Ic => num * positive_or(ctx.elem_metrics.ic_advance_px, elem_fs),
        RelLengthUnit::Ric => num * positive_or(ctx.root_metrics.ic_advance_px, root_fs),
        RelLengthUnit::Cap => num * positive_or(ctx.elem_metrics.cap_height_px, elem_fs * CAP_FALLBACK_RATIO),
        RelLengthUnit::Rcap => num * positive_or(ctx.root_metrics.cap_height_px, root_fs * CAP_FALLBACK_RATIO),
        RelLengthUnit::Lh => num * positive_or(ctx.elem_metrics.line_height_px, elem_fs * LH_FALLBACK_RATIO),
        RelLengthUnit::Rlh => num * positive_or(ctx.root_metrics.line_height_px, root_fs * LH_FALLBACK_RATIO),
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
    let px = if unit.is_empty() || unit.eq_ignore_ascii_case("px") {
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

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    ctx: &'a CalcContext,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self, depth: usize) -> Option<CalcPair> {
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
                if !rhs.has_dim && !rhs.has_pct {
                    lhs.px *= rhs.num;
                    lhs.pct *= rhs.num;
                    lhs.num *= rhs.num;
                } else if !lhs.has_dim && !lhs.has_pct {
                    let s = lhs.num;
                    lhs = CalcPair {
                        px: rhs.px * s,
                        pct: rhs.pct * s,
                        num: rhs.num * s,
                        has_dim: rhs.has_dim,
                        has_pct: rhs.has_pct,
                    };
                } else {
                    return None;
                }
            } else {
                if rhs.has_dim || rhs.has_pct || rhs.num.abs() <= f32::EPSILON {
                    return None;
                }
                lhs.px /= rhs.num;
                lhs.pct /= rhs.num;
                lhs.num /= rhs.num;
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
            return match ident.to_ascii_lowercase().as_str() {
                "pi" => Some(CalcPair::scalar(core::f32::consts::PI)),
                "e" => Some(CalcPair::scalar(core::f32::consts::E)),
                "infinity" => Some(CalcPair::scalar(f32::INFINITY)),
                "nan" => Some(CalcPair::scalar(f32::NAN)),
                _ => None,
            };
        }
        if b == b'-' && self.bytes.get(self.pos + 1).is_some_and(u8::is_ascii_alphabetic) {
            self.pos += 1;
            let val = self.parse_factor(depth + 1)?;
            return Some(CalcPair {
                px: -val.px,
                pct: -val.pct,
                num: -val.num,
                has_dim: val.has_dim,
                has_pct: val.has_pct,
            });
        }
        self.parse_atom()
    }

    fn parse_func(&mut self, name: &str, depth: usize) -> Option<CalcPair> {
        if depth >= MAX_CALC_DEPTH {
            return None;
        }
        if name.eq_ignore_ascii_case("round") {
            return self.parse_round(depth);
        }
        let mut args = Vec::new();
        loop {
            args.push(self.parse_expr(depth)?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b')') => {
                    self.pos += 1;
                    break;
                }
                _ => return None,
            }
        }
        let low = name.to_ascii_lowercase();
        match low.as_str() {
            "calc" if args.len() == 1 => Some(args[0]),
            "min" if !args.is_empty() => {
                let mut best = args[0];
                for &a in &args[1..] {
                    if a.as_scalar_or_px(self.ctx) < best.as_scalar_or_px(self.ctx) {
                        best = a;
                    }
                }
                Some(best)
            }
            "max" if !args.is_empty() => {
                let mut best = args[0];
                for &a in &args[1..] {
                    if a.as_scalar_or_px(self.ctx) > best.as_scalar_or_px(self.ctx) {
                        best = a;
                    }
                }
                Some(best)
            }
            "clamp" if args.len() == 3 => {
                let (lo, val, hi) = (args[0], args[1], args[2]);
                let v_s = val.as_scalar_or_px(self.ctx);
                if v_s < lo.as_scalar_or_px(self.ctx) {
                    Some(lo)
                } else if v_s > hi.as_scalar_or_px(self.ctx) {
                    Some(hi)
                } else {
                    Some(val)
                }
            }
            "abs" if args.len() == 1 => {
                let a = args[0];
                Some(CalcPair {
                    px: a.px.abs(),
                    pct: a.pct.abs(),
                    num: a.num.abs(),
                    has_dim: a.has_dim,
                    has_pct: a.has_pct,
                })
            }
            "sign" if args.len() == 1 => {
                let v = args[0].as_scalar_or_px(self.ctx);
                let s = if v > 0.0 {
                    1.0
                } else if v < 0.0 {
                    -1.0
                } else {
                    0.0
                };
                Some(CalcPair::scalar(s))
            }
            "mod" if args.len() == 2 => {
                let (a, b) = (args[0], args[1]);
                let bv = b.as_scalar_or_px(self.ctx);
                if bv.abs() <= f32::EPSILON {
                    return None;
                }
                let av = a.as_scalar_or_px(self.ctx);
                let r = av.rem_euclid(bv.abs()) * if bv < 0.0 { -1.0 } else { 1.0 };
                Some(wrap_like(a, r))
            }
            "rem" if args.len() == 2 => {
                let (a, b) = (args[0], args[1]);
                let bv = b.as_scalar_or_px(self.ctx);
                if bv.abs() <= f32::EPSILON {
                    return None;
                }
                Some(wrap_like(a, a.as_scalar_or_px(self.ctx) % bv))
            }
            "sin" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.sin())),
            "cos" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.cos())),
            "tan" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.tan())),
            "asin" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.asin())),
            "acos" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.acos())),
            "atan" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.atan())),
            "atan2" if args.len() == 2 => Some(CalcPair::scalar(
                args[0].as_scalar_or_px(self.ctx).atan2(args[1].as_scalar_or_px(self.ctx)),
            )),
            "pow" if args.len() == 2 => Some(CalcPair::scalar(args[0].num.powf(args[1].num))),
            "sqrt" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.sqrt())),
            "hypot" if !args.is_empty() => {
                let first = args[0];
                let sum_sq: f32 = args
                    .iter()
                    .map(|a| {
                        let v = a.as_scalar_or_px(self.ctx);
                        v * v
                    })
                    .sum();
                Some(wrap_like(first, sum_sq.sqrt()))
            }
            "log" if (1..=2).contains(&args.len()) => {
                let res = if args.len() == 2 {
                    args[0].num.log(args[1].num)
                } else {
                    args[0].num.ln()
                };
                Some(CalcPair::scalar(res))
            }
            "exp" if args.len() == 1 => Some(CalcPair::scalar(args[0].num.exp())),
            _ => None,
        }
    }

    fn parse_round(&mut self, depth: usize) -> Option<CalcPair> {
        let mut strategy = 0u8; // 0=nearest, 1=up, 2=down, 3=to-zero
        let saved = self.pos;
        if let Some(b) = self.peek()
            && b.is_ascii_alphabetic()
        {
            let st = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_alphanumeric() || self.bytes[self.pos] == b'-')
            {
                self.pos += 1;
            }
            let kw = core::str::from_utf8(&self.bytes[st..self.pos]).ok()?;
            match kw.to_ascii_lowercase().as_str() {
                "nearest" => strategy = 0,
                "up" => strategy = 1,
                "down" => strategy = 2,
                "to-zero" => strategy = 3,
                _ => self.pos = saved,
            }
            if self.pos != saved && self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        let a = self.parse_expr(depth)?;
        let step = if self.peek() == Some(b',') {
            self.pos += 1;
            let b = self.parse_expr(depth)?;
            b.as_scalar_or_px(self.ctx)
        } else {
            1.0
        };
        if self.peek() != Some(b')') || step.abs() <= f32::EPSILON {
            return None;
        }
        self.pos += 1;
        let av = a.as_scalar_or_px(self.ctx);
        let q = av / step;
        let rq = match strategy {
            0 => q.round(),
            1 => q.ceil(),
            2 => q.floor(),
            _ => q.trunc(),
        };
        Some(wrap_like(a, rq * step))
    }

    fn parse_atom(&mut self) -> Option<CalcPair> {
        self.skip_ws();
        let start = self.pos;
        if self.pos < self.bytes.len() && (self.bytes[self.pos] == b'+' || self.bytes[self.pos] == b'-')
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
        if digits && self.pos + 1 < self.bytes.len() && (self.bytes[self.pos] == b'e' || self.bytes[self.pos] == b'E') {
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
        match unit.to_ascii_lowercase().as_str() {
            "deg" => return Some(CalcPair::scalar(num.to_radians())),
            "rad" => return Some(CalcPair::scalar(num)),
            "turn" => return Some(CalcPair::scalar(num * core::f32::consts::TAU)),
            "grad" => return Some(CalcPair::scalar((num * 0.9).to_radians())),
            _ => {}
        }
        let px = convert_length_unit(num, unit, self.ctx)?;
        Some(CalcPair::px(px))
    }
}

fn wrap_like(template: CalcPair, resolved: f32) -> CalcPair {
    if template.has_dim {
        CalcPair::px(resolved)
    } else if template.has_pct {
        CalcPair::pct(resolved)
    } else {
        CalcPair::scalar(resolved)
    }
}
