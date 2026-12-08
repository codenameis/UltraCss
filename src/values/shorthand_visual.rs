use super::grammar_parse::{
    is_timing_kw, is_valid_font_weight_num, parse_time_ms, split_number_unit,
    split_top_level_comma, split_top_level_ws,
};
use super::shorthand::{invalid_shorthand, reset_omitted_targets};
use super::validators::{validate_bg_image, validate_bg_pos, validate_bg_size};
use super::{compile_longhand, contains_var_call};
use crate::bytecode::DeclarationPool;
use crate::color::parse_css_color;
use crate::error::CssError;
use crate::registry::{PropertyId, ShorthandId, initial_value_str};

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
    if layers.is_empty() || layers.iter().any(|l| l.is_empty()) {
        return Err(invalid_shorthand(sid, v));
    }

    let mut color: Option<&str> = None;
    let mut image: Option<&str> = None;
    let mut repeat: Option<&str> = None;
    let mut attach: Option<&str> = None;
    let mut pos_x: Option<&str> = None;
    let mut pos_y: Option<&str> = None;
    let mut size: Option<&str> = None;
    let mut origin: Option<&str> = None;
    let mut clip: Option<&str> = None;

    for (layer_idx, layer) in layers.iter().enumerate() {
        let is_last = layer_idx + 1 == layers.len();
        let parts = split_top_level_ws(layer);
        if parts.is_empty() {
            return Err(invalid_shorthand(sid, v));
        }
        let mut saw_color_in_layer = false;
        let mut i = 0usize;
        while i < parts.len() {
            let tok = parts[i];
            if parse_css_color(tok).is_some() || contains_var_call(tok) {
                if !is_last || saw_color_in_layer {
                    return Err(invalid_shorthand(sid, v));
                }
                saw_color_in_layer = true;
                color = Some(tok);
            } else if validate_bg_image(tok) {
                if image.is_none() {
                    image = Some(tok);
                }
            } else if matches!(
                tok.to_ascii_lowercase().as_str(),
                "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round"
            ) {
                repeat = Some(tok);
            } else if matches!(tok.to_ascii_lowercase().as_str(), "scroll" | "fixed" | "local") {
                attach = Some(tok);
            } else if matches!(
                tok.to_ascii_lowercase().as_str(),
                "border-box" | "padding-box" | "content-box" | "text"
            ) {
                if origin.is_none() && !tok.eq_ignore_ascii_case("text") {
                    origin = Some(tok);
                    clip = Some(tok);
                } else {
                    clip = Some(tok);
                }
            } else if let Some((pos_p, sz_p)) = tok.split_once('/') {
                if !pos_p.is_empty() && validate_bg_pos(pos_p) {
                    pos_x = Some(pos_p);
                } else if !pos_p.is_empty() {
                    return Err(invalid_shorthand(sid, v));
                }
                if !sz_p.is_empty() && validate_bg_size(sz_p) {
                    size = Some(sz_p);
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
            } else if tok == "/" {
                let Some(next_sz) = parts.get(i + 1) else {
                    return Err(invalid_shorthand(sid, v));
                };
                if !validate_bg_size(next_sz) {
                    return Err(invalid_shorthand(sid, v));
                }
                size = Some(next_sz);
                i += 1;
            } else if validate_bg_pos(tok) {
                if pos_x.is_none() {
                    pos_x = Some(tok);
                } else if pos_y.is_none() {
                    pos_y = Some(tok);
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
            } else {
                return Err(invalid_shorthand(sid, v));
            }
            i += 1;
        }
    }

    let values = [
        color, image, repeat, attach, pos_x, pos_y, size, origin, clip,
    ];
    for (idx, &tid) in targets.iter().enumerate() {
        let pid = PropertyId(tid);
        let chosen = values
            .get(idx)
            .and_then(|o| *o)
            .unwrap_or_else(|| initial_value_str(pid));
        compile_longhand(pid, chosen, important, pool)?;
    }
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
    if parts.len() == 1
        && matches!(
            parts[0].to_ascii_lowercase().as_str(),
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
        let is_size_kw = matches!(
            sz_candidate.to_ascii_lowercase().as_str(),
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
        } else if matches!(tok.to_ascii_lowercase().as_str(), "italic" | "oblique") {
            style = tok;
        } else if tok.eq_ignore_ascii_case("small-caps") {
            caps = tok;
        } else if matches!(tok.to_ascii_lowercase().as_str(), "bold" | "bolder" | "lighter")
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
    let mut first_prop = None;
    let mut first_dur = None;
    let mut first_tf = None;
    let mut first_delay = None;

    for (idx, item) in items.iter().enumerate() {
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
                || tok.starts_with("cubic-bezier(")
                || tok.starts_with("steps(")
                || tok.starts_with("linear(")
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
        if idx == 0 {
            first_prop = p_opt;
            first_dur = d_opt;
            first_tf = tf_opt;
            first_delay = del_opt;
        }
    }
    compile_longhand(PropertyId(targets[0]), first_prop.unwrap_or("all"), important, pool)?;
    compile_longhand(PropertyId(targets[1]), first_dur.unwrap_or("0s"), important, pool)?;
    compile_longhand(PropertyId(targets[2]), first_tf.unwrap_or("ease"), important, pool)?;
    compile_longhand(PropertyId(targets[3]), first_delay.unwrap_or("0s"), important, pool)?;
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
    let mut first = ["none", "0s", "ease", "0s", "1", "normal", "none", "running"];
    for (idx, item) in items.iter().enumerate() {
        let mut time_seen = 0usize;
        let mut nm_seen = false;
        for tok in split_top_level_ws(item) {
            let low = tok.to_ascii_lowercase();
            if parse_time_ms(tok).is_some() {
                if time_seen == 0 {
                    if idx == 0 {
                        first[1] = tok;
                    }
                } else if time_seen == 1 {
                    if idx == 0 {
                        first[3] = tok;
                    }
                } else {
                    return Err(invalid_shorthand(sid, v));
                }
                time_seen += 1;
            } else if is_timing_kw(tok)
                || tok.starts_with("cubic-bezier(")
                || tok.starts_with("steps(")
            {
                if idx == 0 {
                    first[2] = tok;
                }
            } else if low == "infinite" || tok.parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0)
            {
                if idx == 0 {
                    first[4] = tok;
                }
            } else if matches!(
                low.as_str(),
                "normal" | "reverse" | "alternate" | "alternate-reverse"
            ) {
                if idx == 0 {
                    first[5] = tok;
                }
            } else if matches!(low.as_str(), "forwards" | "backwards" | "both") {
                if idx == 0 {
                    first[6] = tok;
                }
            } else if matches!(low.as_str(), "running" | "paused") {
                if idx == 0 {
                    first[7] = tok;
                }
            } else if !nm_seen
                && !tok.starts_with(|c: char| c.is_ascii_digit() || c == '@' || c == '#')
            {
                nm_seen = true;
                if idx == 0 {
                    first[0] = tok;
                }
            } else {
                return Err(invalid_shorthand(sid, v));
            }
        }
    }
    for (i, &val_i) in first.iter().enumerate() {
        compile_longhand(PropertyId(targets[i]), val_i, important, pool)?;
    }
    Ok(())
}
