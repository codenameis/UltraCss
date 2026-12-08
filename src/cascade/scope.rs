use crate::parser::{MAX_SCOPE_ANCESTOR_HOPS, Stylesheet};
use crate::selector::{
    AncestorBloom, ElementView, Selector, matches_selector, matches_selector_with_scope,
};

use super::CascadeRuleEntry;

const MAX_SCOPE_NEST_DEPTH: usize = 32;

/// Evaluates `rule_selector` under optional `@scope` boundaries, returning `Some(scope_proximity)`
/// (`u16::MAX` for unscoped rules, minimum generational hop count for scoped rules).
pub(super) fn evaluate_rule_scope_and_match<'a, E: ElementView<'a>>(
    scope_idx: Option<u16>,
    rule_selector: &Selector,
    elem: E,
    elem_bloom: AncestorBloom,
    sheet: &Stylesheet,
) -> Option<u16> {
    let Some(s_idx) = scope_idx else {
        return matches_selector(&sheet.selector_pool, rule_selector, elem, elem_bloom)
            .then_some(u16::MAX);
    };
    let mut cur = Some(elem);
    let mut hop = 0usize;
    while let Some(cand_root) = cur
        && hop < MAX_SCOPE_ANCESTOR_HOPS
    {
        if is_valid_scope_root_at(s_idx, cand_root, elem, sheet, 0) {
            let root_id = cand_root.node_id();
            if matches_selector_with_scope(
                &sheet.selector_pool,
                rule_selector,
                elem,
                elem_bloom,
                Some(root_id),
            ) {
                return Some(u16::try_from(hop).unwrap_or(u16::MAX));
            }
        }
        cur = cand_root.parent();
        hop += 1;
    }
    None
}

/// Orders cascade entries winner-first:
/// `[important | origin | layer | specificity] DESC`, `scope_proximity ASC`, `source_order DESC`.
#[inline]
pub(super) fn sort_ordered_rules(rules: &mut [CascadeRuleEntry]) {
    rules.sort_unstable_by(|a, b| {
        (b.key >> 24)
            .cmp(&(a.key >> 24))
            .then_with(|| a.scope_proximity.cmp(&b.scope_proximity))
            .then_with(|| (b.key & 0x00FF_FFFF).cmp(&(a.key & 0x00FF_FFFF)))
    });
}

fn matches_scope_start<'a, E: ElementView<'a>>(
    scope: &crate::parser::ScopeRule,
    cand_root: E,
    cand_bloom: AncestorBloom,
    parent_root_id: Option<u64>,
    sheet: &Stylesheet,
) -> bool {
    match scope.start {
        Some(ref starts) => starts.iter().any(|s| {
            s.valid
                && matches_selector_with_scope(
                    &sheet.selector_pool,
                    s,
                    cand_root,
                    cand_bloom,
                    parent_root_id,
                )
        }),
        None => match parent_root_id {
            Some(pr_id) => cand_root.node_id() == pr_id,
            None => cand_root.is_root(),
        },
    }
}

fn is_valid_scope_root_at<'a, E: ElementView<'a>>(
    s_idx: u16,
    cand_root: E,
    subject_elem: E,
    sheet: &Stylesheet,
    depth: usize,
) -> bool {
    if depth >= MAX_SCOPE_NEST_DEPTH {
        return false;
    }
    let Some(scope) = sheet.scope_rules.get(s_idx as usize) else {
        return false;
    };
    let cand_bloom = cand_root.parent_bloom();
    let matches_start = if let Some(parent_idx) = scope.parent_scope {
        let mut outer_cur = Some(cand_root);
        let mut outer_hop = 0usize;
        let mut found = false;
        while let Some(outer_cand) = outer_cur
            && outer_hop < MAX_SCOPE_ANCESTOR_HOPS
        {
            if is_valid_scope_root_at(parent_idx, outer_cand, subject_elem, sheet, depth + 1)
                && matches_scope_start(
                    scope,
                    cand_root,
                    cand_bloom,
                    Some(outer_cand.node_id()),
                    sheet,
                )
            {
                found = true;
                break;
            }
            outer_cur = outer_cand.parent();
            outer_hop += 1;
        }
        found
    } else {
        matches_scope_start(scope, cand_root, cand_bloom, None, sheet)
    };
    if !matches_start {
        return false;
    }

    if let Some(ref ends) = scope.end {
        let root_id = cand_root.node_id();
        let mut probe = Some(subject_elem);
        let mut h = 0usize;
        while let Some(p_node) = probe
            && h < MAX_SCOPE_ANCESTOR_HOPS
        {
            if p_node.node_id() == root_id {
                break;
            }
            let p_bloom = p_node.parent_bloom();
            if ends.iter().any(|e_sel| {
                e_sel.valid
                    && matches_selector_with_scope(
                        &sheet.selector_pool,
                        e_sel,
                        p_node,
                        p_bloom,
                        Some(root_id),
                    )
            }) {
                return false;
            }
            probe = p_node.parent();
            h += 1;
        }
    }
    true
}
