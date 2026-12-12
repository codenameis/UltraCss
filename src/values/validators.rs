use super::complex_grid_shape::parse_timing_functions;
use super::complex_parse::{parse_filter_list, parse_len_pct, parse_transform_list};
use super::gradient_parse::parse_gradient;
use super::grammar_parse::{
    contains_math_fn, fn_name_and_inner, has_balanced_tokens, is_valid_ident,
    is_valid_len_or_pct_tok, is_valid_quoted_string, parse_shadow_layers, parse_time_ms,
    split_number_unit, split_top_level_comma,
};
use super::parse_css_wide_code;
use super::shape_parse::{is_valid_round_radius_tokens, parse_clip_path};
use crate::calc::{CalcContext, convert_length_unit, eval_length_math, eval_pure_number_math};
use crate::color::{ColorEvalContext, Rgba8, parse_css_color_with_ctx, uses_deferred_color};
use crate::registry::{GrammarId, PropertyDescriptor, find_keyword};
use crate::tokenizer::{ascii_lower_buf, split_top_level_ws};

pub(crate) const COLOR_SCHEME_HAS_LIGHT: u8 = 1 << 0;
pub(crate) const COLOR_SCHEME_HAS_DARK: u8 = 1 << 1;
pub(crate) const COLOR_SCHEME_ONLY: u8 = 1 << 2;

/// Validates CSS Color Adjustment L1 `color-scheme` (`normal | [ light | dark | <custom-ident> ]+ && only?`)
/// and extracts packed 3-bit flags (`HAS_LIGHT`, `HAS_DARK`, `ONLY`).
pub(crate) fn parse_color_scheme_flags(v: &str) -> Option<u8> {
    let parts = split_top_level_ws(v.trim());
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 && parts[0].eq_ignore_ascii_case("normal") {
        return Some(0);
    }
    let mut only_count = 0usize;
    let mut only_edge = false;
    let mut flags = 0u8;
    let mut scheme_count = 0usize;

    for (idx, tok) in parts.iter().enumerate() {
        if tok.eq_ignore_ascii_case("only") {
            only_count += 1;
            if idx == 0 || idx + 1 == parts.len() {
                only_edge = true;
            }
            flags |= COLOR_SCHEME_ONLY;
            continue;
        }
        if tok.eq_ignore_ascii_case("normal")
            || tok.eq_ignore_ascii_case("default")
            || parse_css_wide_code(tok).is_some()
            || !is_valid_ident(tok)
        {
            return None;
        }
        scheme_count += 1;
        if tok.eq_ignore_ascii_case("light") {
            flags |= COLOR_SCHEME_HAS_LIGHT;
        } else if tok.eq_ignore_ascii_case("dark") {
            flags |= COLOR_SCHEME_HAS_DARK;
        }
    }
    if only_count > 1 || (only_count == 1 && !only_edge) || scheme_count == 0 {
        return None;
    }
    Some(flags)
}

fn validate_box_rect(v: &str) -> bool {
    let Some((fname, inner)) = fn_name_and_inner(v) else {
        return false;
    };
    let mut fbuf = [0u8; 8];
    let cctx = CalcContext::default();
    match ascii_lower_buf(fname, &mut fbuf).unwrap_or("") {
        "rect" => {
            let args: Vec<&str> = if inner.contains(',') {
                split_top_level_comma(inner)
            } else {
                split_top_level_ws(inner)
            };
            args.len() == 4
                && args
                    .iter()
                    .all(|a| a.eq_ignore_ascii_case("auto") || is_valid_len_or_pct_tok(a))
        }
        "inset" => parse_clip_path(v, &cctx).is_some(),
        "xywh" => {
            let parts = split_top_level_ws(inner);
            let round_pos = parts.iter().position(|p| p.eq_ignore_ascii_case("round"));
            let coords = match round_pos {
                Some(idx) => {
                    let rad_toks = &parts[idx + 1..];
                    if rad_toks.is_empty() || !is_valid_round_radius_tokens(rad_toks, &cctx) {
                        return false;
                    }
                    &parts[..idx]
                }
                None => parts.as_slice(),
            };
            coords.len() == 4
                && is_valid_len_or_pct_tok(coords[0])
                && is_valid_len_or_pct_tok(coords[1])
                && coords[2..4].iter().all(|c| {
                    parse_len_pct(c, &cctx).is_some_and(|lp| match lp {
                        super::complex_parse::CssLengthPct::Px(v)
                        | super::complex_parse::CssLengthPct::Pct(v) => v >= 0.0,
                        super::complex_parse::CssLengthPct::Calc { px, pct } => {
                            !(pct == 0.0 && px < 0.0)
                        }
                    })
                })
        }
        _ => false,
    }
}

pub(crate) fn validate_bg_size(v: &str) -> bool {
    let ctx = CalcContext::default();
    let layers = split_top_level_comma(v);
    !layers.is_empty()
        && layers.iter().all(|layer| {
            let parts = split_top_level_ws(layer);
            !parts.is_empty()
                && parts.len() <= 2
                && parts.iter().all(|p| {
                    p.eq_ignore_ascii_case("auto")
                        || p.eq_ignore_ascii_case("cover")
                        || p.eq_ignore_ascii_case("contain")
                        || (split_number_unit(p).is_some_and(|(n, _)| n >= 0.0)
                            && is_valid_len_or_pct_tok(p))
                        || (contains_math_fn(p) && eval_length_math(p, &ctx).is_some())
                })
        })
}

pub(crate) fn validate_bg_pos(v: &str) -> bool {
    let layers = split_top_level_comma(v);
    !layers.is_empty()
        && layers.iter().all(|layer| {
            let parts = split_top_level_ws(layer);
            !parts.is_empty()
                && parts.len() <= 4
                && parts.iter().all(|p| {
                    let mut pbuf = [0u8; 12];
                    matches!(
                        ascii_lower_buf(p, &mut pbuf).unwrap_or(""),
                        "left"
                            | "center"
                            | "right"
                            | "top"
                            | "bottom"
                            | "x-start"
                            | "x-end"
                            | "y-start"
                            | "y-end"
                    ) || is_valid_len_or_pct_tok(p)
                })
        })
}

pub(crate) fn validate_bg_image(v: &str) -> bool {
    let cctx = CalcContext::default();
    let layers = split_top_level_comma(v);
    !layers.is_empty()
        && layers.iter().all(|layer| {
            if layer.eq_ignore_ascii_case("none") {
                return true;
            }
            let Some((fname, inner)) = fn_name_and_inner(layer) else {
                return false;
            };
            if inner.is_empty() {
                return false;
            }
            let mut fbuf = [0u8; 32];
            match ascii_lower_buf(fname, &mut fbuf).unwrap_or("") {
                "linear-gradient"
                | "repeating-linear-gradient"
                | "radial-gradient"
                | "repeating-radial-gradient"
                | "conic-gradient"
                | "repeating-conic-gradient" => {
                    if uses_deferred_color(layer) {
                        let light_ctx = ColorEvalContext {
                            current_color: Some(Rgba8::BLACK),
                            is_dark: false,
                        };
                        let dark_ctx = ColorEvalContext {
                            current_color: Some(Rgba8::BLACK),
                            is_dark: true,
                        };
                        parse_gradient(layer, &cctx, light_ctx).is_some()
                            && parse_gradient(layer, &cctx, dark_ctx).is_some()
                    } else {
                        parse_gradient(layer, &cctx, ColorEvalContext::default()).is_some()
                    }
                }
                "url"
                | "image"
                | "image-set"
                | "-webkit-image-set"
                | "cross-fade"
                | "element"
                | "-webkit-linear-gradient"
                | "-webkit-radial-gradient" => true,
                _ => false,
            }
        })
}

pub(crate) fn validate_url_or_none(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 2 {
        return false;
    }
    if parts.len() == 1 && parts[0].eq_ignore_ascii_case("none") {
        return true;
    }
    let is_box = |tok: &str| {
        let mut tbuf = [0u8; 16];
        matches!(
            ascii_lower_buf(tok, &mut tbuf).unwrap_or(""),
            "margin-box"
                | "border-box"
                | "padding-box"
                | "content-box"
                | "fill-box"
                | "stroke-box"
                | "view-box"
        )
    };
    let is_shape_fn = |tok: &str, allow_url: bool| {
        let Some((fname, inner)) = fn_name_and_inner(tok) else {
            return false;
        };
        let mut fbuf = [0u8; 12];
        match ascii_lower_buf(fname, &mut fbuf).unwrap_or("") {
            "circle" | "ellipse" | "inset" | "polygon" | "path" => {
                parse_clip_path(tok, &CalcContext::default()).is_some()
            }
            "url" => allow_url && !inner.is_empty(),
            "rect" | "xywh" => validate_box_rect(tok),
            "shape" | "ray" => !inner.is_empty(),
            _ => false,
        }
    };
    match parts.as_slice() {
        [only] => is_box(only) || is_shape_fn(only, true),
        [a, b] => (is_box(a) && is_shape_fn(b, false)) || (is_shape_fn(a, false) && is_box(b)),
        _ => false,
    }
}

pub(crate) fn validate_font_family(v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items.iter().all(|item| {
            if item.is_empty() {
                return false;
            }
            if is_valid_quoted_string(item) {
                return true;
            }
            let parts = split_top_level_ws(item);
            if parts.len() == 1 && parse_css_wide_code(parts[0]).is_some() {
                return false;
            }
            !parts.is_empty() && parts.iter().all(|p| is_valid_ident(p))
        })
}

pub(crate) fn validate_timing_fn(v: &str) -> bool {
    parse_timing_functions(v).is_some()
}

pub(crate) fn validate_translate(v: &str) -> bool {
    if v.eq_ignore_ascii_case("none") {
        return true;
    }
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 3 {
        return false;
    }
    if !is_valid_len_or_pct_tok(parts[0]) {
        return false;
    }
    if parts.len() >= 2 && !is_valid_len_or_pct_tok(parts[1]) {
        return false;
    }
    if let Some(&z) = parts.get(2) {
        let cctx = CalcContext::default();
        if let Some((num, unit)) = split_number_unit(z) {
            return unit != "%" && convert_length_unit(num, unit, &cctx).is_some();
        }
        return contains_math_fn(z)
            && eval_length_math(z, &cctx).is_some_and(|cv| !cv.is_pct_only && cv.pct == 0.0);
    }
    true
}

pub(crate) fn validate_transform_list(v: &str) -> bool {
    parse_transform_list(v, &CalcContext::default()).is_some()
}

fn validate_filter_list(v: &str) -> bool {
    let cctx = CalcContext::default();
    if uses_deferred_color(v) {
        let light_ctx = ColorEvalContext {
            current_color: Some(Rgba8::BLACK),
            is_dark: false,
        };
        let dark_ctx = ColorEvalContext {
            current_color: Some(Rgba8::BLACK),
            is_dark: true,
        };
        parse_filter_list(v, &cctx, light_ctx).is_some()
            && parse_filter_list(v, &cctx, dark_ctx).is_some()
    } else {
        parse_filter_list(v, &cctx, ColorEvalContext::default()).is_some()
    }
}

fn is_valid_track_token(tok: &str) -> bool {
    let mut tbuf = [0u8; 16];
    if matches!(
        ascii_lower_buf(tok, &mut tbuf).unwrap_or(""),
        "auto" | "min-content" | "max-content" | "none"
    ) {
        return true;
    }
    if tok.starts_with('[') && tok.ends_with(']') && tok.len() >= 2 {
        return true;
    }
    if let Some((num, unit)) = split_number_unit(tok) {
        return num >= 0.0
            && (unit == "%"
                || unit.eq_ignore_ascii_case("fr")
                || convert_length_unit(num, unit, &CalcContext::default()).is_some());
    }
    if let Some((fname, inner)) = fn_name_and_inner(tok) {
        if inner.is_empty() {
            return false;
        }
        let mut fbuf = [0u8; 16];
        return matches!(
            ascii_lower_buf(fname, &mut fbuf).unwrap_or(""),
            "repeat" | "minmax" | "fit-content" | "calc" | "min" | "max" | "clamp"
        );
    }
    false
}

fn validate_grid_line(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 3 {
        return false;
    }
    let has_span = parts.iter().any(|p| p.eq_ignore_ascii_case("span"));
    if has_span && parts.len() < 2 {
        return false;
    }
    parts.iter().all(|p| {
        if let Ok(iv) = p.parse::<i32>() {
            iv != 0
        } else {
            is_valid_ident(p)
        }
    })
}

fn validate_string_or_none(v: &str) -> bool {
    for tok in split_top_level_ws(v) {
        for sub in tok.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let valid = is_valid_quoted_string(sub)
                || is_valid_ident(sub)
                || sub.parse::<f32>().is_ok_and(f32::is_finite)
                || fn_name_and_inner(sub).is_some_and(|(_, inner)| !inner.is_empty());
            if !valid {
                return false;
            }
        }
    }
    !v.trim().is_empty()
}

fn validate_content_list(v: &str) -> bool {
    super::complex_grid_shape::parse_content_list(v).is_some()
}

fn validate_ident_list(v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items.iter().all(|item| {
            let parts = split_top_level_ws(item);
            !parts.is_empty()
                && parts.iter().all(|p| {
                    is_valid_ident(p)
                        || is_valid_quoted_string(p)
                        || p.parse::<f32>().is_ok_and(f32::is_finite)
                        || fn_name_and_inner(p).is_some_and(|(_, inner)| !inner.is_empty())
                })
        })
}

fn validate_number_list(v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items.iter().all(|item| {
            let parts = split_top_level_ws(item);
            !parts.is_empty()
                && parts.iter().all(|p| {
                    p.eq_ignore_ascii_case("fill")
                        || p.eq_ignore_ascii_case("auto")
                        || p.eq_ignore_ascii_case("drop")
                        || p.parse::<f32>().is_ok_and(f32::is_finite)
                        || is_valid_len_or_pct_tok(p)
                        || (contains_math_fn(p)
                            && eval_pure_number_math(p, &CalcContext::default()).is_some())
                })
        })
}

/// Validates any of the 17 extended CSS list/functional grammars for descriptor `desc`.
pub(crate) fn validate_extended_grammar(desc: &PropertyDescriptor, v: &str) -> bool {
    if !has_balanced_tokens(v) {
        return false;
    }
    if find_keyword(desc, v).is_some() {
        return true;
    }
    match GrammarId::from_u8(desc.grammar_id) {
        GrammarId::ShadowList => parse_shadow_layers(v, &CalcContext::default()).is_some(),
        GrammarId::BoxRect => validate_box_rect(v),
        GrammarId::BgSize => validate_bg_size(v),
        GrammarId::BgPos => validate_bg_pos(v),
        GrammarId::BgImage => validate_bg_image(v),
        GrammarId::FontFamily => validate_font_family(v),
        GrammarId::TimingFn => validate_timing_fn(v),
        GrammarId::TransformList => validate_transform_list(v),
        GrammarId::FilterList => validate_filter_list(v),
        GrammarId::GridTrackList => {
            let parts = split_top_level_ws(v);
            !parts.is_empty() && parts.iter().all(|t| is_valid_track_token(t))
        }
        GrammarId::GridLine => validate_grid_line(v),
        GrammarId::TrackSize => {
            let parts = split_top_level_ws(v);
            !parts.is_empty()
                && parts.iter().all(|t| {
                    !t.eq_ignore_ascii_case("subgrid")
                        && !t.eq_ignore_ascii_case("masonry")
                        && is_valid_track_token(t)
                })
        }
        GrammarId::StringOrNone => validate_string_or_none(v),
        GrammarId::ContentList => validate_content_list(v),
        GrammarId::IdentList => validate_ident_list(v),
        GrammarId::UrlOrNone => validate_url_or_none(v),
        GrammarId::NumberList => validate_number_list(v),
        GrammarId::ColorScheme => parse_color_scheme_flags(v).is_some(),
        GrammarId::TimeList => validate_time_list(v),
        GrammarId::KeywordList => validate_keyword_list(desc, v),
        GrammarId::NumberOrKwList => validate_number_or_kw_list(desc, v),
        GrammarId::LengthPctList => validate_length_pct_list(desc, v),
        GrammarId::DecorationLine => validate_decoration_line(v),
        GrammarId::FontVariantNumeric => validate_font_variant_numeric(v),
        GrammarId::Translate => validate_translate(v),
        GrammarId::TextBoxEdge => validate_text_box_edge(v),
        GrammarId::ColorPair => {
            let light_ctx = ColorEvalContext {
                current_color: Some(Rgba8::BLACK),
                is_dark: false,
            };
            let dark_ctx = ColorEvalContext {
                current_color: Some(Rgba8::BLACK),
                is_dark: true,
            };
            parse_color_pair_with_ctx(v, light_ctx).is_some()
                && parse_color_pair_with_ctx(v, dark_ctx).is_some()
        }
        _ => false,
    }
}

pub(crate) fn validate_time_list(v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items
            .iter()
            .all(|it| !it.is_empty() && parse_time_ms(it).is_some())
}

pub(crate) fn validate_keyword_list(desc: &PropertyDescriptor, v: &str) -> bool {
    let items = split_top_level_comma(v);
    if items.is_empty() {
        return false;
    }
    let is_bg_repeat = find_keyword(desc, "repeat-x").is_some();
    items.iter().all(|it| {
        if it.is_empty() {
            return false;
        }
        let parts = split_top_level_ws(it);
        if is_bg_repeat && parts.len() == 2 {
            parts.iter().all(|p| {
                !p.eq_ignore_ascii_case("repeat-x")
                    && !p.eq_ignore_ascii_case("repeat-y")
                    && find_keyword(desc, p).is_some()
            })
        } else {
            parts.len() == 1 && find_keyword(desc, parts[0]).is_some()
        }
    })
}

pub(crate) fn validate_number_or_kw_list(desc: &PropertyDescriptor, v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items.iter().all(|it| {
            !it.is_empty()
                && (find_keyword(desc, it).is_some()
                    || it.parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0)
                    || (contains_math_fn(it)
                        && eval_pure_number_math(it, &CalcContext::default())
                            .is_some_and(|n| n >= 0.0)))
        })
}

pub(crate) fn validate_length_pct_list(desc: &PropertyDescriptor, v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items.iter().all(|it| {
            if it.is_empty() {
                return false;
            }
            let parts = split_top_level_ws(it);
            match parts.len() {
                1 => find_keyword(desc, parts[0]).is_some() || is_valid_len_or_pct_tok(parts[0]),
                2 => {
                    (find_keyword(desc, parts[0]).is_some() && is_valid_len_or_pct_tok(parts[1]))
                        || (is_valid_len_or_pct_tok(parts[0])
                            && find_keyword(desc, parts[1]).is_some())
                }
                _ => false,
            }
        })
}

pub(crate) fn validate_decoration_line(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 4 {
        return false;
    }
    if parts.len() == 1 && parts[0].eq_ignore_ascii_case("none") {
        return true;
    }
    let mut seen_mask = 0u8;
    for p in parts {
        let mut pbuf = [0u8; 16];
        let bit = match ascii_lower_buf(p, &mut pbuf).unwrap_or("") {
            "underline" => 1 << 0,
            "overline" => 1 << 1,
            "line-through" => 1 << 2,
            "blink" => 1 << 3,
            _ => return false,
        };
        if (seen_mask & bit) != 0 {
            return false;
        }
        seen_mask |= bit;
    }
    true
}

pub(crate) fn validate_font_variant_numeric(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    if parts.is_empty() {
        return false;
    }
    if parts.len() == 1 && parts[0].eq_ignore_ascii_case("normal") {
        return true;
    }
    let mut seen_mask = 0u8;
    let mut seen_figure = false;
    let mut seen_spacing = false;
    let mut seen_fraction = false;
    for p in parts {
        let mut pbuf = [0u8; 24];
        match ascii_lower_buf(p, &mut pbuf).unwrap_or("") {
            "ordinal" => {
                if (seen_mask & (1 << 0)) != 0 {
                    return false;
                }
                seen_mask |= 1 << 0;
            }
            "slashed-zero" => {
                if (seen_mask & (1 << 1)) != 0 {
                    return false;
                }
                seen_mask |= 1 << 1;
            }
            "lining-nums" | "oldstyle-nums" => {
                if seen_figure {
                    return false;
                }
                seen_figure = true;
            }
            "proportional-nums" | "tabular-nums" => {
                if seen_spacing {
                    return false;
                }
                seen_spacing = true;
            }
            "diagonal-fractions" | "stacked-fractions" => {
                if seen_fraction {
                    return false;
                }
                seen_fraction = true;
            }
            _ => return false,
        }
    }
    true
}

pub(crate) fn parse_color_pair_with_ctx(v: &str, ctx: ColorEvalContext) -> Option<(Rgba8, Rgba8)> {
    let parts = split_top_level_ws(v);
    if parts.len() != 2 {
        return None;
    }
    let fallback = ctx.current_color.unwrap_or(Rgba8::BLACK);
    let c0 = parse_css_color_with_ctx(parts[0], ctx)?.resolve(fallback);
    let c1 = parse_css_color_with_ctx(parts[1], ctx)?.resolve(fallback);
    Some((c0, c1))
}

#[inline]
fn is_text_over_edge(tok: &str) -> bool {
    let mut buf = [0u8; 20];
    matches!(
        ascii_lower_buf(tok, &mut buf).unwrap_or(""),
        "text" | "cap" | "ex" | "ideographic" | "ideographic-ink"
    )
}

#[inline]
fn is_text_under_edge(tok: &str) -> bool {
    let mut buf = [0u8; 20];
    matches!(
        ascii_lower_buf(tok, &mut buf).unwrap_or(""),
        "text" | "alphabetic" | "ideographic" | "ideographic-ink"
    )
}

pub(crate) fn canonical_text_box_edge(v: &str) -> Option<String> {
    let parts = split_top_level_ws(v);
    match parts.as_slice() {
        [single] if single.eq_ignore_ascii_case("auto") => Some("auto".to_owned()),
        [over] if is_text_over_edge(over) => Some(over.to_ascii_lowercase()),
        [over, under] if is_text_over_edge(over) && is_text_under_edge(under) => {
            Some(format!("{} {}", over.to_ascii_lowercase(), under.to_ascii_lowercase()))
        }
        _ => None,
    }
}

pub(crate) fn validate_text_box_edge(v: &str) -> bool {
    canonical_text_box_edge(v).is_some()
}
