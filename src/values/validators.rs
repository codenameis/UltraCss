use super::grammar_parse::{
    contains_math_fn, fn_name_and_inner, for_each_top_level_comma, for_each_top_level_ws,
    has_balanced_tokens, is_timing_kw, is_valid_ident, is_valid_len_or_pct_tok,
    is_valid_quoted_string, split_number_unit, validate_shadow_layers,
};
use crate::calc::{CalcContext, convert_length_unit, eval_number_math};
use crate::registry::{GrammarId, PropertyDescriptor, find_keyword};

const BG_POS_KEYWORDS: [&str; 9] = [
    "left", "center", "right", "top", "bottom", "x-start", "x-end", "y-start", "y-end",
];

const BG_IMAGE_FNS: [&str; 14] = [
    "url",
    "image",
    "image-set",
    "-webkit-image-set",
    "cross-fade",
    "element",
    "linear-gradient",
    "repeating-linear-gradient",
    "radial-gradient",
    "repeating-radial-gradient",
    "conic-gradient",
    "repeating-conic-gradient",
    "-webkit-linear-gradient",
    "-webkit-radial-gradient",
];

const URL_OR_NONE_KEYWORDS: [&str; 8] = [
    "none",
    "margin-box",
    "border-box",
    "padding-box",
    "content-box",
    "fill-box",
    "stroke-box",
    "view-box",
];

const URL_OR_NONE_FNS: [&str; 10] = [
    "url", "inset", "circle", "ellipse", "polygon", "path", "shape", "rect", "xywh", "ray",
];

const TRANSFORM_FNS: [&str; 21] = [
    "translate",
    "translatex",
    "translatey",
    "translatez",
    "translate3d",
    "scale",
    "scalex",
    "scaley",
    "scalez",
    "scale3d",
    "rotate",
    "rotatex",
    "rotatey",
    "rotatez",
    "rotate3d",
    "skew",
    "skewx",
    "skewy",
    "matrix",
    "matrix3d",
    "perspective",
];

const FILTER_FNS: [&str; 11] = [
    "url",
    "blur",
    "brightness",
    "contrast",
    "drop-shadow",
    "grayscale",
    "hue-rotate",
    "invert",
    "opacity",
    "saturate",
    "sepia",
];

#[inline]
fn matches_any_ci(tok: &str, allowed: &[&str]) -> bool {
    allowed.iter().any(|&kw| tok.eq_ignore_ascii_case(kw))
}

fn check_comma_items(v: &str, mut predicate: impl FnMut(&str) -> bool) -> bool {
    let mut count = 0usize;
    for_each_top_level_comma(v, |item| {
        count += 1;
        predicate(item)
    }) && count > 0
}

fn check_ws_tokens(
    s: &str,
    max_tokens: usize,
    mut predicate: impl FnMut(usize, &str) -> bool,
) -> Option<usize> {
    let mut count = 0usize;
    let ok = for_each_top_level_ws(s, |tok| {
        let idx = count;
        count += 1;
        if count > max_tokens {
            return false;
        }
        predicate(idx, tok)
    });
    (ok && count > 0).then_some(count)
}

fn validate_box_rect(v: &str) -> bool {
    let Some((fname, inner)) = fn_name_and_inner(v) else {
        return false;
    };
    if !matches_any_ci(fname, &["rect", "inset", "xywh"]) {
        return false;
    }
    let check_arg = |a: &str| a.eq_ignore_ascii_case("auto") || is_valid_len_or_pct_tok(a);
    if inner.contains(',') {
        let mut count = 0usize;
        let ok = for_each_top_level_comma(inner, |arg| {
            count += 1;
            count <= 4 && check_arg(arg)
        });
        ok && count > 0
    } else {
        check_ws_tokens(inner, 4, |_, arg| check_arg(arg)).is_some()
    }
}

pub(crate) fn validate_bg_size(v: &str) -> bool {
    check_comma_items(v, |layer| {
        check_ws_tokens(layer, 2, |_, p| {
            matches_any_ci(p, &["auto", "cover", "contain"])
                || (split_number_unit(p).is_some_and(|(n, _)| n >= 0.0) && is_valid_len_or_pct_tok(p))
                || contains_math_fn(p)
        })
        .is_some()
    })
}

pub(crate) fn validate_bg_pos(v: &str) -> bool {
    check_comma_items(v, |layer| {
        check_ws_tokens(layer, 4, |_, p| {
            matches_any_ci(p, &BG_POS_KEYWORDS) || is_valid_len_or_pct_tok(p)
        })
        .is_some()
    })
}

pub(crate) fn validate_bg_image(v: &str) -> bool {
    check_comma_items(v, |layer| {
        layer.eq_ignore_ascii_case("none")
            || fn_name_and_inner(layer).is_some_and(|(fname, _)| matches_any_ci(fname, &BG_IMAGE_FNS))
    })
}

pub(crate) fn validate_url_or_none(v: &str) -> bool {
    check_ws_tokens(v, usize::MAX, |_, tok| {
        matches_any_ci(tok, &URL_OR_NONE_KEYWORDS)
            || fn_name_and_inner(tok).is_some_and(|(fname, _)| matches_any_ci(fname, &URL_OR_NONE_FNS))
    })
    .is_some()
}

pub(crate) fn validate_font_family(v: &str) -> bool {
    check_comma_items(v, |item| {
        !item.is_empty()
            && (is_valid_quoted_string(item)
                || check_ws_tokens(item, usize::MAX, |_, p| is_valid_ident(p)).is_some())
    })
}

pub(crate) fn validate_timing_fn(v: &str) -> bool {
    check_comma_items(v, |item| {
        if is_timing_kw(item) {
            return true;
        }
        let Some((fname, inner)) = fn_name_and_inner(item) else {
            return false;
        };
        if fname.eq_ignore_ascii_case("cubic-bezier") {
            let mut count = 0usize;
            let ok = for_each_top_level_comma(inner, |a| {
                let idx = count;
                count += 1;
                match a.parse::<f32>() {
                    Ok(n) if n.is_finite() => idx == 1 || idx == 3 || (0.0..=1.0).contains(&n),
                    _ => false,
                }
            });
            ok && count == 4
        } else if fname.eq_ignore_ascii_case("steps") {
            let mut count = 0usize;
            let mut step_ok = true;
            let ok = for_each_top_level_comma(inner, |a| {
                let idx = count;
                count += 1;
                if idx == 0 {
                    step_ok &= a.parse::<i32>().is_ok_and(|c| c >= 1);
                } else if idx == 1 {
                    step_ok &= matches_any_ci(
                        a,
                        &["start", "end", "jump-start", "jump-end", "jump-none", "jump-both"],
                    );
                } else {
                    step_ok = false;
                }
                step_ok
            });
            ok && (1..=2).contains(&count) && step_ok
        } else if fname.eq_ignore_ascii_case("linear") {
            check_comma_items(inner, |_| true)
        } else {
            false
        }
    })
}

fn validate_transform_list(v: &str) -> bool {
    if v.eq_ignore_ascii_case("none") {
        return true;
    }
    let mut count = 0usize;
    let mut all_len = true;
    let mut all_fn = true;
    let ok = for_each_top_level_ws(v, |tok| {
        count += 1;
        all_len &= is_valid_len_or_pct_tok(tok);
        all_fn &= fn_name_and_inner(tok).is_some_and(|(f, _)| matches_any_ci(f, &TRANSFORM_FNS));
        (all_len && count <= 3) || all_fn
    });
    ok && count > 0 && ((all_len && count <= 3) || all_fn)
}

fn validate_filter_list(v: &str) -> bool {
    v.eq_ignore_ascii_case("none")
        || check_ws_tokens(v, usize::MAX, |_, tok| {
            fn_name_and_inner(tok).is_some_and(|(f, _)| matches_any_ci(f, &FILTER_FNS))
        })
        .is_some()
}

fn is_valid_track_token(tok: &str) -> bool {
    if matches_any_ci(
        tok,
        &["auto", "min-content", "max-content", "none", "subgrid", "masonry"],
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
    fn_name_and_inner(tok).is_some_and(|(fname, _)| {
        matches_any_ci(
            fname,
            &["repeat", "minmax", "fit-content", "calc", "min", "max", "clamp"],
        )
    })
}

fn validate_grid_line(v: &str) -> bool {
    let mut has_span = false;
    let Some(count) = check_ws_tokens(v, 3, |_, p| {
        if p.eq_ignore_ascii_case("span") {
            has_span = true;
        }
        if let Ok(iv) = p.parse::<i32>() {
            iv != 0
        } else {
            is_valid_ident(p)
        }
    }) else {
        return false;
    };
    !has_span || count >= 2
}

fn validate_string_or_none(v: &str) -> bool {
    if v.trim().is_empty() {
        return false;
    }
    check_ws_tokens(v, usize::MAX, |_, tok| {
        tok.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .all(|sub| {
                is_valid_quoted_string(sub)
                    || is_valid_ident(sub)
                    || sub.parse::<f32>().is_ok_and(f32::is_finite)
                    || fn_name_and_inner(sub).is_some()
            })
    })
    .is_some()
}

fn validate_content_list(v: &str) -> bool {
    check_ws_tokens(v, usize::MAX, |_, tok| {
        is_valid_quoted_string(tok)
            || tok == "/"
            || matches_any_ci(
                tok,
                &[
                    "normal",
                    "none",
                    "open-quote",
                    "close-quote",
                    "no-open-quote",
                    "no-close-quote",
                ],
            )
            || fn_name_and_inner(tok)
                .is_some_and(|(f, _)| matches_any_ci(f, &["url", "attr", "counter", "counters", "image-set"]))
    })
    .is_some()
}

fn validate_ident_list(v: &str) -> bool {
    check_comma_items(v, |item| {
        check_ws_tokens(item, usize::MAX, |_, p| {
            is_valid_ident(p)
                || is_valid_quoted_string(p)
                || p.parse::<f32>().is_ok_and(f32::is_finite)
                || fn_name_and_inner(p).is_some()
        })
        .is_some()
    })
}

fn validate_number_list(v: &str) -> bool {
    check_comma_items(v, |item| {
        check_ws_tokens(item, usize::MAX, |_, p| {
            matches_any_ci(p, &["fill", "auto", "drop"])
                || is_valid_len_or_pct_tok(p)
                || (contains_math_fn(p) && eval_number_math(p, &CalcContext::default()).is_some())
        })
        .is_some()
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
        GrammarId::ShadowList => validate_shadow_layers(v, &CalcContext::default()),
        GrammarId::BoxRect => validate_box_rect(v),
        GrammarId::BgSize => validate_bg_size(v),
        GrammarId::BgPos => validate_bg_pos(v),
        GrammarId::BgImage => validate_bg_image(v),
        GrammarId::FontFamily => validate_font_family(v),
        GrammarId::TimingFn => validate_timing_fn(v),
        GrammarId::TransformList => validate_transform_list(v),
        GrammarId::FilterList => validate_filter_list(v),
        GrammarId::GridTrackList => {
            check_ws_tokens(v, usize::MAX, |_, t| is_valid_track_token(t)).is_some()
        }
        GrammarId::GridLine => validate_grid_line(v),
        GrammarId::TrackSize => check_ws_tokens(v, usize::MAX, |_, t| {
            !matches_any_ci(t, &["subgrid", "masonry"]) && is_valid_track_token(t)
        })
        .is_some(),
        GrammarId::StringOrNone => validate_string_or_none(v),
        GrammarId::ContentList => validate_content_list(v),
        GrammarId::IdentList => validate_ident_list(v),
        GrammarId::UrlOrNone => validate_url_or_none(v),
        GrammarId::NumberList => validate_number_list(v),
        _ => false,
    }
}
