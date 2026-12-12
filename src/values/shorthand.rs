use super::grammar_parse::{
    contains_math_fn, has_balanced_tokens, is_border_style_kw, split_number_unit,
    split_top_level_comma,
};
use super::shorthand_visual::{
    expand_animation, expand_background, expand_font, expand_transition, parse_bg_position_layer,
};
use super::validators::validate_font_variant_numeric;
use super::{
    compile_longhand_subtoken, contains_var_call, is_valid_color_token, parse_css_wide_code,
};
use crate::bytecode::{DeclarationPool, ValueTag};
use crate::calc::{CalcContext, convert_length_unit, eval_length_math};
use crate::error::CssError;
use crate::registry::{
    LONGHAND_COUNT, PROP_DIRECTION, PROP_UNICODE_BIDI, PropertyId, SH_ALL, SH_ANIMATION,
    SH_BACKGROUND, SH_BG_POSITION, SH_BORDER_3, SH_BORDER_FULL, SH_FLEX, SH_FLEX_FLOW, SH_FONT,
    SH_FONT_VARIANT, SH_FOUR_SIDES, SH_GRID, SH_GRID_AREA, SH_GRID_LINE_PAIR, SH_GRID_TEMPLATE,
    SH_RADIUS, SH_SEQUENCE, SH_TEXT_BOX, SH_TEXT_DECORATION, SH_TRANSITION, SH_TWO_AXIS,
    SH_WHITE_SPACE,
    SHORTHANDS, ShorthandId, descriptor, find_keyword, initial_value_str, property_name,
    shorthand_name, shorthand_targets,
};
use crate::tokenizer::{ascii_lower_buf, split_once_top_level, split_top_level_ws};

fn is_outline_style_kw(tok: &str) -> bool {
    tok.eq_ignore_ascii_case("auto")
        || (!tok.eq_ignore_ascii_case("hidden") && is_border_style_kw(tok))
}

fn split_top_level_slash(v: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = v;
    while let Some((head, tail)) = split_once_top_level(rest, '/') {
        out.push(head.trim());
        rest = tail;
    }
    out.push(rest.trim());
    out
}

pub(super) fn invalid_shorthand(sid: ShorthandId, val: &str) -> CssError {
    CssError::InvalidValue {
        property: shorthand_name(sid).to_owned(),
        value: val.to_owned(),
    }
}

pub(crate) fn compile_shorthand(
    sid: ShorthandId,
    val: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let Some(sh) = SHORTHANDS.get(sid.0 as usize) else {
        return Ok(());
    };
    let targets = shorthand_targets(sid);
    let v = val.trim();
    if v.is_empty() || !has_balanced_tokens(v) {
        return Err(invalid_shorthand(sid, v));
    }

    if sh.kind == SH_ALL {
        if let Some(wide) = parse_css_wide_code(v) {
            for pid_raw in 0..LONGHAND_COUNT as u16 {
                if pid_raw != PROP_DIRECTION.0 && pid_raw != PROP_UNICODE_BIDI.0 {
                    pool.push_simple(PropertyId(pid_raw), important, ValueTag::CssWide, wide);
                }
            }
            return Ok(());
        }
        if contains_var_call(v) {
            let pending_idx = pool.push_pending_shorthand_entry(sid.0, v);
            for pid_raw in 0..LONGHAND_COUNT as u16 {
                if pid_raw != PROP_DIRECTION.0 && pid_raw != PROP_UNICODE_BIDI.0 {
                    pool.push_pending_shorthand(PropertyId(pid_raw), important, pending_idx);
                }
            }
            return Ok(());
        }
        return Err(invalid_shorthand(sid, v));
    }

    if let Some(wide) = parse_css_wide_code(v) {
        for &tid in targets {
            pool.push_simple(PropertyId(tid), important, ValueTag::CssWide, wide);
        }
        return Ok(());
    }

    if contains_var_call(v) {
        let pending_idx = pool.push_pending_shorthand_entry(sid.0, v);
        for &tid in targets {
            pool.push_pending_shorthand(PropertyId(tid), important, pending_idx);
        }
        return Ok(());
    }

    match sh.kind {
        SH_FOUR_SIDES => expand_four_sides(sid, targets, v, important, pool),
        SH_RADIUS => expand_border_radius(sid, targets, v, important, pool),
        SH_TWO_AXIS => expand_two_axis(sid, targets, v, important, pool),
        SH_BORDER_3 | SH_BORDER_FULL => expand_border(sid, targets, v, important, pool),
        SH_FLEX => expand_flex(sid, targets, v, important, pool),
        SH_FLEX_FLOW => expand_flex_flow(sid, targets, v, important, pool),
        SH_BACKGROUND => expand_background(sid, targets, v, important, pool),
        SH_BG_POSITION => expand_background_position(sid, targets, v, important, pool),
        SH_FONT => expand_font(sid, targets, v, important, pool),
        SH_FONT_VARIANT => expand_font_variant(sid, targets, v, important, pool),
        SH_TRANSITION => expand_transition(sid, targets, v, important, pool),
        SH_ANIMATION => expand_animation(sid, targets, v, important, pool),
        SH_GRID_LINE_PAIR => expand_grid_line_pair(sid, targets, v, important, pool),
        SH_GRID_AREA => expand_grid_area(sid, targets, v, important, pool),
        SH_GRID_TEMPLATE | SH_GRID => expand_grid_template(sid, targets, v, important, pool),
        SH_SEQUENCE => expand_sequence(sid, targets, v, important, pool),
        SH_WHITE_SPACE => expand_white_space(sid, targets, v, important, pool),
        SH_TEXT_BOX => expand_text_box(sid, targets, v, important, pool),
        SH_TEXT_DECORATION => expand_text_decoration(sid, targets, v, important, pool),
        _ => Err(invalid_shorthand(sid, v)),
    }
}

fn expand_four_sides(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 4 {
        return Err(invalid_shorthand(sid, v));
    }
    let assigned = expand_four_list(&parts);
    for (idx, &tid) in targets.iter().take(4).enumerate() {
        compile_longhand_subtoken(PropertyId(tid), assigned[idx], important, pool)?;
    }
    Ok(())
}

fn expand_border_radius(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let (horiz_str, vert_opt) = match split_once_top_level(v, '/') {
        Some((h, vert)) => {
            if split_once_top_level(vert, '/').is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            (h.trim(), Some(vert.trim()))
        }
        None => (v.trim(), None),
    };
    if horiz_str.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let h_parts = split_top_level_ws(horiz_str);
    if h_parts.is_empty() || h_parts.len() > 4 {
        return Err(invalid_shorthand(sid, v));
    }
    let h_corners = expand_four_list(&h_parts);
    if let Some(vert_str) = vert_opt {
        let v_parts = split_top_level_ws(vert_str);
        if v_parts.is_empty() || v_parts.len() > 4 {
            return Err(invalid_shorthand(sid, v));
        }
        let v_corners = expand_four_list(&v_parts);
        for (idx, &tid) in targets.iter().take(4).enumerate() {
            if h_corners[idx] == v_corners[idx] {
                compile_longhand_subtoken(PropertyId(tid), h_corners[idx], important, pool)?;
            } else {
                let pair = format!("{} {}", h_corners[idx], v_corners[idx]);
                compile_longhand_subtoken(PropertyId(tid), &pair, important, pool)?;
            }
        }
    } else {
        for (idx, &tid) in targets.iter().take(4).enumerate() {
            compile_longhand_subtoken(PropertyId(tid), h_corners[idx], important, pool)?;
        }
    }
    Ok(())
}

fn expand_four_list<'a>(parts: &[&'a str]) -> [&'a str; 4] {
    match parts.len() {
        1 => [parts[0], parts[0], parts[0], parts[0]],
        2 => [parts[0], parts[1], parts[0], parts[1]],
        3 => [parts[0], parts[1], parts[2], parts[1]],
        _ => [parts[0], parts[1], parts[2], parts[3]],
    }
}

fn expand_two_axis(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 2 {
        return Err(invalid_shorthand(sid, v));
    }
    let a = parts[0];
    let b = parts.get(1).copied().unwrap_or(a);
    for (idx, &tid) in targets.iter().enumerate() {
        let chosen = if idx % 2 == 0 { a } else { b };
        compile_longhand_subtoken(PropertyId(tid), chosen, important, pool)?;
    }
    Ok(())
}

fn expand_background_position(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 2 {
        return Err(invalid_shorthand(sid, v));
    }
    let layers = split_top_level_comma(v);
    if layers.is_empty() || layers.iter().any(|l| l.is_empty()) {
        return Err(invalid_shorthand(sid, v));
    }
    let mut xs = Vec::with_capacity(layers.len());
    let mut ys = Vec::with_capacity(layers.len());
    for layer in layers {
        let toks = split_top_level_ws(layer);
        let Some((x, y)) = parse_bg_position_layer(&toks) else {
            return Err(invalid_shorthand(sid, v));
        };
        xs.push(x);
        ys.push(y);
    }
    compile_longhand_subtoken(PropertyId(targets[0]), &xs.join(", "), important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[1]), &ys.join(", "), important, pool)?;
    Ok(())
}

fn expand_border(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 3 {
        return Err(invalid_shorthand(sid, v));
    }
    let is_outline = shorthand_name(sid) == "outline";
    let mut w_tok: Option<&str> = None;
    let mut s_tok: Option<&str> = None;
    let mut c_tok: Option<&str> = None;
    for tok in parts {
        let style_match = if is_outline {
            is_outline_style_kw(tok)
        } else {
            is_border_style_kw(tok)
        };
        if s_tok.is_none() && style_match {
            s_tok = Some(tok);
        } else if w_tok.is_none()
            && (tok.eq_ignore_ascii_case("thin")
                || tok.eq_ignore_ascii_case("medium")
                || tok.eq_ignore_ascii_case("thick")
                || split_number_unit(tok).is_some_and(|(n, _)| n >= 0.0)
                || (contains_math_fn(tok)
                    && eval_length_math(tok, &CalcContext::default()).is_some()))
        {
            w_tok = Some(tok);
        } else if c_tok.is_none()
            && (is_valid_color_token(tok) || (is_outline && tok.eq_ignore_ascii_case("invert")))
        {
            c_tok = Some(tok);
        } else {
            return Err(invalid_shorthand(sid, v));
        }
    }
    let w_val = w_tok.unwrap_or("medium");
    let s_val = s_tok.unwrap_or("none");
    let c_val = c_tok.unwrap_or("currentcolor");
    for &tid in targets {
        let pid = PropertyId(tid);
        let pname = property_name(pid);
        if pname.ends_with("-width") {
            compile_longhand_subtoken(pid, w_val, important, pool)?;
        } else if pname.ends_with("-style") {
            compile_longhand_subtoken(pid, s_val, important, pool)?;
        } else {
            compile_longhand_subtoken(pid, c_val, important, pool)?;
        }
    }
    Ok(())
}

fn expand_flex(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 3 || targets.len() < 3 {
        return Err(invalid_shorthand(sid, v));
    }
    let (grow, shrink, basis) = match parts.len() {
        1 => {
            let p0 = parts[0];
            if p0.eq_ignore_ascii_case("none") {
                ("0", "0", "auto")
            } else if p0.eq_ignore_ascii_case("auto") {
                ("1", "1", "auto")
            } else if p0.parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0) {
                (p0, "1", "0px")
            } else {
                ("1", "1", p0)
            }
        }
        2 => {
            if !parts[0]
                .parse::<f32>()
                .is_ok_and(|n| n.is_finite() && n >= 0.0)
            {
                return Err(invalid_shorthand(sid, v));
            }
            if parts[1]
                .parse::<f32>()
                .is_ok_and(|n| n.is_finite() && n >= 0.0)
            {
                (parts[0], parts[1], "0px")
            } else {
                (parts[0], "1", parts[1])
            }
        }
        _ => (parts[0], parts[1], parts[2]),
    };
    compile_longhand_subtoken(PropertyId(targets[0]), grow, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[1]), shrink, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[2]), basis, important, pool)?;
    Ok(())
}

fn expand_flex_flow(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_ws(v);
    if parts.is_empty() || parts.len() > 2 || targets.len() < 2 {
        return Err(invalid_shorthand(sid, v));
    }
    let mut dir = "row";
    let mut wrap = "nowrap";
    let mut seen_dir = false;
    let mut seen_wrap = false;
    for tok in parts {
        let mut tbuf = [0u8; 16];
        let low = ascii_lower_buf(tok, &mut tbuf).unwrap_or("");
        if !seen_wrap && matches!(low, "nowrap" | "wrap" | "wrap-reverse") {
            wrap = tok;
            seen_wrap = true;
        } else if !seen_dir && matches!(low, "row" | "row-reverse" | "column" | "column-reverse") {
            dir = tok;
            seen_dir = true;
        } else {
            return Err(invalid_shorthand(sid, v));
        }
    }
    compile_longhand_subtoken(PropertyId(targets[0]), dir, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[1]), wrap, important, pool)?;
    Ok(())
}

fn expand_grid_line_pair(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_slash(v);
    if parts.is_empty() || parts.len() > 2 || parts.iter().any(|p| p.is_empty()) {
        return Err(invalid_shorthand(sid, v));
    }
    let s = parts[0];
    let e = parts.get(1).copied().unwrap_or("auto");
    if let Some(&t0) = targets.first() {
        compile_longhand_subtoken(PropertyId(t0), s, important, pool)?;
    }
    if let Some(&t1) = targets.get(1) {
        compile_longhand_subtoken(PropertyId(t1), e, important, pool)?;
    }
    Ok(())
}

fn expand_grid_area(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_slash(v);
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(|p| p.is_empty()) {
        return Err(invalid_shorthand(sid, v));
    }
    for (idx, &tid) in targets.iter().enumerate() {
        let val_i = parts.get(idx).copied().unwrap_or("auto");
        compile_longhand_subtoken(PropertyId(tid), val_i, important, pool)?;
    }
    Ok(())
}

fn expand_grid_template(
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
    if let Some((rows, cols)) = split_once_top_level(v, '/') {
        let rows_t = rows.trim();
        let cols_t = cols.trim();
        if rows_t.is_empty() || cols_t.is_empty() || split_once_top_level(cols_t, '/').is_some() {
            return Err(invalid_shorthand(sid, v));
        }
        if let Some(&t0) = targets.first() {
            compile_longhand_subtoken(PropertyId(t0), rows_t, important, pool)?;
        }
        if let Some(&t1) = targets.get(1) {
            compile_longhand_subtoken(PropertyId(t1), cols_t, important, pool)?;
        }
        reset_omitted_targets(targets, &[0, 1], important, pool)?;
        return Ok(());
    }
    if let Some(&t1) = targets.get(1) {
        compile_longhand_subtoken(PropertyId(t1), v, important, pool)?;
        reset_omitted_targets(targets, &[1], important, pool)?;
        return Ok(());
    }
    Err(invalid_shorthand(sid, v))
}

fn expand_font_variant(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 5 {
        return Err(invalid_shorthand(sid, v));
    }
    if v.eq_ignore_ascii_case("normal") {
        return reset_omitted_targets(targets, &[], important, pool);
    }
    if v.eq_ignore_ascii_case("none") {
        compile_longhand_subtoken(PropertyId(targets[0]), "none", important, pool)?;
        return reset_omitted_targets(targets, &[0], important, pool);
    }
    let parts = split_top_level_ws(v);
    if parts.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let mut used = [false; 5];
    let mut numeric_toks: Vec<&str> = Vec::new();
    for part in parts {
        if part.eq_ignore_ascii_case("normal") || part.eq_ignore_ascii_case("none") {
            return Err(invalid_shorthand(sid, v));
        }
        if validate_font_variant_numeric(part) {
            numeric_toks.push(part);
            continue;
        }
        let mut matched = false;
        for ti in [0usize, 1, 3, 4] {
            if used[ti] {
                continue;
            }
            let pid = PropertyId(targets[ti]);
            let cp = pool.checkpoint();
            if compile_longhand_subtoken(pid, part, important, pool).is_ok() {
                used[ti] = true;
                matched = true;
                break;
            }
            pool.rollback(cp);
        }
        if !matched {
            return Err(invalid_shorthand(sid, v));
        }
    }
    if !numeric_toks.is_empty() {
        let joined = numeric_toks.join(" ");
        if !validate_font_variant_numeric(&joined) {
            return Err(invalid_shorthand(sid, v));
        }
        compile_longhand_subtoken(PropertyId(targets[2]), &joined, important, pool)?;
        used[2] = true;
    }
    for (ti, &tid) in targets.iter().take(5).enumerate() {
        if !used[ti] {
            let pid = PropertyId(tid);
            compile_longhand_subtoken(pid, initial_value_str(pid), important, pool)?;
        }
    }
    Ok(())
}

fn expand_sequence(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let parts = split_top_level_ws(v);
    if parts.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let mut used = vec![false; targets.len()];
    for part in parts {
        let mut matched_idx = None;
        for (ti, &tid) in targets.iter().enumerate() {
            if used[ti] {
                continue;
            }
            let pid = PropertyId(tid);
            if let Some(desc) = descriptor(pid)
                && find_keyword(desc, part).is_some()
            {
                let cp = pool.checkpoint();
                if compile_longhand_subtoken(pid, part, important, pool).is_ok() {
                    matched_idx = Some(ti);
                    break;
                }
                pool.rollback(cp);
            }
        }
        if matched_idx.is_none() {
            for (ti, &tid) in targets.iter().enumerate() {
                if used[ti] {
                    continue;
                }
                let pid = PropertyId(tid);
                let cp = pool.checkpoint();
                if compile_longhand_subtoken(pid, part, important, pool).is_ok() {
                    matched_idx = Some(ti);
                    break;
                }
                pool.rollback(cp);
            }
        }
        if let Some(ti) = matched_idx {
            used[ti] = true;
        } else {
            return Err(invalid_shorthand(sid, v));
        }
    }
    for (ti, &tid) in targets.iter().enumerate() {
        if !used[ti] {
            let pid = PropertyId(tid);
            compile_longhand_subtoken(pid, initial_value_str(pid), important, pool)?;
        }
    }
    Ok(())
}

fn expand_white_space(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 2 {
        return Err(invalid_shorthand(sid, v));
    }
    let parts = split_top_level_ws(v);
    if parts.len() == 1 {
        let mut wbuf = [0u8; 16];
        let mapped = match ascii_lower_buf(parts[0], &mut wbuf).unwrap_or("") {
            "normal" => Some(("collapse", "wrap")),
            "pre" => Some(("preserve", "nowrap")),
            "pre-wrap" => Some(("preserve", "wrap")),
            "pre-line" => Some(("preserve-breaks", "wrap")),
            "nowrap" => Some(("collapse", "nowrap")),
            "break-spaces" => Some(("break-spaces", "wrap")),
            _ => None,
        };
        if let Some((collapse, wrap)) = mapped {
            compile_longhand_subtoken(PropertyId(targets[0]), collapse, important, pool)?;
            compile_longhand_subtoken(PropertyId(targets[1]), wrap, important, pool)?;
            return Ok(());
        }
    }
    expand_sequence(sid, targets, v, important, pool)
}

#[inline]
fn is_text_box_trim_kw(tok: &str) -> bool {
    let mut buf = [0u8; 16];
    matches!(
        ascii_lower_buf(tok, &mut buf).unwrap_or(""),
        "none" | "trim-start" | "trim-end" | "trim-both"
    )
}

fn expand_text_box(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 2 {
        return Err(invalid_shorthand(sid, v));
    }
    let trimmed = v.trim();
    if trimmed.eq_ignore_ascii_case("normal") {
        compile_longhand_subtoken(PropertyId(targets[0]), "none", important, pool)?;
        compile_longhand_subtoken(PropertyId(targets[1]), "auto", important, pool)?;
        return Ok(());
    }
    let parts = split_top_level_ws(trimmed);
    if parts.is_empty() || parts.len() > 3 {
        return Err(invalid_shorthand(sid, v));
    }
    let (trim, edge): (&str, String) = if is_text_box_trim_kw(parts[0]) {
        if parts.len() == 1 {
            (parts[0], "auto".to_owned())
        } else {
            (parts[0], parts[1..].join(" "))
        }
    } else if parts.len() >= 2 && is_text_box_trim_kw(parts[parts.len() - 1]) {
        (parts[parts.len() - 1], parts[..parts.len() - 1].join(" "))
    } else {
        ("trim-both", parts.join(" "))
    };
    if !super::validators::validate_text_box_edge(&edge) {
        return Err(invalid_shorthand(sid, v));
    }
    compile_longhand_subtoken(PropertyId(targets[0]), trim, important, pool)?;
    compile_longhand_subtoken(PropertyId(targets[1]), &edge, important, pool)?;
    Ok(())
}

fn expand_text_decoration(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    if targets.len() < 4 {
        return Err(invalid_shorthand(sid, v));
    }
    let parts = split_top_level_ws(v);
    if parts.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let mut lines: Vec<&str> = Vec::new();
    let mut saw_none = false;
    let mut style: Option<&str> = None;
    let mut color: Option<&str> = None;
    let mut thickness: Option<&str> = None;

    for tok in parts {
        let mut tbuf = [0u8; 16];
        let low = ascii_lower_buf(tok, &mut tbuf).unwrap_or("");
        if low == "none" {
            if saw_none || !lines.is_empty() {
                return Err(invalid_shorthand(sid, v));
            }
            saw_none = true;
        } else if matches!(low, "underline" | "overline" | "line-through" | "blink") {
            if saw_none || lines.iter().any(|l| l.eq_ignore_ascii_case(tok)) {
                return Err(invalid_shorthand(sid, v));
            }
            lines.push(tok);
        } else if matches!(low, "solid" | "double" | "dotted" | "dashed" | "wavy") {
            if style.is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            style = Some(tok);
        } else if matches!(low, "auto" | "from-font")
            || split_number_unit(tok).is_some_and(|(n, u)| {
                u == "%" || convert_length_unit(n, u, &CalcContext::default()).is_some()
            })
            || (contains_math_fn(tok) && eval_length_math(tok, &CalcContext::default()).is_some())
        {
            if thickness.is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            thickness = Some(tok);
        } else if is_valid_color_token(tok) {
            if color.is_some() {
                return Err(invalid_shorthand(sid, v));
            }
            color = Some(tok);
        } else {
            return Err(invalid_shorthand(sid, v));
        }
    }

    let line_str = if lines.is_empty() {
        "none".to_owned()
    } else {
        lines.join(" ")
    };
    compile_longhand_subtoken(PropertyId(targets[0]), &line_str, important, pool)?;
    compile_longhand_subtoken(
        PropertyId(targets[1]),
        style.unwrap_or("solid"),
        important,
        pool,
    )?;
    compile_longhand_subtoken(
        PropertyId(targets[2]),
        color.unwrap_or("currentcolor"),
        important,
        pool,
    )?;
    compile_longhand_subtoken(
        PropertyId(targets[3]),
        thickness.unwrap_or("auto"),
        important,
        pool,
    )?;
    Ok(())
}

pub(super) fn reset_omitted_targets(
    targets: &[u16],
    skip_indices: &[usize],
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    for (idx, &tid) in targets.iter().enumerate() {
        if skip_indices.contains(&idx) {
            continue;
        }
        let pid = PropertyId(tid);
        compile_longhand_subtoken(pid, initial_value_str(pid), important, pool)?;
    }
    Ok(())
}
