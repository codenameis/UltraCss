use super::grammar_parse::{
    for_each_top_level_comma, for_each_top_level_ws, is_timing_kw, is_valid_font_weight_num,
    parse_time_ms, split_number_unit,
};
use super::shorthand::{invalid_shorthand, reset_omitted_targets};
use super::validators::{validate_bg_image, validate_bg_pos, validate_bg_size};
use super::{compile_longhand, contains_var_call};
use crate::bytecode::DeclarationPool;
use crate::color::parse_css_color;
use crate::error::CssError;
use crate::registry::{PropertyId, ShorthandId, initial_value_str};

#[inline]
fn matches_any_ci(tok: &str, kws: &[&str]) -> bool {
    kws.iter().any(|&k| tok.eq_ignore_ascii_case(k))
}

#[inline]
fn starts_with_ci(tok: &str, prefix: &str) -> bool {
    tok.len() >= prefix.len()
        && tok.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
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
    let mut total_layers = 0usize;
    let valid_layers = for_each_top_level_comma(v, |layer| {
        if layer.is_empty() {
            return false;
        }
        total_layers += 1;
        true
    });
    if !valid_layers || total_layers == 0 {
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

    let mut layer_idx = 0usize;
    let ok = for_each_top_level_comma(v, |layer| {
        let is_last = layer_idx + 1 == total_layers;
        layer_idx += 1;
        let mut saw_color_in_layer = false;
        let mut expect_bg_size = false;
        let mut tok_count = 0usize;
        let ws_ok = for_each_top_level_ws(layer, |tok| {
            tok_count += 1;
            if expect_bg_size {
                expect_bg_size = false;
                if !validate_bg_size(tok) {
                    return false;
                }
                size = Some(tok);
                return true;
            }
            if parse_css_color(tok).is_some() || contains_var_call(tok) {
                if !is_last || saw_color_in_layer {
                    return false;
                }
                saw_color_in_layer = true;
                color = Some(tok);
            } else if validate_bg_image(tok) {
                if image.is_none() {
                    image = Some(tok);
                }
            } else if matches_any_ci(
                tok,
                &["repeat", "repeat-x", "repeat-y", "no-repeat", "space", "round"],
            ) {
                repeat = Some(tok);
            } else if matches_any_ci(tok, &["scroll", "fixed", "local"]) {
                attach = Some(tok);
            } else if matches_any_ci(tok, &["border-box", "padding-box", "content-box", "text"]) {
                if origin.is_none() && !tok.eq_ignore_ascii_case("text") {
                    origin = Some(tok);
                    clip = Some(tok);
                } else {
                    clip = Some(tok);
                }
            } else if tok == "/" {
                expect_bg_size = true;
            } else if let Some((pos_p, sz_p)) = tok.split_once('/') {
                if !pos_p.is_empty() && validate_bg_pos(pos_p) {
                    pos_x = Some(pos_p);
                } else if !pos_p.is_empty() {
                    return false;
                }
                if !sz_p.is_empty() && validate_bg_size(sz_p) {
                    size = Some(sz_p);
                } else {
                    return false;
                }
            } else if validate_bg_pos(tok) {
                if pos_x.is_none() {
                    pos_x = Some(tok);
                } else if pos_y.is_none() {
                    pos_y = Some(tok);
                } else {
                    return false;
                }
            } else {
                return false;
            }
            true
        });
        ws_ok && tok_count > 0 && !expect_bg_size
    });
    if !ok {
        return Err(invalid_shorthand(sid, v));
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
    let mut style = "normal";
    let mut caps = "normal";
    let mut weight = "normal";
    let mut size_tok: Option<&str> = None;
    let mut tok_count = 0usize;
    let mut first_is_sys_kw = false;
    let mut bad_tok = false;

    let _ = for_each_top_level_ws(v, |tok| {
        if first_is_sys_kw {
            bad_tok = true;
            return false;
        }
        if tok_count == 0
            && matches_any_ci(
                tok,
                &[
                    "caption",
                    "icon",
                    "menu",
                    "message-box",
                    "small-caption",
                    "status-bar",
                ],
            )
        {
            first_is_sys_kw = true;
            tok_count = 1;
            return true;
        }
        tok_count += 1;
        let sz_candidate = tok.split_once('/').map_or(tok, |(s, _)| s);
        let is_size_kw = matches_any_ci(
            sz_candidate,
            &[
                "xx-small",
                "x-small",
                "small",
                "medium",
                "large",
                "x-large",
                "xx-large",
                "xxx-large",
                "smaller",
                "larger",
            ],
        );
        if split_number_unit(sz_candidate).is_some_and(|(_, u)| !u.is_empty()) || is_size_kw {
            size_tok = Some(tok);
            return false;
        }
        if matches_any_ci(tok, &["italic", "oblique"]) {
            style = tok;
        } else if tok.eq_ignore_ascii_case("small-caps") {
            caps = tok;
        } else if matches_any_ci(tok, &["bold", "bolder", "lighter"])
            || tok.parse::<f32>().is_ok_and(is_valid_font_weight_num)
        {
            weight = tok;
        } else if !tok.eq_ignore_ascii_case("normal") {
            bad_tok = true;
            return false;
        }
        true
    });

    if bad_tok || tok_count == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    if tok_count == 1 && first_is_sys_kw {
        reset_omitted_targets(targets, &[], important, pool)?;
        return Ok(());
    }
    let Some(st) = size_tok else {
        return Err(invalid_shorthand(sid, v));
    };
    let start_off = (st.as_ptr() as usize).checked_sub(v.as_ptr() as usize);
    let end_off = start_off.and_then(|d| d.checked_add(st.len()));
    let fam = end_off.and_then(|e| v.get(e..)).map_or("", str::trim);
    if fam.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let (sz, lh) = st.split_once('/').map_or((st, "normal"), |(s, l)| (s, l));

    compile_longhand(PropertyId(targets[0]), style, important, pool)?;
    compile_longhand(PropertyId(targets[1]), caps, important, pool)?;
    compile_longhand(PropertyId(targets[2]), weight, important, pool)?;
    compile_longhand(PropertyId(targets[3]), sz, important, pool)?;
    compile_longhand(PropertyId(targets[4]), lh, important, pool)?;
    compile_longhand(PropertyId(targets[5]), fam, important, pool)?;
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
    if targets.len() < 4 {
        return Err(invalid_shorthand(sid, v));
    }
    let mut first_prop = None;
    let mut first_dur = None;
    let mut first_tf = None;
    let mut first_delay = None;
    let mut item_count = 0usize;

    let ok = for_each_top_level_comma(v, |item| {
        if item.is_empty() {
            return false;
        }
        let idx = item_count;
        item_count += 1;
        let mut time_seen = 0usize;
        let mut p_opt = None;
        let mut d_opt = None;
        let mut tf_opt = None;
        let mut del_opt = None;
        let ws_ok = for_each_top_level_ws(item, |tok| {
            if parse_time_ms(tok).is_some() {
                if time_seen == 0 {
                    d_opt = Some(tok);
                } else if time_seen == 1 {
                    del_opt = Some(tok);
                } else {
                    return false;
                }
                time_seen += 1;
            } else if is_timing_kw(tok)
                || starts_with_ci(tok, "cubic-bezier(")
                || starts_with_ci(tok, "steps(")
                || starts_with_ci(tok, "linear(")
            {
                if tf_opt.is_some() {
                    return false;
                }
                tf_opt = Some(tok);
            } else if p_opt.is_none()
                && !tok.starts_with(|c: char| c.is_ascii_digit() || c == '@' || c == '#')
            {
                p_opt = Some(tok);
            } else {
                return false;
            }
            true
        });
        if !ws_ok {
            return false;
        }
        if idx == 0 {
            first_prop = p_opt;
            first_dur = d_opt;
            first_tf = tf_opt;
            first_delay = del_opt;
        }
        true
    });
    if !ok || item_count == 0 {
        return Err(invalid_shorthand(sid, v));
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
    if targets.len() < 8 {
        return Err(invalid_shorthand(sid, v));
    }
    let mut first = ["none", "0s", "ease", "0s", "1", "normal", "none", "running"];
    let mut item_count = 0usize;
    let ok = for_each_top_level_comma(v, |item| {
        if item.is_empty() {
            return false;
        }
        let idx = item_count;
        item_count += 1;
        let mut time_seen = 0usize;
        let mut nm_seen = false;
        for_each_top_level_ws(item, |tok| {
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
                    return false;
                }
                time_seen += 1;
            } else if is_timing_kw(tok)
                || starts_with_ci(tok, "cubic-bezier(")
                || starts_with_ci(tok, "steps(")
            {
                if idx == 0 {
                    first[2] = tok;
                }
            } else if tok.eq_ignore_ascii_case("infinite")
                || tok.parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0)
            {
                if idx == 0 {
                    first[4] = tok;
                }
            } else if matches_any_ci(tok, &["normal", "reverse", "alternate", "alternate-reverse"]) {
                if idx == 0 {
                    first[5] = tok;
                }
            } else if matches_any_ci(tok, &["forwards", "backwards", "both"]) {
                if idx == 0 {
                    first[6] = tok;
                }
            } else if matches_any_ci(tok, &["running", "paused"]) {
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
                return false;
            }
            true
        })
    });
    if !ok || item_count == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    for (i, &val_i) in first.iter().enumerate() {
        compile_longhand(PropertyId(targets[i]), val_i, important, pool)?;
    }
    Ok(())
}
