use super::grammar_parse::{
    contains_math_fn, is_timing_kw, is_valid_font_weight_num, is_valid_len_or_pct_tok,
    parse_time_ms, split_number_unit, split_top_level_comma, split_top_level_ws,
};
use super::shorthand::{invalid_shorthand, reset_omitted_targets};
use super::validators::{validate_bg_image, validate_bg_size};
use super::{compile_longhand_subtoken, is_valid_color_token, parse_css_wide_code};
use crate::bytecode::DeclarationPool;
use crate::calc::{CalcContext, eval_length_math};
use crate::error::CssError;
use crate::registry::{PropertyId, ShorthandId};
use crate::tokenizer::{ascii_lower_buf, split_once_top_level};

#[derive(Clone, Copy)]
enum PosTok<'a> {
    Center,
    HorizKw(&'a str),
    VertKw(&'a str),
    LenPct(&'a str),
}

fn classify_pos_tok(tok: &str) -> Option<PosTok<'_>> {
    let mut pbuf = [0u8; 8];
    match ascii_lower_buf(tok, &mut pbuf).unwrap_or("") {
        "center" => Some(PosTok::Center),
        "left" | "right" => Some(PosTok::HorizKw(tok)),
        "top" | "bottom" => Some(PosTok::VertKw(tok)),
        _ => is_valid_len_or_pct_tok(tok).then_some(PosTok::LenPct(tok)),
    }
}

pub(super) fn parse_bg_position_layer(tokens: &[&str]) -> Option<(String, String)> {
    match tokens.len() {
        1 => match classify_pos_tok(tokens[0])? {
            PosTok::Center => Some(("center".to_owned(), "center".to_owned())),
            PosTok::HorizKw(x) | PosTok::LenPct(x) => Some((x.to_owned(), "center".to_owned())),
            PosTok::VertKw(y) => Some(("center".to_owned(), y.to_owned())),
        },
        2 => match (classify_pos_tok(tokens[0])?, classify_pos_tok(tokens[1])?) {
            (PosTok::HorizKw(x), PosTok::VertKw(y) | PosTok::LenPct(y))
            | (PosTok::LenPct(x), PosTok::VertKw(y) | PosTok::LenPct(y)) => {
                Some((x.to_owned(), y.to_owned()))
            }
            (PosTok::HorizKw(x), PosTok::Center) | (PosTok::LenPct(x), PosTok::Center) => {
                Some((x.to_owned(), "center".to_owned()))
            }
            (PosTok::Center, PosTok::VertKw(y) | PosTok::LenPct(y)) => {
                Some(("center".to_owned(), y.to_owned()))
            }
            (PosTok::Center, PosTok::Center) => Some(("center".to_owned(), "center".to_owned())),
            (PosTok::Center, PosTok::HorizKw(x)) => Some((x.to_owned(), "center".to_owned())),
            (PosTok::VertKw(y), PosTok::HorizKw(x)) => Some((x.to_owned(), y.to_owned())),
            (PosTok::VertKw(y), PosTok::Center) => Some(("center".to_owned(), y.to_owned())),
            _ => None,
        },
        3 | 4 => {
            let mut x_val: Option<String> = None;
            let mut y_val: Option<String> = None;
            let mut i = 0usize;
            for _ in 0..2 {
                let tok = *tokens.get(i)?;
                match classify_pos_tok(tok)? {
                    PosTok::Center => {
                        if x_val.is_none() && y_val.is_some() {
                            x_val = Some("center".to_owned());
                        } else if y_val.is_none() && x_val.is_some() {
                            y_val = Some("center".to_owned());
                        } else if x_val.is_none() && y_val.is_none() {
                            x_val = Some("center".to_owned());
                        } else {
                            return None;
                        }
                        i += 1;
                    }
                    PosTok::HorizKw(edge) => {
                        if x_val.is_some() && y_val.is_none() && x_val.as_deref() == Some("center")
                        {
                            y_val = x_val.take();
                        }
                        if x_val.is_some() {
                            return None;
                        }
                        i += 1;
                        if let Some(&next) = tokens.get(i)
                            && let Some(PosTok::LenPct(off)) = classify_pos_tok(next)
                        {
                            x_val = Some(format!("{edge} {off}"));
                            i += 1;
                        } else {
                            x_val = Some(edge.to_owned());
                        }
                    }
                    PosTok::VertKw(edge) => {
                        if y_val.is_some() {
                            return None;
                        }
                        i += 1;
                        if let Some(&next) = tokens.get(i)
                            && let Some(PosTok::LenPct(off)) = classify_pos_tok(next)
                        {
                            y_val = Some(format!("{edge} {off}"));
                            i += 1;
                        } else {
                            y_val = Some(edge.to_owned());
                        }
                    }
                    PosTok::LenPct(_) => return None,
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

#[inline]
fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn is_bg_size_scalar_tok(tok: &str) -> bool {
    tok.eq_ignore_ascii_case("auto")
        || (split_number_unit(tok).is_some_and(|(n, _)| n >= 0.0) && validate_bg_size(tok))
        || (contains_math_fn(tok) && eval_length_math(tok, &CalcContext::default()).is_some())
}

fn join_comma_layers(vals: &[String]) -> String {
    vals.join(", ")
}

fn compile_layered_strs(
    pid: PropertyId,
    layers: &[&str],
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if layers.len() == 1 {
        compile_longhand_subtoken(pid, layers[0], important, pool)
    } else {
        let joined = layers.join(", ");
        compile_longhand_subtoken(pid, &joined, important, pool)
    }
}

fn compile_layered_owned(
    pid: PropertyId,
    layers: &[String],
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if layers.len() == 1 {
        compile_longhand_subtoken(pid, &layers[0], important, pool)
    } else {
        let joined = join_comma_layers(layers);
        compile_longhand_subtoken(pid, &joined, important, pool)
    }
}

pub(super) fn expand_background(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if v.eq_ignore_ascii_case("none") {
        reset_omitted_targets(targets, &[], important, pool)?;
        return Ok(());
    }
    let layers = split_top_level_comma(v);
    if layers.is_empty() || layers.iter().any(|l| l.is_empty()) || targets.len() < 9 {
        return Err(invalid_shorthand(sid, v));
    }

    let mut color: Option<&str> = None;
    let mut images: Vec<&str> = Vec::with_capacity(layers.len());
    let mut repeats: Vec<String> = Vec::with_capacity(layers.len());
    let mut attaches: Vec<&str> = Vec::with_capacity(layers.len());
    let mut pos_xs: Vec<String> = Vec::with_capacity(layers.len());
    let mut pos_ys: Vec<String> = Vec::with_capacity(layers.len());
    let mut sizes: Vec<String> = Vec::with_capacity(layers.len());
    let mut origins: Vec<&str> = Vec::with_capacity(layers.len());
    let mut clips: Vec<&str> = Vec::with_capacity(layers.len());

    for (layer_idx, layer) in layers.iter().enumerate() {
        let is_last = layer_idx + 1 == layers.len();
        let parts = split_top_level_ws(layer);
        if parts.is_empty() {
            return Err(invalid_shorthand(sid, v));
        }
        let mut l_image: Option<&str> = None;
        let mut l_repeat_a: Option<&str> = None;
        let mut l_repeat_b: Option<&str> = None;
        let mut l_attach: Option<&str> = None;
        let mut l_pos_tokens: Vec<&str> = Vec::with_capacity(4);
        let mut l_pos_done = false;
        let mut l_size: Option<String> = None;
        let mut l_origin: Option<&str> = None;
        let mut l_clip: Option<&str> = None;
        let mut saw_color_in_layer = false;
        let mut i = 0usize;
        while i < parts.len() {
            let tok = parts[i];
            let mut tbuf = [0u8; 16];
            let low = ascii_lower_buf(tok, &mut tbuf).unwrap_or("");
            if is_valid_color_token(tok) {
                if !is_last || saw_color_in_layer {
                    return Err(invalid_shorthand(sid, v));
                }
                if !l_pos_tokens.is_empty() {
                    l_pos_done = true;
                }
                saw_color_in_layer = true;
                color = Some(tok);
            } else if validate_bg_image(tok) {
                if l_image.is_some() {
                    return Err(invalid_shorthand(sid, v));
                }
                if !l_pos_tokens.is_empty() {
                    l_pos_done = true;
                }
                l_image = Some(tok);
            } else if matches!(
                low,
                "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round"
            ) {
                if !l_pos_tokens.is_empty() {
                    l_pos_done = true;
                }
                if l_repeat_a.is_none() {
                    l_repeat_a = Some(tok);
                } else if l_repeat_b.is_none()
                    && !matches!(low, "repeat-x" | "repeat-y")
                    && !l_repeat_a.is_some_and(|a| {
                        a.eq_ignore_ascii_case("repeat-x") || a.eq_ignore_ascii_case("repeat-y")
                    })
                {
                    l_repeat_b = Some(tok);
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
            } else if matches!(low, "scroll" | "fixed" | "local") {
                if !l_pos_tokens.is_empty() {
                    l_pos_done = true;
                }
                if l_attach.is_some() {
                    return Err(invalid_shorthand(sid, v));
                }
                l_attach = Some(tok);
            } else if matches!(low, "border-box" | "padding-box" | "content-box" | "text") {
                if !l_pos_tokens.is_empty() {
                    l_pos_done = true;
                }
                if l_origin.is_none() && low != "text" {
                    l_origin = Some(tok);
                    l_clip = Some(tok);
                } else {
                    l_clip = Some(tok);
                }
            } else if let Some((pos_p, raw_sz)) = split_once_top_level(tok, '/') {
                let pos_pt = pos_p.trim();
                if !pos_pt.is_empty() {
                    if l_pos_done || classify_pos_tok(pos_pt).is_none() || l_pos_tokens.len() >= 4 {
                        return Err(invalid_shorthand(sid, v));
                    }
                    l_pos_tokens.push(pos_pt);
                }
                if l_pos_tokens.is_empty() || l_size.is_some() {
                    return Err(invalid_shorthand(sid, v));
                }
                l_pos_done = true;
                let first_sz = if !raw_sz.trim().is_empty() {
                    raw_sz.trim()
                } else {
                    let Some(&next_sz) = parts.get(i + 1) else {
                        return Err(invalid_shorthand(sid, v));
                    };
                    i += 1;
                    next_sz
                };
                if split_once_top_level(first_sz, '/').is_some() || !validate_bg_size(first_sz) {
                    return Err(invalid_shorthand(sid, v));
                }
                if !first_sz.eq_ignore_ascii_case("cover")
                    && !first_sz.eq_ignore_ascii_case("contain")
                    && let Some(&next_tok) = parts.get(i + 1)
                    && is_bg_size_scalar_tok(next_tok)
                {
                    l_size = Some(format!("{first_sz} {next_tok}"));
                    i += 1;
                } else {
                    l_size = Some(first_sz.to_owned());
                }
            } else if classify_pos_tok(tok).is_some() {
                if l_pos_done || l_pos_tokens.len() >= 4 {
                    return Err(invalid_shorthand(sid, v));
                }
                l_pos_tokens.push(tok);
            } else {
                return Err(invalid_shorthand(sid, v));
            }
            i += 1;
        }
        images.push(l_image.unwrap_or("none"));
        let rep = match (l_repeat_a, l_repeat_b) {
            (Some(a), Some(b)) => format!("{a} {b}"),
            (Some(a), None) => a.to_owned(),
            _ => "repeat".to_owned(),
        };
        repeats.push(rep);
        attaches.push(l_attach.unwrap_or("scroll"));
        let (px_val, py_val) = if l_pos_tokens.is_empty() {
            ("0%".to_owned(), "0%".to_owned())
        } else {
            let Some(pair) = parse_bg_position_layer(&l_pos_tokens) else {
                return Err(invalid_shorthand(sid, v));
            };
            pair
        };
        pos_xs.push(px_val);
        pos_ys.push(py_val);
        sizes.push(l_size.unwrap_or_else(|| "auto".to_owned()));
        origins.push(l_origin.unwrap_or("padding-box"));
        clips.push(l_clip.unwrap_or("border-box"));
    }

    compile_longhand_subtoken(
        PropertyId(targets[0]),
        color.unwrap_or("transparent"),
        important,
        pool,
    )?;
    compile_layered_strs(PropertyId(targets[1]), &images, important, pool)?;
    compile_layered_owned(PropertyId(targets[2]), &repeats, important, pool)?;
    compile_layered_strs(PropertyId(targets[3]), &attaches, important, pool)?;
    compile_layered_owned(PropertyId(targets[4]), &pos_xs, important, pool)?;
    compile_layered_owned(PropertyId(targets[5]), &pos_ys, important, pool)?;
    compile_layered_owned(PropertyId(targets[6]), &sizes, important, pool)?;
    compile_layered_strs(PropertyId(targets[7]), &origins, important, pool)?;
    compile_layered_strs(PropertyId(targets[8]), &clips, important, pool)?;
    Ok(())
}

pub(super) fn expand_font(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 6 {
        return Err(invalid_shorthand(sid, v));
    }
    let parts = split_top_level_ws(v);
    if parts.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let mut fbuf = [0u8; 16];
    if parts.len() == 1
        && matches!(
            ascii_lower_buf(parts[0], &mut fbuf).unwrap_or(""),
            "caption" | "icon" | "menu" | "message-box" | "small-caption" | "status-bar"
        )
    {
        reset_omitted_targets(targets, &[], important, pool)?;
        return Ok(());
    }

    let mut style = "normal";
    let mut caps = "normal";
    let mut weight = "normal";
    let mut seen_style = false;
    let mut seen_caps = false;
    let mut seen_weight = false;
    let mut size_idx: Option<usize> = None;

    for (idx, tok) in parts.iter().enumerate() {
        if parse_css_wide_code(tok).is_some() {
            return Err(invalid_shorthand(sid, v));
        }
        let sz_candidate = split_once_top_level(tok, '/').map_or(*tok, |(s, _)| s.trim());
        let mut sbuf = [0u8; 16];
        let is_size_kw = matches!(
            ascii_lower_buf(sz_candidate, &mut sbuf).unwrap_or(""),
            "xx-small"
                | "x-small"
                | "small"
                | "medium"
                | "large"
                | "x-large"
                | "xx-large"
                | "xxx-large"
                | "smaller"
                | "larger"
        );
        let is_len_sz = split_number_unit(sz_candidate)
            .is_some_and(|(n, u)| !u.is_empty() || n == 0.0)
            || (contains_math_fn(sz_candidate)
                && eval_length_math(sz_candidate, &CalcContext::default()).is_some());
        if is_len_sz || is_size_kw {
            size_idx = Some(idx);
            break;
        } else if (tok.eq_ignore_ascii_case("italic") || tok.eq_ignore_ascii_case("oblique"))
            && !seen_style
        {
            style = tok;
            seen_style = true;
        } else if tok.eq_ignore_ascii_case("small-caps") && !seen_caps {
            caps = tok;
            seen_caps = true;
        } else if !seen_weight
            && (tok.eq_ignore_ascii_case("bold")
                || tok.eq_ignore_ascii_case("bolder")
                || tok.eq_ignore_ascii_case("lighter")
                || tok.parse::<f32>().is_ok_and(is_valid_font_weight_num))
        {
            weight = tok;
            seen_weight = true;
        } else if !tok.eq_ignore_ascii_case("normal") {
            return Err(invalid_shorthand(sid, v));
        }
    }

    let Some(sidx) = size_idx else {
        return Err(invalid_shorthand(sid, v));
    };
    let (sz, lh, fam_start) = match split_once_top_level(parts[sidx], '/') {
        Some((s, l)) => {
            let lt = l.trim();
            if split_once_top_level(lt, '/').is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            if lt.is_empty() {
                let Some(&next_lh) = parts.get(sidx + 1) else {
                    return Err(invalid_shorthand(sid, v));
                };
                (s.trim(), next_lh, sidx + 2)
            } else {
                (s.trim(), lt, sidx + 1)
            }
        }
        None => {
            if let Some(&next) = parts.get(sidx + 1) {
                if next == "/" {
                    let Some(&next_lh) = parts.get(sidx + 2) else {
                        return Err(invalid_shorthand(sid, v));
                    };
                    (parts[sidx], next_lh, sidx + 3)
                } else if let Some(rest) = next.strip_prefix('/') {
                    let lt = rest.trim();
                    if lt.is_empty() || split_once_top_level(lt, '/').is_some() {
                        return Err(invalid_shorthand(sid, v));
                    }
                    (parts[sidx], lt, sidx + 2)
                } else {
                    (parts[sidx], "normal", sidx + 1)
                }
            } else {
                return Err(invalid_shorthand(sid, v));
            }
        }
    };
    if fam_start >= parts.len() {
        return Err(invalid_shorthand(sid, v));
    }
    let fam = parts[fam_start..].join(" ");

    compile_longhand_subtoken(PropertyId(targets[0]), style, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[1]), caps, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[2]), weight, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[3]), sz, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[4]), lh, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[5]), &fam, important, pool)?;
    Ok(())
}

pub(super) fn expand_transition(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 4 {
        return Err(invalid_shorthand(sid, v));
    }
    if v.eq_ignore_ascii_case("none") {
        compile_longhand_subtoken(PropertyId(targets[0]), "none", important, pool)?;
        reset_omitted_targets(targets, &[0], important, pool)?;
        return Ok(());
    }
    let items = split_top_level_comma(v);
    if items.is_empty() || items.iter().any(|it| it.is_empty()) {
        return Err(invalid_shorthand(sid, v));
    }
    let mut props = Vec::with_capacity(items.len());
    let mut durs = Vec::with_capacity(items.len());
    let mut tfs = Vec::with_capacity(items.len());
    let mut delays = Vec::with_capacity(items.len());

    for item in &items {
        let mut time_seen = 0usize;
        let mut p_opt = None;
        let mut d_opt = None;
        let mut tf_opt = None;
        let mut del_opt = None;
        for tok in split_top_level_ws(item) {
            if parse_css_wide_code(tok).is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            if parse_time_ms(tok).is_some() {
                if time_seen == 0 {
                    d_opt = Some(tok);
                } else if time_seen == 1 {
                    del_opt = Some(tok);
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
                time_seen += 1;
            } else if is_timing_kw(tok)
                || starts_with_ci(tok, "cubic-bezier(")
                || starts_with_ci(tok, "steps(")
                || starts_with_ci(tok, "linear(")
            {
                if tf_opt.is_some() {
                    return Err(invalid_shorthand(sid, v));
                }
                tf_opt = Some(tok);
            } else if p_opt.is_none()
                && !tok.starts_with(|c: char| c.is_ascii_digit() || c == '@' || c == '#')
            {
                p_opt = Some(tok);
            } else {
                return Err(invalid_shorthand(sid, v));
            }
        }
        props.push(p_opt.unwrap_or("all"));
        durs.push(d_opt.unwrap_or("0s"));
        tfs.push(tf_opt.unwrap_or("ease"));
        delays.push(del_opt.unwrap_or("0s"));
    }
    compile_layered_strs(PropertyId(targets[0]), &props, important, pool)?;
    compile_layered_strs(PropertyId(targets[1]), &durs, important, pool)?;
    compile_layered_strs(PropertyId(targets[2]), &tfs, important, pool)?;
    compile_layered_strs(PropertyId(targets[3]), &delays, important, pool)?;
    Ok(())
}

pub(super) fn expand_animation(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if v.eq_ignore_ascii_case("none") {
        reset_omitted_targets(targets, &[], important, pool)?;
        return Ok(());
    }
    let items = split_top_level_comma(v);
    if items.is_empty() || items.iter().any(|it| it.is_empty()) || targets.len() < 8 {
        return Err(invalid_shorthand(sid, v));
    }
    let mut slots: [Vec<&str>; 8] = Default::default();
    let defaults = ["none", "0s", "ease", "0s", "1", "normal", "none", "running"];

    for item in &items {
        let mut layer = defaults;
        let mut time_seen = 0usize;
        let mut nm_seen = false;
        let mut tf_seen = false;
        let mut iter_seen = false;
        let mut dir_seen = false;
        let mut fill_seen = false;
        let mut ambiguous_none = false;
        let mut play_seen = false;
        for tok in split_top_level_ws(item) {
            if parse_css_wide_code(tok).is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            let mut abuf = [0u8; 20];
            let low = ascii_lower_buf(tok, &mut abuf).unwrap_or("");
            if parse_time_ms(tok).is_some() {
                if time_seen == 0 {
                    layer[1] = tok;
                } else if time_seen == 1 {
                    layer[3] = tok;
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
                time_seen += 1;
            } else if !tf_seen
                && (is_timing_kw(tok)
                    || starts_with_ci(tok, "cubic-bezier(")
                    || starts_with_ci(tok, "steps(")
                    || starts_with_ci(tok, "linear("))
            {
                tf_seen = true;
                layer[2] = tok;
            } else if !iter_seen
                && (low == "infinite"
                    || tok.parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0))
            {
                iter_seen = true;
                layer[4] = tok;
            } else if !dir_seen
                && matches!(
                    low,
                    "normal" | "reverse" | "alternate" | "alternate-reverse"
                )
            {
                dir_seen = true;
                layer[5] = tok;
            } else if low == "none" {
                if !fill_seen && !nm_seen {
                    fill_seen = true;
                    ambiguous_none = true;
                    layer[6] = tok;
                } else if !fill_seen {
                    fill_seen = true;
                    layer[6] = tok;
                } else if !nm_seen {
                    nm_seen = true;
                    layer[0] = tok;
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
            } else if matches!(low, "forwards" | "backwards" | "both") {
                if !fill_seen {
                    fill_seen = true;
                    layer[6] = tok;
                } else if ambiguous_none && !nm_seen {
                    nm_seen = true;
                    layer[0] = "none";
                    layer[6] = tok;
                    ambiguous_none = false;
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
            } else if !play_seen && matches!(low, "running" | "paused") {
                play_seen = true;
                layer[7] = tok;
            } else if !nm_seen
                && !tok.starts_with(|c: char| c.is_ascii_digit() || c == '@' || c == '#')
            {
                nm_seen = true;
                layer[0] = tok;
            } else {
                return Err(invalid_shorthand(sid, v));
            }
        }
        for (i, &val_i) in layer.iter().enumerate() {
            slots[i].push(val_i);
        }
    }
    for (i, list) in slots.iter().enumerate() {
        compile_layered_strs(PropertyId(targets[i]), list, important, pool)?;
    }
    Ok(())
}
