use super::decls::finalize_rule_decls_winner_first;
use super::{CssRule, HEADER_NONE_IDX, RULE_FLAG_HAS_CUSTOM_PROPS, RuleFastHeader, Stylesheet};
use crate::bytecode::DeclBlock;
use crate::error::CssError;
use crate::mem_report::vec_bytes;
use crate::selector::{
    CascadeOrigin, PSEUDO_ELEMENT_SLOTS, PseudoElement, Selector, SelectorPool, SimpleOp,
    is_host_local_atom, pack_cascade_key_with_origin,
};

/// Immutable Compressed Sparse Row (CSR) lookup table keyed by `atom_id` (`u32`).
#[derive(Clone, Debug, Default)]
pub struct CsrIndex {
    pub(crate) offsets: Vec<u32>,
    pub(crate) values: Vec<u32>,
}

impl CsrIndex {
    #[inline]
    pub fn get(&self, atom: u32) -> &[u32] {
        if is_host_local_atom(atom) {
            return &[];
        }
        let idx = atom as usize;
        let Some(&start) = self.offsets.get(idx) else {
            return &[];
        };
        let Some(&end) = self.offsets.get(idx + 1) else {
            return &[];
        };
        self.values.get(start as usize..end as usize).unwrap_or(&[])
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    #[inline]
    pub(crate) fn heap_bytes(&self) -> usize {
        vec_bytes(&self.offsets).saturating_add(vec_bytes(&self.values))
    }

    pub(crate) fn append_and_finalize(&mut self, pairs: &mut Vec<(u32, u32)>, atom_count: usize) {
        if pairs.is_empty() {
            return;
        }
        let mut max_atom = atom_count;
        for &(a, _) in pairs.iter() {
            if !is_host_local_atom(a) {
                max_atom = max_atom.max(a as usize + 1);
            }
        }
        if !self.offsets.is_empty() {
            max_atom = max_atom.max(self.offsets.len() - 1);
        }
        let mut counts = vec![0u32; max_atom];
        if self.offsets.len() >= 2 {
            let old_atoms = self.offsets.len() - 1;
            for (atom_idx, count) in counts.iter_mut().take(old_atoms).enumerate() {
                *count = self.offsets[atom_idx + 1].saturating_sub(self.offsets[atom_idx]);
            }
        }
        for &(atom, _) in pairs.iter() {
            if !is_host_local_atom(atom)
                && let Some(c) = counts.get_mut(atom as usize)
            {
                *c = c.saturating_add(1);
            }
        }

        let mut offsets = vec![0u32; max_atom + 1];
        let mut total = 0u32;
        for (idx, &cnt) in counts.iter().enumerate() {
            offsets[idx] = total;
            total = total.saturating_add(cnt);
        }
        offsets[max_atom] = total;

        let mut cursor = offsets[..max_atom].to_vec();
        let mut values = vec![0u32; total as usize];
        if self.offsets.len() >= 2 {
            let old_atoms = self.offsets.len() - 1;
            for atom_idx in 0..old_atoms {
                let s = self.offsets[atom_idx] as usize;
                let e = self.offsets[atom_idx + 1] as usize;
                for &rule_idx in &self.values[s..e] {
                    let dst = cursor[atom_idx] as usize;
                    values[dst] = rule_idx;
                    cursor[atom_idx] += 1;
                }
            }
        }
        for &(atom, rule_idx) in pairs.iter() {
            if !is_host_local_atom(atom)
                && let Some(c) = cursor.get_mut(atom as usize)
            {
                values[*c as usize] = rule_idx;
                *c += 1;
            }
        }
        pairs.clear();
        self.offsets = offsets;
        self.values = values;
    }
}

#[derive(Clone, Copy)]
pub(super) struct CsrQueryKey<'a> {
    pub(super) id_atom: u32,
    pub(super) classes: &'a [u32],
    pub(super) tag_atom: u32,
}

#[inline]
pub(super) fn collect_from_csr_group(
    by_id: &CsrIndex,
    by_class: &CsrIndex,
    by_tag: &CsrIndex,
    universal: &[u32],
    key: CsrQueryKey<'_>,
    out: &mut Vec<u32>,
) {
    if key.id_atom != 0 {
        out.extend_from_slice(by_id.get(key.id_atom));
    }
    for &cls in key.classes {
        out.extend_from_slice(by_class.get(cls));
    }
    if key.tag_atom != 0 {
        out.extend_from_slice(by_tag.get(key.tag_atom));
    }
    out.extend_from_slice(universal);
}

#[derive(Default)]
pub(super) struct StagingRuleGroup {
    pub(super) id_pairs: Vec<(u32, u32)>,
    pub(super) class_pairs: Vec<(u32, u32)>,
    pub(super) tag_pairs: Vec<(u32, u32)>,
    pub(super) universal: Vec<u32>,
}

#[derive(Default)]
pub(super) struct StagingBuckets {
    pub(super) normal: StagingRuleGroup,
    pub(super) pseudos: [StagingRuleGroup; PSEUDO_ELEMENT_SLOTS],
    pub(super) structural: StagingRuleGroup,
    pub(super) decl_spans: Vec<(usize, usize)>,
    pub(super) decl_words: Vec<u32>,
}

pub(super) fn subject_pseudo_mask(sel: &Selector, pool: &SelectorPool) -> u32 {
    let Some(rightmost) = pool.iter_compounds(sel).next() else {
        return 0;
    };
    let mut mask = 0u32;
    for part in rightmost.iter_parts() {
        if let SimpleOp::PseudoFlag(flag) = part {
            mask |= flag;
        }
    }
    mask
}

pub(super) fn finalize_group(
    src: &mut StagingRuleGroup,
    atom_count: usize,
    by_id: &mut CsrIndex,
    by_class: &mut CsrIndex,
    by_tag: &mut CsrIndex,
    universal: &mut Vec<u32>,
) {
    by_id.append_and_finalize(&mut src.id_pairs, atom_count);
    by_class.append_and_finalize(&mut src.class_pairs, atom_count);
    by_tag.append_and_finalize(&mut src.tag_pairs, atom_count);
    universal.append(&mut src.universal);
}

pub(super) fn index_rule_into_group(
    rule_idx: u32,
    sel: &Selector,
    pool: &SelectorPool,
    group: &mut StagingRuleGroup,
) {
    let Some(rightmost) = pool.iter_compounds(sel).next() else {
        group.universal.push(rule_idx);
        return;
    };
    if let Some(id_atom) = rightmost.iter_parts().find_map(|p| match p {
        SimpleOp::Id(a) => Some(a),
        _ => None,
    }) {
        group.id_pairs.push((id_atom, rule_idx));
        return;
    }
    if let Some(cls_atom) = rightmost.iter_parts().find_map(|p| match p {
        SimpleOp::Class(a) => Some(a),
        _ => None,
    }) {
        group.class_pairs.push((cls_atom, rule_idx));
        return;
    }
    if let Some(tag_atom) = rightmost.iter_parts().find_map(|p| match p {
        SimpleOp::Tag(a) => Some(a),
        _ => None,
    }) {
        group.tag_pairs.push((tag_atom, rule_idx));
        return;
    }

    let mut branched = false;
    for p in rightmost.iter_parts() {
        if let SimpleOp::Is(inner)
        | SimpleOp::Where(inner)
        | SimpleOp::NthChildOf { list: inner, .. } = p
        {
            let mut branch_keys = Vec::new();
            let mut all_keyed = !inner.is_empty();
            for sub in inner {
                if !sub.valid {
                    continue;
                }
                let Some(rm) = pool.iter_compounds(sub).next() else {
                    all_keyed = false;
                    break;
                };
                if let Some(c) = rm.iter_parts().find_map(|sp| match sp {
                    SimpleOp::Class(a) => Some((1u8, a)),
                    SimpleOp::Id(a) => Some((0u8, a)),
                    SimpleOp::Tag(a) => Some((2u8, a)),
                    _ => None,
                }) {
                    branch_keys.push(c);
                } else {
                    all_keyed = false;
                    break;
                }
            }
            if all_keyed && !branch_keys.is_empty() {
                branch_keys.sort_unstable();
                branch_keys.dedup();
                for (kind, atom) in branch_keys {
                    match kind {
                        0 => group.id_pairs.push((atom, rule_idx)),
                        1 => group.class_pairs.push((atom, rule_idx)),
                        _ => group.tag_pairs.push((atom, rule_idx)),
                    }
                }
                branched = true;
                break;
            }
        }
    }
    if !branched {
        group.universal.push(rule_idx);
    }
}

pub(super) fn collect_attr_atoms(sel: &Selector, pool: &SelectorPool, out: &mut Vec<u32>) {
    for c in pool.iter_compounds(sel) {
        for p in c.iter_parts() {
            match p {
                SimpleOp::Attr { name, .. } => {
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
                SimpleOp::Is(v)
                | SimpleOp::Where(v)
                | SimpleOp::Not(v)
                | SimpleOp::Has(v)
                | SimpleOp::HostFn(v)
                | SimpleOp::NthChildOf { list: v, .. } => {
                    for inner in v {
                        collect_attr_atoms(inner, pool, out);
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PseudoRuleIndex {
    pub(crate) by_id: CsrIndex,
    pub(crate) by_class: CsrIndex,
    pub(crate) by_tag: CsrIndex,
    pub(crate) universal: Vec<u32>,
}

impl PseudoRuleIndex {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.by_id.is_empty()
            && self.by_class.is_empty()
            && self.by_tag.is_empty()
            && self.universal.is_empty()
    }

    #[inline]
    pub(crate) fn heap_bytes(&self) -> usize {
        self.by_id
            .heap_bytes()
            .saturating_add(self.by_class.heap_bytes())
            .saturating_add(self.by_tag.heap_bytes())
            .saturating_add(vec_bytes(&self.universal))
    }
}

#[inline]
pub(super) fn group_for_pseudo(
    pe: PseudoElement,
    staging: &mut StagingBuckets,
) -> &mut StagingRuleGroup {
    match pe.slot_index() {
        Some(slot) => &mut staging.pseudos[slot],
        None => &mut staging.normal,
    }
}

pub(super) fn finalize_pseudo_buckets(
    pseudos: &mut [StagingRuleGroup; PSEUDO_ELEMENT_SLOTS],
    atom_count: usize,
    dst: &mut [PseudoRuleIndex; PSEUDO_ELEMENT_SLOTS],
) {
    for (src, bucket) in pseudos.iter_mut().zip(dst.iter_mut()) {
        finalize_group(
            src,
            atom_count,
            &mut bucket.by_id,
            &mut bucket.by_class,
            &mut bucket.by_tag,
            &mut bucket.universal,
        );
    }
}

impl Stylesheet {
    #[expect(clippy::too_many_arguments)]
    pub(super) fn flush_qualified_decls(
        &mut self,
        selectors: &[Selector],
        has_valid_selector: bool,
        word_start: usize,
        custom_start: usize,
        origin: CascadeOrigin,
        layer_order: u16,
        media_idx: Option<u16>,
        container_idx: Option<u16>,
        scope_idx: Option<u16>,
        staging: &mut StagingBuckets,
    ) {
        if self.pool.words.len() == word_start && self.custom_decls.len() == custom_start {
            return;
        }
        let mut flags = 0u16;
        let (word_len, custom_len, normal_mask, imp_mask) = if has_valid_selector {
            let fin = finalize_rule_decls_winner_first(
                &mut self.pool,
                word_start,
                &mut self.custom_decls,
                custom_start,
                &mut flags,
                &mut staging.decl_spans,
                &mut staging.decl_words,
            );
            if fin.truncated {
                self.diagnostics.push(CssError::Syntax {
                    offset: 0,
                    reason: "rule declaration count exceeded u16 capacity",
                });
            }
            (fin.word_len, fin.custom_len, fin.normal_mask, fin.imp_mask)
        } else {
            self.pool.words.truncate(word_start);
            self.custom_decls.truncate(custom_start);
            (0, 0, [0u64; 8], [0u64; 8])
        };
        if custom_len > 0 {
            flags |= RULE_FLAG_HAS_CUSTOM_PROPS;
        }

        if (word_len > 0 || custom_len > 0) && has_valid_selector {
            let word_start_u32 = u32::try_from(word_start).unwrap_or(u32::MAX);
            let custom_start_u32 = u32::try_from(custom_start).unwrap_or(u32::MAX);
            let normal_mask_id = self.mask_table.intern(normal_mask);
            let imp_mask_id = self.mask_table.intern(imp_mask);
            for &sel in selectors {
                if !sel.valid {
                    continue;
                }
                let source_order = self.next_source_order;
                self.next_source_order = self.next_source_order.saturating_add(1);
                let rule_idx = u32::try_from(self.rules.len()).unwrap_or(u32::MAX);
                let spec = sel.specificity;
                let pe = sel.pseudo_element;
                let bloom_lo = sel.required_bloom as u64;
                let bloom_hi = (sel.required_bloom >> 64) as u64;
                let full_pseudo_mask = subject_pseudo_mask(&sel, &self.selector_pool);
                let pseudo_mask = (full_pseudo_mask & 0xFFFF) as u16;
                let pseudo_mask_hi = (full_pseudo_mask >> 16) as u16;
                collect_attr_atoms(&sel, &self.selector_pool, &mut self.attr_selector_atoms);
                self.rule_headers.push(RuleFastHeader {
                    bloom_lo,
                    pseudo_mask,
                    flags,
                    media_idx: media_idx.unwrap_or(HEADER_NONE_IDX),
                    container_idx: container_idx.unwrap_or(HEADER_NONE_IDX),
                });
                self.rule_pseudo_mask_hi.push(pseudo_mask_hi);
                self.rule_bloom_hi.push(bloom_hi);
                self.rule_mask_ids.push([normal_mask_id, imp_mask_id]);
                let rule = CssRule {
                    selector: sel,
                    decls: DeclBlock {
                        word_start: word_start_u32,
                        word_len,
                    },
                    custom_start: custom_start_u32,
                    custom_len,
                    origin,
                    layer_order,
                    source_order,
                    media_idx,
                    container_idx,
                    scope_idx,
                    flags,
                    cascade_normal_key: pack_cascade_key_with_origin(
                        false,
                        origin,
                        layer_order,
                        spec,
                        source_order,
                    ),
                    cascade_imp_key: pack_cascade_key_with_origin(
                        true,
                        origin,
                        layer_order,
                        spec,
                        source_order,
                    ),
                };
                self.index_rule(rule_idx, pe, &rule.selector, staging);
                if scope_idx.is_some() {
                    self.scoped_rule_indices.push(rule_idx);
                }
                self.rules.push(rule);
                self.rule_layer_nodes.push(layer_order);
            }
        }
    }

    fn index_rule(
        &mut self,
        rule_idx: u32,
        pe: PseudoElement,
        sel: &Selector,
        staging: &mut StagingBuckets,
    ) {
        self.invalidation.record_selector(sel, &self.selector_pool);
        if sel.uses_structural {
            index_rule_into_group(rule_idx, sel, &self.selector_pool, &mut staging.structural);
        }
        let group = group_for_pseudo(pe, staging);
        index_rule_into_group(rule_idx, sel, &self.selector_pool, group);
    }
}
