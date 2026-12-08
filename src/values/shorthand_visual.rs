use super::grammar_parse::{
    contains_math_fn, is_timing_kw, is_valid_font_weight_num, parse_time_ms, split_number_unit,
    split_top_level_comma, split_top_level_ws,
};
use super::shorthand::{invalid_shorthand, reset_omitted_targets};
use super::validators::{validate_bg_image, validate_bg_pos, validate_bg_size};
use super::compile_longhand;
use crate::bytecode::DeclarationPool;
use crate::calc::{CalcContext, eval_length_math};
use crate::color::parse_css_color;
use crate::error::CssError;
use crate::registry::{PropertyId, ShorthandId};
use crate::tokenizer::{ascii_lower_buf, split_once_top_level};

#[inline]
fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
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
        compile_longhand(pid, layers[0], important, pool)
    } else {
        let joined = layers.join(", ");
        compile_longhand(pid, &joined, important, pool)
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
    let mut pos_xs: Vec<&str> = Vec::with_capacity(layers.len());
    let mut pos_ys: Vec<&str> = Vec::with_capacity(layers.len());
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
        let mut l_pos_x: Option<&str> = None;
        let mut l_pos_y: Option<&str> = None;
        let mut l_size: Option<String> = None;
        let mut l_origin: Option<&str> = None;
        let mut l_clip: Option<&str> = None;
        let mut saw_color_in_layer = false;
        let mut i = 0usize;
        while i < parts.len() {
            let tok = parts[i];
            let mut tbuf = [0u8; 16];
            let low = ascii_lower_buf(tok, &mut tbuf).unwrap_or("");
            if parse_css_color(tok).is_some() {
                if !is_last || saw_color_in_layer {
                    return Err(invalid_shorthand(sid, v));
                }
                saw_color_in_layer = true;
                color = Some(tok);
            } else if validate_bg_image(tok) {
                if l_image.is_some() {
                    return Err(invalid_shorthand(sid, v));
                }
                l_image = Some(tok);
            } else if matches!(
                low,
                "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round"
            ) {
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
                if l_attach.is_some() {
                    return Err(invalid_shorthand(sid, v));
                }
                l_attach = Some(tok);
            } else if matches!(
                low,
                "border-box" | "padding-box" | "content-box" | "text"
            ) {
                if l_origin.is_none() && low != "text" {
                    l_origin = Some(tok);
                    l_clip = Some(tok);
                } else {
                    l_clip = Some(tok);
                }
            } else if let Some((pos_p, raw_sz)) = split_once_top_level(tok, '/') {
                if !pos_p.is_empty() {
                    if !validate_bg_pos(pos_p) {
                        return Err(invalid_shorthand(sid, v));
                    }
                    if l_pos_x.is_none() {
                        l_pos_x = Some(pos_p);
                    } else if l_pos_y.is_none() {
                        l_pos_y = Some(pos_p);
                    } else {
                        return Err(invalid_shorthand(sid, v));
                    }
                }
                let first_sz = if !raw_sz.is_empty() {
                    raw_sz
                } else {
                    let Some(&next_sz) = parts.get(i + 1) else {
                        return Err(invalid_shorthand(sid, v));
                    };
                    i += 1;
                    next_sz
                };
                if !validate_bg_size(first_sz) || l_size.is_some() {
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
            } else if validate_bg_pos(tok) {
                if l_pos_x.is_none() {
                    l_pos_x = Some(tok);
                } else if l_pos_y.is_none() {
                    l_pos_y = Some(tok);
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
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
        let (px_val, py_val) = match (l_pos_x, l_pos_y) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) if a.eq_ignore_ascii_case("top") || a.eq_ignore_ascii_case("bottom") => {
                ("center", a)
            }
            (Some(a), None) => (a, "center"),
            _ => ("0%", "0%"),
        };
        pos_xs.push(px_val);
        pos_ys.push(py_val);
        sizes.push(l_size.unwrap_or_else(|| "auto".to_owned()));
        origins.push(l_origin.unwrap_or("padding-box"));
        clips.push(l_clip.unwrap_or("border-box"));
    }

    compile_longhand(PropertyId(targets[0]), color.unwrap_or("transparent"), important, pool)?;
    compile_layered_strs(PropertyId(targets[1]), &images, important, pool)?;
    let rep_joined = if repeats.len() == 1 {
        repeats[0].clone()
    } else {
        join_comma_layers(&repeats)
    };
    compile_longhand(PropertyId(targets[2]), &rep_joined, important, pool)?;
    compile_layered_strs(PropertyId(targets[3]), &attaches, important, pool)?;
    compile_layered_strs(PropertyId(targets[4]), &pos_xs, important, pool)?;
    compile_layered_strs(PropertyId(targets[5]), &pos_ys, important, pool)?;
    let sz_joined = if sizes.len() == 1 {
        sizes[0].clone()
    } else {
        join_comma_layers(&sizes)
    };
    compile_longhand(PropertyId(targets[6]), &sz_joined, important, pool)?;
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
    let mut size_idx: Option<usize> = None;

    for (idx, tok) in parts.iter().enumerate() {
        let sz_candidate = tok.split_once('/').map_or(*tok, |(s, _)| s);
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
        if split_number_unit(sz_candidate).is_some_and(|(_, u)| !u.is_empty()) || is_size_kw {
            size_idx = Some(idx);
            break;
        } else if tok.eq_ignore_ascii_case("italic") || tok.eq_ignore_ascii_case("oblique") {
            style = tok;
        } else if tok.eq_ignore_ascii_case("small-caps") {
            caps = tok;
        } else if tok.eq_ignore_ascii_case("bold")
            || tok.eq_ignore_ascii_case("bolder")
            || tok.eq_ignore_ascii_case("lighter")
            || tok.parse::<f32>().is_ok_and(is_valid_font_weight_num)
        {
            weight = tok;
        } else if !tok.eq_ignore_ascii_case("normal") {
            return Err(invalid_shorthand(sid, v));
        }
    }

    let Some(sidx) = size_idx else {
        return Err(invalid_shorthand(sid, v));
    };
    if sidx + 1 >= parts.len() {
        return Err(invalid_shorthand(sid, v));
    }
    let (sz, lh) = parts[sidx]
        .split_once('/')
        .map_or((parts[sidx], "normal"), |(s, l)| (s, l));
    let fam = parts[sidx + 1..].join(" ");

    compile_longhand(PropertyId(targets[0]), style, important, pool)?;
    compile_longhand(PropertyId(targets[1]), caps, important, pool)?;
    compile_longhand(PropertyId(targets[2]), weight, important, pool)?;
    compile_longhand(PropertyId(targets[3]), sz, important, pool)?;
    compile_longhand(PropertyId(targets[4]), lh, important, pool)?;
    compile_longhand(PropertyId(targets[5]), &fam, important, pool)?;
    Ok(())
}

pub(super) fn expand_transition(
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
    if items.is_empty() || items.iter().any(|it| it.is_empty()) || targets.len() < 4 {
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
        let mut play_seen = false;
        for tok in split_top_level_ws(item) {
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
            } else if !fill_seen && matches!(low, "forwards" | "backwards" | "both") {
                fill_seen = true;
                layer[6] = tok;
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
