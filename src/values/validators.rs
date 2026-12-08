use super::grammar_parse::{
    contains_math_fn, fn_name_and_inner, has_balanced_tokens, is_timing_kw, is_valid_ident,
    is_valid_len_or_pct_tok, is_valid_quoted_string, parse_shadow_layers, split_number_unit,
    split_top_level_comma, split_top_level_ws,
};
use crate::calc::{CalcContext, convert_length_unit, eval_number_math};
use crate::registry::{GrammarId, PropertyDescriptor, find_keyword};

fn validate_box_rect(v: &str) -> bool {
    let Some((fname, inner)) = fn_name_and_inner(v) else {
        return false;
    };
    let lower = fname.to_ascii_lowercase();
    if !matches!(lower.as_str(), "rect" | "inset" | "xywh") {
        return false;
    }
    let args: Vec<&str> = if inner.contains(',') {
        split_top_level_comma(inner)
    } else {
        split_top_level_ws(inner)
    };
    !args.is_empty()
        && args.len() <= 4
        && args
            .iter()
            .all(|a| a.eq_ignore_ascii_case("auto") || is_valid_len_or_pct_tok(a))
}

pub(crate) fn validate_bg_size(v: &str) -> bool {
    let layers = split_top_level_comma(v);
    !layers.is_empty()
        && layers.iter().all(|layer| {
            let parts = split_top_level_ws(layer);
            !parts.is_empty()
                && parts.len() <= 2
                && parts.iter().all(|p| {
                    matches!(p.to_ascii_lowercase().as_str(), "auto" | "cover" | "contain")
                        || (split_number_unit(p).is_some_and(|(n, _)| n >= 0.0)
                            && is_valid_len_or_pct_tok(p))
                        || contains_math_fn(p)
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
                    matches!(
                        p.to_ascii_lowercase().as_str(),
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
    let layers = split_top_level_comma(v);
    !layers.is_empty()
        && layers.iter().all(|layer| {
            if layer.eq_ignore_ascii_case("none") {
                return true;
            }
            let Some((fname, _)) = fn_name_and_inner(layer) else {
                return false;
            };
            matches!(
                fname.to_ascii_lowercase().as_str(),
                "url"
                    | "image"
                    | "image-set"
                    | "-webkit-image-set"
                    | "cross-fade"
                    | "element"
                    | "linear-gradient"
                    | "repeating-linear-gradient"
                    | "radial-gradient"
                    | "repeating-radial-gradient"
                    | "conic-gradient"
                    | "repeating-conic-gradient"
                    | "-webkit-linear-gradient"
                    | "-webkit-radial-gradient"
            )
        })
}

pub(crate) fn validate_url_or_none(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    !parts.is_empty()
        && parts.iter().all(|tok| {
            if matches!(
                tok.to_ascii_lowercase().as_str(),
                "none"
                    | "margin-box"
                    | "border-box"
                    | "padding-box"
                    | "content-box"
                    | "fill-box"
                    | "stroke-box"
                    | "view-box"
            ) {
                return true;
            }
            let Some((fname, _)) = fn_name_and_inner(tok) else {
                return false;
            };
            matches!(
                fname.to_ascii_lowercase().as_str(),
                "url" | "inset" | "circle" | "ellipse" | "polygon" | "path" | "shape" | "rect" | "xywh" | "ray"
            )
        })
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
            !parts.is_empty() && parts.iter().all(|p| is_valid_ident(p))
        })
}

pub(crate) fn validate_timing_fn(v: &str) -> bool {
    let items = split_top_level_comma(v);
    !items.is_empty()
        && items.iter().all(|item| {
            if is_timing_kw(item) {
                return true;
            }
            let Some((fname, inner)) = fn_name_and_inner(item) else {
                return false;
            };
            match fname.to_ascii_lowercase().as_str() {
                "cubic-bezier" => {
                    let args = split_top_level_comma(inner);
                    args.len() == 4
                        && args.iter().enumerate().all(|(idx, a)| match a.parse::<f32>() {
                            Ok(n) if n.is_finite() => idx == 1 || idx == 3 || (0.0..=1.0).contains(&n),
                            _ => false,
                        })
                }
                "steps" => {
                    let args = split_top_level_comma(inner);
                    if args.is_empty() || args.len() > 2 {
                        return false;
                    }
                    let Ok(cnt) = args[0].parse::<i32>() else {
                        return false;
                    };
                    cnt >= 1
                        && args.get(1).is_none_or(|p| {
                            matches!(
                                p.to_ascii_lowercase().as_str(),
                                "start"
                                    | "end"
                                    | "jump-start"
                                    | "jump-end"
                                    | "jump-none"
                                    | "jump-both"
                            )
                        })
                }
                "linear" => !split_top_level_comma(inner).is_empty(),
                _ => false,
            }
        })
}

fn validate_transform_list(v: &str) -> bool {
    if v.eq_ignore_ascii_case("none") {
        return true;
    }
    let parts = split_top_level_ws(v);
    if !parts.is_empty() && parts.len() <= 3 && parts.iter().all(|p| is_valid_len_or_pct_tok(p)) {
        return true;
    }
    !parts.is_empty()
        && parts.iter().all(|tok| {
            let Some((fname, _)) = fn_name_and_inner(tok) else {
                return false;
            };
            matches!(
                fname.to_ascii_lowercase().as_str(),
                "translate"
                    | "translatex"
                    | "translatey"
                    | "translatez"
                    | "translate3d"
                    | "scale"
                    | "scalex"
                    | "scaley"
                    | "scalez"
                    | "scale3d"
                    | "rotate"
                    | "rotatex"
                    | "rotatey"
                    | "rotatez"
                    | "rotate3d"
                    | "skew"
                    | "skewx"
                    | "skewy"
                    | "matrix"
                    | "matrix3d"
                    | "perspective"
            )
        })
}

fn validate_filter_list(v: &str) -> bool {
    if v.eq_ignore_ascii_case("none") {
        return true;
    }
    let parts = split_top_level_ws(v);
    !parts.is_empty()
        && parts.iter().all(|tok| {
            let Some((fname, _)) = fn_name_and_inner(tok) else {
                return false;
            };
            matches!(
                fname.to_ascii_lowercase().as_str(),
                "url"
                    | "blur"
                    | "brightness"
                    | "contrast"
                    | "drop-shadow"
                    | "grayscale"
                    | "hue-rotate"
                    | "invert"
                    | "opacity"
                    | "saturate"
                    | "sepia"
            )
        })
}

fn is_valid_track_token(tok: &str) -> bool {
    let lower = tok.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "auto" | "min-content" | "max-content" | "none" | "subgrid" | "masonry"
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
    if let Some((fname, _)) = fn_name_and_inner(tok) {
        return matches!(
            fname.to_ascii_lowercase().as_str(),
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
                || fn_name_and_inner(sub).is_some();
            if !valid {
                return false;
            }
        }
    }
    !v.trim().is_empty()
}

fn validate_content_list(v: &str) -> bool {
    let parts = split_top_level_ws(v);
    !parts.is_empty()
        && parts.iter().all(|tok| {
            is_valid_quoted_string(tok)
                || *tok == "/"
                || matches!(
                    tok.to_ascii_lowercase().as_str(),
                    "normal"
                        | "none"
                        | "open-quote"
                        | "close-quote"
                        | "no-open-quote"
                        | "no-close-quote"
                )
                || fn_name_and_inner(tok).is_some_and(|(f, _)| {
                    matches!(
                        f.to_ascii_lowercase().as_str(),
                        "url" | "attr" | "counter" | "counters" | "image-set"
                    )
                })
        })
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
                        || fn_name_and_inner(p).is_some()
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
                        || is_valid_len_or_pct_tok(p)
                        || (contains_math_fn(p) && eval_number_math(p, &CalcContext::default()).is_some())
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
                    !matches!(t.to_ascii_lowercase().as_str(), "subgrid" | "masonry")
                        && is_valid_track_token(t)
                })
        }
        GrammarId::StringOrNone => validate_string_or_none(v),
        GrammarId::ContentList => validate_content_list(v),
        GrammarId::IdentList => validate_ident_list(v),
        GrammarId::UrlOrNone => validate_url_or_none(v),
        GrammarId::NumberList => validate_number_list(v),
        _ => false,
    }
}
