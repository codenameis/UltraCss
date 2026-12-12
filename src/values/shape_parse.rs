use crate::calc::CalcContext;
use crate::tokenizer::ascii_lower_buf;

use super::complex_parse::{CssLengthPct, default_box_center, parse_len_pct, unquote_css_string};
use super::grammar_parse::{
    fn_name_and_inner, is_valid_quoted_string, split_top_level_comma, split_top_level_ws,
};

/// Parsed CSS `clip-path` shape descriptor.
#[derive(Clone, Debug, PartialEq)]
pub enum BasicShape {
    None,
    Url(String),
    GeometryBox(String),
    Inset {
        top: CssLengthPct,
        right: CssLengthPct,
        bottom: CssLengthPct,
        left: CssLengthPct,
        radius: Option<String>,
    },
    Circle {
        radius: Option<CssLengthPct>,
        center_x: CssLengthPct,
        center_y: CssLengthPct,
    },
    Ellipse {
        rx: Option<CssLengthPct>,
        ry: Option<CssLengthPct>,
        center_x: CssLengthPct,
        center_y: CssLengthPct,
    },
    Polygon {
        fill_rule: Option<String>,
        points: Vec<(CssLengthPct, CssLengthPct)>,
    },
    Path {
        fill_rule: Option<String>,
        data: String,
    },
}

fn geometry_box_name(tok: &str) -> Option<&'static str> {
    let mut gbuf = [0u8; 16];
    match ascii_lower_buf(tok, &mut gbuf).unwrap_or("") {
        "margin-box" => Some("margin-box"),
        "border-box" => Some("border-box"),
        "padding-box" => Some("padding-box"),
        "content-box" => Some("content-box"),
        "fill-box" => Some("fill-box"),
        "stroke-box" => Some("stroke-box"),
        "view-box" => Some("view-box"),
        _ => None,
    }
}

/// Parses a CSS `clip-path` declaration into a typed [`BasicShape`].
pub fn parse_clip_path(raw: &str, ctx: &CalcContext) -> Option<BasicShape> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if v.eq_ignore_ascii_case("none") {
        return Some(BasicShape::None);
    }
    let parts = split_top_level_ws(v);
    if parts.len() == 1
        && let Some(g) = geometry_box_name(parts[0])
    {
        return Some(BasicShape::GeometryBox(g.to_owned()));
    }
    let shape_tok = match parts.as_slice() {
        [only] => *only,
        [a, b] => {
            if geometry_box_name(a).is_some() {
                *b
            } else if geometry_box_name(b).is_some() {
                *a
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let (fname, inner) = fn_name_and_inner(shape_tok)?;
    let mut fbuf = [0u8; 12];
    match ascii_lower_buf(fname, &mut fbuf).unwrap_or("") {
        "url" => {
            if parts.len() != 1 || inner.is_empty() {
                return None;
            }
            Some(BasicShape::Url(unquote_css_string(inner)))
        }
        "inset" => parse_inset_shape(inner, ctx),
        "circle" => parse_circle_shape(inner, ctx),
        "ellipse" => parse_ellipse_shape(inner, ctx),
        "polygon" => parse_polygon_shape(inner, ctx),
        "path" => parse_path_shape(inner),
        _ => None,
    }
}

fn is_non_neg_shape_len(lp: CssLengthPct) -> bool {
    match lp {
        CssLengthPct::Px(v) | CssLengthPct::Pct(v) => v >= 0.0,
        CssLengthPct::Calc { px, pct } => !(pct == 0.0 && px < 0.0),
    }
}

pub(super) fn is_valid_round_radius_tokens(tokens: &[&str], ctx: &CalcContext) -> bool {
    let joined = tokens.join(" ");
    let (h_str, v_opt) = match crate::tokenizer::split_once_top_level(&joined, '/') {
        Some((h, v)) => {
            if crate::tokenizer::split_once_top_level(v, '/').is_some() {
                return false;
            }
            (h.trim(), Some(v.trim()))
        }
        None => (joined.trim(), None),
    };
    let check_side = |s: &str| -> bool {
        let toks = split_top_level_ws(s);
        !toks.is_empty()
            && toks.len() <= 4
            && toks
                .iter()
                .all(|t| parse_len_pct(t, ctx).is_some_and(is_non_neg_shape_len))
    };
    check_side(h_str) && v_opt.is_none_or(check_side)
}

fn parse_inset_shape(inner: &str, ctx: &CalcContext) -> Option<BasicShape> {
    let parts = split_top_level_ws(inner);
    let round_pos = parts.iter().position(|p| p.eq_ignore_ascii_case("round"));
    let (edges_slice, radius) = match round_pos {
        Some(idx) => {
            let rad_toks = parts.get(idx + 1..)?;
            if rad_toks.is_empty() || !is_valid_round_radius_tokens(rad_toks, ctx) {
                return None;
            }
            (&parts[..idx], Some(rad_toks.join(" ")))
        }
        None => (parts.as_slice(), None),
    };
    if edges_slice.is_empty() || edges_slice.len() > 4 {
        return None;
    }
    let mut vals = Vec::with_capacity(edges_slice.len());
    for e in edges_slice {
        vals.push(parse_len_pct(e, ctx)?);
    }
    let (top, right, bottom, left) = match vals.len() {
        1 => (vals[0], vals[0], vals[0], vals[0]),
        2 => (vals[0], vals[1], vals[0], vals[1]),
        3 => (vals[0], vals[1], vals[2], vals[1]),
        _ => (vals[0], vals[1], vals[2], vals[3]),
    };
    Some(BasicShape::Inset {
        top,
        right,
        bottom,
        left,
        radius,
    })
}

fn parse_circle_shape(inner: &str, ctx: &CalcContext) -> Option<BasicShape> {
    let parts = split_top_level_ws(inner);
    let at_pos = parts.iter().position(|p| p.eq_ignore_ascii_case("at"));
    let (rad_slice, center) = match at_pos {
        Some(idx) => (&parts[..idx], parse_center_xy(&parts[idx + 1..], ctx)?),
        None => (
            parts.as_slice(),
            (default_box_center(), default_box_center()),
        ),
    };
    let radius = match rad_slice {
        [] => None,
        [r] if r.eq_ignore_ascii_case("closest-side")
            || r.eq_ignore_ascii_case("farthest-side") =>
        {
            None
        }
        [r] => Some(parse_len_pct(r, ctx).filter(|&v| is_non_neg_shape_len(v))?),
        _ => return None,
    };
    Some(BasicShape::Circle {
        radius,
        center_x: center.0,
        center_y: center.1,
    })
}

fn parse_ellipse_shape(inner: &str, ctx: &CalcContext) -> Option<BasicShape> {
    let parts = split_top_level_ws(inner);
    let at_pos = parts.iter().position(|p| p.eq_ignore_ascii_case("at"));
    let (rad_slice, center) = match at_pos {
        Some(idx) => (&parts[..idx], parse_center_xy(&parts[idx + 1..], ctx)?),
        None => (
            parts.as_slice(),
            (default_box_center(), default_box_center()),
        ),
    };
    let (rx, ry) = match rad_slice {
        [] => (None, None),
        [a, b] => {
            let rx_v = if a.eq_ignore_ascii_case("closest-side")
                || a.eq_ignore_ascii_case("farthest-side")
            {
                None
            } else {
                Some(parse_len_pct(a, ctx).filter(|&v| is_non_neg_shape_len(v))?)
            };
            let ry_v = if b.eq_ignore_ascii_case("closest-side")
                || b.eq_ignore_ascii_case("farthest-side")
            {
                None
            } else {
                Some(parse_len_pct(b, ctx).filter(|&v| is_non_neg_shape_len(v))?)
            };
            (rx_v, ry_v)
        }
        _ => return None,
    };
    Some(BasicShape::Ellipse {
        rx,
        ry,
        center_x: center.0,
        center_y: center.1,
    })
}

#[derive(Clone, Copy)]
enum ShapePosTok {
    Center,
    Left,
    Right,
    Top,
    Bottom,
    Len(CssLengthPct),
}

fn classify_shape_pos(t: &str, ctx: &CalcContext) -> Option<ShapePosTok> {
    let mut pbuf = [0u8; 8];
    match ascii_lower_buf(t, &mut pbuf).unwrap_or("") {
        "center" => Some(ShapePosTok::Center),
        "left" => Some(ShapePosTok::Left),
        "right" => Some(ShapePosTok::Right),
        "top" => Some(ShapePosTok::Top),
        "bottom" => Some(ShapePosTok::Bottom),
        _ => parse_len_pct(t, ctx).map(ShapePosTok::Len),
    }
}

fn offset_from_far_edge(off: CssLengthPct) -> CssLengthPct {
    match off {
        CssLengthPct::Px(px) => CssLengthPct::Calc {
            px: -px,
            pct: 100.0,
        },
        CssLengthPct::Pct(pct) => CssLengthPct::Pct(100.0 - pct),
        CssLengthPct::Calc { px, pct } => CssLengthPct::Calc {
            px: -px,
            pct: 100.0 - pct,
        },
    }
}

fn parse_center_xy(tokens: &[&str], ctx: &CalcContext) -> Option<(CssLengthPct, CssLengthPct)> {
    let c50 = default_box_center();
    match tokens.len() {
        1 => match classify_shape_pos(tokens[0], ctx)? {
            ShapePosTok::Center => Some((c50, c50)),
            ShapePosTok::Left => Some((CssLengthPct::Pct(0.0), c50)),
            ShapePosTok::Right => Some((CssLengthPct::Pct(100.0), c50)),
            ShapePosTok::Top => Some((c50, CssLengthPct::Pct(0.0))),
            ShapePosTok::Bottom => Some((c50, CssLengthPct::Pct(100.0))),
            ShapePosTok::Len(x) => Some((x, c50)),
        },
        2 => {
            let a = classify_shape_pos(tokens[0], ctx)?;
            let b = classify_shape_pos(tokens[1], ctx)?;
            let x = match (a, b) {
                (
                    ShapePosTok::Left,
                    ShapePosTok::Top
                    | ShapePosTok::Bottom
                    | ShapePosTok::Center
                    | ShapePosTok::Len(_),
                )
                | (
                    ShapePosTok::Top | ShapePosTok::Bottom | ShapePosTok::Center,
                    ShapePosTok::Left,
                ) => CssLengthPct::Pct(0.0),
                (
                    ShapePosTok::Right,
                    ShapePosTok::Top
                    | ShapePosTok::Bottom
                    | ShapePosTok::Center
                    | ShapePosTok::Len(_),
                )
                | (
                    ShapePosTok::Top | ShapePosTok::Bottom | ShapePosTok::Center,
                    ShapePosTok::Right,
                ) => CssLengthPct::Pct(100.0),
                (
                    ShapePosTok::Center,
                    ShapePosTok::Center
                    | ShapePosTok::Top
                    | ShapePosTok::Bottom
                    | ShapePosTok::Len(_),
                ) => c50,
                (ShapePosTok::Top | ShapePosTok::Bottom, ShapePosTok::Center) => c50,
                (
                    ShapePosTok::Len(v),
                    ShapePosTok::Center
                    | ShapePosTok::Top
                    | ShapePosTok::Bottom
                    | ShapePosTok::Len(_),
                ) => v,
                _ => return None,
            };
            let y = match (a, b) {
                (
                    ShapePosTok::Top,
                    ShapePosTok::Left | ShapePosTok::Right | ShapePosTok::Center,
                )
                | (
                    ShapePosTok::Left
                    | ShapePosTok::Right
                    | ShapePosTok::Center
                    | ShapePosTok::Len(_),
                    ShapePosTok::Top,
                ) => CssLengthPct::Pct(0.0),
                (
                    ShapePosTok::Bottom,
                    ShapePosTok::Left | ShapePosTok::Right | ShapePosTok::Center,
                )
                | (
                    ShapePosTok::Left
                    | ShapePosTok::Right
                    | ShapePosTok::Center
                    | ShapePosTok::Len(_),
                    ShapePosTok::Bottom,
                ) => CssLengthPct::Pct(100.0),
                (
                    ShapePosTok::Center
                    | ShapePosTok::Left
                    | ShapePosTok::Right
                    | ShapePosTok::Len(_),
                    ShapePosTok::Center,
                )
                | (ShapePosTok::Center, ShapePosTok::Left | ShapePosTok::Right) => c50,
                (
                    ShapePosTok::Left
                    | ShapePosTok::Right
                    | ShapePosTok::Center
                    | ShapePosTok::Len(_),
                    ShapePosTok::Len(v),
                ) => v,
                _ => return None,
            };
            Some((x, y))
        }
        3 | 4 => {
            let mut x_val: Option<CssLengthPct> = None;
            let mut y_val: Option<CssLengthPct> = None;
            let mut i = 0usize;
            for _ in 0..2 {
                match classify_shape_pos(tokens.get(i)?, ctx)? {
                    ShapePosTok::Center => {
                        if x_val.is_none() && y_val.is_some() {
                            x_val = Some(c50);
                        } else if y_val.is_none() && x_val.is_some() {
                            y_val = Some(c50);
                        } else if x_val.is_none() && y_val.is_none() {
                            x_val = Some(c50);
                        } else {
                            return None;
                        }
                        i += 1;
                    }
                    edge @ (ShapePosTok::Left | ShapePosTok::Right) => {
                        if x_val.is_some() && y_val.is_none() && x_val == Some(c50) {
                            y_val = x_val.take();
                        }
                        if x_val.is_some() {
                            return None;
                        }
                        i += 1;
                        let pos = if let Some(&next) = tokens.get(i)
                            && let Some(ShapePosTok::Len(off)) = classify_shape_pos(next, ctx)
                        {
                            i += 1;
                            if matches!(edge, ShapePosTok::Left) {
                                off
                            } else {
                                offset_from_far_edge(off)
                            }
                        } else if matches!(edge, ShapePosTok::Left) {
                            CssLengthPct::Pct(0.0)
                        } else {
                            CssLengthPct::Pct(100.0)
                        };
                        x_val = Some(pos);
                    }
                    edge @ (ShapePosTok::Top | ShapePosTok::Bottom) => {
                        if y_val.is_some() {
                            return None;
                        }
                        i += 1;
                        let pos = if let Some(&next) = tokens.get(i)
                            && let Some(ShapePosTok::Len(off)) = classify_shape_pos(next, ctx)
                        {
                            i += 1;
                            if matches!(edge, ShapePosTok::Top) {
                                off
                            } else {
                                offset_from_far_edge(off)
                            }
                        } else if matches!(edge, ShapePosTok::Top) {
                            CssLengthPct::Pct(0.0)
                        } else {
                            CssLengthPct::Pct(100.0)
                        };
                        y_val = Some(pos);
                    }
                    ShapePosTok::Len(_) => return None,
                }
            }
            if i != tokens.len() {
                return None;
            }
            Some((x_val?, y_val?))
        }
        _ => None,
    }
}

fn parse_polygon_shape(inner: &str, ctx: &CalcContext) -> Option<BasicShape> {
    let args = split_top_level_comma(inner);
    if args.is_empty() {
        return None;
    }
    let mut fbuf = [0u8; 8];
    let (fill_rule, pts_start) =
        if let Some(r @ ("nonzero" | "evenodd")) = ascii_lower_buf(args[0], &mut fbuf) {
            (Some(r.to_owned()), 1usize)
        } else {
            (None, 0usize)
        };
    let pt_args = &args[pts_start..];
    if pt_args.is_empty() {
        return None;
    }
    let mut points = Vec::with_capacity(pt_args.len());
    for pair in pt_args {
        let ws = split_top_level_ws(pair);
        if ws.len() != 2 {
            return None;
        }
        points.push((parse_len_pct(ws[0], ctx)?, parse_len_pct(ws[1], ctx)?));
    }
    Some(BasicShape::Polygon { fill_rule, points })
}

fn parse_path_shape(inner: &str) -> Option<BasicShape> {
    let args = split_top_level_comma(inner);
    match args.as_slice() {
        [data] if is_valid_quoted_string(data) => Some(BasicShape::Path {
            fill_rule: None,
            data: unquote_css_string(data),
        }),
        [rule, data] if is_valid_quoted_string(data) => {
            let mut rbuf = [0u8; 8];
            let r = ascii_lower_buf(rule, &mut rbuf)?;
            if !matches!(r, "nonzero" | "evenodd") {
                return None;
            }
            Some(BasicShape::Path {
                fill_rule: Some(r.to_owned()),
                data: unquote_css_string(data),
            })
        }
        _ => None,
    }
}
