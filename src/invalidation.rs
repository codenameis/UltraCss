use crate::arena::StyleArena;
use crate::invalidation_map::{
    INV_DESC_ALL_MASK, INV_DESC_ATTR, INV_HAS_ANCESTOR, INV_HAS_ANCESTOR_PREV_ALL,
    INV_HAS_ANCESTOR_PREV_NEXT, INV_HAS_PREV_ALL, INV_HAS_PREV_NEXT, INV_SIB_NEXT_ALL_MASK,
    INV_SIB_NEXT_DESC, INV_SIB_SUBSEQ_ALL_MASK, INV_SIB_SUBSEQ_DESC,
};
pub use crate::invalidation_map::{InvalidationIndex, InvalidationMap};
use crate::parser::Stylesheet;
use crate::selector::ElementView;

pub(crate) const MAX_INVALIDATION_DEPTH: usize = 64;
const MAX_SIBLING_INVALIDATION: usize = 4096;

/// Granular DOM / style mutation passed to precision invalidation and `StyleEngine::restyle_mutations_into`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomMutation {
    ClassChanged { node: usize, class_atom: u32 },
    ClassDelta { node: usize, added: u32, removed: u32 },
    AttrChanged { node: usize, attr_atom: u32 },
    AttrDelta { node: usize, attr_atom: u32 },
    IdChanged { node: usize, id_atom: u32 },
    PseudoChanged { node: usize, flipped_mask: u16 },
    PseudoDelta { node: usize, old_mask: u16, new_mask: u16 },
    InlineStyleChanged { node: usize },
    InlineStyle { node: usize },
    CustomVarOnly { node: usize },
    TreeStructureChanged { node: usize },
    Children { parent: usize },
}

/// Summary returned by [`crate::cascade::StyleEngine::restyle_dirty`].
#[derive(Clone, Debug, Default)]
pub struct RestyleReport {
    pub changed_mask: [u64; 8],
    pub restyled_nodes: Vec<usize>,
    pub layout_damage: bool,
}

/// Precision dirty-closure computation keyed by explicit [`DomMutation`] events and per-atom [`InvalidationMap`].
pub fn collect_mutations_closure_with_scratch<'a, E, F>(
    sheet: &Stylesheet,
    _node_count: usize,
    mutations: &[DomMutation],
    get_elem: F,
    dirty_out: &mut Vec<usize>,
    visited_epoch: &mut Vec<u32>,
) where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<E>,
{
    dirty_out.clear();
    let epoch = next_epoch(visited_epoch);
    let inv = sheet.invalidation();

    for &mut_ev in mutations {
        match mut_ev {
            DomMutation::ClassChanged { node, class_atom } => {
                apply_atom_mutation(
                    node,
                    inv.atom_flags(class_atom),
                    inv.descendant_universal,
                    &get_elem,
                    visited_epoch,
                    epoch,
                    dirty_out,
                );
            }
            DomMutation::ClassDelta { node, added, removed } => {
                apply_atom_mutation(
                    node,
                    inv.atom_flags(added) | inv.atom_flags(removed),
                    inv.descendant_universal,
                    &get_elem,
                    visited_epoch,
                    epoch,
                    dirty_out,
                );
            }
            DomMutation::AttrChanged { node, attr_atom }
            | DomMutation::AttrDelta { node, attr_atom } => {
                let mut flags = inv.atom_flags(attr_atom);
                let attr_name = sheet.atoms.resolve(attr_atom);
                if (inv.descendant_lang && attr_name.eq_ignore_ascii_case("lang"))
                    || (inv.descendant_dir && attr_name.eq_ignore_ascii_case("dir"))
                {
                    flags |= INV_DESC_ATTR;
                }
                apply_atom_mutation(
                    node,
                    flags,
                    inv.descendant_universal,
                    &get_elem,
                    visited_epoch,
                    epoch,
                    dirty_out,
                );
            }
            DomMutation::IdChanged { node, id_atom } => {
                apply_atom_mutation(
                    node,
                    inv.atom_flags(id_atom),
                    inv.descendant_universal,
                    &get_elem,
                    visited_epoch,
                    epoch,
                    dirty_out,
                );
            }
            DomMutation::PseudoChanged { node, flipped_mask } => {
                apply_pseudo_mutation(node, flipped_mask, inv, &get_elem, visited_epoch, epoch, dirty_out);
            }
            DomMutation::PseudoDelta { node, old_mask, new_mask } => {
                apply_pseudo_mutation(
                    node,
                    old_mask ^ new_mask,
                    inv,
                    &get_elem,
                    visited_epoch,
                    epoch,
                    dirty_out,
                );
            }
            DomMutation::InlineStyleChanged { node }
            | DomMutation::InlineStyle { node }
            | DomMutation::CustomVarOnly { node } => {
                push_unique_epoch(node, visited_epoch, epoch, dirty_out);
                if matches!(mut_ev, DomMutation::CustomVarOnly { .. })
                    && let Some(elem) = get_elem(node)
                {
                    enqueue_subtree(elem, visited_epoch, epoch, dirty_out);
                }
            }
            DomMutation::Children { parent } => {
                push_unique_epoch(parent, visited_epoch, epoch, dirty_out);
                if let Some(elem) = get_elem(parent) {
                    enqueue_subtree(elem, visited_epoch, epoch, dirty_out);
                    if inv.has_any_has_ancestor {
                        enqueue_ancestors(elem, visited_epoch, epoch, dirty_out);
                    }
                    if inv.has_any_has_prev_all || inv.has_any_has_prev_next {
                        enqueue_prev_siblings(
                            elem,
                            inv.has_any_has_prev_all,
                            visited_epoch,
                            epoch,
                            dirty_out,
                        );
                    }
                    if inv.has_any_has_ancestor_prev_all || inv.has_any_has_ancestor_prev_next {
                        enqueue_ancestor_prev_siblings(
                            elem,
                            inv.has_any_has_ancestor_prev_all,
                            visited_epoch,
                            epoch,
                            dirty_out,
                        );
                    }
                }
            }
            DomMutation::TreeStructureChanged { node } => {
                push_unique_epoch(node, visited_epoch, epoch, dirty_out);
                if let Some(elem) = get_elem(node) {
                    enqueue_subtree(elem, visited_epoch, epoch, dirty_out);
                    enqueue_next_siblings(elem, true, true, visited_epoch, epoch, dirty_out);
                    enqueue_prev_siblings(elem, true, visited_epoch, epoch, dirty_out);
                    enqueue_ancestors(elem, visited_epoch, epoch, dirty_out);
                    if inv.has_any_has_ancestor_prev_all || inv.has_any_has_ancestor_prev_next {
                        enqueue_ancestor_prev_siblings(
                            elem,
                            inv.has_any_has_ancestor_prev_all,
                            visited_epoch,
                            epoch,
                            dirty_out,
                        );
                    }
                }
            }
        }
    }
}

fn apply_pseudo_mutation<'a, E, F>(
    node: usize,
    flipped_mask: u16,
    inv: &InvalidationMap,
    get_elem: &F,
    visited_epoch: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<E>,
{
    push_unique_epoch(node, visited_epoch, epoch, dirty_out);
    if let Some(elem) = get_elem(node) {
        if (flipped_mask & inv.descendant_pseudos) != 0 {
            enqueue_subtree(elem, visited_epoch, epoch, dirty_out);
        }
        let sib_subseq = (flipped_mask & inv.sibling_subseq_pseudos) != 0;
        let sib_subseq_desc = (flipped_mask & inv.sibling_subseq_desc_pseudos) != 0;
        let sib_next = (flipped_mask & inv.sibling_next_pseudos) != 0;
        let sib_next_desc = (flipped_mask & inv.sibling_next_desc_pseudos) != 0;
        if sib_subseq {
            enqueue_next_siblings(elem, true, sib_subseq_desc, visited_epoch, epoch, dirty_out);
        } else if sib_next {
            enqueue_next_siblings(elem, false, sib_next_desc, visited_epoch, epoch, dirty_out);
        }
        if !sib_subseq_desc && sib_next_desc && let Some(ns) = elem.next_sibling() {
            enqueue_subtree(ns, visited_epoch, epoch, dirty_out);
        }
        if (flipped_mask & inv.has_pseudos) != 0 {
            if inv.has_any_has_prev_all {
                enqueue_prev_siblings(elem, true, visited_epoch, epoch, dirty_out);
            } else if inv.has_any_has_prev_next {
                enqueue_prev_siblings(elem, false, visited_epoch, epoch, dirty_out);
            }
            if inv.has_any_has_ancestor {
                enqueue_ancestors(elem, visited_epoch, epoch, dirty_out);
            }
            if inv.has_any_has_ancestor_prev_all || inv.has_any_has_ancestor_prev_next {
                enqueue_ancestor_prev_siblings(
                    elem,
                    inv.has_any_has_ancestor_prev_all,
                    visited_epoch,
                    epoch,
                    dirty_out,
                );
            }
        }
    }
}

/// Computes the dirty-node closure induced by legacy seed node indices.
pub fn collect_dirty_closure<'a, E, F>(
    seeds: &[usize],
    get_elem: &F,
    sheet: &Stylesheet,
    arena: &StyleArena,
) -> Vec<usize>
where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<(E, Option<usize>)>,
{
    let mut dirty = Vec::with_capacity(seeds.len().saturating_mul(2).max(4));
    let mut queued = Vec::new();
    collect_dirty_closure_with_scratch(seeds, get_elem, sheet, arena, &mut queued, &mut dirty);
    dirty
}

pub(crate) fn collect_dirty_closure_with_scratch<'a, E, F>(
    seeds: &[usize],
    get_elem: &F,
    sheet: &Stylesheet,
    arena: &StyleArena,
    epoch_marks: &mut Vec<u32>,
    dirty_out: &mut Vec<usize>,
) where
    E: ElementView<'a>,
    F: Fn(usize) -> Option<(E, Option<usize>)>,
{
    dirty_out.clear();
    let epoch = next_epoch(epoch_marks);
    let inv = sheet.invalidation();

    for &seed in seeds {
        push_unique_epoch(seed, epoch_marks, epoch, dirty_out);
        let Some((elem, _)) = get_elem(seed) else {
            continue;
        };
        let old_pseudo = arena.handles.get(seed).map_or(0, |h| h.pseudo_state());
        let flipped_pseudo = old_pseudo ^ elem.pseudo_state().0;

        let need_desc = if flipped_pseudo != 0 {
            (flipped_pseudo & inv.descendant_pseudos) != 0
        } else {
            inv.has_any_descendant_non_pseudo()
        };
        if need_desc {
            enqueue_subtree(elem, epoch_marks, epoch, dirty_out);
        }
        if inv.any_subseq_sibling
            && (flipped_pseudo == 0 || (flipped_pseudo & inv.sibling_subseq_pseudos) != 0)
        {
            enqueue_next_siblings(
                elem,
                true,
                inv.has_any_subseq_sib_desc
                    && (flipped_pseudo == 0
                        || (flipped_pseudo & inv.sibling_subseq_desc_pseudos) != 0),
                epoch_marks,
                epoch,
                dirty_out,
            );
        } else if inv.any_next_sibling
            && (flipped_pseudo == 0 || (flipped_pseudo & inv.sibling_next_pseudos) != 0)
        {
            enqueue_next_siblings(
                elem,
                false,
                inv.has_any_next_sib_desc
                    && (flipped_pseudo == 0
                        || (flipped_pseudo & inv.sibling_next_desc_pseudos) != 0),
                epoch_marks,
                epoch,
                dirty_out,
            );
        }

        if (inv.has_any_has_prev_all
            || inv.has_any_has_prev_next
            || inv.has_any_has_ancestor
            || inv.has_any_has_ancestor_prev_all
            || inv.has_any_has_ancestor_prev_next)
            && (flipped_pseudo == 0 || (flipped_pseudo & inv.has_pseudos) != 0)
        {
            if inv.has_any_has_prev_all {
                enqueue_prev_siblings(elem, true, epoch_marks, epoch, dirty_out);
            } else if inv.has_any_has_prev_next {
                enqueue_prev_siblings(elem, false, epoch_marks, epoch, dirty_out);
            }
            if inv.has_any_has_ancestor {
                enqueue_ancestors(elem, epoch_marks, epoch, dirty_out);
            }
            if inv.has_any_has_ancestor_prev_all || inv.has_any_has_ancestor_prev_next {
                enqueue_ancestor_prev_siblings(
                    elem,
                    inv.has_any_has_ancestor_prev_all,
                    epoch_marks,
                    epoch,
                    dirty_out,
                );
            }
        }
    }
}

fn apply_atom_mutation<'a, E: ElementView<'a>, F: Fn(usize) -> Option<E>>(
    node: usize,
    flags: u16,
    descendant_universal: bool,
    get_elem: &F,
    epoch_marks: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) {
    push_unique_epoch(node, epoch_marks, epoch, dirty_out);
    if flags == 0 && !descendant_universal {
        return;
    }
    let Some(elem) = get_elem(node) else {
        return;
    };
    if (flags & INV_DESC_ALL_MASK) != 0 || descendant_universal {
        enqueue_subtree(elem, epoch_marks, epoch, dirty_out);
    }
    let subseq_desc = (flags & INV_SIB_SUBSEQ_DESC) != 0;
    let next_desc = (flags & INV_SIB_NEXT_DESC) != 0;
    if (flags & INV_SIB_SUBSEQ_ALL_MASK) != 0 {
        enqueue_next_siblings(elem, true, subseq_desc, epoch_marks, epoch, dirty_out);
    } else if (flags & INV_SIB_NEXT_ALL_MASK) != 0 {
        enqueue_next_siblings(elem, false, next_desc, epoch_marks, epoch, dirty_out);
    }
    if !subseq_desc && next_desc && let Some(ns) = elem.next_sibling() {
        enqueue_subtree(ns, epoch_marks, epoch, dirty_out);
    }
    if (flags & INV_HAS_PREV_ALL) != 0 {
        enqueue_prev_siblings(elem, true, epoch_marks, epoch, dirty_out);
    } else if (flags & INV_HAS_PREV_NEXT) != 0 {
        enqueue_prev_siblings(elem, false, epoch_marks, epoch, dirty_out);
    }
    if (flags & INV_HAS_ANCESTOR) != 0 {
        enqueue_ancestors(elem, epoch_marks, epoch, dirty_out);
    }
    if (flags & (INV_HAS_ANCESTOR_PREV_ALL | INV_HAS_ANCESTOR_PREV_NEXT)) != 0 {
        enqueue_ancestor_prev_siblings(
            elem,
            (flags & INV_HAS_ANCESTOR_PREV_ALL) != 0,
            epoch_marks,
            epoch,
            dirty_out,
        );
    }
}

fn next_epoch(marks: &mut Vec<u32>) -> u32 {
    if marks.is_empty() {
        marks.push(0);
    }
    let cur = marks[0];
    let next = cur.wrapping_add(1).max(1);
    if next == 1 {
        marks.fill(0);
    }
    marks[0] = next;
    next
}

#[inline]
fn push_unique_epoch(nid: usize, marks: &mut Vec<u32>, epoch: u32, dirty_out: &mut Vec<usize>) {
    let slot = nid.saturating_add(1);
    if slot >= marks.len() {
        marks.resize(slot + 1, 0);
    }
    if marks[slot] != epoch {
        marks[slot] = epoch;
        dirty_out.push(nid);
    }
}

fn enqueue_ancestors<'a, E: ElementView<'a>>(
    elem: E,
    marks: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) {
    let mut anc = elem.parent();
    let mut steps = 0usize;
    while let Some(a) = anc
        && steps < 65_536
    {
        push_unique_epoch(a.node_id() as usize, marks, epoch, dirty_out);
        anc = a.parent();
        steps += 1;
    }
}

fn enqueue_ancestor_prev_siblings<'a, E: ElementView<'a>>(
    elem: E,
    all_preceding: bool,
    marks: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) {
    let mut anc = elem.parent();
    let mut steps = 0usize;
    while let Some(a) = anc
        && steps < 65_536
    {
        enqueue_prev_siblings(a, all_preceding, marks, epoch, dirty_out);
        anc = a.parent();
        steps += 1;
    }
}

fn enqueue_next_siblings<'a, E: ElementView<'a>>(
    elem: E,
    all_subsequent: bool,
    include_subtrees: bool,
    marks: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) {
    let mut sib = elem.next_sibling();
    let mut steps = 0usize;
    while let Some(s) = sib
        && steps < MAX_SIBLING_INVALIDATION
    {
        push_unique_epoch(s.node_id() as usize, marks, epoch, dirty_out);
        if include_subtrees {
            enqueue_subtree(s, marks, epoch, dirty_out);
        }
        if !all_subsequent {
            break;
        }
        sib = s.next_sibling();
        steps += 1;
    }
}

fn enqueue_prev_siblings<'a, E: ElementView<'a>>(
    elem: E,
    all_preceding: bool,
    marks: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) {
    let mut sib = elem.prev_sibling();
    let mut steps = 0usize;
    while let Some(s) = sib
        && steps < MAX_SIBLING_INVALIDATION
    {
        push_unique_epoch(s.node_id() as usize, marks, epoch, dirty_out);
        if !all_preceding {
            break;
        }
        sib = s.prev_sibling();
        steps += 1;
    }
}

fn enqueue_subtree<'a, E: ElementView<'a>>(
    root: E,
    marks: &mut Vec<u32>,
    epoch: u32,
    dirty_out: &mut Vec<usize>,
) {
    let root_id = root.node_id();
    let Some(mut cur) = root.first_child() else {
        return;
    };
    let mut steps = 0usize;
    while cur.node_id() != root_id && steps < 1_048_576 {
        steps += 1;
        push_unique_epoch(cur.node_id() as usize, marks, epoch, dirty_out);
        if let Some(child) = cur.first_child()
            && child.node_id() != root_id
        {
            cur = child;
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
        }
    }
}
