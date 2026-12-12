use crate::calc::{CalcContext, convert_length_unit};
use crate::parser::ContainerRule;
use crate::tokenizer::ascii_lower_buf;
use crate::values::{split_number_unit, split_top_level_comma};

use super::container::{
    ContainerCtx, eval_container_query, resolve_physical_and_logical_dims, sanitize_container_dim,
    split_top_level_keyword, strip_leading_kw, strip_outer_parens,
};

pub(crate) const CONTAINER_BITSET_WORDS: usize = 4;
pub(crate) const CONTAINER_INDEX_LIMIT: usize = CONTAINER_BITSET_WORDS * 64;

#[inline]
pub(crate) fn or_container_masks(
    dst: &mut [u64; CONTAINER_BITSET_WORDS],
    src: &[u64; CONTAINER_BITSET_WORDS],
) {
    let mut i = 0usize;
    while i < CONTAINER_BITSET_WORDS {
        dst[i] |= src[i];
        i += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AxisKind {
    Width = 0,
    Height = 1,
    InlineSize = 2,
    BlockSize = 3,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ContainerAxisTable {
    pub thresholds: Vec<f32>,
    pub below_masks: Vec<[u64; CONTAINER_BITSET_WORDS]>,
    pub exact_masks: Vec<[u64; CONTAINER_BITSET_WORDS]>,
    pub unknown_mask: [u64; CONTAINER_BITSET_WORDS],
}

impl ContainerAxisTable {
    #[inline]
    pub fn eval_into(&self, dim: Option<f32>, out: &mut [u64; CONTAINER_BITSET_WORDS]) {
        if self.thresholds.is_empty() {
            return;
        }
        let Some(v) = sanitize_container_dim(dim) else {
            or_container_masks(out, &self.unknown_mask);
            return;
        };
        let mask = match self.thresholds.binary_search_by(|t| t.total_cmp(&v)) {
            Ok(idx) => &self.exact_masks[idx],
            Err(idx) => &self.below_masks[idx],
        };
        or_container_masks(out, mask);
    }
}

/// Precomputed `O(log M)` per-axis interval index for unnamed root `@container` rules (`< 256`),
/// preserving Kleene 3-valued logic and routing compound/named/nested/overflow queries to `fallback_indices`.
#[derive(Clone, Debug, Default)]
pub(crate) struct ContainerIntervalIndex {
    pub width: ContainerAxisTable,
    pub height: ContainerAxisTable,
    pub inline_size: ContainerAxisTable,
    pub block_size: ContainerAxisTable,
    pub fallback_indices: Vec<u16>,
    pub has_indexed: bool,
}

impl ContainerIntervalIndex {
    pub(crate) fn build(container_rules: &[ContainerRule]) -> Self {
        let mut by_axis: [Vec<(u16, f32)>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let mut rule_list: [Vec<u16>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let mut fallback_indices = Vec::new();
        let mut has_indexed = false;

        for (i, cr) in container_rules.iter().enumerate() {
            let mut extracted_axis: Option<AxisKind> = None;
            let mut thresholds = Vec::new();
            let can_index = i < CONTAINER_INDEX_LIMIT
                && cr.name.is_none()
                && cr.parent_container.is_none()
                && extract_single_axis(&cr.query, &mut extracted_axis, &mut thresholds)
                && !thresholds.is_empty();
            if can_index && let Some(axis) = extracted_axis {
                let ai = axis as usize;
                rule_list[ai].push(i as u16);
                for t in thresholds {
                    by_axis[ai].push((i as u16, t));
                }
                has_indexed = true;
            } else {
                fallback_indices.push(i as u16);
            }
        }

        Self {
            width: build_axis_table(AxisKind::Width, container_rules, &rule_list[0], &by_axis[0]),
            height: build_axis_table(
                AxisKind::Height,
                container_rules,
                &rule_list[1],
                &by_axis[1],
            ),
            inline_size: build_axis_table(
                AxisKind::InlineSize,
                container_rules,
                &rule_list[2],
                &by_axis[2],
            ),
            block_size: build_axis_table(
                AxisKind::BlockSize,
                container_rules,
                &rule_list[3],
                &by_axis[3],
            ),
            fallback_indices,
            has_indexed,
        }
    }

    #[inline]
    pub(crate) fn eval_into(
        &self,
        dims: super::container::ContainerDims,
        out: &mut [u64; CONTAINER_BITSET_WORDS],
    ) {
        self.width.eval_into(dims.width, out);
        self.height.eval_into(dims.height, out);
        self.inline_size.eval_into(dims.inline, out);
        self.block_size.eval_into(dims.block, out);
    }
}

fn build_axis_table(
    axis: AxisKind,
    rules: &[ContainerRule],
    rule_indices: &[u16],
    raw_thresholds: &[(u16, f32)],
) -> ContainerAxisTable {
    if rule_indices.is_empty() || raw_thresholds.is_empty() {
        return ContainerAxisTable::default();
    }
    let mut thresholds: Vec<f32> = raw_thresholds.iter().map(|&(_, t)| t).collect();
    thresholds.sort_by(|a, b| a.total_cmp(b));
    thresholds.dedup_by(|a, b| a.total_cmp(b).is_eq());

    let unknown_ctx = sample_ctx(axis, None);
    let mut unknown_mask = [0u64; CONTAINER_BITSET_WORDS];
    for &idx in rule_indices {
        let i = idx as usize;
        if i < CONTAINER_INDEX_LIMIT
            && rules
                .get(i)
                .is_some_and(|r| eval_container_query(&r.query, &unknown_ctx).is_true())
        {
            unknown_mask[i / 64] |= 1u64 << (i % 64);
        }
    }

    let mut exact_masks = Vec::with_capacity(thresholds.len());
    for &t in &thresholds {
        exact_masks.push(eval_rules_mask(axis, rules, rule_indices, Some(t)));
    }

    let mut below_masks = Vec::with_capacity(thresholds.len() + 1);
    for k in 0..=thresholds.len() {
        let mask = if k == 0 {
            if thresholds[0] > 0.0 {
                eval_rules_mask(axis, rules, rule_indices, Some(thresholds[0] * 0.5))
            } else {
                [0u64; CONTAINER_BITSET_WORDS]
            }
        } else if k == thresholds.len() {
            eval_rules_mask(axis, rules, rule_indices, Some(thresholds[k - 1] + 1.0))
        } else {
            let lo = thresholds[k - 1];
            let hi = thresholds[k];
            let mid = lo + 0.5 * (hi - lo);
            eval_rules_mask(axis, rules, rule_indices, Some(mid))
        };
        below_masks.push(mask);
    }

    ContainerAxisTable {
        thresholds,
        below_masks,
        exact_masks,
        unknown_mask,
    }
}

fn eval_rules_mask(
    axis: AxisKind,
    rules: &[ContainerRule],
    rule_indices: &[u16],
    sample: Option<f32>,
) -> [u64; CONTAINER_BITSET_WORDS] {
    let ctx = sample_ctx(axis, sample);
    let mut mask = [0u64; CONTAINER_BITSET_WORDS];
    for &idx in rule_indices {
        let i = idx as usize;
        if i < CONTAINER_INDEX_LIMIT
            && rules
                .get(i)
                .is_some_and(|r| eval_container_query(&r.query, &ctx).is_true())
        {
            mask[i / 64] |= 1u64 << (i % 64);
        }
    }
    mask
}

#[inline]
fn sample_ctx(axis: AxisKind, sample: Option<f32>) -> ContainerCtx {
    let sz = match axis {
        AxisKind::Width | AxisKind::InlineSize => crate::selector::ContainerSize {
            width: sample,
            height: None,
        },
        AxisKind::Height | AxisKind::BlockSize => crate::selector::ContainerSize {
            width: None,
            height: sample,
        },
    };
    let mut ctx = ContainerCtx {
        size: Some(sz),
        is_vertical: false,
        calc: CalcContext::default(),
    };
    let _ = resolve_physical_and_logical_dims(&ctx);
    ctx.calc = CalcContext::default();
    ctx
}

fn extract_single_axis(
    query: &str,
    axis_out: &mut Option<AxisKind>,
    thresholds: &mut Vec<f32>,
) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    for item in split_top_level_comma(trimmed) {
        if !extract_or_expr(item, axis_out, thresholds) {
            return false;
        }
    }
    true
}

fn extract_or_expr(raw: &str, axis_out: &mut Option<AxisKind>, out: &mut Vec<f32>) -> bool {
    if let Some(parts) = split_top_level_keyword(raw, "or") {
        parts
            .into_iter()
            .all(|p| extract_and_expr(p, axis_out, out))
    } else {
        extract_and_expr(raw, axis_out, out)
    }
}

fn extract_and_expr(raw: &str, axis_out: &mut Option<AxisKind>, out: &mut Vec<f32>) -> bool {
    if let Some(parts) = split_top_level_keyword(raw, "and") {
        parts
            .into_iter()
            .all(|p| extract_atom_expr(p, axis_out, out))
    } else {
        extract_atom_expr(raw, axis_out, out)
    }
}

fn extract_atom_expr(raw: &str, axis_out: &mut Option<AxisKind>, out: &mut Vec<f32>) -> bool {
    let mut s = raw.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(rest) = strip_leading_kw(s, "not") {
        return extract_atom_expr(rest, axis_out, out);
    }
    let stripped = strip_outer_parens(s);
    if stripped != s {
        s = stripped;
        if let Some(rest) = strip_leading_kw(s, "not") {
            return extract_atom_expr(rest, axis_out, out);
        }
        if split_top_level_keyword(s, "or").is_some() {
            return extract_or_expr(s, axis_out, out);
        }
        if split_top_level_keyword(s, "and").is_some() {
            return extract_and_expr(s, axis_out, out);
        }
    }
    if let Some((feat, val)) = s.split_once(':') {
        let mut fbuf = [0u8; 20];
        let axis = match ascii_lower_buf(feat.trim(), &mut fbuf).unwrap_or("") {
            "min-width" | "max-width" => AxisKind::Width,
            "min-height" | "max-height" => AxisKind::Height,
            "min-inline-size" | "max-inline-size" => AxisKind::InlineSize,
            "min-block-size" | "max-block-size" => AxisKind::BlockSize,
            _ => return false,
        };
        let Some(px) = parse_abs_px(val.trim()) else {
            return false;
        };
        return record_axis_bound(axis, px, axis_out, out);
    }
    extract_range_feature(s, axis_out, out)
}

fn extract_range_feature(expr: &str, axis_out: &mut Option<AxisKind>, out: &mut Vec<f32>) -> bool {
    let mut ops: [(usize, usize); 2] = [(0, 0); 2];
    let mut op_len = 0usize;
    let b = expr.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        let step = if b.get(i..i + 2) == Some(b"<=") || b.get(i..i + 2) == Some(b">=") {
            Some(2usize)
        } else if b[i] == b'<' || b[i] == b'>' {
            Some(1usize)
        } else if b[i] == b'=' {
            // Exact `=` uses EQ_LEN_EPSILON window -> keep in fallback_indices
            return false;
        } else {
            None
        };
        if let Some(sz) = step {
            if op_len < 2 {
                ops[op_len] = (i, i + sz);
                op_len += 1;
            } else {
                return false;
            }
            i += sz;
        } else {
            i += 1;
        }
    }
    if op_len == 1 {
        let lhs = expr.get(..ops[0].0).unwrap_or("").trim();
        let rhs = expr.get(ops[0].1..).unwrap_or("").trim();
        if let Some(axis) = axis_from_name(lhs) {
            return parse_abs_px(rhs).is_some_and(|v| record_axis_bound(axis, v, axis_out, out));
        }
        if let Some(axis) = axis_from_name(rhs) {
            return parse_abs_px(lhs).is_some_and(|v| record_axis_bound(axis, v, axis_out, out));
        }
        return false;
    }
    if op_len == 2 {
        let left = expr.get(..ops[0].0).unwrap_or("").trim();
        let mid = expr.get(ops[0].1..ops[1].0).unwrap_or("").trim();
        let right = expr.get(ops[1].1..).unwrap_or("").trim();
        let Some(axis) = axis_from_name(mid) else {
            return false;
        };
        let (Some(lv), Some(rv)) = (parse_abs_px(left), parse_abs_px(right)) else {
            return false;
        };
        return record_axis_bound(axis, lv, axis_out, out)
            && record_axis_bound(axis, rv, axis_out, out);
    }
    false
}

#[inline]
fn record_axis_bound(
    axis: AxisKind,
    px: f32,
    axis_out: &mut Option<AxisKind>,
    out: &mut Vec<f32>,
) -> bool {
    if !px.is_finite() || px < 0.0 {
        return false;
    }
    match *axis_out {
        None => *axis_out = Some(axis),
        Some(prev) if prev != axis => return false,
        Some(_) => {}
    }
    out.push(px);
    true
}

fn axis_from_name(name: &str) -> Option<AxisKind> {
    let mut nbuf = [0u8; 16];
    match ascii_lower_buf(name, &mut nbuf).unwrap_or("") {
        "width" => Some(AxisKind::Width),
        "height" => Some(AxisKind::Height),
        "inline-size" => Some(AxisKind::InlineSize),
        "block-size" => Some(AxisKind::BlockSize),
        _ => None,
    }
}

fn parse_abs_px(v: &str) -> Option<f32> {
    let (num, unit) = split_number_unit(v)?;
    if unit.is_empty()
        || unit.eq_ignore_ascii_case("px")
        || unit.eq_ignore_ascii_case("pt")
        || unit.eq_ignore_ascii_case("pc")
        || unit.eq_ignore_ascii_case("in")
        || unit.eq_ignore_ascii_case("cm")
        || unit.eq_ignore_ascii_case("mm")
        || unit.eq_ignore_ascii_case("q")
    {
        convert_length_unit(num, unit, &CalcContext::default())
            .filter(|v| v.is_finite() && *v >= 0.0)
    } else {
        None
    }
}
