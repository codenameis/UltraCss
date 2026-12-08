use crate::arena::{DAMAGE_CONTAINER, HANDLE_ID_MAX, NodeStyleHandle, StyleArena};
use crate::error::CssError;
use crate::i18n::{FontMetricsProvider, NoopFontMetrics};
use crate::invalidation::{
    DomMutation, RestyleReport, collect_dirty_closure_with_scratch,
    collect_mutations_closure_with_scratch, next_epoch, push_unique_epoch,
};
use crate::media::MediaEnv;
use crate::parser::Stylesheet;
use crate::selector::ElementView;

use super::diff::has_layout_damage;
use super::structural::{compute_topological_order, intern_ancestor_chain_for_parent};
use super::{CascadeScratch, CascadeStats, RestyleBuffer, RestyleSummary};

const MAX_CONTAINER_PASSES: usize = 2;
const MAX_CONTAINER_SUBTREE_VISIT: usize = 1_048_576;

#[inline]
fn validate_node_id(nid: usize) -> Result<(), CssError> {
    if nid > HANDLE_ID_MAX as usize {
        return Err(CssError::ArenaCapacityExceeded {
            arena: "handles",
            limit: HANDLE_ID_MAX,
        });
    }
    Ok(())
}

#[inline]
fn mutation_node_id(mutation: &DomMutation) -> usize {
    match *mutation {
        DomMutation::ClassChanged { node, .. }
        | DomMutation::ClassDelta { node, .. }
        | DomMutation::AttrChanged { node, .. }
        | DomMutation::AttrDelta { node, .. }
        | DomMutation::IdChanged { node, .. }
        | DomMutation::PseudoChanged { node, .. }
        | DomMutation::PseudoDelta { node, .. }
        | DomMutation::InlineStyleChanged { node }
        | DomMutation::InlineStyle { node }
        | DomMutation::CustomVarOnly { node }
        | DomMutation::TreeStructureChanged { node } => node,
        DomMutation::Children { parent } => parent,
    }
}

/// Cascading style resolver with O(N) topological pass, exact `AncestorChainId`, zero-`Arc` Rule Tree,
/// 2-phase logical cascade, Kleene 3-valued `@container`, and zero-allocation steady-state restyle.
pub struct StyleEngine {
    pub(crate) scratch: CascadeScratch,
    pub(crate) stats: CascadeStats,
    pub(crate) diagnostics: Vec<CssError>,
}

impl Default for StyleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleEngine {
    pub fn new() -> Self {
        Self {
            scratch: CascadeScratch::new(),
            stats: CascadeStats::default(),
            diagnostics: Vec::new(),
        }
    }

    #[inline]
    pub fn stats(&self) -> CascadeStats {
        self.stats
    }

    #[inline]
    pub fn diagnostics(&self) -> &[CssError] {
        &self.diagnostics
    }

    pub fn compute_tree<'a, E, F>(
        &mut self,
        node_count: usize,
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
    ) -> Result<StyleArena, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.compute_tree_with_metrics(node_count, get_elem, sheet, env, &NoopFontMetrics)
    }

    pub fn compute_tree_with_metrics<'a, E, F>(
        &mut self,
        node_count: usize,
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        metrics: &dyn FontMetricsProvider,
    ) -> Result<StyleArena, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        if node_count > HANDLE_ID_MAX as usize + 1 {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "handles",
                limit: HANDLE_ID_MAX,
            });
        }
        self.diagnostics.clear();
        let media_mask = sheet.active_media_mask(env);
        let mut topo_state = vec![0u8; node_count];
        let mut topo_order = Vec::with_capacity(node_count);
        compute_topological_order(
            node_count,
            &get_elem,
            &mut topo_state,
            &mut self.scratch.topo_chain,
            &mut topo_order,
        );
        drop(topo_state);

        let mut arena = StyleArena::with_node_capacity(node_count);
        arena.handles.resize(node_count, NodeStyleHandle::default());
        let mut node_chain_ids = vec![0u32; node_count];
        self.scratch.chain_table.begin_pass();
        self.scratch.sharing_cache.begin_pass();
        self.stats = CascadeStats::default();

        for &node_id_u32 in &topo_order {
            let node_id = node_id_u32 as usize;
            let Some((elem, parent_id_opt)) = get_elem(node_id) else {
                continue;
            };
            let parent_handle = parent_id_opt
                .and_then(|pid| arena.handles.get(pid).copied())
                .unwrap_or_default();
            let parent_chain_id = parent_id_opt
                .and_then(|pid| node_chain_ids.get(pid).copied())
                .unwrap_or(0);
            let mut dummy_mask = [0u64; 8];
            self.compute_single_node(
                node_id,
                elem,
                parent_handle,
                parent_chain_id,
                sheet,
                env,
                &media_mask,
                metrics,
                &mut arena,
                false,
                false,
                Some(&mut node_chain_ids),
                &mut dummy_mask,
            )?;
        }
        arena.sort_pseudos();
        Ok(arena)
    }

    pub fn restyle_nodes<'a, E, F>(
        &mut self,
        dirty_nodes: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
    ) -> Result<[u64; 8], CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.diagnostics.clear();
        for &node_id in dirty_nodes {
            validate_node_id(node_id)?;
        }
        let media_mask = sheet.active_media_mask(env);
        let mut total_changed = [0u64; 8];
        self.scratch.chain_table.begin_pass();
        self.scratch.sharing_cache.begin_pass();

        for &node_id in dirty_nodes {
            let Some((elem, parent_id_opt)) = get_elem(node_id) else {
                continue;
            };
            let parent_handle = parent_id_opt
                .and_then(|pid| arena.handles.get(pid).copied())
                .unwrap_or_default();
            let parent_chain = elem.parent().map_or(0, |p| {
                intern_ancestor_chain_for_parent(
                    p,
                    &mut self.scratch.chain_table,
                    &mut self.scratch.container_ancestors_buf,
                    sheet,
                    env,
                    arena,
                )
            });
            let mut node_changed = [0u64; 8];
            let _ = self.compute_single_node(
                node_id,
                elem,
                parent_handle,
                parent_chain,
                sheet,
                env,
                &media_mask,
                &NoopFontMetrics,
                arena,
                true,
                false,
                None,
                &mut node_changed,
            )?;
            for (dst, &src) in total_changed.iter_mut().zip(node_changed.iter()) {
                *dst |= src;
            }
        }
        Ok(total_changed)
    }

    pub fn restyle_dirty_into<'a, E, F>(
        &mut self,
        seeds: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.restyle_dirty_with_metrics_into(
            seeds,
            get_elem,
            sheet,
            env,
            &NoopFontMetrics,
            arena,
            buf,
        )
    }

    #[expect(clippy::too_many_arguments)]
    pub fn restyle_dirty_with_metrics_into<'a, E, F>(
        &mut self,
        seeds: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.diagnostics.clear();
        for &seed in seeds {
            validate_node_id(seed)?;
        }
        self.scratch.begin_restyle_buffer(buf);
        let media_mask = sheet.active_media_mask(env);
        collect_dirty_closure_with_scratch(
            seeds,
            &get_elem,
            sheet,
            arena,
            &mut self.scratch.invalidation_epoch_marks,
            &mut self.scratch.dirty_seed_scratch,
        );
        self.execute_bucket_restyle(
            &get_elem,
            sheet,
            env,
            &media_mask,
            metrics,
            arena,
            buf,
            false,
            0,
        )
    }

    pub fn restyle_mutations_into<'a, E, F>(
        &mut self,
        mutations: &[DomMutation],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.restyle_mutations_with_metrics_into(
            mutations,
            get_elem,
            sheet,
            env,
            &NoopFontMetrics,
            arena,
            buf,
        )
    }

    #[expect(clippy::too_many_arguments)]
    pub fn restyle_mutations_with_metrics_into<'a, E, F>(
        &mut self,
        mutations: &[DomMutation],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.diagnostics.clear();
        for mutation in mutations {
            validate_node_id(mutation_node_id(mutation))?;
        }
        self.scratch.begin_restyle_buffer(buf);
        let media_mask = sheet.active_media_mask(env);
        let all_custom_only = !mutations.is_empty()
            && mutations
                .iter()
                .all(|m| matches!(m, DomMutation::CustomVarOnly { .. }));

        collect_mutations_closure_with_scratch(
            sheet,
            arena.handle_count(),
            mutations,
            |id| get_elem(id).map(|(e, _)| e),
            &mut self.scratch.dirty_seed_scratch,
            &mut self.scratch.invalidation_epoch_marks,
        );

        self.execute_bucket_restyle(
            &get_elem,
            sheet,
            env,
            &media_mask,
            metrics,
            arena,
            buf,
            all_custom_only,
            0,
        )
    }

    pub fn restyle_containers_into<'a, E, F>(
        &mut self,
        changed_containers: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.restyle_containers_with_metrics_into(
            changed_containers,
            get_elem,
            sheet,
            env,
            &NoopFontMetrics,
            arena,
            buf,
        )
    }

    #[expect(clippy::too_many_arguments)]
    pub fn restyle_containers_with_metrics_into<'a, E, F>(
        &mut self,
        changed_containers: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        metrics: &dyn FontMetricsProvider,
        arena: &mut StyleArena,
        buf: &mut RestyleBuffer,
    ) -> Result<RestyleSummary, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        self.diagnostics.clear();
        for &cid in changed_containers {
            validate_node_id(cid)?;
        }
        self.scratch.begin_restyle_buffer(buf);
        let media_mask = sheet.active_media_mask(env);
        let mut total_summary = RestyleSummary::default();

        enqueue_container_descendants(
            changed_containers,
            &get_elem,
            &mut self.scratch.invalidation_epoch_marks,
            &mut self.scratch.dirty_seed_scratch,
        );

        let mut pass = 0usize;
        while !self.scratch.dirty_seed_scratch.is_empty() && pass < MAX_CONTAINER_PASSES {
            pass += 1;
            let pass_sum = self.execute_bucket_restyle(
                &get_elem,
                sheet,
                env,
                &media_mask,
                metrics,
                arena,
                buf,
                false,
                pass,
            )?;
            total_summary.restyled_count = buf.nodes.len();
            total_summary.union_damage |= pass_sum.union_damage;
            total_summary.layout_damage = (total_summary.union_damage & crate::arena::DAMAGE_LAYOUT) != 0;
            total_summary.composite_only = total_summary.union_damage == crate::arena::DAMAGE_COMPOSITE;
            total_summary.container_reruns = pass;
            total_summary.compaction_recommended = pass_sum.compaction_recommended;

            if (pass_sum.union_damage & DAMAGE_CONTAINER) == 0 || pass >= MAX_CONTAINER_PASSES {
                break;
            }
            self.scratch.topo_chain.clear();
            for rn in &buf.nodes {
                if (rn.damage & DAMAGE_CONTAINER) != 0 {
                    self.scratch.topo_chain.push(rn.node_id);
                }
            }
            enqueue_container_descendants(
                &self.scratch.topo_chain,
                &get_elem,
                &mut self.scratch.invalidation_epoch_marks,
                &mut self.scratch.dirty_seed_scratch,
            );
        }
        Ok(total_summary)
    }

    pub fn restyle_dirty<'a, E, F>(
        &mut self,
        seeds: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
    ) -> Result<RestyleReport, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        let mut buf = RestyleBuffer::default();
        self.restyle_dirty_into(seeds, get_elem, sheet, env, arena, &mut buf)?;
        Ok(buffer_to_report(&buf))
    }

    pub fn restyle_mutations<'a, E, F>(
        &mut self,
        mutations: &[DomMutation],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
    ) -> Result<RestyleReport, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        let mut buf = RestyleBuffer::default();
        self.restyle_mutations_into(mutations, get_elem, sheet, env, arena, &mut buf)?;
        Ok(buffer_to_report(&buf))
    }

    pub fn restyle_containers<'a, E, F>(
        &mut self,
        changed_containers: &[usize],
        get_elem: F,
        sheet: &Stylesheet,
        env: &MediaEnv,
        arena: &mut StyleArena,
    ) -> Result<RestyleReport, CssError>
    where
        E: ElementView<'a>,
        F: Fn(usize) -> Option<(E, Option<usize>)>,
    {
        let mut buf = RestyleBuffer::default();
        self.restyle_containers_into(changed_containers, get_elem, sheet, env, arena, &mut buf)?;
        Ok(buffer_to_report(&buf))
    }
}

fn enqueue_container_descendants<'a, E, F>(
    container_roots: &[usize],
    get_elem: &F,
    epoch_marks: &mut Vec<u32>,
    dirty_out: &mut Vec<usize>,
) where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<(E, Option<usize>)>,
{
    dirty_out.clear();
    let epoch = next_epoch(epoch_marks);
    let mut steps = 0usize;
    for &cid in container_roots {
        if let Some((c_elem, _)) = get_elem(cid) {
            let mut child = c_elem.first_child();
            while let Some(ch) = child
                && steps < MAX_CONTAINER_SUBTREE_VISIT
            {
                steps += 1;
                push_unique_epoch(ch.node_id() as usize, epoch_marks, epoch, dirty_out);
                child = ch.next_sibling();
            }
        }
    }
    let mut idx = 0usize;
    while idx < dirty_out.len() && steps < MAX_CONTAINER_SUBTREE_VISIT {
        let nid = dirty_out[idx];
        idx += 1;
        if let Some((el, _)) = get_elem(nid) {
            let mut child = el.first_child();
            while let Some(ch) = child
                && steps < MAX_CONTAINER_SUBTREE_VISIT
            {
                steps += 1;
                push_unique_epoch(ch.node_id() as usize, epoch_marks, epoch, dirty_out);
                child = ch.next_sibling();
            }
        }
    }
}

fn buffer_to_report(buf: &RestyleBuffer) -> RestyleReport {
    let mut union = [0u64; 8];
    let mut nodes = Vec::with_capacity(buf.nodes.len());
    for rn in &buf.nodes {
        nodes.push(rn.node_id);
        for (dst, &src) in union.iter_mut().zip(rn.changed_mask.iter()) {
            *dst |= src;
        }
    }
    RestyleReport {
        changed_mask: union,
        restyled_nodes: nodes,
        layout_damage: has_layout_damage(&union),
    }
}
