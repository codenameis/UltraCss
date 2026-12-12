use crate::arena::StyleArena;
use crate::calc::{CalcContext, convert_length_unit};
use crate::i18n::{FontMetrics, WritingModeKey};
use crate::parser::Stylesheet;
use crate::registry::{
    PROP_CONTAINER_NAME, PROP_CONTAINER_TYPE, PROP_DIRECTION, PROP_WRITING_MODE, descriptor,
    keyword_str,
};
use crate::selector::{ContainerSize, ElementView};
use crate::tokenizer::{ascii_lower_buf, utf8_char_len};
use crate::values::{ComputedValue, split_number_unit, split_top_level_comma};

use super::apply_values::{extract_font_size, extract_line_height_px};
use super::container_index::{
    CONTAINER_BITSET_WORDS, CONTAINER_INDEX_LIMIT, ContainerIntervalIndex,
};

const ASPECT_EPSILON: f32 = 1e-3;
const EQ_LEN_EPSILON: f32 = 0.5;
const ASPECT_DIV_MIN: f32 = 1e-5;

/// Kleene 3-valued truth value for CSS Containment Level 3 `@container` query evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TriBool {
    False = 0,
    True = 1,
    Unknown = 2,
}

impl TriBool {
    #[inline(always)]
    pub const fn not(self) -> Self {
        match self {
            Self::False => Self::True,
            Self::True => Self::False,
            Self::Unknown => Self::Unknown,
        }
    }

    #[inline(always)]
    pub const fn and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    #[inline(always)]
    pub const fn or(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    #[inline(always)]
    pub const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }
}

/// Evaluation context for a single candidate query container.
#[derive(Clone, Copy, Debug, Default)]
pub struct ContainerCtx {
    pub size: Option<ContainerSize>,
    pub is_vertical: bool,
    pub calc: CalcContext,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ContainerDims {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub inline: Option<f32>,
    pub block: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ContainerEvalState {
    pub active_masks: [u64; CONTAINER_BITSET_WORDS],
    pub has_overflow_rules: bool,
    pub cq_dims: ContainerDims,
}

impl ContainerEvalState {
    #[inline]
    pub(crate) fn is_active(&self, idx: usize) -> bool {
        let w = idx / 64;
        w < CONTAINER_BITSET_WORDS && (self.active_masks[w] & (1u64 << (idx % 64))) != 0
    }
}

#[inline]
pub(crate) fn sanitize_container_dim(dim: Option<f32>) -> Option<f32> {
    dim.filter(|v| v.is_finite() && *v >= 0.0)
}

#[inline]
pub(crate) fn resolve_physical_and_logical_dims(ctx: &ContainerCtx) -> ContainerDims {
    let Some(sz) = ctx.size else {
        return ContainerDims::default();
    };
    let w = sanitize_container_dim(sz.width);
    let h = sanitize_container_dim(sz.height);
    let (inline, block) = if ctx.is_vertical { (h, w) } else { (w, h) };
    ContainerDims {
        width: w,
        height: h,
        inline,
        block,
    }
}

/// Evaluates a CSS Containment Level 3 `@container` condition under Kleene 3-valued logic.
pub fn eval_container_query(query: &str, ctx: &ContainerCtx) -> TriBool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return TriBool::True;
    }
    let items = split_top_level_comma(trimmed);
    let mut acc = TriBool::False;
    for item in items {
        acc = acc.or(eval_or_expr(item, ctx));
        if acc == TriBool::True {
            return TriBool::True;
        }
    }
    acc
}

fn eval_or_expr(raw: &str, ctx: &ContainerCtx) -> TriBool {
    if let Some(parts) = split_top_level_keyword(raw, "or") {
        let mut acc = TriBool::False;
        for part in parts {
            acc = acc.or(eval_and_expr(part, ctx));
            if acc == TriBool::True {
                return TriBool::True;
            }
        }
        acc
    } else {
        eval_and_expr(raw, ctx)
    }
}

fn eval_and_expr(raw: &str, ctx: &ContainerCtx) -> TriBool {
    if let Some(parts) = split_top_level_keyword(raw, "and") {
        let mut acc = TriBool::True;
        for part in parts {
            acc = acc.and(eval_atom_expr(part, ctx));
            if acc == TriBool::False {
                return TriBool::False;
            }
        }
        acc
    } else {
        eval_atom_expr(raw, ctx)
    }
}

fn eval_atom_expr(raw: &str, ctx: &ContainerCtx) -> TriBool {
    let mut s = raw.trim();
    if s.is_empty() {
        return TriBool::Unknown;
    }
    if let Some(rest) = strip_leading_kw(s, "not") {
        return eval_atom_expr(rest, ctx).not();
    }
    let stripped = strip_outer_parens(s);
    if stripped != s {
        s = stripped;
        if let Some(rest) = strip_leading_kw(s, "not") {
            return eval_atom_expr(rest, ctx).not();
        }
        if split_top_level_keyword(s, "or").is_some() {
            return eval_or_expr(s, ctx);
        }
        if split_top_level_keyword(s, "and").is_some() {
            return eval_and_expr(s, ctx);
        }
    }
    if let Some((feat, val)) = s.split_once(':') {
        return eval_colon_feature(feat.trim(), val.trim(), ctx);
    }
    if s.contains('<') || s.contains('>') || s.contains('=') {
        return eval_range_feature(s, ctx);
    }
    let dims = resolve_physical_and_logical_dims(ctx);
    let mut sbuf = [0u8; 16];
    match ascii_lower_buf(s, &mut sbuf).unwrap_or("") {
        "width" => dims
            .width
            .map_or(TriBool::Unknown, |v| bool_to_tri(v > 0.0)),
        "height" => dims
            .height
            .map_or(TriBool::Unknown, |v| bool_to_tri(v > 0.0)),
        "inline-size" => dims
            .inline
            .map_or(TriBool::Unknown, |v| bool_to_tri(v > 0.0)),
        "block-size" => dims
            .block
            .map_or(TriBool::Unknown, |v| bool_to_tri(v > 0.0)),
        _ => TriBool::Unknown,
    }
}

#[inline(always)]
const fn bool_to_tri(b: bool) -> TriBool {
    if b { TriBool::True } else { TriBool::False }
}

fn eval_colon_feature(feat_raw: &str, val_raw: &str, ctx: &ContainerCtx) -> TriBool {
    let mut fbuf = [0u8; 24];
    let Some(feat) = ascii_lower_buf(feat_raw, &mut fbuf) else {
        return TriBool::Unknown;
    };
    let val = val_raw.trim();
    let dims = resolve_physical_and_logical_dims(ctx);
    match feat {
        "min-width" => cmp_opt(dims.width, parse_len_px(val, &ctx.calc), CmpOp::Ge),
        "max-width" => cmp_opt(dims.width, parse_len_px(val, &ctx.calc), CmpOp::Le),
        "width" => cmp_opt(dims.width, parse_len_px(val, &ctx.calc), CmpOp::Eq),
        "min-height" => cmp_opt(dims.height, parse_len_px(val, &ctx.calc), CmpOp::Ge),
        "max-height" => cmp_opt(dims.height, parse_len_px(val, &ctx.calc), CmpOp::Le),
        "height" => cmp_opt(dims.height, parse_len_px(val, &ctx.calc), CmpOp::Eq),
        "min-inline-size" => cmp_opt(dims.inline, parse_len_px(val, &ctx.calc), CmpOp::Ge),
        "max-inline-size" => cmp_opt(dims.inline, parse_len_px(val, &ctx.calc), CmpOp::Le),
        "inline-size" => cmp_opt(dims.inline, parse_len_px(val, &ctx.calc), CmpOp::Eq),
        "min-block-size" => cmp_opt(dims.block, parse_len_px(val, &ctx.calc), CmpOp::Ge),
        "max-block-size" => cmp_opt(dims.block, parse_len_px(val, &ctx.calc), CmpOp::Le),
        "block-size" => cmp_opt(dims.block, parse_len_px(val, &ctx.calc), CmpOp::Eq),
        "orientation" => match (dims.width, dims.height) {
            (Some(w), Some(h)) => {
                if val.eq_ignore_ascii_case("portrait") {
                    bool_to_tri(h >= w)
                } else if val.eq_ignore_ascii_case("landscape") {
                    bool_to_tri(w > h)
                } else {
                    TriBool::Unknown
                }
            }
            _ => TriBool::Unknown,
        },
        "aspect-ratio" | "min-aspect-ratio" | "max-aspect-ratio" => {
            let ratio = match (dims.width, dims.height) {
                (Some(w), Some(h)) if h > ASPECT_DIV_MIN => Some(w / h),
                _ => None,
            };
            let target = parse_aspect(val);
            let op = match feat {
                "min-aspect-ratio" => CmpOp::Ge,
                "max-aspect-ratio" => CmpOp::Le,
                _ => CmpOp::Eq,
            };
            match (ratio, target) {
                (Some(r), Some(t)) => bool_to_tri(cmp_ratio(r, op, t)),
                _ => TriBool::Unknown,
            }
        }
        _ => TriBool::Unknown,
    }
}

#[derive(Clone, Copy)]
enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

fn cmp_opt(lhs: Option<f32>, rhs: Option<f32>, op: CmpOp) -> TriBool {
    match (lhs, rhs) {
        (Some(l), Some(r)) if l.is_finite() && r.is_finite() => bool_to_tri(match op {
            CmpOp::Lt => l < r,
            CmpOp::Le => l <= r,
            CmpOp::Gt => l > r,
            CmpOp::Ge => l >= r,
            CmpOp::Eq => (l - r).abs() < EQ_LEN_EPSILON,
        }),
        _ => TriBool::Unknown,
    }
}

fn cmp_ratio(l: f32, op: CmpOp, r: f32) -> bool {
    match op {
        CmpOp::Lt => l < r,
        CmpOp::Le => l <= r,
        CmpOp::Gt => l > r,
        CmpOp::Ge => l >= r,
        CmpOp::Eq => (l - r).abs() <= ASPECT_EPSILON,
    }
}

fn eval_range_feature(expr: &str, ctx: &ContainerCtx) -> TriBool {
    let mut ops: [(usize, usize, CmpOp); 2] = [(0, 0, CmpOp::Eq); 2];
    let mut op_len = 0usize;
    let b = expr.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        let op = if b.get(i..i + 2) == Some(b"<=") {
            Some((2, CmpOp::Le))
        } else if b.get(i..i + 2) == Some(b">=") {
            Some((2, CmpOp::Ge))
        } else if b[i] == b'<' {
            Some((1, CmpOp::Lt))
        } else if b[i] == b'>' {
            Some((1, CmpOp::Gt))
        } else if b[i] == b'=' {
            Some((1, CmpOp::Eq))
        } else {
            None
        };
        if let Some((step, kind)) = op {
            if op_len < 2 {
                ops[op_len] = (i, i + step, kind);
                op_len += 1;
            } else {
                return TriBool::Unknown;
            }
            i += step;
        } else {
            i += 1;
        }
    }

    let dims = resolve_physical_and_logical_dims(ctx);
    if op_len == 1 {
        let (s0, e0, op) = ops[0];
        let lhs = expr.get(..s0).unwrap_or("").trim();
        let rhs = expr.get(e0..).unwrap_or("").trim();
        if let Some(feat) = resolve_feat(lhs, &dims) {
            return cmp_opt(feat, resolve_bound(lhs, rhs, &ctx.calc), op);
        }
        if let Some(feat) = resolve_feat(rhs, &dims) {
            return cmp_opt(resolve_bound(rhs, lhs, &ctx.calc), feat, op);
        }
        return TriBool::Unknown;
    }
    if op_len == 2 {
        let (s0, e0, op0) = ops[0];
        let (s1, e1, op1) = ops[1];
        let left = expr.get(..s0).unwrap_or("").trim();
        let mid = expr.get(e0..s1).unwrap_or("").trim();
        let right = expr.get(e1..).unwrap_or("").trim();
        let Some(feat_val) = resolve_feat(mid, &dims) else {
            return TriBool::Unknown;
        };
        let lval = resolve_bound(mid, left, &ctx.calc);
        let rval = resolve_bound(mid, right, &ctx.calc);
        return cmp_opt(lval, feat_val, op0).and(cmp_opt(feat_val, rval, op1));
    }
    TriBool::Unknown
}

fn resolve_feat(name: &str, dims: &ContainerDims) -> Option<Option<f32>> {
    let mut nbuf = [0u8; 16];
    match ascii_lower_buf(name, &mut nbuf).unwrap_or("") {
        "width" => Some(dims.width),
        "height" => Some(dims.height),
        "inline-size" => Some(dims.inline),
        "block-size" => Some(dims.block),
        "aspect-ratio" => Some(match (dims.width, dims.height) {
            (Some(w), Some(h)) if h > ASPECT_DIV_MIN => Some(w / h),
            _ => None,
        }),
        _ => None,
    }
}

fn resolve_bound(feat: &str, val: &str, calc: &CalcContext) -> Option<f32> {
    let mut fbuf = [0u8; 16];
    match ascii_lower_buf(feat, &mut fbuf).unwrap_or("") {
        "width" | "height" | "inline-size" | "block-size" => parse_len_px(val, calc),
        "aspect-ratio" => parse_aspect(val),
        _ => None,
    }
}

fn parse_len_px(v: &str, calc: &CalcContext) -> Option<f32> {
    let (num, unit) = split_number_unit(v)?;
    convert_length_unit(num, unit, calc)
}

fn parse_aspect(v: &str) -> Option<f32> {
    if let Some((a, b)) = v.split_once('/') {
        let na: f32 = a.trim().parse().ok()?;
        let nb: f32 = b.trim().parse().ok()?;
        (na.is_finite() && nb.is_finite() && nb > ASPECT_DIV_MIN).then_some(na / nb)
    } else {
        v.trim().parse::<f32>().ok().filter(|n| n.is_finite())
    }
}

#[inline]
pub(crate) fn is_container_type_active(arena: &StyleArena, inh_id: u32, non_inh_id: u32) -> bool {
    let Some(desc) = descriptor(PROP_CONTAINER_TYPE) else {
        return false;
    };
    let ComputedValue::Keyword(kw) =
        arena.get_computed_for_pair(inh_id, non_inh_id, PROP_CONTAINER_TYPE)
    else {
        return false;
    };
    keyword_str(desc, kw).is_some_and(|s| s != "normal")
}

#[inline]
fn ancestor_writing_mode_is_vertical(arena: &StyleArena, inh_id: u32) -> bool {
    let Some(wm_desc) = descriptor(PROP_WRITING_MODE) else {
        return false;
    };
    let Some(dir_desc) = descriptor(PROP_DIRECTION) else {
        return false;
    };
    let Some(inh) = arena.hot_inherited.get(inh_id as usize) else {
        return false;
    };
    let wm = inh.get_keyword(wm_desc) as u8;
    let is_rtl = keyword_str(dir_desc, inh.get_keyword(dir_desc)) == Some("rtl");
    WritingModeKey::from_mode_dir(wm, is_rtl).is_vertical()
}

fn ancestor_container_has_name(
    arena: &StyleArena,
    inh_id: u32,
    non_inh_id: u32,
    target_name: &str,
) -> bool {
    match arena.get_computed_for_pair(inh_id, non_inh_id, PROP_CONTAINER_NAME) {
        ComputedValue::InternedText(tid) => arena
            .get_string(tid)
            .split_whitespace()
            .any(|tok| tok == target_name),
        _ => false,
    }
}

/// Evaluates all `@container` rules and resolves nearest container dimensions for `cq*` units.
#[expect(clippy::too_many_arguments)]
pub(crate) fn resolve_element_container_state_into<'a, E: ElementView<'a>>(
    elem: E,
    sheet: &Stylesheet,
    c_index: &ContainerIntervalIndex,
    arena: &StyleArena,
    root_font_px: f32,
    viewport_w: f32,
    viewport_h: f32,
    root_metrics: FontMetrics,
    ancestors_out: &mut Vec<(ContainerCtx, u32, u32)>,
) -> ContainerEvalState {
    ancestors_out.clear();
    let c_rules = sheet.container_rules();
    let has_c_rules = !c_rules.is_empty();

    let mut cur = elem.parent();
    let mut cq_dims = ContainerDims::default();
    let mut steps = 0usize;
    let max_steps = arena.handles.len().max(4096);
    while let Some(a) = cur
        && steps < max_steps
    {
        let nid = a.node_id() as usize;
        let (inh_id, non_inh_id) = arena
            .handles
            .get(nid)
            .map_or((0, 0), |h| (h.inherited_id(), h.non_inherited_id()));
        if is_container_type_active(arena, inh_id, non_inh_id) {
            let sz = a.container_size();
            let is_vert = ancestor_writing_mode_is_vertical(arena, inh_id);
            let (anc_fs, anc_metrics) =
                if let Some(inh_rec) = arena.hot_inherited.get(inh_id as usize) {
                    let fs = extract_font_size(inh_rec);
                    let mut m = if (fs - root_font_px).abs() > 1e-4 && root_font_px > 0.0 {
                        let scale = fs / root_font_px;
                        FontMetrics {
                            x_height_px: root_metrics.x_height_px * scale,
                            ch_advance_px: root_metrics.ch_advance_px * scale,
                            cap_height_px: root_metrics.cap_height_px * scale,
                            ic_advance_px: root_metrics.ic_advance_px * scale,
                            line_height_px: root_metrics.line_height_px * scale,
                        }
                    } else {
                        root_metrics
                    };
                    if let Some(lh) = extract_line_height_px(arena, inh_rec, fs) {
                        m.line_height_px = lh;
                    }
                    (fs, m)
                } else {
                    (root_font_px, root_metrics)
                };
            let ctx = ContainerCtx {
                size: sz,
                is_vertical: is_vert,
                calc: CalcContext {
                    root_font_px,
                    elem_font_px: anc_fs,
                    viewport_w,
                    viewport_h,
                    root_metrics,
                    elem_metrics: anc_metrics,
                    ..CalcContext::default()
                },
            };
            let dims = resolve_physical_and_logical_dims(&ctx);
            if cq_dims.width.is_none() {
                cq_dims.width = dims.width;
            }
            if cq_dims.height.is_none() {
                cq_dims.height = dims.height;
            }
            if cq_dims.inline.is_none() {
                cq_dims.inline = dims.inline;
            }
            if cq_dims.block.is_none() {
                cq_dims.block = dims.block;
            }
            if has_c_rules {
                ancestors_out.push((ctx, inh_id, non_inh_id));
            }
        }
        cur = a.parent();
        steps += 1;
    }

    if !has_c_rules || ancestors_out.is_empty() {
        return ContainerEvalState {
            active_masks: [0; CONTAINER_BITSET_WORDS],
            has_overflow_rules: false,
            cq_dims,
        };
    }

    let mut active_masks = [0u64; CONTAINER_BITSET_WORDS];
    let has_overflow_rules = c_rules.len() > CONTAINER_INDEX_LIMIT;
    if c_index.has_indexed {
        let first_dims = resolve_physical_and_logical_dims(&ancestors_out[0].0);
        c_index.eval_into(first_dims, &mut active_masks);
    }
    for &c_idx_u16 in &c_index.fallback_indices {
        let c_idx = c_idx_u16 as usize;
        if c_idx >= CONTAINER_INDEX_LIMIT {
            continue;
        }
        let Some(cr) = c_rules.get(c_idx) else {
            continue;
        };
        let mut matched = false;
        for &(ref c_ctx, inh_id, non_inh_id) in ancestors_out.iter() {
            if let Some(ref req_name) = cr.name
                && !ancestor_container_has_name(arena, inh_id, non_inh_id, req_name)
            {
                continue;
            }
            matched = eval_container_query(&cr.query, c_ctx).is_true();
            break;
        }
        if matched && let Some(parent_idx) = cr.parent_container {
            let p_idx = parent_idx as usize;
            matched = p_idx < CONTAINER_INDEX_LIMIT
                && (active_masks[p_idx / 64] & (1u64 << (p_idx % 64))) != 0;
        }
        if matched {
            active_masks[c_idx / 64] |= 1u64 << (c_idx % 64);
        }
    }

    ContainerEvalState {
        active_masks,
        has_overflow_rules,
        cq_dims,
    }
}

#[inline]
pub(crate) fn is_rule_container_active(
    container_idx: Option<u16>,
    sheet: &Stylesheet,
    arena: &StyleArena,
    state: &ContainerEvalState,
    elem_containers: &[(ContainerCtx, u32, u32)],
) -> bool {
    let Some(idx) = container_idx else {
        return true;
    };
    let i = idx as usize;
    if i < CONTAINER_INDEX_LIMIT {
        return state.is_active(i);
    }
    eval_overflow_container_rule(i, sheet, arena, state, elem_containers)
}

fn eval_overflow_container_rule(
    mut idx: usize,
    sheet: &Stylesheet,
    arena: &StyleArena,
    state: &ContainerEvalState,
    ancestors: &[(ContainerCtx, u32, u32)],
) -> bool {
    let c_rules = sheet.container_rules();
    let mut guard = 0usize;
    while let Some(cr) = c_rules.get(idx) {
        if guard > c_rules.len() {
            return false;
        }
        guard += 1;
        let mut matched = false;
        for &(ref c_ctx, inh_id, non_inh_id) in ancestors {
            if let Some(ref req_name) = cr.name
                && !ancestor_container_has_name(arena, inh_id, non_inh_id, req_name)
            {
                continue;
            }
            matched = eval_container_query(&cr.query, c_ctx).is_true();
            break;
        }
        if !matched {
            return false;
        }
        match cr.parent_container {
            None => return true,
            Some(p) if (p as usize) < CONTAINER_INDEX_LIMIT => {
                return state.is_active(p as usize);
            }
            Some(p) => idx = p as usize,
        }
    }
    false
}

pub(super) fn strip_leading_kw<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let head = s.get(..kw.len())?;
    if !head.eq_ignore_ascii_case(kw) {
        return None;
    }
    let rest = s.get(kw.len()..)?;
    if rest.starts_with(char::is_whitespace) || rest.starts_with('(') {
        Some(rest.trim())
    } else {
        None
    }
}

pub(super) fn strip_outer_parens(s: &str) -> &str {
    let t = s.trim();
    if !(t.starts_with('(') && t.ends_with(')')) {
        return t;
    }
    let mut depth = 0usize;
    let b = t.as_bytes();
    for (idx, &ch) in b.iter().enumerate() {
        match ch {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + 1 < b.len() {
                    return t;
                }
            }
            _ => {}
        }
    }
    t.get(1..t.len().saturating_sub(1)).map_or(t, str::trim)
}

pub(super) fn split_top_level_keyword<'a>(s: &'a str, kw: &str) -> Option<Vec<&'a str>> {
    let mut parts = Vec::new();
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && i + kw.len() <= bytes.len() => {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')';
                let next_ok = bytes
                    .get(i + kw.len())
                    .is_some_and(|&c| c.is_ascii_whitespace() || c == b'(');
                if prev_ok
                    && next_ok
                    && s.get(i..i + kw.len())
                        .is_some_and(|w| w.eq_ignore_ascii_case(kw))
                {
                    parts.push(s.get(start..i).unwrap_or("").trim());
                    i += kw.len();
                    start = i;
                    continue;
                }
            }
            _ => {}
        }
        i += if bytes[i] >= 0x80 {
            utf8_char_len(s, i)
        } else {
            1
        };
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(s.get(start..).unwrap_or("").trim());
    Some(parts)
}
