use crate::calc::{CalcContext, CalcPair, MAX_CALC_DEPTH, Parser};
use crate::tokenizer::ascii_lower_buf;

/// Finite clamping ceiling for `infinity`, `-infinity`, and overflowed CSS math outputs.
pub(crate) const MAX_CALC_CLAMP: f32 = 1.0e30;

/// Clamps resolved CSS calculation results (`NaN -> 0.0`, `±inf -> ±MAX_CALC_CLAMP`).
#[inline]
pub(crate) fn clamp_calc_float(v: f32) -> f32 {
    if v.is_nan() {
        0.0
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            MAX_CALC_CLAMP
        } else {
            -MAX_CALC_CLAMP
        }
    } else {
        v.clamp(-MAX_CALC_CLAMP, MAX_CALC_CLAMP)
    }
}

pub(crate) fn eval_stepped_pair(
    a: CalcPair,
    b: CalcPair,
    ctx: &CalcContext,
    f: impl FnOnce(f32, f32) -> f32,
) -> Option<CalcPair> {
    if !a.same_domain(b) {
        return None;
    }
    let all_pct = a.is_pure_pct() && b.is_pure_pct();
    let av = a.domain_scalar(all_pct, ctx);
    let bv = b.domain_scalar(all_pct, ctx);
    let resolved = f(av, bv);
    if all_pct {
        Some(CalcPair::pct(resolved))
    } else if a.has_dim || a.has_pct || b.has_dim || b.has_pct {
        Some(CalcPair::px(resolved))
    } else if a.has_angle {
        Some(CalcPair::angle(resolved))
    } else {
        Some(CalcPair::scalar(resolved))
    }
}

fn domain_nan_pair(sample: CalcPair, all_pct: bool) -> CalcPair {
    if all_pct {
        CalcPair::pct(f32::NAN)
    } else if sample.has_dim || sample.has_pct {
        CalcPair::px(f32::NAN)
    } else {
        wrap_like(sample, f32::NAN)
    }
}

pub(crate) fn wrap_like(template: CalcPair, resolved: f32) -> CalcPair {
    if template.has_dim {
        CalcPair::px(resolved)
    } else if template.has_pct {
        CalcPair::pct(resolved)
    } else if template.has_angle {
        CalcPair::angle(resolved)
    } else {
        CalcPair::scalar(resolved)
    }
}

impl<'a> Parser<'a> {
    pub(crate) fn parse_func(&mut self, name: &str, depth: usize) -> Option<CalcPair> {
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
        let mut fbuf = [0u8; 24];
        let low = ascii_lower_buf(name, &mut fbuf).unwrap_or("");
        match low {
            "calc" if args.len() == 1 => Some(args[0]),
            "min" | "max" if !args.is_empty() => {
                if !args.iter().all(|&a| a.same_domain(args[0])) {
                    return None;
                }
                let is_min = low == "min";
                let all_pct = args.iter().all(|a| a.is_pure_pct());
                for &a in &args {
                    if a.domain_scalar(all_pct, self.ctx).is_nan() {
                        return Some(domain_nan_pair(args[0], all_pct));
                    }
                }
                let mut best = args[0];
                let mut best_v = best.domain_scalar(all_pct, self.ctx);
                for &a in &args[1..] {
                    let av = a.domain_scalar(all_pct, self.ctx);
                    if (is_min && av < best_v) || (!is_min && av > best_v) {
                        best = a;
                        best_v = av;
                    }
                }
                Some(best)
            }
            "clamp" if args.len() == 3 => {
                let (lo, val, hi) = (args[0], args[1], args[2]);
                if !lo.same_domain(val) || !val.same_domain(hi) {
                    return None;
                }
                let all_pct = lo.is_pure_pct() && val.is_pure_pct() && hi.is_pure_pct();
                let lo_s = lo.domain_scalar(all_pct, self.ctx);
                let v_s = val.domain_scalar(all_pct, self.ctx);
                let hi_s = hi.domain_scalar(all_pct, self.ctx);
                if lo_s.is_nan() || v_s.is_nan() || hi_s.is_nan() {
                    return Some(domain_nan_pair(lo, all_pct));
                }
                let (inner, inner_s) = if v_s < hi_s { (val, v_s) } else { (hi, hi_s) };
                Some(if lo_s >= inner_s { lo } else { inner })
            }
            "abs" if args.len() == 1 => {
                let a = args[0];
                if a.has_dim && a.has_pct {
                    Some(CalcPair::px(a.as_scalar_or_px(self.ctx).abs()))
                } else {
                    Some(CalcPair {
                        px: if a.has_dim { a.px.abs() } else { 0.0 },
                        pct: if a.has_pct { a.pct.abs() } else { 0.0 },
                        num: if a.has_angle || a.is_scalar() {
                            a.num.abs()
                        } else {
                            0.0
                        },
                        has_dim: a.has_dim,
                        has_pct: a.has_pct,
                        has_angle: a.has_angle,
                    })
                }
            }
            "sign" if args.len() == 1 => {
                let v = args[0].domain_scalar(args[0].is_pure_pct(), self.ctx);
                let s = if v.is_nan() {
                    f32::NAN
                } else if v == 0.0 {
                    v
                } else if v > 0.0 {
                    1.0
                } else {
                    -1.0
                };
                Some(CalcPair::scalar(s))
            }
            "mod" if args.len() == 2 => eval_stepped_pair(args[0], args[1], self.ctx, |av, bv| {
                if av.is_nan() || bv.is_nan() || bv == 0.0 || av.is_infinite() {
                    return f32::NAN;
                }
                if bv.is_infinite() {
                    return if (av >= 0.0 && bv > 0.0) || (av <= 0.0 && bv < 0.0) {
                        av
                    } else {
                        f32::NAN
                    };
                }
                let r = av % bv;
                if r == 0.0 {
                    0.0_f32.copysign(bv)
                } else if (r < 0.0) != (bv < 0.0) {
                    r + bv
                } else {
                    r
                }
            }),
            "rem" if args.len() == 2 => eval_stepped_pair(args[0], args[1], self.ctx, |av, bv| {
                if av.is_nan() || bv.is_nan() || bv == 0.0 || av.is_infinite() {
                    return f32::NAN;
                }
                if bv.is_infinite() {
                    return av;
                }
                av % bv
            }),
            "sin" if args.len() == 1 && !args[0].has_dim && !args[0].has_pct => {
                Some(CalcPair::scalar(args[0].num.sin()))
            }
            "cos" if args.len() == 1 && !args[0].has_dim && !args[0].has_pct => {
                Some(CalcPair::scalar(args[0].num.cos()))
            }
            "tan" if args.len() == 1 && !args[0].has_dim && !args[0].has_pct => {
                Some(CalcPair::scalar(args[0].num.tan()))
            }
            "asin" if args.len() == 1 && args[0].is_scalar() => {
                Some(CalcPair::angle(args[0].num.asin()))
            }
            "acos" if args.len() == 1 && args[0].is_scalar() => {
                Some(CalcPair::angle(args[0].num.acos()))
            }
            "atan" if args.len() == 1 && args[0].is_scalar() => {
                Some(CalcPair::angle(args[0].num.atan()))
            }
            "atan2" if args.len() == 2 => {
                if !args[0].same_domain(args[1]) {
                    return None;
                }
                let all_pct = args[0].is_pure_pct() && args[1].is_pure_pct();
                Some(CalcPair::angle(
                    args[0]
                        .domain_scalar(all_pct, self.ctx)
                        .atan2(args[1].domain_scalar(all_pct, self.ctx)),
                ))
            }
            "pow" if args.len() == 2 && args[0].is_scalar() && args[1].is_scalar() => {
                Some(CalcPair::scalar(args[0].num.powf(args[1].num)))
            }
            "sqrt" if args.len() == 1 && args[0].is_scalar() => {
                Some(CalcPair::scalar(args[0].num.sqrt()))
            }
            "hypot" if !args.is_empty() => {
                if !args.iter().all(|&a| a.same_domain(args[0])) {
                    return None;
                }
                let all_pct = args.iter().all(|a| a.is_pure_pct());
                let sum_sq: f32 = args
                    .iter()
                    .map(|a| {
                        let v = a.domain_scalar(all_pct, self.ctx);
                        v * v
                    })
                    .sum();
                let r = sum_sq.sqrt();
                if all_pct {
                    Some(CalcPair::pct(r))
                } else if args.iter().any(|a| a.has_dim || a.has_pct) {
                    Some(CalcPair::px(r))
                } else {
                    Some(wrap_like(args[0], r))
                }
            }
            "log" if (1..=2).contains(&args.len()) && args.iter().all(|a| a.is_scalar()) => {
                let res = if args.len() == 2 {
                    args[0].num.log(args[1].num)
                } else {
                    args[0].num.ln()
                };
                Some(CalcPair::scalar(res))
            }
            "exp" if args.len() == 1 && args[0].is_scalar() => {
                Some(CalcPair::scalar(args[0].num.exp()))
            }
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
            let mut kbuf = [0u8; 16];
            match ascii_lower_buf(kw, &mut kbuf).unwrap_or("") {
                "nearest" => strategy = 0,
                "up" => strategy = 1,
                "down" => strategy = 2,
                "to-zero" => strategy = 3,
                _ => self.pos = saved,
            }
            if self.pos != saved {
                if self.peek() != Some(b',') {
                    return None;
                }
                self.pos += 1;
            }
        }
        let a = self.parse_expr(depth)?;
        let b = if self.peek() == Some(b',') {
            self.pos += 1;
            self.parse_expr(depth)?
        } else {
            CalcPair::scalar(1.0)
        };
        if self.peek() != Some(b')') {
            return None;
        }
        self.pos += 1;
        eval_stepped_pair(a, b, self.ctx, |av, step| {
            let s = step.abs();
            if av.is_nan() || s.is_nan() || s == 0.0 || (av.is_infinite() && s.is_infinite()) {
                return f32::NAN;
            }
            if av.is_infinite() {
                return av;
            }
            if s.is_infinite() {
                return match strategy {
                    0 | 3 => 0.0_f32.copysign(av),
                    1 => {
                        if av > 0.0 {
                            f32::INFINITY
                        } else {
                            0.0_f32.copysign(av)
                        }
                    }
                    _ => {
                        if av < 0.0 {
                            f32::NEG_INFINITY
                        } else {
                            0.0_f32.copysign(av)
                        }
                    }
                };
            }
            let q = av / s;
            let rq = match strategy {
                0 => {
                    let n = (q + 0.5).floor();
                    if n == 0.0 { 0.0_f32.copysign(av) } else { n }
                }
                1 => q.ceil(),
                2 => q.floor(),
                _ => q.trunc(),
            };
            rq * s
        })
    }
}
