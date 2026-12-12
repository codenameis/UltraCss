use crate::calc::{
    CalcContext, CalcValue, MAX_CALC_DEPTH, convert_length_unit, sanitize_linear_bases,
};

const PERCENT_DIVISOR: f32 = 100.0;

/// Flattened first-order linear combination across core CSS length units (`px`, `%`,
/// font, viewport, and container units) for O(1) dot-product evaluation during cascade.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinearCalc {
    pub px: f32,
    pub pct: f32,
    pub em: f32,
    pub rem: f32,
    pub vw: f32,
    pub vh: f32,
    pub vmin: f32,
    pub vmax: f32,
    pub cqi: f32,
    pub cqb: f32,
    pub cqw: f32,
    pub cqh: f32,
    pub has_pct: bool,
    pub has_dim: bool,
}

impl LinearCalc {
    #[inline(always)]
    pub const fn uses_cq_units(self) -> bool {
        self.cqi != 0.0 || self.cqb != 0.0 || self.cqw != 0.0 || self.cqh != 0.0
    }

    #[inline(always)]
    pub const fn uses_root_font_units(self) -> bool {
        self.rem != 0.0
    }

    /// Evaluates the normalized linear expression via flat dot product against `ctx`.
    #[inline]
    pub fn eval(self, ctx: &CalcContext) -> CalcValue {
        let b = sanitize_linear_bases(ctx);
        let rel_pct = (self.vw * b.vw
            + self.vh * b.vh
            + self.vmin * b.vmin
            + self.vmax * b.vmax
            + self.cqi * b.cqi
            + self.cqb * b.cqb
            + self.cqw * b.cqw
            + self.cqh * b.cqh)
            / PERCENT_DIVISOR;
        let px = self.px + self.em * b.elem_fs + self.rem * b.root_fs + rel_pct;
        if self.has_pct && !self.has_dim && px == 0.0 {
            CalcValue::pct(self.pct)
        } else {
            CalcValue {
                px,
                pct: self.pct,
                is_pct_only: false,
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct LinearTerm {
    c: LinearCalc,
    num: f32,
}

impl LinearTerm {
    #[inline]
    fn scalar(num: f32) -> Self {
        Self {
            c: LinearCalc::default(),
            num,
        }
    }

    #[inline]
    fn is_scalar(self) -> bool {
        !self.c.has_dim && !self.c.has_pct
    }

    fn all_finite(self) -> bool {
        self.num.is_finite()
            && self.c.px.is_finite()
            && self.c.pct.is_finite()
            && self.c.em.is_finite()
            && self.c.rem.is_finite()
            && self.c.vw.is_finite()
            && self.c.vh.is_finite()
            && self.c.vmin.is_finite()
            && self.c.vmax.is_finite()
            && self.c.cqi.is_finite()
            && self.c.cqb.is_finite()
            && self.c.cqw.is_finite()
            && self.c.cqh.is_finite()
    }

    fn add(self, rhs: Self, sign: f32) -> Self {
        Self {
            c: LinearCalc {
                px: self.c.px + sign * rhs.c.px,
                pct: self.c.pct + sign * rhs.c.pct,
                em: self.c.em + sign * rhs.c.em,
                rem: self.c.rem + sign * rhs.c.rem,
                vw: self.c.vw + sign * rhs.c.vw,
                vh: self.c.vh + sign * rhs.c.vh,
                vmin: self.c.vmin + sign * rhs.c.vmin,
                vmax: self.c.vmax + sign * rhs.c.vmax,
                cqi: self.c.cqi + sign * rhs.c.cqi,
                cqb: self.c.cqb + sign * rhs.c.cqb,
                cqw: self.c.cqw + sign * rhs.c.cqw,
                cqh: self.c.cqh + sign * rhs.c.cqh,
                has_pct: self.c.has_pct || rhs.c.has_pct,
                has_dim: self.c.has_dim || rhs.c.has_dim,
            },
            num: self.num + sign * rhs.num,
        }
    }

    fn scale(self, s: f32) -> Self {
        Self {
            c: LinearCalc {
                px: self.c.px * s,
                pct: self.c.pct * s,
                em: self.c.em * s,
                rem: self.c.rem * s,
                vw: self.c.vw * s,
                vh: self.c.vh * s,
                vmin: self.c.vmin * s,
                vmax: self.c.vmax * s,
                cqi: self.c.cqi * s,
                cqb: self.c.cqb * s,
                cqw: self.c.cqw * s,
                cqh: self.c.cqh * s,
                has_pct: self.c.has_pct,
                has_dim: self.c.has_dim,
            },
            num: self.num * s,
        }
    }
}

/// Attempts to parse and fold a pure linear CSS `calc(...)` expression into [`LinearCalc`].
/// Returns `None` for non-linear math functions (`min`/`max`/`clamp`/trig) or unsupported units.
pub fn try_normalize_linear_calc(raw: &str) -> Option<LinearCalc> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let mut parser = LinearParser {
        bytes: s.as_bytes(),
        pos: 0,
    };
    let term = parser.parse_expr(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() || !term.all_finite() {
        return None;
    }
    if !term.c.has_dim && !term.c.has_pct {
        return None;
    }
    Some(term.c)
}

struct LinearParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> LinearParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self, depth: usize) -> Option<LinearTerm> {
        if depth >= MAX_CALC_DEPTH {
            return None;
        }
        let mut lhs = self.parse_term(depth)?;
        loop {
            self.skip_ws();
            let sign = match self.bytes.get(self.pos).copied() {
                Some(b'+') => {
                    self.pos += 1;
                    1.0
                }
                Some(b'-') => {
                    self.pos += 1;
                    -1.0
                }
                _ => break,
            };
            let rhs = self.parse_term(depth)?;
            lhs = lhs.add(rhs, sign);
        }
        Some(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> Option<LinearTerm> {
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
                if rhs.is_scalar() {
                    lhs = lhs.scale(rhs.num);
                } else if lhs.is_scalar() {
                    lhs = rhs.scale(lhs.num);
                } else {
                    return None;
                }
            } else {
                if !rhs.is_scalar() || rhs.num.abs() <= f32::EPSILON {
                    return None;
                }
                lhs = lhs.scale(1.0 / rhs.num);
            }
        }
        Some(lhs)
    }

    fn parse_factor(&mut self, depth: usize) -> Option<LinearTerm> {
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
            let st = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_alphanumeric() || self.bytes[self.pos] == b'-')
            {
                self.pos += 1;
            }
            let ident = core::str::from_utf8(&self.bytes[st..self.pos]).ok()?;
            if self.bytes.get(self.pos) == Some(&b'(') {
                if !ident.eq_ignore_ascii_case("calc") {
                    return None;
                }
                self.pos += 1;
                let inner = self.parse_expr(depth + 1)?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                return Some(inner);
            }
            if ident.eq_ignore_ascii_case("pi") {
                return Some(LinearTerm::scalar(core::f32::consts::PI));
            }
            if ident.eq_ignore_ascii_case("e") {
                return Some(LinearTerm::scalar(core::f32::consts::E));
            }
            return None;
        }
        if b == b'-'
            && self
                .bytes
                .get(self.pos + 1)
                .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'(')
        {
            self.pos += 1;
            return Some(self.parse_factor(depth + 1)?.scale(-1.0));
        }
        self.parse_atom()
    }

    fn parse_atom(&mut self) -> Option<LinearTerm> {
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
        let num: f32 = core::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse()
            .ok()?;
        if !num.is_finite() {
            return None;
        }
        if self.bytes.get(self.pos) == Some(&b'%') {
            self.pos += 1;
            return Some(LinearTerm {
                c: LinearCalc {
                    pct: num,
                    has_pct: true,
                    ..LinearCalc::default()
                },
                num: 0.0,
            });
        }
        let u_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
            self.pos += 1;
        }
        let unit = core::str::from_utf8(&self.bytes[u_start..self.pos]).ok()?;
        if unit.is_empty() {
            return Some(LinearTerm::scalar(num));
        }
        let mut c = LinearCalc {
            has_dim: true,
            ..LinearCalc::default()
        };
        if unit.eq_ignore_ascii_case("em") {
            c.em = num;
        } else if unit.eq_ignore_ascii_case("rem") {
            c.rem = num;
        } else if unit.eq_ignore_ascii_case("vw") {
            c.vw = num;
        } else if unit.eq_ignore_ascii_case("vh") {
            c.vh = num;
        } else if unit.eq_ignore_ascii_case("vmin") {
            c.vmin = num;
        } else if unit.eq_ignore_ascii_case("vmax") {
            c.vmax = num;
        } else if unit.eq_ignore_ascii_case("cqi") {
            c.cqi = num;
        } else if unit.eq_ignore_ascii_case("cqb") {
            c.cqb = num;
        } else if unit.eq_ignore_ascii_case("cqw") {
            c.cqw = num;
        } else if unit.eq_ignore_ascii_case("cqh") {
            c.cqh = num;
        } else if unit.eq_ignore_ascii_case("px")
            || unit.eq_ignore_ascii_case("pt")
            || unit.eq_ignore_ascii_case("pc")
            || unit.eq_ignore_ascii_case("in")
            || unit.eq_ignore_ascii_case("cm")
            || unit.eq_ignore_ascii_case("mm")
            || unit.eq_ignore_ascii_case("q")
        {
            c.px = convert_length_unit(num, unit, &CalcContext::default())?;
        } else {
            return None;
        }
        Some(LinearTerm { c, num: 0.0 })
    }
}
