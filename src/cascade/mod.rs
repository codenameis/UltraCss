mod ancestor_chain;
mod apply;
mod apply_pass;
mod apply_values;
pub mod container;
pub(crate) mod container_index;
mod diff;
mod engine;
mod pending;
mod registered;
mod resolve;
mod rule_tree;
mod scope;
mod structural;

use self::container::ContainerCtx;
use crate::arena::{ColdInherited, CustomVarPair};
use crate::bytecode::DeclarationPool;
use crate::invalidation::MAX_INVALIDATION_DEPTH;
use crate::parser::CustomDecl;
use crate::registry::PropertyId;
use crate::selector::CascadeOrigin;
use crate::tokenizer::Token;
use crate::values::ComputedValue;

use ancestor_chain::{AncestorChainTable, SharingCache};

pub use crate::invalidation::RestyleReport;
pub use diff::{has_layout_damage, prop_causes_layout};
pub use engine::StyleEngine;

pub(crate) const INLINE_RULE_IDX: u32 = u32::MAX;
pub(crate) const DEFAULT_FONT_SIZE_PX: f32 = 16.0;

/// Single restyled node entry emitted into caller-reused [`RestyleBuffer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestyledNode {
    pub node_id: usize,
    pub damage: u8,
    pub changed_mask: [u64; 8],
}

/// Zero-allocation caller-owned output buffer populated by `restyle_*_into`.
#[derive(Clone, Debug, Default)]
pub struct RestyleBuffer {
    pub nodes: Vec<RestyledNode>,
}

impl RestyleBuffer {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    #[inline]
    pub fn nodes(&self) -> &[RestyledNode] {
        &self.nodes
    }
}

/// Summary metrics returned alongside populated [`RestyleBuffer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestyleSummary {
    pub restyled_count: usize,
    pub union_damage: u8,
    pub layout_damage: bool,
    pub composite_only: bool,
    pub container_reruns: usize,
}

/// Statistics gathered across cascade runs for performance telemetry.
#[derive(Clone, Copy, Debug, Default)]
pub struct CascadeStats {
    pub nodes_styled: u64,
    pub style_sharing_hits: u64,
    pub style_sharing_misses: u64,
    pub bloom_rejected_candidates: u64,
    pub rules_matched: u64,
}

impl CascadeStats {
    pub fn sharing_hit_rate(&self) -> f64 {
        let total = self.style_sharing_hits + self.style_sharing_misses;
        if total == 0 {
            0.0
        } else {
            self.style_sharing_hits as f64 / total as f64
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CascadeRuleEntry {
    pub key: u64,
    pub rule_idx: u32,
    pub imp_pass: bool,
    pub origin: CascadeOrigin,
    pub layer_order: u16,
    pub is_inline: bool,
    pub scope_proximity: u16,
}

#[derive(Clone, Copy)]
pub(crate) enum RevertScope {
    Origin(CascadeOrigin),
    Layer {
        origin: CascadeOrigin,
        layer_order: u16,
        is_inline: bool,
    },
}

/// Reusable scratch buffers keeping per-node and steady-state incremental restyle allocations at zero.
pub struct CascadeScratch {
    pub(crate) matched_indices: Vec<u32>,
    pub(crate) ordered_rules: Vec<CascadeRuleEntry>,
    pub(crate) pseudo_indices: Vec<u32>,
    pub(crate) struct_indices: Vec<u32>,
    pub(crate) rule_instr_offs: Vec<usize>,
    pub(crate) var_buf_a: String,
    pub(crate) var_stack: Vec<u32>,
    pub(crate) custom_pairs: Vec<CustomVarPair>,
    pub(crate) custom_history: Vec<(u32, CascadeOrigin, u16, bool, Option<u32>)>,
    pub(crate) inline_pool: DeclarationPool,
    pub(crate) inline_customs: Vec<CustomDecl>,
    pub(crate) inline_named_raw: Vec<(u32, u16, u32, u16, bool)>,
    pub(crate) inline_toks: Vec<Token>,
    pub(crate) reverts: Vec<(u16, RevertScope)>,
    pub(crate) dirty_seed_scratch: Vec<usize>,
    pub(crate) invalidation_epoch_marks: Vec<u32>,
    pub(crate) restyle_epoch_marks: Vec<u32>,
    pub(crate) restyle_epoch: u32,
    pub(crate) topo_chain: Vec<usize>,
    pub(crate) depth_buckets: [Vec<usize>; MAX_INVALIDATION_DEPTH],
    pub(crate) overflow_depth_buf: Vec<(usize, usize)>,
    pub(crate) container_ancestors_buf: Vec<(ContainerCtx, u32, u32)>,
    pub(crate) chain_table: AncestorChainTable,
    pub(crate) sharing_cache: SharingCache,
    pub(crate) cold_inh_builder: ColdInherited,
    pub(crate) cold_inh: [Vec<(u16, ComputedValue)>; 16],
    pub(crate) cold_non_inh: [Vec<(u16, ComputedValue)>; 16],
    pub(crate) diff_cold_prev: Vec<(u16, ComputedValue)>,
    pub(crate) diff_cold_next: Vec<(u16, ComputedValue)>,
    pub(crate) pending_expanded_pool: DeclarationPool,
    pub(crate) pending_cache: Vec<pending::PendingCacheEntry>,
    pub(crate) deferred_reg_vars: Vec<(u32, u32)>,
    pub(crate) reg_snapshot: Vec<CustomVarPair>,
    pub(crate) reg_worklist: Vec<(usize, u32, bool)>,
    pub(crate) reg_deferred_flags: Vec<(u32, u32)>,
    pub(crate) container_index_sheet: u64,
    pub(crate) container_index_gen: u64,
    pub(crate) container_index: container_index::ContainerIntervalIndex,
}

const EMPTY_BUCKET: Vec<usize> = Vec::new();

impl Default for CascadeScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl CascadeScratch {
    pub fn new() -> Self {
        Self {
            matched_indices: Vec::with_capacity(64),
            ordered_rules: Vec::with_capacity(64),
            pseudo_indices: Vec::with_capacity(16),
            struct_indices: Vec::with_capacity(16),
            rule_instr_offs: Vec::with_capacity(32),
            var_buf_a: String::with_capacity(256),
            var_stack: Vec::with_capacity(16),
            custom_pairs: Vec::with_capacity(64),
            custom_history: Vec::with_capacity(16),
            inline_pool: DeclarationPool::new(),
            inline_customs: Vec::new(),
            inline_named_raw: Vec::new(),
            inline_toks: Vec::new(),
            reverts: Vec::new(),
            dirty_seed_scratch: Vec::new(),
            invalidation_epoch_marks: Vec::new(),
            restyle_epoch_marks: Vec::new(),
            restyle_epoch: 0,
            topo_chain: Vec::with_capacity(64),
            depth_buckets: [EMPTY_BUCKET; MAX_INVALIDATION_DEPTH],
            overflow_depth_buf: Vec::new(),
            container_ancestors_buf: Vec::new(),
            chain_table: AncestorChainTable::default(),
            sharing_cache: SharingCache::default(),
            cold_inh_builder: ColdInherited::default(),
            cold_inh: Default::default(),
            cold_non_inh: Default::default(),
            diff_cold_prev: Vec::with_capacity(8),
            diff_cold_next: Vec::with_capacity(8),
            pending_expanded_pool: DeclarationPool::new(),
            pending_cache: Vec::new(),
            deferred_reg_vars: Vec::new(),
            reg_snapshot: Vec::new(),
            reg_worklist: Vec::new(),
            reg_deferred_flags: Vec::new(),
            container_index_sheet: 0,
            container_index_gen: 0,
            container_index: container_index::ContainerIntervalIndex::default(),
        }
    }

    pub(crate) fn ensure_container_index(
        &mut self,
        sheet: &crate::parser::Stylesheet,
    ) -> &container_index::ContainerIntervalIndex {
        if self.container_index_sheet != sheet.sheet_id
            || self.container_index_gen != sheet.container_gen
        {
            self.container_index =
                container_index::ContainerIntervalIndex::build(&sheet.container_rules);
            self.container_index_sheet = sheet.sheet_id;
            self.container_index_gen = sheet.container_gen;
        }
        &self.container_index
    }

    pub(crate) fn clear_cold(&mut self) {
        for v in &mut self.cold_inh {
            v.clear();
        }
        for v in &mut self.cold_non_inh {
            v.clear();
        }
    }

    pub(crate) fn clear_inline(&mut self) {
        self.inline_pool.clear();
        self.inline_customs.clear();
        self.inline_named_raw.clear();
    }

    pub(crate) fn clear_depth_buckets(&mut self) {
        for b in &mut self.depth_buckets {
            b.clear();
        }
    }
}

pub(crate) fn set_mask_bit(mask: &mut [u64; 8], pid: PropertyId) {
    let idx = pid.0 as usize;
    let w = idx / 64;
    if let Some(slot) = mask.get_mut(w) {
        *slot |= 1u64 << (idx % 64);
    }
}
