use super::grammar_parse::{
    for_each_top_level_ws, has_balanced_tokens, is_border_style_kw, split_number_unit,
};
use super::shorthand_visual::{expand_animation, expand_background, expand_font, expand_transition};
use super::{compile_longhand, contains_var_call, parse_css_wide_code};
use crate::bytecode::{DeclarationPool, ValueTag};
use crate::color::parse_css_color;
use crate::error::CssError;
use crate::registry::{
    LONGHAND_COUNT, PropertyId, SH_ALL, SH_ANIMATION, SH_BACKGROUND, SH_BORDER_3, SH_BORDER_FULL,
    SH_FLEX, SH_FLEX_FLOW, SH_FONT, SH_FOUR_SIDES, SH_GRID, SH_GRID_AREA, SH_GRID_LINE_PAIR,
    SH_GRID_TEMPLATE, SH_RADIUS, SH_SEQUENCE, SH_TRANSITION, SH_TWO_AXIS, SHORTHANDS,
    ShorthandId, descriptor, find_keyword, initial_value_str, property_name, shorthand_name,
    shorthand_targets,
};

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

    if let Some(wide) = parse_css_wide_code(v) {
        for &tid in targets {
            pool.push_simple(PropertyId(tid), important, ValueTag::CssWide, wide);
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
        SH_FONT => expand_font(sid, targets, v, important, pool),
        SH_TRANSITION => expand_transition(sid, targets, v, important, pool),
        SH_ANIMATION => expand_animation(sid, targets, v, important, pool),
        SH_GRID_LINE_PAIR => expand_grid_line_pair(sid, targets, v, important, pool),
        SH_GRID_AREA => expand_grid_area(sid, targets, v, important, pool),
        SH_GRID_TEMPLATE | SH_GRID => expand_grid_template(sid, targets, v, important, pool),
        SH_SEQUENCE => expand_sequence(sid, targets, v, important, pool),
        SH_ALL => {
            let Some(wide) = parse_css_wide_code(v) else {
                return Err(invalid_shorthand(sid, v));
            };
            for pid_raw in 0..LONGHAND_COUNT as u16 {
                pool.push_simple(PropertyId(pid_raw), important, ValueTag::CssWide, wide);
            }
            Ok(())
        }
        _ => Err(invalid_shorthand(sid, v)),
    }
}

fn collect_ws_tokens<const N: usize>(s: &str) -> ([&str; N], usize, bool) {
    let mut out = [""; N];
    let mut len = 0usize;
    let ok = for_each_top_level_ws(s, |tok| {
        if len >= N {
            return false;
        }
        out[len] = tok;
        len += 1;
        true
    });
    (out, len, !ok)
}

fn expand_four_sides(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let (parts, len, overflow) = collect_ws_tokens::<4>(v);
    if overflow || len == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    let assigned = expand_four_list(&parts[..len]);
    for (idx, &tid) in targets.iter().take(4).enumerate() {
        compile_longhand(PropertyId(tid), assigned[idx], important, pool)?;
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
    let mut slash_iter = v.split('/');
    let horiz_str = slash_iter.next().map_or("", str::trim);
    let vert_opt = slash_iter.next().map(str::trim);
    if slash_iter.next().is_some() || horiz_str.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    let (h_parts, h_len, h_overflow) = collect_ws_tokens::<4>(horiz_str);
    if h_overflow || h_len == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    let h_corners = expand_four_list(&h_parts[..h_len]);
    if let Some(vert_str) = vert_opt {
        let (v_parts, v_len, v_overflow) = collect_ws_tokens::<4>(vert_str);
        if v_overflow || v_len == 0 {
            return Err(invalid_shorthand(sid, v));
        }
        let v_corners = expand_four_list(&v_parts[..v_len]);
        for (idx, &tid) in targets.iter().take(4).enumerate() {
            let h = h_corners[idx];
            let vc = v_corners[idx];
            if h == vc {
                compile_longhand(PropertyId(tid), h, important, pool)?;
            } else if h.len() + 1 + vc.len() <= 128 {
                let mut buf = [0u8; 128];
                let hl = h.len();
                let vl = vc.len();
                buf[..hl].copy_from_slice(h.as_bytes());
                buf[hl] = b' ';
                buf[hl + 1..hl + 1 + vl].copy_from_slice(vc.as_bytes());
                let pair = core::str::from_utf8(&buf[..hl + 1 + vl])
                    .map_err(|_| invalid_shorthand(sid, v))?;
                compile_longhand(PropertyId(tid), pair, important, pool)?;
            } else {
                let pair = format!("{h} {vc}");
                compile_longhand(PropertyId(tid), &pair, important, pool)?;
            }
        }
    } else {
        for (idx, &tid) in targets.iter().take(4).enumerate() {
            compile_longhand(PropertyId(tid), h_corners[idx], important, pool)?;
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
    let (parts, len, overflow) = collect_ws_tokens::<2>(v);
    if overflow || len == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    let a = parts[0];
    let b = if len > 1 { parts[1] } else { a };
    for (idx, &tid) in targets.iter().enumerate() {
        let chosen = if idx % 2 == 0 { a } else { b };
        compile_longhand(PropertyId(tid), chosen, important, pool)?;
    }
    Ok(())
}

fn expand_border(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let (parts, len, overflow) = collect_ws_tokens::<3>(v);
    if overflow || len == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    let mut w_tok: Option<&str> = None;
    let mut s_tok: Option<&str> = None;
    let mut c_tok: Option<&str> = None;
    for &tok in &parts[..len] {
        if s_tok.is_none() && is_border_style_kw(tok) {
            s_tok = Some(tok);
        } else if w_tok.is_none()
            && (tok.eq_ignore_ascii_case("thin")
                || tok.eq_ignore_ascii_case("medium")
                || tok.eq_ignore_ascii_case("thick")
                || split_number_unit(tok).is_some_and(|(n, _)| n >= 0.0)
                || contains_var_call(tok))
        {
            w_tok = Some(tok);
        } else if c_tok.is_none() && (parse_css_color(tok).is_some() || contains_var_call(tok)) {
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
            compile_longhand(pid, w_val, important, pool)?;
        } else if pname.ends_with("-style") {
            compile_longhand(pid, s_val, important, pool)?;
        } else {
            compile_longhand(pid, c_val, important, pool)?;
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
    let (parts, len, overflow) = collect_ws_tokens::<3>(v);
    if overflow || len == 0 || targets.len() < 3 {
        return Err(invalid_shorthand(sid, v));
    }
    let (grow, shrink, basis) = match len {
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
            if !parts[0].parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0) {
                return Err(invalid_shorthand(sid, v));
            }
            if parts[1].parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.0) {
                (parts[0], parts[1], "0px")
            } else {
                (parts[0], "1", parts[1])
            }
        }
        _ => (parts[0], parts[1], parts[2]),
    };
    compile_longhand(PropertyId(targets[0]), grow, important, pool)?;
    compile_longhand(PropertyId(targets[1]), shrink, important, pool)?;
    compile_longhand(PropertyId(targets[2]), basis, important, pool)?;
    Ok(())
}

fn expand_flex_flow(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let (parts, len, overflow) = collect_ws_tokens::<2>(v);
    if overflow || len == 0 || targets.len() < 2 {
        return Err(invalid_shorthand(sid, v));
    }
    let mut dir = "row";
    let mut wrap = "nowrap";
    let mut seen_dir = false;
    let mut seen_wrap = false;
    for &tok in &parts[..len] {
        if !seen_wrap
            && (tok.eq_ignore_ascii_case("nowrap")
                || tok.eq_ignore_ascii_case("wrap")
                || tok.eq_ignore_ascii_case("wrap-reverse"))
        {
            wrap = tok;
            seen_wrap = true;
        } else if !seen_dir
            && (tok.eq_ignore_ascii_case("row")
                || tok.eq_ignore_ascii_case("row-reverse")
                || tok.eq_ignore_ascii_case("column")
                || tok.eq_ignore_ascii_case("column-reverse"))
        {
            dir = tok;
            seen_dir = true;
        } else {
            return Err(invalid_shorthand(sid, v));
        }
    }
    compile_longhand(PropertyId(targets[0]), dir, important, pool)?;
    compile_longhand(PropertyId(targets[1]), wrap, important, pool)?;
    Ok(())
}

fn expand_grid_line_pair(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let mut parts = v.split('/');
    let s = parts.next().map_or("", str::trim);
    let e = parts.next().map_or("auto", str::trim);
    if parts.next().is_some() || s.is_empty() || e.is_empty() {
        return Err(invalid_shorthand(sid, v));
    }
    if let Some(&t0) = targets.first() {
        compile_longhand(PropertyId(t0), s, important, pool)?;
    }
    if let Some(&t1) = targets.get(1) {
        compile_longhand(PropertyId(t1), e, important, pool)?;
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
    let mut parts = [""; 4];
    let mut len = 0usize;
    for seg in v.split('/') {
        let t = seg.trim();
        if t.is_empty() || len >= 4 {
            return Err(invalid_shorthand(sid, v));
        }
        parts[len] = t;
        len += 1;
    }
    if len == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    for (idx, &tid) in targets.iter().enumerate() {
        let val_i = if idx < len { parts[idx] } else { "auto" };
        compile_longhand(PropertyId(tid), val_i, important, pool)?;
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
    if let Some((rows, cols)) = v.split_once('/') {
        if let Some(&t0) = targets.first() {
            compile_longhand(PropertyId(t0), rows.trim(), important, pool)?;
        }
        if let Some(&t1) = targets.get(1) {
            compile_longhand(PropertyId(t1), cols.trim(), important, pool)?;
        }
        return Ok(());
    }
    if let Some(&t1) = targets.get(1) {
        return compile_longhand(PropertyId(t1), v, important, pool);
    }
    Err(invalid_shorthand(sid, v))
}

fn expand_sequence(
    sid: ShorthandId,
    targets: &[u16],
    v: &str,
    important: bool,
    pool: &mut DeclarationPool,
) -> Result<(), CssError> {
    let mut count = 0usize;
    let mut used = [0u64; 4];
    let is_used = |u: &[u64; 4], i: usize| -> bool {
        i < 256 && (u[i >> 6] & (1u64 << (i & 63))) != 0
    };
    let mut first_err: Option<CssError> = None;
    let _ = for_each_top_level_ws(v, |part| {
        count += 1;
        let mut matched_idx = None;
        for (ti, &tid) in targets.iter().enumerate() {
            if ti >= 256 || is_used(&used, ti) {
                continue;
            }
            let pid = PropertyId(tid);
            if let Some(desc) = descriptor(pid)
                && (find_keyword(desc, part).is_some() || contains_var_call(part))
            {
                let cp = pool.checkpoint();
                if compile_longhand(pid, part, important, pool).is_ok() {
                    matched_idx = Some(ti);
                    break;
                }
                pool.rollback(cp);
            }
        }
        if matched_idx.is_none() {
            for (ti, &tid) in targets.iter().enumerate() {
                if ti >= 256 || is_used(&used, ti) {
                    continue;
                }
                let pid = PropertyId(tid);
                let cp = pool.checkpoint();
                if compile_longhand(pid, part, important, pool).is_ok() {
                    matched_idx = Some(ti);
                    break;
                }
                pool.rollback(cp);
            }
        }
        if let Some(ti) = matched_idx {
            used[ti >> 6] |= 1u64 << (ti & 63);
            true
        } else {
            first_err = Some(invalid_shorthand(sid, v));
            false
        }
    });
    if let Some(err) = first_err {
        return Err(err);
    }
    if count == 0 {
        return Err(invalid_shorthand(sid, v));
    }
    for (ti, &tid) in targets.iter().enumerate() {
        if !is_used(&used, ti) {
            let pid = PropertyId(tid);
            compile_longhand(pid, initial_value_str(pid), important, pool)?;
        }
    }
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
        compile_longhand(pid, initial_value_str(pid), important, pool)?;
    }
    Ok(())
}
