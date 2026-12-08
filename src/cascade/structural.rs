use crate::arena::{HotInherited, HotNonInherited, StyleArena};
use crate::bytecode::{DeclarationPool, unpack_header};
use crate::error::CssError;
use crate::i18n::FontMetricsProvider;
use crate::invalidation::MAX_INVALIDATION_DEPTH;
use crate::media::{MediaActiveMask, MediaEnv};
use crate::parser::{
    HEADER_NONE_IDX, RULE_FLAG_HAS_IMPORTANT, RULE_FLAG_USES_CQ_UNITS, Stylesheet,
};
use crate::selector::{AncestorBloom, ElementView, PSEUDO_ELEMENT_SLOTS, PseudoElement};

use super::ancestor_chain::{AncestorChainTable, UNSHARED_CHAIN_ID};
use super::apply::apply_cascade;
use super::apply_values::is_content_active;
use super::container::{
    ContainerCtx, ContainerEvalState, is_rule_container_active,
    resolve_element_container_state_into,
};
use super::container_index::{CONTAINER_BITSET_WORDS, ContainerIntervalIndex};
use super::scope::{evaluate_rule_scope_and_match, sort_ordered_rules};
use super::{CascadeRuleEntry, StyleEngine};

#[inline]
pub(super) fn has_pool_importance(pool: &DeclarationPool, important: bool) -> bool {
    let mut cursor = 0usize;
    while let Some(&header) = pool.words.get(cursor) {
        let (_, decl_imp, tag, _) = unpack_header(header);
        if decl_imp == important {
            return true;
        }
        cursor += DeclarationPool::instruction_word_len(tag);
    }
    false
}

#[expect(clippy::too_many_arguments)]
#[inline]
pub(super) fn passes_rule_fast_header(
    sheet: &Stylesheet,
    rule_idx: u32,
    bloom_lo: u64,
    bloom_hi: u64,
    elem_pseudo_lo: u16,
    elem_pseudo_hi: u16,
    media_mask: &MediaActiveMask,
    bloom_rejected: Option<&mut u64>,
) -> bool {
    let idx = rule_idx as usize;
    let Some(hdr) = sheet.rule_headers.get(idx) else {
        return false;
    };
    if hdr.media_idx != HEADER_NONE_IDX && !media_mask.is_active(Some(hdr.media_idx)) {
        return false;
    }
    if (hdr.pseudo_mask & elem_pseudo_lo) != hdr.pseudo_mask {
        return false;
    }
    let pm_hi = sheet.rule_pseudo_mask_hi.get(idx).copied().unwrap_or(0);
    if (pm_hi & elem_pseudo_hi) != pm_hi {
        return false;
    }
    let rb_hi = sheet.rule_bloom_hi.get(idx).copied().unwrap_or(0);
    if (hdr.bloom_lo & bloom_lo) != hdr.bloom_lo || (rb_hi & bloom_hi) != rb_hi {
        if let Some(stat) = bloom_rejected {
            *stat += 1;
        }
        return false;
    }
    true
}

#[expect(clippy::too_many_arguments)]
pub(super) fn compute_structural_sig<'a, E: ElementView<'a>>(
    scratch: &mut Vec<u32>,
    elem: E,
    bloom: AncestorBloom,
    sheet: &Stylesheet,
    arena: &StyleArena,
    media_mask: &MediaActiveMask,
    c_state: &ContainerEvalState,
    elem_containers: &[(ContainerCtx, u32, u32)],
) -> u64 {
    if !sheet.has_structural_rules() && !sheet.has_scoped_rules() {
        return 0;
    }
    scratch.clear();
    if sheet.has_structural_rules() {
        sheet.collect_structural_candidates_into(
            elem.id_atom(),
            elem.class_atoms(),
            elem.tag_atom(),
            scratch,
        );
    }
    if sheet.has_scoped_rules() {
        scratch.extend_from_slice(&sheet.scoped_rule_indices);
    }
    if scratch.len() > 1 {
        scratch.sort_unstable();
        scratch.dedup();
    }
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut matched_cnt = 0u64;
    let bloom_lo = bloom.low();
    let bloom_hi = bloom.high();
    let pseudo_raw = elem.pseudo_state().0;
    let elem_pseudo_lo = (pseudo_raw & 0xFFFF) as u16;
    let elem_pseudo_hi = (pseudo_raw >> 16) as u16;
    for &rule_idx in scratch.iter() {
        if !passes_rule_fast_header(
            sheet,
            rule_idx,
            bloom_lo,
            bloom_hi,
            elem_pseudo_lo,
            elem_pseudo_hi,
            media_mask,
            None,
        ) {
            continue;
        }
        let Some(rule) = sheet.rules.get(rule_idx as usize) else {
            continue;
        };
        if rule.container_idx.is_some()
            && !is_rule_container_active(rule.container_idx, sheet, arena, c_state, elem_containers)
        {
            continue;
        }
        if let Some(prox) =
            evaluate_rule_scope_and_match(rule.scope_idx, &rule.selector, elem, bloom, sheet)
        {
            matched_cnt += 1;
            h ^= (u64::from(rule_idx) + 1) ^ (u64::from(prox) << 32);
            h = h.wrapping_mul(0x0100_0000_01B3);
        }
    }
    if matched_cnt == 0 {
        0
    } else {
        h ^ (matched_cnt << 48)
    }
}

pub(crate) fn sync_node_pseudos(
    node_id: usize,
    pairs: &[Option<(u32, u32)>; PSEUDO_ELEMENT_SLOTS],
    diff_changes: bool,
    arena: &mut StyleArena,
) {
    for (slot_idx, &pe) in PseudoElement::ALL_GENERATED.iter().enumerate() {
        if let Some((pi, pni)) = pairs[slot_idx] {
            if diff_changes {
                arena.record_pseudo(pe, node_id as u32, pi, pni);
            } else {
                arena.push_pseudo_unsorted(pe, node_id as u32, pi, pni);
            }
        } else if diff_changes {
            arena.remove_pseudo(pe, node_id as u32);
        }
    }
}

pub(crate) fn intern_ancestor_chain_for_parent<'a, E: ElementView<'a>>(
    parent: E,
    table: &mut AncestorChainTable,
    container_ancestors_buf: &mut Vec<(ContainerCtx, u32, u32)>,
    c_index: &ContainerIntervalIndex,
    sheet: &Stylesheet,
    env: &MediaEnv,
    arena: &StyleArena,
) -> u32 {
    let mut stack: [Option<E>; MAX_INVALIDATION_DEPTH] = [None; MAX_INVALIDATION_DEPTH];
    let mut len = 0usize;
    let mut cur = Some(parent);
    while let Some(a) = cur
        && len < MAX_INVALIDATION_DEPTH
    {
        stack[len] = Some(a);
        len += 1;
        cur = a.parent();
    }
    if cur.is_some() {
        return UNSHARED_CHAIN_ID;
    }
    let has_containers = !sheet.container_rules().is_empty();
    let mut chain_id = 0u32;
    for idx in (0..len).rev() {
        let Some(a) = stack[idx] else {
            continue;
        };
        let nid = a.node_id() as usize;
        let inh_id = arena.handles.get(nid).map_or(0, |h| h.inherited_id());
        let lang_str_id = arena
            .hot_inherited
            .get(inh_id as usize)
            .map_or(0, |r| r.effective_lang_str_id);
        let c_masks = if has_containers {
            resolve_element_container_state_into(
                a,
                sheet,
                c_index,
                arena,
                arena.root_font_px,
                env.viewport_w,
                env.viewport_h,
                arena.root_metrics,
                container_ancestors_buf,
            )
            .active_masks
        } else {
            [0u64; CONTAINER_BITSET_WORDS]
        };
        chain_id = table.intern_node(
            chain_id,
            a,
            &sheet.attr_selector_atoms,
            lang_str_id,
            c_masks,
        );
    }
    chain_id
}

pub(crate) fn compute_topological_order<'a, E, F>(
    node_count: usize,
    get_elem: &F,
    state: &mut Vec<u8>,
    chain: &mut Vec<usize>,
    order_out: &mut Vec<u32>,
) where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<(E, Option<usize>)>,
{
    order_out.clear();
    state.clear();
    state.resize(node_count, 0);
    for start in 0..node_count {
        if state[start] != 0 {
            continue;
        }
        chain.clear();
        let mut cur = Some(start);
        while let Some(nid) = cur {
            if nid >= node_count || state[nid] != 0 {
                break;
            }
            state[nid] = 1;
            chain.push(nid);
            cur = get_elem(nid).and_then(|(_, p)| p);
        }
        while let Some(nid) = chain.pop() {
            state[nid] = 2;
            order_out.push(nid as u32);
        }
    }
}

pub(super) fn node_depth_exact<'a, E, F>(mut nid: usize, get_elem: &F) -> usize
where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<(E, Option<usize>)>,
{
    let mut d = 0usize;
    while d < 65_536 {
        if let Some((_, Some(pid))) = get_elem(nid) {
            nid = pid;
            d += 1;
        } else {
            break;
        }
    }
    d
}

pub(super) fn enqueue_subtree_for_depth<'a, E: ElementView<'a>>(
    root: E,
    root_depth: usize,
    buckets: &mut [Vec<usize>; MAX_INVALIDATION_DEPTH],
    full_subtree: bool,
) {
    if !full_subtree {
        let next_d = root_depth.saturating_add(1).min(MAX_INVALIDATION_DEPTH - 1);
        let mut child = root.first_child();
        let mut steps = 0usize;
        while let Some(c) = child
            && steps < 65_536
        {
            buckets[next_d].push(c.node_id() as usize);
            child = c.next_sibling();
            steps += 1;
        }
        return;
    }
    let root_id = root.node_id();
    let Some(mut cur) = root.first_child() else {
        return;
    };
    let mut depth = root_depth.saturating_add(1);
    let mut steps = 0usize;
    while cur.node_id() != root_id && steps < 1_048_576 {
        steps += 1;
        buckets[depth.min(MAX_INVALIDATION_DEPTH - 1)].push(cur.node_id() as usize);
        if let Some(child) = cur.first_child()
            && child.node_id() != root_id
        {
            cur = child;
            depth += 1;
            continue;
        }
        while cur.node_id() != root_id {
            if let Some(sib) = cur.next_sibling() {
                cur = sib;
                break;
            }
            let Some(parent) = cur.parent() else {
                return;
            };
            if parent.node_id() == root_id {
                return;
            }
            cur = parent;
            depth = depth.saturating_sub(1);
        }
    }
}

impl StyleEngine {
    #[expect(clippy::too_many_arguments)]
    pub(super) fn cascade_pseudo<'a, E: ElementView<'a>>(
        &mut self,
        elem: E,
        bloom: AncestorBloom,
        c_state: &ContainerEvalState,
        elem_inh: HotInherited,
        elem_non_inh: HotNonInherited,
        sheet: &Stylesheet,
        env: &MediaEnv,
        media_mask: &MediaActiveMask,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        pe: PseudoElement,
    ) -> Result<(Option<(u32, u32)>, bool), CssError> {
        if !sheet.has_pseudo_rules(pe) {
            return Ok((None, false));
        }
        self.collect_pseudo_candidates(elem, sheet, pe);
        if self.scratch.pseudo_indices.is_empty() {
            return Ok((None, false));
        }
        self.scratch.ordered_rules.clear();
        self.scratch.clear_inline();
        let len = self.scratch.pseudo_indices.len();
        let bloom_lo = bloom.low();
        let bloom_hi = bloom.high();
        let pseudo_raw = elem.pseudo_state().0;
        let elem_pseudo_lo = (pseudo_raw & 0xFFFF) as u16;
        let elem_pseudo_hi = (pseudo_raw >> 16) as u16;
        let mut pseudo_uses_cq = false;
        for i in 0..len {
            let Some(&rule_idx) = self.scratch.pseudo_indices.get(i) else {
                continue;
            };
            if !passes_rule_fast_header(
                sheet,
                rule_idx,
                bloom_lo,
                bloom_hi,
                elem_pseudo_lo,
                elem_pseudo_hi,
                media_mask,
                None,
            ) {
                continue;
            }
            let Some(rule) = sheet.rules.get(rule_idx as usize) else {
                continue;
            };
            if rule.container_idx.is_some()
                && !is_rule_container_active(
                    rule.container_idx,
                    sheet,
                    arena,
                    c_state,
                    &self.scratch.container_ancestors_buf,
                )
            {
                continue;
            }
            if !bloom.might_contain(rule.selector.required_bloom) {
                continue;
            }
            if let Some(scope_prox) =
                evaluate_rule_scope_and_match(rule.scope_idx, &rule.selector, elem, bloom, sheet)
            {
                pseudo_uses_cq |= (rule.flags & RULE_FLAG_USES_CQ_UNITS) != 0;
                self.scratch.ordered_rules.push(CascadeRuleEntry {
                    key: rule.cascade_normal_key,
                    rule_idx,
                    imp_pass: false,
                    origin: rule.origin,
                    layer_order: rule.layer_order,
                    is_inline: false,
                    scope_proximity: scope_prox,
                });
                if (rule.flags & RULE_FLAG_HAS_IMPORTANT) != 0 {
                    self.scratch.ordered_rules.push(CascadeRuleEntry {
                        key: rule.cascade_imp_key,
                        rule_idx,
                        imp_pass: true,
                        origin: rule.origin,
                        layer_order: rule.layer_order,
                        is_inline: false,
                        scope_proximity: scope_prox,
                    });
                }
            }
        }
        if self.scratch.ordered_rules.is_empty() {
            return Ok((None, false));
        }
        sort_ordered_rules(&mut self.scratch.ordered_rules);

        let (pi, pni, cq_rt) = apply_cascade(
            &mut self.scratch,
            &mut self.diagnostics,
            elem_inh,
            elem_non_inh,
            elem_inh,
            elem.lang(),
            false,
            c_state.cq_dims,
            sheet,
            env,
            media_mask,
            metrics,
            arena,
        )?;
        pseudo_uses_cq |= cq_rt;
        let active = match pe {
            PseudoElement::Before | PseudoElement::After => is_content_active(arena, pni),
            PseudoElement::Placeholder | PseudoElement::Selection | PseudoElement::Backdrop => true,
            PseudoElement::None => false,
        };
        Ok((active.then_some((pi, pni)), pseudo_uses_cq))
    }

    pub(super) fn collect_candidates<'a, E: ElementView<'a>>(
        &mut self,
        elem: E,
        sheet: &Stylesheet,
    ) {
        self.scratch.matched_indices.clear();
        sheet.collect_rule_candidates_into(
            PseudoElement::None,
            elem.id_atom(),
            elem.class_atoms(),
            elem.tag_atom(),
            &mut self.scratch.matched_indices,
        );
        self.scratch.matched_indices.sort_unstable();
        self.scratch.matched_indices.dedup();
    }

    pub(super) fn collect_pseudo_candidates<'a, E: ElementView<'a>>(
        &mut self,
        elem: E,
        sheet: &Stylesheet,
        pe: PseudoElement,
    ) {
        self.scratch.pseudo_indices.clear();
        sheet.collect_rule_candidates_into(
            pe,
            elem.id_atom(),
            elem.class_atoms(),
            elem.tag_atom(),
            &mut self.scratch.pseudo_indices,
        );
        self.scratch.pseudo_indices.sort_unstable();
        self.scratch.pseudo_indices.dedup();
    }
}
