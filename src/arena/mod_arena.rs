use crate::calc::CalcContext;
use crate::color::Rgba8;
use crate::i18n::FontMetrics;
use crate::mem_report::{MemoryBreakdown, vec_bytes};
use crate::registry::{
    FLAG_INHERITED, GrammarId, PROP_BOX_SHADOW, PropertyId, SG_COLD_BASE, SG_COLD_INH_SUBARENA,
    SG_HOT_INH_BITFIELD, SG_HOT_INH_I18N, SG_HOT_INH_SCALAR, SG_HOT_NON_INH_BITFIELD,
    SG_HOT_NON_INH_SCALAR, descriptor, initial_value_str,
};
use crate::selector::{PSEUDO_ELEMENT_SLOTS, PseudoElement};
use crate::values::serialize_computed_value_with_shadows;
use crate::values::{ComputedValue, ShadowLayer, parse_computed_value};

use super::cold::{
    ColdInherited, CustomEnvSpan, CustomVarPair, PseudoEntry, RuleTreeNode, hash_cold_inherited,
    hash_custom_pairs,
};
use super::gc::compact_live_impl;
use super::handle::NodeStyleHandle;
use super::hot::{HotInherited, HotNonInherited, hash_hot_inh, hash_hot_non_inh};
use super::index::{BucketIndex, hash_u32_slice, hash_u64_pair};
use super::style_ref::{ComputedStyleRef, ShadowSlice};

const DEFAULT_ROOT_FONT_PX: f32 = 16.0;

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<StyleArena>();
};

/// Sparse hash-consed style arena holding deduplicated Hot, Cold, CustomEnv, RuleTree, Shadow,
/// FontFamily, String, and pseudo-element records behind 12-byte [`NodeStyleHandle`]s.
#[derive(Clone, Debug)]
pub struct StyleArena {
    pub(crate) handles: Vec<NodeStyleHandle>,
    pub(crate) hot_inherited: Vec<HotInherited>,
    pub(crate) hot_non_inherited: Vec<HotNonInherited>,
    pub(crate) cold_inherited: Vec<ColdInherited>,
    pub(crate) cold_pool: Vec<u32>,
    pub(crate) cold_items: Vec<u32>,
    pub(crate) cold_records: [Vec<(u32, u16)>; 16],
    pub(crate) custom_vars: Vec<CustomVarPair>,
    pub(crate) custom_envs: Vec<CustomEnvSpan>,
    pub(crate) strings: Vec<u8>,
    pub(crate) string_spans: Vec<(u32, u16)>,
    pub(crate) font_family_items: Vec<u32>,
    pub(crate) font_family_spans: Vec<(u32, u16)>,
    pub(crate) shadow_layers: Vec<ShadowLayer>,
    pub(crate) shadow_spans: Vec<(u32, u16)>,
    pub(crate) length_pcts: Vec<(f32, f32)>,
    pub(crate) pseudo_pairs: Vec<(u32, u32)>,
    pub(crate) pseudo_nodes: [Vec<PseudoEntry>; PSEUDO_ELEMENT_SLOTS],
    pub(crate) pseudo_state_hi: Vec<u16>,
    pub(crate) rule_nodes: Vec<RuleTreeNode>,
    pub(crate) string_index: BucketIndex,
    pub(crate) inh_index: BucketIndex,
    pub(crate) non_inh_index: BucketIndex,
    pub(crate) cold_inh_index: BucketIndex,
    pub(crate) font_family_index: BucketIndex,
    pub(crate) custom_env_index: BucketIndex,
    pub(crate) pseudo_index: BucketIndex,
    pub(crate) shadow_index: BucketIndex,
    pub(crate) length_pct_index: BucketIndex,
    pub(crate) cold_pool_entries: Vec<(u16, u32, u8)>,
    pub(crate) cold_pool_index: BucketIndex,
    pub(crate) cold_indexes: [BucketIndex; 16],
    pub(crate) rule_node_index: BucketIndex,
    pub(crate) root_font_px: f32,
    pub(crate) root_metrics: FontMetrics,
}

#[inline]
pub(crate) fn hash_rule_node_key(parent: u32, rule_idx: u32, imp_pass: u8) -> u64 {
    let a = (u64::from(parent) << 32) | u64::from(rule_idx);
    hash_u64_pair(a, u64::from(imp_pass))
}

impl StyleArena {
    pub fn with_node_capacity(node_count: usize) -> Self {
        let mut arena = Self {
            handles: Vec::with_capacity(node_count),
            hot_inherited: Vec::with_capacity(16),
            hot_non_inherited: Vec::with_capacity(32),
            cold_inherited: Vec::with_capacity(2),
            cold_pool: Vec::new(),
            cold_items: Vec::new(),
            cold_records: Default::default(),
            custom_vars: Vec::new(),
            custom_envs: Vec::with_capacity(4),
            strings: Vec::new(),
            string_spans: Vec::new(),
            font_family_items: Vec::new(),
            font_family_spans: Vec::with_capacity(4),
            shadow_layers: Vec::new(),
            shadow_spans: Vec::new(),
            length_pcts: Vec::new(),
            pseudo_pairs: Vec::new(),
            pseudo_nodes: Default::default(),
            pseudo_state_hi: Vec::new(),
            rule_nodes: Vec::with_capacity(32),
            string_index: BucketIndex::default(),
            inh_index: BucketIndex::default(),
            non_inh_index: BucketIndex::default(),
            cold_inh_index: BucketIndex::default(),
            font_family_index: BucketIndex::default(),
            custom_env_index: BucketIndex::default(),
            pseudo_index: BucketIndex::default(),
            shadow_index: BucketIndex::default(),
            length_pct_index: BucketIndex::default(),
            cold_pool_entries: Vec::new(),
            cold_pool_index: BucketIndex::default(),
            cold_indexes: Default::default(),
            rule_node_index: BucketIndex::default(),
            root_font_px: DEFAULT_ROOT_FONT_PX,
            root_metrics: FontMetrics::default(),
        };

        let def_inh = HotInherited::default();
        arena.inh_index.push(hash_hot_inh(&def_inh), 0);
        arena.hot_inherited.push(def_inh);

        let def_non_inh = HotNonInherited::default();
        arena.non_inh_index.push(hash_hot_non_inh(&def_non_inh), 0);
        arena.hot_non_inherited.push(def_non_inh);

        let def_cold_inh = ColdInherited::default();
        arena
            .cold_inh_index
            .push(hash_cold_inherited(&def_cold_inh), 0);
        arena.cold_inherited.push(def_cold_inh);

        arena.custom_env_index.push(hash_custom_pairs(&[]), 0);
        arena.custom_envs.push(CustomEnvSpan::default());

        arena.font_family_index.push(hash_u32_slice(&[]), 0);
        arena.font_family_spans.push((0, 0));

        arena.rule_nodes.push(RuleTreeNode {
            static_non_inh_id: 0,
            ..RuleTreeNode::default()
        });

        let _ = arena.intern_string("");
        arena
    }

    #[inline]
    pub fn initial_non_inherited(&self) -> HotNonInherited {
        self.hot_non_inherited.first().copied().unwrap_or_default()
    }

    #[inline]
    pub fn initial_cold_inherited(&self) -> ColdInherited {
        self.cold_inherited.first().copied().unwrap_or_default()
    }

    #[inline]
    pub fn handles(&self) -> &[NodeStyleHandle] {
        &self.handles
    }

    #[inline]
    pub fn handle_count(&self) -> usize {
        self.handles.len()
    }

    #[inline]
    pub fn push_handle(&mut self, handle: NodeStyleHandle) -> usize {
        let idx = self.handles.len();
        self.handles.push(handle);
        idx
    }

    #[inline]
    pub fn hot_inherited_count(&self) -> usize {
        self.hot_inherited.len()
    }

    #[inline]
    pub fn hot_non_inherited_count(&self) -> usize {
        self.hot_non_inherited.len()
    }

    #[inline]
    pub fn cold_inherited_count(&self) -> usize {
        self.cold_inherited.len()
    }

    #[inline]
    pub fn get_cold_inherited(&self, cold_inh_id: u16) -> &ColdInherited {
        self.cold_inherited
            .get(cold_inh_id as usize)
            .unwrap_or(&self.cold_inherited[0])
    }

    fn intern_pseudo_pair(&mut self, inh_id: u32, non_inh_id: u32) -> u32 {
        let h = hash_u64_pair(u64::from(inh_id), u64::from(non_inh_id));
        if let Some(hit) = self.pseudo_index.find(h, |idx| {
            self.pseudo_pairs.get(idx as usize) == Some(&(inh_id, non_inh_id))
        }) {
            return hit;
        }
        let id = self.pseudo_pairs.len() as u32;
        self.pseudo_pairs.push((inh_id, non_inh_id));
        self.pseudo_index.push(h, id);
        id
    }

    #[inline]
    pub fn node_pseudo_state(&self, node_id: usize) -> u32 {
        let lo = self
            .handles
            .get(node_id)
            .map_or(0, |h| u32::from(h.pseudo_state()));
        let hi = self.pseudo_state_hi.get(node_id).copied().unwrap_or(0);
        lo | (u32::from(hi) << 16)
    }

    pub(crate) fn set_node_pseudo_state_hi(&mut self, node_id: usize, hi: u16) {
        if hi == 0 && self.pseudo_state_hi.is_empty() {
            return;
        }
        if node_id >= self.pseudo_state_hi.len() {
            if hi == 0 {
                return;
            }
            self.pseudo_state_hi
                .resize(self.handles.len().max(node_id + 1), 0);
        }
        self.pseudo_state_hi[node_id] = hi;
    }

    pub(crate) fn push_pseudo_unsorted(
        &mut self,
        pseudo: PseudoElement,
        node_id: u32,
        inh_id: u32,
        non_inh_id: u32,
    ) {
        let Some(slot) = pseudo.slot_index() else {
            return;
        };
        let pair_idx = self.intern_pseudo_pair(inh_id, non_inh_id);
        self.pseudo_nodes[slot].push(PseudoEntry { node_id, pair_idx });
    }

    pub(crate) fn sort_pseudos(&mut self) {
        for list in &mut self.pseudo_nodes {
            list.sort_unstable_by_key(|e| e.node_id);
            list.dedup_by_key(|e| e.node_id);
            list.shrink_to_fit();
        }
        self.hot_inherited.shrink_to_fit();
        self.hot_non_inherited.shrink_to_fit();
        self.cold_inherited.shrink_to_fit();
        self.cold_pool.shrink_to_fit();
        self.cold_items.shrink_to_fit();
        self.cold_pool_entries.shrink_to_fit();
        self.rule_nodes.shrink_to_fit();
        self.strings.shrink_to_fit();
        self.string_spans.shrink_to_fit();
        self.custom_vars.shrink_to_fit();
        self.custom_envs.shrink_to_fit();
        self.font_family_items.shrink_to_fit();
        self.font_family_spans.shrink_to_fit();
        self.shadow_layers.shrink_to_fit();
        self.shadow_spans.shrink_to_fit();
        self.length_pcts.shrink_to_fit();
        self.pseudo_pairs.shrink_to_fit();
        for rec in &mut self.cold_records {
            rec.shrink_to_fit();
        }
        for idx in &mut self.cold_indexes {
            idx.shrink_to_fit();
        }
        self.shrink_indexes();
    }

    pub(crate) fn record_pseudo(
        &mut self,
        pseudo: PseudoElement,
        node_id: u32,
        inh_id: u32,
        non_inh_id: u32,
    ) {
        let Some(slot) = pseudo.slot_index() else {
            return;
        };
        let pair_idx = self.intern_pseudo_pair(inh_id, non_inh_id);
        let entry = PseudoEntry { node_id, pair_idx };
        let target = &mut self.pseudo_nodes[slot];
        match target.binary_search_by_key(&node_id, |e| e.node_id) {
            Ok(pos) => target[pos] = entry,
            Err(pos) => target.insert(pos, entry),
        }
    }

    pub(crate) fn remove_pseudo(&mut self, pseudo: PseudoElement, node_id: u32) {
        let Some(slot) = pseudo.slot_index() else {
            return;
        };
        let target = &mut self.pseudo_nodes[slot];
        if let Ok(pos) = target.binary_search_by_key(&node_id, |e| e.node_id) {
            target.remove(pos);
        }
    }

    #[inline]
    pub fn pseudo_style(&self, pseudo: PseudoElement, node_id: u32) -> Option<(u32, u32)> {
        let slot = pseudo.slot_index()?;
        let list = &self.pseudo_nodes[slot];
        let pos = list.binary_search_by_key(&node_id, |e| e.node_id).ok()?;
        let pair_idx = list.get(pos)?.pair_idx as usize;
        self.pseudo_pairs.get(pair_idx).copied()
    }

    #[inline]
    pub fn computed_pseudo_style(
        &self,
        node_id: usize,
        pseudo: PseudoElement,
    ) -> Option<ComputedStyleRef<'_>> {
        let handle = *self.handles.get(node_id)?;
        let (pi, pni) = self.pseudo_style(pseudo, node_id as u32)?;
        let p_handle = handle.with_ids(pi, pni).ok()?;
        Some(ComputedStyleRef {
            arena: self,
            node_id: None,
            inherited_id: pi,
            non_inherited_id: pni,
            handle: p_handle,
            pseudo_state_hi: (self.node_pseudo_state(node_id) >> 16) as u16,
        })
    }

    #[inline]
    pub fn computed_style(&self, node_id: usize) -> Option<ComputedStyleRef<'_>> {
        let handle = *self.handles.get(node_id)?;
        Some(ComputedStyleRef {
            arena: self,
            node_id: Some(node_id),
            inherited_id: handle.inherited_id(),
            non_inherited_id: handle.non_inherited_id(),
            handle,
            pseudo_state_hi: (self.node_pseudo_state(node_id) >> 16) as u16,
        })
    }

    pub fn get_computed_value(&self, node_id: usize, pid: PropertyId) -> ComputedValue {
        let Some(&handle) = self.handles.get(node_id) else {
            return ComputedValue::Auto;
        };
        self.get_computed_for_pair(handle.inherited_id(), handle.non_inherited_id(), pid)
    }

    pub fn get_computed_for_pair(
        &self,
        inh_id: u32,
        non_inh_id: u32,
        pid: PropertyId,
    ) -> ComputedValue {
        let Some(desc) = descriptor(pid) else {
            return ComputedValue::Auto;
        };
        match desc.storage_group {
            SG_HOT_INH_BITFIELD | SG_HOT_INH_I18N => {
                let Some(rec) = self.hot_inherited.get(inh_id as usize) else {
                    return ComputedValue::Keyword(0);
                };
                ComputedValue::Keyword(rec.get_keyword(desc))
            }
            SG_HOT_NON_INH_BITFIELD => {
                let Some(rec) = self.hot_non_inherited.get(non_inh_id as usize) else {
                    return ComputedValue::Keyword(0);
                };
                ComputedValue::Keyword(rec.get_keyword(desc))
            }
            SG_HOT_INH_SCALAR => self
                .hot_inherited
                .get(inh_id as usize)
                .and_then(|rec| self.get_inh_scalar(rec, desc.bit_width as usize))
                .unwrap_or(ComputedValue::Auto),
            SG_HOT_NON_INH_SCALAR => self
                .hot_non_inherited
                .get(non_inh_id as usize)
                .and_then(|rec| self.get_non_inh_scalar(rec, desc.bit_width as usize))
                .unwrap_or(ComputedValue::Auto),
            SG_COLD_INH_SUBARENA => {
                let cid = self
                    .hot_inherited
                    .get(inh_id as usize)
                    .map_or(0, |r| r.cold_inh_id);
                self.get_cold_inherited(cid)
                    .get_slot(desc.bit_offset as usize)
                    .unwrap_or(ComputedValue::Normal)
            }
            sg => {
                let group = sg.saturating_sub(SG_COLD_BASE) as usize;
                let (mask, off) = if (desc.flags & FLAG_INHERITED) != 0 {
                    self.hot_inherited
                        .get(inh_id as usize)
                        .map_or((0, 0), |r| (r.cold_active_mask, r.cold_pool_offset))
                } else {
                    self.hot_non_inherited
                        .get(non_inh_id as usize)
                        .map_or((0, 0), |r| (r.cold_active_mask, r.cold_pool_offset))
                };
                if let Some(cv) = self.read_cold_value(mask, off, group, desc.bit_offset) {
                    return cv;
                }
                let init_str = initial_value_str(pid);
                if matches!(GrammarId::from_u8(desc.grammar_id), GrammarId::Keyword) {
                    ComputedValue::Keyword(0)
                } else {
                    parse_computed_value(
                        desc,
                        init_str,
                        &CalcContext::default(),
                        Rgba8::BLACK,
                        &mut |_| 0,
                    )
                    .unwrap_or(ComputedValue::NoneVal)
                }
            }
        }
    }

    pub fn format_computed_css_text(&self, node_id: usize, pid: PropertyId, out: &mut String) {
        out.clear();
        let Some(desc) = descriptor(pid) else {
            return;
        };
        let cv = self.get_computed_value(node_id, pid);
        serialize_computed_value_with_shadows(
            desc,
            cv,
            |tid| self.get_string(tid),
            |sid| self.get_shadow_list(sid),
            out,
        );
    }

    #[inline]
    pub fn box_shadow_slice(&self, non_inh_id: u32) -> ShadowSlice<'_> {
        let Some(rec) = self.hot_non_inherited.get(non_inh_id as usize) else {
            return ShadowSlice::Empty;
        };
        let Some(desc) = descriptor(PROP_BOX_SHADOW) else {
            return ShadowSlice::Empty;
        };
        let Some(group) = desc.storage_group.checked_sub(SG_COLD_BASE) else {
            return ShadowSlice::Empty;
        };
        match self.read_cold_value(
            rec.cold_active_mask,
            rec.cold_pool_offset,
            group as usize,
            desc.bit_offset,
        ) {
            Some(ComputedValue::Shadow(layer)) => ShadowSlice::Single(layer),
            Some(ComputedValue::ShadowList(id)) => {
                let s = self.get_shadow_list(id);
                if s.is_empty() {
                    ShadowSlice::Empty
                } else {
                    ShadowSlice::Multi(s)
                }
            }
            _ => ShadowSlice::Empty,
        }
    }

    #[inline]
    pub fn box_shadow(&self, non_inh_id: u32) -> Option<ShadowLayer> {
        let rec = self.hot_non_inherited.get(non_inh_id as usize)?;
        let desc = descriptor(PROP_BOX_SHADOW)?;
        let group = desc.storage_group.checked_sub(SG_COLD_BASE)? as usize;
        match self.read_cold_value(
            rec.cold_active_mask,
            rec.cold_pool_offset,
            group,
            desc.bit_offset,
        )? {
            ComputedValue::Shadow(layer) => Some(layer),
            ComputedValue::ShadowList(id) => self.get_shadow_list(id).first().copied(),
            ComputedValue::InternedText(tid) => {
                crate::values::parse_shadow_layer(self.get_string(tid), &CalcContext::default())
            }
            _ => None,
        }
    }

    pub fn box_shadow_layers(&self, non_inh_id: u32) -> ShadowSlice<'_> {
        self.box_shadow_slice(non_inh_id)
    }

    pub fn compact_live(&mut self) {
        compact_live_impl(self);
    }

    pub(crate) fn shrink_indexes(&mut self) {
        self.string_index.shrink_to_fit();
        self.inh_index.shrink_to_fit();
        self.non_inh_index.shrink_to_fit();
        self.cold_inh_index.shrink_to_fit();
        self.font_family_index.shrink_to_fit();
        self.custom_env_index.shrink_to_fit();
        self.pseudo_index.shrink_to_fit();
        self.shadow_index.shrink_to_fit();
        self.length_pct_index.shrink_to_fit();
        self.cold_pool_index.shrink_to_fit();
        self.rule_node_index.shrink_to_fit();
    }

    /// Returns a named breakdown of heap bytes allocated across every storage and index field.
    pub fn memory_breakdown(&self) -> MemoryBreakdown {
        let cold_records_bytes: usize = self.cold_records.iter().map(vec_bytes).sum();
        let pseudo_nodes_bytes: usize = self.pseudo_nodes.iter().map(vec_bytes).sum();
        let cold_indexes_bytes: usize = self.cold_indexes.iter().map(BucketIndex::heap_bytes).sum();

        MemoryBreakdown {
            entries: vec![
                ("handles", vec_bytes(&self.handles)),
                ("hot_inherited", vec_bytes(&self.hot_inherited)),
                ("hot_non_inherited", vec_bytes(&self.hot_non_inherited)),
                ("cold_inherited", vec_bytes(&self.cold_inherited)),
                ("cold_pool", vec_bytes(&self.cold_pool)),
                ("cold_items", vec_bytes(&self.cold_items)),
                ("cold_records", cold_records_bytes),
                ("custom_vars", vec_bytes(&self.custom_vars)),
                ("custom_envs", vec_bytes(&self.custom_envs)),
                ("strings", vec_bytes(&self.strings)),
                ("string_spans", vec_bytes(&self.string_spans)),
                ("font_family_items", vec_bytes(&self.font_family_items)),
                ("font_family_spans", vec_bytes(&self.font_family_spans)),
                ("shadow_layers", vec_bytes(&self.shadow_layers)),
                ("shadow_spans", vec_bytes(&self.shadow_spans)),
                ("length_pcts", vec_bytes(&self.length_pcts)),
                ("pseudo_pairs", vec_bytes(&self.pseudo_pairs)),
                ("pseudo_nodes", pseudo_nodes_bytes),
                ("pseudo_state_hi", vec_bytes(&self.pseudo_state_hi)),
                ("rule_nodes", vec_bytes(&self.rule_nodes)),
                ("string_index", self.string_index.heap_bytes()),
                ("inh_index", self.inh_index.heap_bytes()),
                ("non_inh_index", self.non_inh_index.heap_bytes()),
                ("cold_inh_index", self.cold_inh_index.heap_bytes()),
                ("font_family_index", self.font_family_index.heap_bytes()),
                ("custom_env_index", self.custom_env_index.heap_bytes()),
                ("pseudo_index", self.pseudo_index.heap_bytes()),
                ("shadow_index", self.shadow_index.heap_bytes()),
                ("length_pct_index", self.length_pct_index.heap_bytes()),
                ("cold_pool_entries", vec_bytes(&self.cold_pool_entries)),
                ("cold_pool_index", self.cold_pool_index.heap_bytes()),
                ("cold_indexes", cold_indexes_bytes),
                ("rule_node_index", self.rule_node_index.heap_bytes()),
            ],
        }
    }

    /// Returns the total heap bytes allocated by this [`StyleArena`].
    pub fn heap_bytes(&self) -> usize {
        self.memory_breakdown().total()
    }
}
