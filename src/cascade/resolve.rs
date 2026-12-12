use crate::arena::{NodeStyleHandle, RULE_NODE_UNSHARED, StyleArena};
use crate::error::CssError;
use crate::i18n::FontMetricsProvider;
use crate::invalidation::MAX_INVALIDATION_DEPTH;
use crate::media::{MediaActiveMask, MediaEnv};
use crate::parser::{
    RULE_FLAG_HAS_IMPORTANT, Stylesheet, UNLAYERED_LAYER, parse_inline_declarations,
};
use crate::registry::PROP_FONT_SIZE;
use crate::selector::{CascadeOrigin, ElementView, PSEUDO_ELEMENT_SLOTS, PseudoElement};

use super::ancestor_chain::SharingCache;
use super::apply::apply_cascade;
use super::container::{
    ContainerEvalState, is_rule_container_active, resolve_element_container_state_into,
};
use super::diff::{diff_and_classify, is_prop_changed};
use super::rule_tree::{intern_rule_path, reconstruct_rules_from_node};
use super::scope::{evaluate_rule_scope_and_match, sort_ordered_rules};
use super::structural::{
    compute_structural_sig, enqueue_subtree_for_depth, has_pool_importance,
    intern_ancestor_chain_for_parent, node_depth_exact, passes_rule_fast_header, sync_node_pseudos,
};
use super::{
    CascadeRuleEntry, INLINE_RULE_IDX, RestyleBuffer, RestyleSummary, RestyledNode, StyleEngine,
};

type PseudoPairArray = [Option<(u32, u32)>; PSEUDO_ELEMENT_SLOTS];
type CustomCascadeTuple = (u32, u32, u32, PseudoPairArray);
type FullCascadeTuple = (u32, u32, u32, PseudoPairArray, bool);

impl StyleEngine {
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn execute_bucket_restyle<'a, E, F>(
        &mut self,
        get_elem: &F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        media_mask: &MediaActiveMask,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
        custom_only_mode: bool,
        container_reruns: usize,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        let handle_len = arena.handles.len();
        self.scratch.clear_depth_buckets();
        for idx in 0..self.scratch.dirty_seed_scratch.len() {
            let nid = self.scratch.dirty_seed_scratch[idx];
            let d = node_depth_exact(nid, get_elem).min(MAX_INVALIDATION_DEPTH - 1);
            self.scratch.depth_buckets[d].push(nid);
        }

        self.scratch.restyle_epoch = self.scratch.restyle_epoch.wrapping_add(1).max(1);
        let restyle_epoch = self.scratch.restyle_epoch;
        if self.scratch.restyle_epoch_marks.len() < handle_len {
            self.scratch.restyle_epoch_marks.resize(handle_len, 0);
        }
        self.scratch.chain_table.begin_pass();
        self.scratch.sharing_cache.begin_pass();

        let mut union_damage = 0u8;
        let old_root_fs = arena.root_font_px;

        for d in 0..(MAX_INVALIDATION_DEPTH - 1) {
            let mut head = 0usize;
            while head < self.scratch.depth_buckets[d].len() {
                let nid = self.scratch.depth_buckets[d][head];
                head += 1;
                union_damage |= self.process_bucket_node(
                    nid,
                    d,
                    restyle_epoch,
                    old_root_fs,
                    &get_elem,
                    sheet,
                    env,
                    media_mask,
                    metrics,
                    arena,
                    custom_only_mode,
                    buf,
                )?;
            }
        }

        let overflow_b = MAX_INVALIDATION_DEPTH - 1;
        while !self.scratch.depth_buckets[overflow_b].is_empty() {
            self.scratch.overflow_depth_buf.clear();
            for idx in 0..self.scratch.depth_buckets[overflow_b].len() {
                let nid = self.scratch.depth_buckets[overflow_b][idx];
                let exact_d = node_depth_exact(nid, get_elem);
                self.scratch.overflow_depth_buf.push((exact_d, nid));
            }
            self.scratch.depth_buckets[overflow_b].clear();
            self.scratch.overflow_depth_buf.sort_unstable();
            self.scratch.overflow_depth_buf.dedup();
            let min_d = self.scratch.overflow_depth_buf[0].0;
            let mut tier_end = 0usize;
            while tier_end < self.scratch.overflow_depth_buf.len()
                && self.scratch.overflow_depth_buf[tier_end].0 == min_d
            {
                tier_end += 1;
            }
            for idx in tier_end..self.scratch.overflow_depth_buf.len() {
                let rem_nid = self.scratch.overflow_depth_buf[idx].1;
                self.scratch.depth_buckets[overflow_b].push(rem_nid);
            }
            for idx in 0..tier_end {
                let nid = self.scratch.overflow_depth_buf[idx].1;
                union_damage |= self.process_bucket_node(
                    nid,
                    min_d,
                    restyle_epoch,
                    old_root_fs,
                    &get_elem,
                    sheet,
                    env,
                    media_mask,
                    metrics,
                    arena,
                    custom_only_mode,
                    buf,
                )?;
            }
        }

        Ok(RestyleSummary {
            restyled_count: buf.nodes.len(),
            union_damage,
            layout_damage: (union_damage & crate::arena::DAMAGE_LAYOUT) != 0,
            composite_only: union_damage == crate::arena::DAMAGE_COMPOSITE,
            container_reruns,
        })
    }

    #[expect(clippy::too_many_arguments)]
    fn process_bucket_node<'a, E, F>(
        &mut self,
        nid: usize,
        exact_depth: usize,
        restyle_epoch: u32,
        old_root_fs: f32,
        get_elem: &F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        media_mask: &MediaActiveMask,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        custom_only_mode: bool,
        buf: &mut RestyleBuffer,
    ) -> Result<u8, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        if nid >= self.scratch.restyle_epoch_marks.len() {
            self.scratch.restyle_epoch_marks.resize(nid + 1, 0);
        }
        if self.scratch.restyle_epoch_marks[nid] == restyle_epoch {
            return Ok(0);
        }
        self.scratch.restyle_epoch_marks[nid] = restyle_epoch;

        let Some((elem, parent_id_opt)) = get_elem(nid) else {
            return Ok(0);
        };
        let old_inh_id = arena.handles.get(nid).map_or(0, |h| h.inherited_id());
        let parent_handle = parent_id_opt
            .and_then(|pid| arena.handles.get(pid).copied())
            .unwrap_or_default();
        let parent_chain = elem.parent().map_or(0, |p| {
            self.scratch.ensure_container_index(sheet);
            intern_ancestor_chain_for_parent(
                p,
                &mut self.scratch.chain_table,
                &mut self.scratch.container_ancestors_buf,
                &self.scratch.container_index,
                sheet,
                env,
                arena,
            )
        });

        let mut node_changed = [0u64; 8];
        let node_damage = self.compute_single_node(
            nid,
            elem,
            parent_handle,
            parent_chain,
            sheet,
            env,
            media_mask,
            metrics,
            arena,
            true,
            custom_only_mode,
            None,
            &mut node_changed,
        )?;
        buf.nodes.push(RestyledNode {
            node_id: nid,
            damage: node_damage,
            changed_mask: node_changed,
        });

        let new_inh_id = arena.handles.get(nid).map_or(0, |h| h.inherited_id());
        let root_fs_changed = elem.is_root()
            && (is_prop_changed(&node_changed, PROP_FONT_SIZE)
                || (arena.root_font_px - old_root_fs).abs() > 1e-4);
        if new_inh_id != old_inh_id || root_fs_changed {
            enqueue_subtree_for_depth(
                elem,
                exact_depth,
                &mut self.scratch.depth_buckets,
                root_fs_changed,
            );
        }
        Ok(node_damage)
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn compute_single_node<'a, E: ElementView<'a>>(
        &mut self,
        node_id: usize,
        elem: E,
        parent_handle: NodeStyleHandle,
        parent_chain_id: u32,
        sheet: &Stylesheet,
        env: &MediaEnv,
        media_mask: &MediaActiveMask,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        diff_changes: bool,
        custom_only_skip_match: bool,
        node_chain_ids: Option<&mut [u32]>,
        changed_mask_out: &mut [u64; 8],
    ) -> Result<u8, CssError> {
        self.stats.nodes_styled += 1;
        let old_handle = arena.handles.get(node_id).copied().unwrap_or_default();
        let old_pseudos: PseudoPairArray = if diff_changes {
            core::array::from_fn(|i| {
                arena.pseudo_style(PseudoElement::ALL_GENERATED[i], node_id as u32)
            })
        } else {
            [None; PSEUDO_ELEMENT_SLOTS]
        };

        let root_metrics = arena.root_metrics;
        let root_fs = arena.root_font_px;
        let c_state = {
            self.scratch.ensure_container_index(sheet);
            resolve_element_container_state_into(
                elem,
                sheet,
                &self.scratch.container_index,
                arena,
                root_fs,
                env.viewport_w,
                env.viewport_h,
                root_metrics,
                &mut self.scratch.container_ancestors_buf,
            )
        };

        let self_lang_id = match elem.lang() {
            Some(l) => {
                let trimmed = l.trim();
                if trimmed.is_empty() {
                    0
                } else {
                    arena.intern_string(trimmed)?
                }
            }
            None => arena
                .hot_inherited
                .get(parent_handle.inherited_id() as usize)
                .map_or(0, |r| r.effective_lang_str_id),
        };
        let self_chain_id = self.scratch.chain_table.intern_node(
            parent_chain_id,
            elem,
            &sheet.attr_selector_atoms,
            self_lang_id,
            c_state.active_masks,
        );
        if let Some(chain_ids) = node_chain_ids
            && let Some(slot) = chain_ids.get_mut(node_id)
        {
            *slot = self_chain_id;
        }

        let (inh_id, non_inh_id, rn_id, pseudo_pairs) =
            if custom_only_skip_match && old_handle.rule_node_id() != RULE_NODE_UNSHARED {
                let res = self.cascade_node_custom_var_only(
                    elem,
                    old_handle.rule_node_id(),
                    parent_handle,
                    &c_state,
                    sheet,
                    env,
                    media_mask,
                    metrics,
                    arena,
                )?;
                sync_node_pseudos(node_id, &res.3, diff_changes, arena);
                res
            } else {
                let struct_sig = compute_structural_sig(
                    &mut self.scratch.struct_indices,
                    elem,
                    elem.parent_bloom(),
                    sheet,
                    arena,
                    media_mask,
                    &c_state,
                    &self.scratch.container_ancestors_buf,
                );
                let share_key = SharingCache::build_key(
                    elem,
                    parent_chain_id,
                    parent_handle,
                    &sheet.attr_selector_atoms,
                    struct_sig,
                    c_state.active_masks,
                    c_state.has_overflow_rules,
                    arena,
                );
                if let Some(ref key) = share_key
                    && let Some(slot) = self.scratch.sharing_cache.lookup(key)
                {
                    self.stats.style_sharing_hits += 1;
                    sync_node_pseudos(node_id, &slot.pseudo_pairs, diff_changes, arena);
                    (
                        slot.inherited_id,
                        slot.non_inherited_id,
                        slot.rule_node_id,
                        slot.pseudo_pairs,
                    )
                } else {
                    self.stats.style_sharing_misses += 1;
                    let res = self.cascade_node_full(
                        elem,
                        parent_handle,
                        &c_state,
                        sheet,
                        env,
                        media_mask,
                        metrics,
                        arena,
                    )?;
                    sync_node_pseudos(node_id, &res.3, diff_changes, arena);
                    if let Some(ref key) = share_key
                        && !res.4
                    {
                        self.scratch
                            .sharing_cache
                            .insert(key, res.0, res.1, res.2, res.3);
                    }
                    (res.0, res.1, res.2, res.3)
                }
            };

        let damage = if diff_changes {
            diff_and_classify(
                arena,
                old_handle.inherited_id(),
                old_handle.non_inherited_id(),
                inh_id,
                non_inh_id,
                &old_pseudos,
                &pseudo_pairs,
                &mut self.scratch.diff_cold_prev,
                &mut self.scratch.diff_cold_next,
                changed_mask_out,
            )
        } else {
            0
        };

        let pseudo_raw = elem.pseudo_state().0;
        let needed = node_id
            .checked_add(1)
            .ok_or(CssError::ArenaCapacityExceeded {
                arena: "handles",
                limit: u32::MAX,
            })?;
        if needed > arena.handles.len() {
            arena.handles.resize(needed, NodeStyleHandle::default());
        }
        arena.handles[node_id] = NodeStyleHandle::try_new(
            inh_id,
            non_inh_id,
            rn_id,
            (pseudo_raw & 0xFFFF) as u16,
            damage,
        )?;
        arena.set_node_pseudo_state_hi(node_id, (pseudo_raw >> 16) as u16);
        Ok(damage)
    }

    #[expect(clippy::too_many_arguments)]
    fn cascade_node_custom_var_only<'a, E: ElementView<'a>>(
        &mut self,
        elem: E,
        rn_id: u32,
        parent_handle: NodeStyleHandle,
        c_state: &ContainerEvalState,
        sheet: &Stylesheet,
        env: &MediaEnv,
        media_mask: &MediaActiveMask,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
    ) -> Result<CustomCascadeTuple, CssError> {
        reconstruct_rules_from_node(arena, rn_id, sheet, &mut self.scratch.ordered_rules);
        self.append_inline_style_entries(elem, sheet);

        let parent_inh = arena
            .hot_inherited
            .get(parent_handle.inherited_id() as usize)
            .copied()
            .unwrap_or_default();
        let parent_non_inh = arena
            .hot_non_inherited
            .get(parent_handle.non_inherited_id() as usize)
            .copied()
            .unwrap_or_else(|| arena.initial_non_inherited());
        let (inh_id, non_inh_id, _used_cq_runtime) = apply_cascade(
            &mut self.scratch,
            &mut self.diagnostics,
            parent_inh,
            parent_non_inh,
            parent_inh,
            elem.lang(),
            elem.is_root(),
            c_state.cq_dims,
            sheet,
            env,
            media_mask,
            metrics,
            arena,
        )?;
        let elem_inh = arena
            .hot_inherited
            .get(inh_id as usize)
            .copied()
            .unwrap_or_default();
        let elem_non_inh = arena
            .hot_non_inherited
            .get(non_inh_id as usize)
            .copied()
            .unwrap_or_else(|| arena.initial_non_inherited());
        let bloom = elem.parent_bloom();
        let mut pseudo_pairs = [None; PSEUDO_ELEMENT_SLOTS];
        for (slot_idx, &pe) in PseudoElement::ALL_GENERATED.iter().enumerate() {
            let (pair, _) = self.cascade_pseudo(
                elem,
                bloom,
                c_state,
                elem_inh,
                elem_non_inh,
                sheet,
                env,
                media_mask,
                metrics,
                arena,
                pe,
            )?;
            pseudo_pairs[slot_idx] = pair;
        }
        Ok((inh_id, non_inh_id, rn_id, pseudo_pairs))
    }

    #[expect(clippy::too_many_arguments)]
    fn cascade_node_full<'a, E: ElementView<'a>>(
        &mut self,
        elem: E,
        parent_handle: NodeStyleHandle,
        c_state: &ContainerEvalState,
        sheet: &Stylesheet,
        env: &MediaEnv,
        media_mask: &MediaActiveMask,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
    ) -> Result<FullCascadeTuple, CssError> {
        let bloom = elem.parent_bloom();
        self.collect_candidates(elem, sheet);

        self.scratch.ordered_rules.clear();
        let len = self.scratch.matched_indices.len();
        let mut uses_cq_units = false;
        let bloom_lo = bloom.low();
        let bloom_hi = bloom.high();
        let pseudo_raw = elem.pseudo_state().0;
        let elem_pseudo_lo = (pseudo_raw & 0xFFFF) as u16;
        let elem_pseudo_hi = (pseudo_raw >> 16) as u16;
        for i in 0..len {
            let Some(&rule_idx) = self.scratch.matched_indices.get(i) else {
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
                Some(&mut self.stats.bloom_rejected_candidates),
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
            if let Some(scope_prox) =
                evaluate_rule_scope_and_match(rule.scope_idx, &rule.selector, elem, bloom, sheet)
            {
                self.stats.rules_matched += 1;
                uses_cq_units |= (rule.flags & crate::parser::RULE_FLAG_USES_CQ_UNITS) != 0;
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

        sort_ordered_rules(&mut self.scratch.ordered_rules);
        let rn_id = intern_rule_path(arena, &self.scratch.ordered_rules)?;
        self.append_inline_style_entries(elem, sheet);

        let parent_inh = arena
            .hot_inherited
            .get(parent_handle.inherited_id() as usize)
            .copied()
            .unwrap_or_default();
        let parent_non_inh = arena
            .hot_non_inherited
            .get(parent_handle.non_inherited_id() as usize)
            .copied()
            .unwrap_or_else(|| arena.initial_non_inherited());
        let (inh_id, non_inh_id, used_cq_runtime) = apply_cascade(
            &mut self.scratch,
            &mut self.diagnostics,
            parent_inh,
            parent_non_inh,
            parent_inh,
            elem.lang(),
            elem.is_root(),
            c_state.cq_dims,
            sheet,
            env,
            media_mask,
            metrics,
            arena,
        )?;
        uses_cq_units |= used_cq_runtime;
        let elem_inh = arena
            .hot_inherited
            .get(inh_id as usize)
            .copied()
            .unwrap_or_default();
        let elem_non_inh = arena
            .hot_non_inherited
            .get(non_inh_id as usize)
            .copied()
            .unwrap_or_else(|| arena.initial_non_inherited());
        let mut pseudo_pairs = [None; PSEUDO_ELEMENT_SLOTS];
        for (slot_idx, &pe) in PseudoElement::ALL_GENERATED.iter().enumerate() {
            let (pair, pseudo_cq) = self.cascade_pseudo(
                elem,
                bloom,
                c_state,
                elem_inh,
                elem_non_inh,
                sheet,
                env,
                media_mask,
                metrics,
                arena,
                pe,
            )?;
            pseudo_pairs[slot_idx] = pair;
            uses_cq_units |= pseudo_cq;
        }
        Ok((inh_id, non_inh_id, rn_id, pseudo_pairs, uses_cq_units))
    }

    fn append_inline_style_entries<'a, E: ElementView<'a>>(&mut self, elem: E, sheet: &Stylesheet) {
        self.scratch.clear_inline();
        if let Some(raw_inline) = elem.inline_style()
            && !raw_inline.trim().is_empty()
        {
            parse_inline_declarations(
                raw_inline,
                &sheet.atoms,
                &mut self.scratch.inline_pool,
                &mut self.scratch.inline_customs,
                &mut self.scratch.inline_named_raw,
                &mut self.scratch.inline_toks,
                &mut self.diagnostics,
            );
            let inline_has_normal = has_pool_importance(&self.scratch.inline_pool, false)
                || self.scratch.inline_customs.iter().any(|c| !c.important)
                || self.scratch.inline_named_raw.iter().any(|c| !c.4);
            let inline_has_imp = has_pool_importance(&self.scratch.inline_pool, true)
                || self.scratch.inline_customs.iter().any(|c| c.important)
                || self.scratch.inline_named_raw.iter().any(|c| c.4);

            if inline_has_normal {
                let norm_pos = self
                    .scratch
                    .ordered_rules
                    .iter()
                    .position(|r| !r.imp_pass)
                    .unwrap_or(self.scratch.ordered_rules.len());
                self.scratch.ordered_rules.insert(
                    norm_pos,
                    CascadeRuleEntry {
                        key: u64::MAX,
                        rule_idx: INLINE_RULE_IDX,
                        imp_pass: false,
                        origin: CascadeOrigin::Author,
                        layer_order: UNLAYERED_LAYER,
                        is_inline: true,
                        scope_proximity: u16::MAX,
                    },
                );
            }
            if inline_has_imp {
                let imp_pos = self
                    .scratch
                    .ordered_rules
                    .iter()
                    .position(|r| !r.imp_pass || r.origin == CascadeOrigin::Author)
                    .unwrap_or(self.scratch.ordered_rules.len());
                self.scratch.ordered_rules.insert(
                    imp_pos,
                    CascadeRuleEntry {
                        key: u64::MAX,
                        rule_idx: INLINE_RULE_IDX,
                        imp_pass: true,
                        origin: CascadeOrigin::Author,
                        layer_order: UNLAYERED_LAYER,
                        is_inline: true,
                        scope_proximity: u16::MAX,
                    },
                );
            }
        }
    }
}
