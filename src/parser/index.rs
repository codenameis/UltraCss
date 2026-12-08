use crate::selector::{
    PseudoElement, Selector, SelectorPool, SimpleOp, is_host_local_atom,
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

    pub(crate) fn append_and_finalize(
        &mut self,
        pairs: &mut Vec<(u32, u32)>,
        atom_count: usize,
    ) {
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
    pub(super) before: StagingRuleGroup,
    pub(super) after: StagingRuleGroup,
    pub(super) structural: StagingRuleGroup,
    pub(super) decl_spans: Vec<(usize, usize)>,
    pub(super) decl_words: Vec<u32>,
}

pub(super) fn subject_pseudo_mask(sel: &Selector, pool: &SelectorPool) -> u16 {
    let Some(rightmost) = pool.iter_compounds(sel).next() else {
        return 0;
    };
    let mut mask = 0u16;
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
        if let SimpleOp::Is(inner) | SimpleOp::Where(inner) = p {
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
                SimpleOp::Is(v) | SimpleOp::Where(v) | SimpleOp::Not(v) | SimpleOp::Has(v) => {
                    for inner in v {
                        collect_attr_atoms(inner, pool, out);
                    }
                }
                _ => {}
            }
        }
    }
}

#[inline]
pub(super) fn group_for_pseudo(
    pe: PseudoElement,
    staging: &mut StagingBuckets,
) -> &mut StagingRuleGroup {
    match pe {
        PseudoElement::None => &mut staging.normal,
        PseudoElement::Before => &mut staging.before,
        PseudoElement::After => &mut staging.after,
    }
}
