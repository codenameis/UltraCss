use crate::calc::CalcContext;
use crate::tokenizer::ascii_lower_buf;

use super::complex_parse::{CssLengthPct, parse_len_pct, parse_pct_only, unquote_css_string};
use super::grammar_parse::{
    fn_name_and_inner, is_valid_ident, is_valid_quoted_string, split_top_level_comma,
    split_top_level_ws,
};

/// Typed CSS Grid track size specification.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackSize {
    Px(f32),
    Pct(f32),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
    Calc { px: f32, pct: f32 },
    MinMax(Box<TrackSize>, Box<TrackSize>),
    FitContent(CssLengthPct),
}

/// Grid `repeat(<count>, ...)` repetition mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatCount {
    Count(u32),
    AutoFill,
    AutoFit,
}

/// Item inside `grid-template-columns` / `grid-template-rows`.
#[derive(Clone, Debug, PartialEq)]
pub enum GridTrackItem {
    Track(TrackSize),
    Repeat(RepeatCount, Vec<TrackSize>),
    LineNames(Vec<String>),
}

/// Step boundary keyword inside CSS `steps(n, <pos>)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepPosition {
    JumpStart,
    JumpEnd,
    JumpNone,
    JumpBoth,
}

/// Typed CSS easing / timing function descriptor.
#[derive(Clone, Debug, PartialEq)]
pub enum TimingFunction {
    Ease,
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    StepStart,
    StepEnd,
    CubicBezier(f32, f32, f32, f32),
    Steps(i32, StepPosition),
    LinearStops(Vec<(f32, Option<f32>)>),
}

/// Typed CSS `content` item node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentItem {
    Normal,
    None,
    Text(String),
    OpenQuote,
    CloseQuote,
    NoOpenQuote,
    NoCloseQuote,
    Attr(String),
    Url(String),
    Counter {
        name: String,
        style: Option<String>,
    },
    Counters {
        name: String,
        separator: String,
        style: Option<String>,
    },
}

/// Parses CSS `grid-template-columns` / `grid-template-rows` into [`GridTrackItem`] AST nodes.
pub fn parse_grid_track_list(raw: &str, ctx: &CalcContext) -> Option<Vec<GridTrackItem>> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if v.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let parts = split_top_level_ws(v);
    let mut items = Vec::with_capacity(parts.len());
    for tok in parts {
        if tok.starts_with('[') && tok.ends_with(']') {
            let names: Vec<String> = tok[1..tok.len() - 1]
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            items.push(GridTrackItem::LineNames(names));
            continue;
        }
        if let Some((fname, inner)) = fn_name_and_inner(tok)
            && fname.eq_ignore_ascii_case("repeat")
        {
            let args = split_top_level_comma(inner);
            if args.len() != 2 {
                return None;
            }
            let mut rbuf = [0u8; 16];
            let rep_count = match ascii_lower_buf(args[0], &mut rbuf).unwrap_or("") {
                "auto-fill" => RepeatCount::AutoFill,
                "auto-fit" => RepeatCount::AutoFit,
                _ => {
                    let n: u32 = args[0].parse().ok().filter(|&n| n >= 1)?;
                    RepeatCount::Count(n)
                }
            };
            let track_parts = split_top_level_ws(args[1]);
            let mut sub_tracks = Vec::new();
            for sub in track_parts {
                if sub.starts_with('[') && sub.ends_with(']') {
                    continue;
                }
                sub_tracks.push(parse_track_size(sub, ctx)?);
            }
            if sub_tracks.is_empty() {
                return None;
            }
            items.push(GridTrackItem::Repeat(rep_count, sub_tracks));
            continue;
        }
        items.push(GridTrackItem::Track(parse_track_size(tok, ctx)?));
    }
    Some(items)
}

/// Parses comma-separated `transition-timing-function` / `animation-timing-function` layers.
pub fn parse_timing_functions(raw: &str) -> Option<Vec<TimingFunction>> {
    let items = split_top_level_comma(raw.trim());
    if items.is_empty() || items.iter().any(|s| s.is_empty()) {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let mut ibuf = [0u8; 16];
        let tf = match ascii_lower_buf(item, &mut ibuf).unwrap_or("") {
            "ease" => TimingFunction::Ease,
            "linear" => TimingFunction::Linear,
            "ease-in" => TimingFunction::EaseIn,
            "ease-out" => TimingFunction::EaseOut,
            "ease-in-out" => TimingFunction::EaseInOut,
            "step-start" => TimingFunction::StepStart,
            "step-end" => TimingFunction::StepEnd,
            _ => {
                let (fname, inner) = fn_name_and_inner(item)?;
                let mut fbuf = [0u8; 16];
                match ascii_lower_buf(fname, &mut fbuf).unwrap_or("") {
                    "cubic-bezier" => {
                        let args = split_top_level_comma(inner);
                        if args.len() != 4 {
                            return None;
                        }
                        let mut c = [0.0f32; 4];
                        for (idx, a) in args.iter().enumerate() {
                            let val: f32 = a.parse().ok().filter(|n: &f32| n.is_finite())?;
                            if (idx == 0 || idx == 2) && !(0.0..=1.0).contains(&val) {
                                return None;
                            }
                            c[idx] = val;
                        }
                        TimingFunction::CubicBezier(c[0], c[1], c[2], c[3])
                    }
                    "steps" => {
                        let args = split_top_level_comma(inner);
                        if args.is_empty() || args.len() > 2 {
                            return None;
                        }
                        let cnt: i32 = args[0].parse().ok().filter(|&n| n >= 1)?;
                        let pos = match args.get(1) {
                            None => StepPosition::JumpEnd,
                            Some(p) => {
                                let mut pbuf = [0u8; 16];
                                match ascii_lower_buf(p, &mut pbuf).unwrap_or("") {
                                    "start" | "jump-start" => StepPosition::JumpStart,
                                    "end" | "jump-end" => StepPosition::JumpEnd,
                                    "jump-none" => StepPosition::JumpNone,
                                    "jump-both" => StepPosition::JumpBoth,
                                    _ => return None,
                                }
                            }
                        };
                        if pos == StepPosition::JumpNone && cnt < 2 {
                            return None;
                        }
                        TimingFunction::Steps(cnt, pos)
                    }
                    "linear" => {
                        if inner.is_empty() {
                            return None;
                        }
                        let stops_raw = split_top_level_comma(inner);
                        if stops_raw.len() < 2 || stops_raw.iter().any(|s| s.is_empty()) {
                            return None;
                        }
                        let mut stops = Vec::with_capacity(stops_raw.len());
                        for st in stops_raw {
                            let ws = split_top_level_ws(st);
                            if ws.is_empty() || ws.len() > 3 {
                                return None;
                            }
                            let out_v: f32 =
                                ws[0].parse().ok().filter(|n: &f32| n.is_finite())?;
                            let pct_1 = match ws.get(1) {
                                Some(p) => Some(parse_pct_only(p, &CalcContext::default())?),
                                None => None,
                            };
                            stops.push((out_v, pct_1));
                            if let Some(p2) = ws.get(2) {
                                let pct_2 = parse_pct_only(p2, &CalcContext::default())?;
                                stops.push((out_v, Some(pct_2)));
                            }
                        }
                        TimingFunction::LinearStops(stops)
                    }
                    _ => return None,
                }
            }
        };
        out.push(tf);
    }
    Some(out)
}

fn parse_content_token(tok: &str) -> Option<ContentItem> {
    if is_valid_quoted_string(tok) {
        return Some(ContentItem::Text(unquote_css_string(tok)));
    }
    let mut tbuf = [0u8; 16];
    let item = match ascii_lower_buf(tok, &mut tbuf).unwrap_or("") {
        "normal" => ContentItem::Normal,
        "none" => ContentItem::None,
        "open-quote" => ContentItem::OpenQuote,
        "close-quote" => ContentItem::CloseQuote,
        "no-open-quote" => ContentItem::NoOpenQuote,
        "no-close-quote" => ContentItem::NoCloseQuote,
        _ => {
            let (fname, inner) = fn_name_and_inner(tok)?;
            let mut fbuf = [0u8; 16];
            match ascii_lower_buf(fname, &mut fbuf).unwrap_or("") {
                "attr" => {
                    let attr_ws = split_top_level_ws(inner);
                    let attr_name = *attr_ws.first()?;
                    if !is_valid_ident(attr_name) {
                        return None;
                    }
                    ContentItem::Attr(inner.trim().to_owned())
                }
                "url" => {
                    if inner.is_empty() {
                        return None;
                    }
                    ContentItem::Url(unquote_css_string(inner))
                }
                "image-set" => parse_image_set_content_url(inner)?,
                "counter" => {
                    let args = split_top_level_comma(inner);
                    if args.is_empty() || args.len() > 2 || !is_valid_ident(args[0]) {
                        return None;
                    }
                    let style = match args.get(1) {
                        Some(&s) => {
                            if !is_valid_ident(s) {
                                return None;
                            }
                            Some(s.to_owned())
                        }
                        None => None,
                    };
                    ContentItem::Counter {
                        name: args[0].to_owned(),
                        style,
                    }
                }
                "counters" => {
                    let args = split_top_level_comma(inner);
                    if args.len() < 2
                        || args.len() > 3
                        || !is_valid_ident(args[0])
                        || !is_valid_quoted_string(args[1])
                    {
                        return None;
                    }
                    let style = match args.get(2) {
                        Some(&s) => {
                            if !is_valid_ident(s) {
                                return None;
                            }
                            Some(s.to_owned())
                        }
                        None => None,
                    };
                    ContentItem::Counters {
                        name: args[0].to_owned(),
                        separator: unquote_css_string(args[1]),
                        style,
                    }
                }
                _ => return None,
            }
        }
    };
    Some(item)
}

fn parse_image_set_content_url(inner: &str) -> Option<ContentItem> {
    let cands = split_top_level_comma(inner);
    if cands.is_empty() || cands.iter().any(|c| c.is_empty()) {
        return None;
    }
    let mut first_url: Option<String> = None;
    for cand in cands {
        let ws = split_top_level_ws(cand);
        let src_tok = *ws.first()?;
        let url = if is_valid_quoted_string(src_tok) {
            unquote_css_string(src_tok)
        } else if let Some((uf, u_inner)) = fn_name_and_inner(src_tok)
            && uf.eq_ignore_ascii_case("url")
            && !u_inner.is_empty()
        {
            unquote_css_string(u_inner)
        } else {
            return None;
        };
        if first_url.is_none() {
            first_url = Some(url);
        }
    }
    first_url.map(ContentItem::Url)
}

/// Parses a CSS `content` property value into typed [`ContentItem`] entries.
pub fn parse_content_list(raw: &str) -> Option<Vec<ContentItem>> {
    let parts = split_top_level_ws(raw.trim());
    if parts.is_empty() {
        return None;
    }
    let content_parts = match parts.iter().position(|&t| t == "/") {
        Some(idx) => {
            let before = &parts[..idx];
            let after = &parts[idx + 1..];
            if before.is_empty()
                || after.is_empty()
                || after.contains(&"/")
                || !after.iter().all(|&t| {
                    matches!(
                        parse_content_token(t),
                        Some(
                            ContentItem::Text(_)
                                | ContentItem::Attr(_)
                                | ContentItem::Counter { .. }
                                | ContentItem::Counters { .. }
                        )
                    )
                })
            {
                return None;
            }
            before
        }
        None => parts.as_slice(),
    };
    let mut out = Vec::with_capacity(content_parts.len());
    for &tok in content_parts {
        out.push(parse_content_token(tok)?);
    }
    (!out.is_empty()).then_some(out)
}

fn parse_track_size(tok: &str, ctx: &CalcContext) -> Option<TrackSize> {
    let mut tbuf = [0u8; 32];
    if let Some(low) = ascii_lower_buf(tok, &mut tbuf) {
        match low {
            "auto" => return Some(TrackSize::Auto),
            "min-content" => return Some(TrackSize::MinContent),
            "max-content" => return Some(TrackSize::MaxContent),
            _ => {}
        }
        if let Some(fr_s) = low.strip_suffix("fr")
            && let Ok(n) = fr_s.trim().parse::<f32>()
            && n.is_finite()
            && n >= 0.0
        {
            return Some(TrackSize::Fr(n));
        }
    }
    if let Some((fname, inner)) = fn_name_and_inner(tok) {
        let mut fbuf = [0u8; 16];
        let f_low = ascii_lower_buf(fname, &mut fbuf).unwrap_or("");
        if f_low == "minmax" {
            let args = split_top_level_comma(inner);
            if args.len() != 2 {
                return None;
            }
            return Some(TrackSize::MinMax(
                Box::new(parse_track_size(args[0], ctx)?),
                Box::new(parse_track_size(args[1], ctx)?),
            ));
        }
        if f_low == "fit-content" {
            return Some(TrackSize::FitContent(parse_len_pct(inner, ctx)?));
        }
    }
    match parse_len_pct(tok, ctx)? {
        CssLengthPct::Px(px) => Some(TrackSize::Px(px)),
        CssLengthPct::Pct(pct) => Some(TrackSize::Pct(pct)),
        CssLengthPct::Calc { px, pct } => Some(TrackSize::Calc { px, pct }),
    }
}
