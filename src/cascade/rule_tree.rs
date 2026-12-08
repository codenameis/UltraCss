use crate::arena::{RuleTreeNode, StyleArena};
use crate::arena::mod_arena::hash_rule_node_key;
use crate::error::CssError;
use crate::parser::Stylesheet;

use super::CascadeRuleEntry;

/// Interns the matched non-inline rule sequence into [`StyleArena`]'s flat zero-`Arc` rule tree,
/// sharing common prefix rule chains across siblings and subtrees.
pub(crate) fn intern_rule_path(
    arena: &mut StyleArena,
    ordered_rules: &[CascadeRuleEntry],
) -> Result<u32, CssError> {
    let mut cur = 0u32;
    for entry in ordered_rules.iter().rev() {
        if entry.is_inline {
            continue;
        }
        let imp = u8::from(entry.imp_pass);
        let key_hash = hash_rule_node_key(cur, entry.rule_idx, imp);
        if let Some(hit) = arena.rule_node_index.find(key_hash, |idx| {
            arena.rule_nodes.get(idx as usize).is_some_and(|n| {
                n.parent == cur && n.rule_idx == entry.rule_idx && n.imp_pass == imp
            })
        }) {
            cur = hit;
            continue;
        }
        let id = u32::try_from(arena.rule_nodes.len()).map_err(|_| {
            CssError::ArenaCapacityExceeded {
                arena: "rule_nodes",
                limit: crate::arena::RULE_NODE_UNSHARED - 1,
            }
        })?;
        if id >= crate::arena::RULE_NODE_UNSHARED {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "rule_nodes",
                limit: crate::arena::RULE_NODE_UNSHARED - 1,
            });
        }
        arena.rule_nodes.push(RuleTreeNode {
            parent: cur,
            rule_idx: entry.rule_idx,
            static_non_inh_id: 0,
            flags: 0,
            imp_pass: imp,
            _pad: 0,
        });
        arena.rule_node_index.push(key_hash, id);
        cur = id;
    }
    Ok(cur)
}

/// Reconstructs `ordered_rules` directly from a cached `rule_node_id` without selector matching.
pub(crate) fn reconstruct_rules_from_node(
    arena: &StyleArena,
    mut rule_node_id: u32,
    sheet: &Stylesheet,
    out: &mut Vec<CascadeRuleEntry>,
) {
    out.clear();
    let max_hops = arena.rule_nodes.len();
    let mut guard = 0usize;
    while rule_node_id != 0
        && rule_node_id != crate::arena::RULE_NODE_UNSHARED
        && guard < max_hops
    {
        let Some(&node) = arena.rule_nodes.get(rule_node_id as usize) else {
            break;
        };
        if let Some(rule) = sheet.rules.get(node.rule_idx as usize) {
            let imp = node.imp_pass != 0;
            out.push(CascadeRuleEntry {
                key: if imp {
                    rule.cascade_imp_key
                } else {
                    rule.cascade_normal_key
                },
                rule_idx: node.rule_idx,
                imp_pass: imp,
                origin: rule.origin,
                layer_order: rule.layer_order,
                is_inline: false,
                scope_proximity: u16::MAX,
            });
        }
        rule_node_id = node.parent;
        guard += 1;
    }
}
