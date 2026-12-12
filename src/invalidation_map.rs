use crate::selector::{
    Combinator, PseudoState, Selector, SelectorPool, SimpleOp, is_host_local_atom,
};

pub(crate) const INV_DESC_CLASS: u32 = 1 << 0;
pub(crate) const INV_DESC_ATTR: u32 = 1 << 1;
pub(crate) const INV_DESC_ID: u32 = 1 << 2;
pub(crate) const INV_DESC_TAG: u32 = 1 << 3;
pub(crate) const INV_SIB_NEXT_CLASS: u32 = 1 << 4;
pub(crate) const INV_SIB_NEXT_ATTR: u32 = 1 << 5;
pub(crate) const INV_SIB_SUBSEQ_CLASS: u32 = 1 << 6;
pub(crate) const INV_SIB_SUBSEQ_ATTR: u32 = 1 << 7;
pub(crate) const INV_HAS_ANCESTOR: u32 = 1 << 8;
pub(crate) const INV_HAS_PREV_NEXT: u32 = 1 << 9;
pub(crate) const INV_HAS_PREV_ALL: u32 = 1 << 10;
pub(crate) const INV_SIB_NEXT_DESC: u32 = 1 << 11;
pub(crate) const INV_SIB_SUBSEQ_DESC: u32 = 1 << 12;
pub(crate) const INV_HAS_ANCESTOR_PREV_NEXT: u32 = 1 << 13;
pub(crate) const INV_HAS_ANCESTOR_PREV_ALL: u32 = 1 << 14;
pub(crate) const INV_HAS_SUBTREE: u32 = 1 << 15;
pub(crate) const INV_SIB_PREV_ALL: u32 = 1 << 16;
pub(crate) const INV_SIB_PREV_DESC: u32 = 1 << 17;

pub(crate) const INV_DESC_ALL_MASK: u32 =
    INV_DESC_CLASS | INV_DESC_ATTR | INV_DESC_ID | INV_DESC_TAG;
pub(crate) const INV_SIB_NEXT_ALL_MASK: u32 =
    INV_SIB_NEXT_CLASS | INV_SIB_NEXT_ATTR | INV_SIB_NEXT_DESC;
pub(crate) const INV_SIB_SUBSEQ_ALL_MASK: u32 =
    INV_SIB_SUBSEQ_CLASS | INV_SIB_SUBSEQ_ATTR | INV_SIB_SUBSEQ_DESC;

/// Zero-`HashMap` O(1) per-atom selector dependency bitmask for precision incremental invalidation.
#[derive(Clone, Debug, Default)]
pub struct InvalidationMap {
    atom_flags: Vec<u32>,
    pub descendant_pseudos: u32,
    pub descendant_universal: bool,
    pub descendant_lang: bool,
    pub descendant_dir: bool,
    pub sibling_next_pseudos: u32,
    pub sibling_subseq_pseudos: u32,
    pub sibling_next_desc_pseudos: u32,
    pub sibling_subseq_desc_pseudos: u32,
    pub sibling_prev_all_pseudos: u32,
    pub sibling_prev_all_desc_pseudos: u32,
    pub has_pseudos: u32,
    pub has_any_has_prev_next: bool,
    pub has_any_has_prev_all: bool,
    pub has_any_has_ancestor: bool,
    pub has_any_has_ancestor_prev_next: bool,
    pub has_any_has_ancestor_prev_all: bool,
    pub has_any_next_sib_desc: bool,
    pub has_any_subseq_sib_desc: bool,
    pub has_in_anc_subtree: bool,
    pub has_in_sib_next: bool,
    pub has_in_sib_subseq: bool,
    pub has_in_sib_desc: bool,
    pub sibling_dir_next: bool,
    pub sibling_dir_subseq: bool,
    pub sibling_dir_next_desc: bool,
    pub sibling_dir_subseq_desc: bool,
    pub sibling_dir_prev_all: bool,
    pub sibling_dir_prev_all_desc: bool,
    pub(crate) any_descendant_non_pseudo: bool,
    pub(crate) any_next_sibling: bool,
    pub(crate) any_subseq_sibling: bool,
    pub(crate) any_prev_sibling: bool,
    pub(crate) has_any_prev_sib_desc: bool,
}

/// Backwards-compatible alias while transitioning tests to [`InvalidationMap`].
pub type InvalidationIndex = InvalidationMap;

impl InvalidationMap {
    #[inline]
    pub fn atom_flags(&self, atom: u32) -> u32 {
        if is_host_local_atom(atom) {
            return 0;
        }
        self.atom_flags.get(atom as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub fn has_any_descendant_non_pseudo(&self) -> bool {
        self.any_descendant_non_pseudo
    }

    #[inline]
    fn add_atom_flag(&mut self, atom: u32, bit: u32) {
        if atom == 0 || is_host_local_atom(atom) {
            return;
        }
        let idx = atom as usize;
        if idx >= self.atom_flags.len() {
            self.atom_flags.resize(idx + 1, 0);
        }
        self.atom_flags[idx] |= bit;
    }

    pub(crate) fn record_scope_selector(&mut self, sel: &Selector, pool: &SelectorPool) {
        if !sel.valid {
            return;
        }
        for comp in pool.iter_compounds(sel) {
            self.record_compound_descendant(comp.parts_words, pool);
            for part in comp.iter_parts() {
                self.scan_lang_dir_deps(part, pool);
            }
        }
    }

    pub fn record_selector(&mut self, sel: &Selector, pool: &SelectorPool) {
        if !sel.valid {
            return;
        }
        let mut prev_comb = Combinator::None;
        let mut saw_desc_or_child_to_right = false;
        for (idx, comp) in pool.iter_compounds(sel).enumerate() {
            for part in comp.iter_parts() {
                self.scan_lang_dir_deps(part, pool);
            }
            if idx == 0 {
                for part in comp.iter_parts() {
                    self.scan_subject_has_or_nested(part, pool);
                }
            } else {
                match prev_comb {
                    Combinator::Descendant | Combinator::Child => {
                        saw_desc_or_child_to_right = true;
                        self.record_compound_descendant(comp.parts_words, pool);
                    }
                    Combinator::NextSibling => {
                        self.any_next_sibling = true;
                        self.has_any_next_sib_desc |= saw_desc_or_child_to_right;
                        self.record_compound_sibling(
                            comp.parts_words,
                            pool,
                            false,
                            saw_desc_or_child_to_right,
                        );
                    }
                    Combinator::SubsequentSibling => {
                        self.any_subseq_sibling = true;
                        self.has_any_subseq_sib_desc |= saw_desc_or_child_to_right;
                        self.record_compound_sibling(
                            comp.parts_words,
                            pool,
                            true,
                            saw_desc_or_child_to_right,
                        );
                    }
                    Combinator::None => {}
                }
            }
            for part in comp.iter_parts() {
                if let SimpleOp::NthChildOf { from_end, list, .. } = part {
                    self.record_nth_of_list(list, pool, from_end, saw_desc_or_child_to_right);
                }
            }
            prev_comb = comp.combinator_to_left;
        }
    }

    fn record_nth_of_list(
        &mut self,
        list: &[Selector],
        pool: &SelectorPool,
        from_end: bool,
        with_descendant: bool,
    ) {
        let dir = if from_end {
            SiblingDir::PrevAll
        } else {
            SiblingDir::Subseq
        };
        for sub in list {
            if !sub.valid {
                continue;
            }
            self.record_selector(sub, pool);
            for comp in pool.iter_compounds(sub) {
                if from_end {
                    self.any_prev_sibling = true;
                    self.has_any_prev_sib_desc |= with_descendant;
                } else {
                    self.any_subseq_sibling = true;
                    self.has_any_subseq_sib_desc |= with_descendant;
                }
                self.record_compound_sibling_dir(comp.parts_words, pool, dir, with_descendant);
            }
        }
    }

    fn scan_lang_dir_deps(&mut self, part: SimpleOp<'_>, pool: &SelectorPool) {
        match part {
            SimpleOp::Lang(_) => self.descendant_lang = true,
            SimpleOp::Dir(_) => self.descendant_dir = true,
            SimpleOp::Is(inner)
            | SimpleOp::Where(inner)
            | SimpleOp::Not(inner)
            | SimpleOp::Has(inner)
            | SimpleOp::HostFn(inner)
            | SimpleOp::NthChildOf { list: inner, .. } => {
                for sub in inner {
                    if sub.valid {
                        for comp in pool.iter_compounds(sub) {
                            for sp in comp.iter_parts() {
                                self.scan_lang_dir_deps(sp, pool);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn scan_subject_has_or_nested(&mut self, part: SimpleOp<'_>, pool: &SelectorPool) {
        match part {
            SimpleOp::Has(inner) => self.record_has_list(inner, pool, HasScope::Subject),
            SimpleOp::Is(inner)
            | SimpleOp::Where(inner)
            | SimpleOp::Not(inner)
            | SimpleOp::HostFn(inner) => {
                for sub in inner {
                    self.record_selector(sub, pool);
                }
            }
            _ => {}
        }
    }

    fn record_has_list(&mut self, inner: &[Selector], pool: &SelectorPool, scope: HasScope) {
        for sub in inner {
            if !sub.valid {
                continue;
            }
            let mut inner_has_subseq = false;
            let mut inner_has_next = false;
            let internal_limit = usize::from(sub.compound_count).saturating_sub(1);
            for (c_idx, comp) in pool.iter_compounds(sub).enumerate() {
                if c_idx < internal_limit {
                    match comp.combinator_to_left {
                        Combinator::SubsequentSibling => inner_has_subseq = true,
                        Combinator::NextSibling => inner_has_next = true,
                        _ => {}
                    }
                }
            }
            let (flag, is_sib_all, is_sib_next, is_anc, is_anc_prev_all, is_anc_prev_next) =
                match sub.leftmost_combinator {
                    Combinator::SubsequentSibling => {
                        let anc = if sub.compound_count > 1 {
                            INV_HAS_ANCESTOR | INV_HAS_ANCESTOR_PREV_ALL
                        } else {
                            0
                        };
                        (
                            INV_HAS_PREV_ALL | anc,
                            true,
                            false,
                            sub.compound_count > 1,
                            sub.compound_count > 1,
                            false,
                        )
                    }
                    Combinator::NextSibling => {
                        let has_sibling_chain = inner_has_subseq || inner_has_next;
                        let anc = if sub.compound_count > 1 {
                            INV_HAS_ANCESTOR
                                | INV_HAS_ANCESTOR_PREV_NEXT
                                | if has_sibling_chain {
                                    INV_HAS_ANCESTOR_PREV_ALL
                                } else {
                                    0
                                }
                        } else {
                            0
                        };
                        (
                            INV_HAS_PREV_NEXT
                                | if has_sibling_chain {
                                    INV_HAS_PREV_ALL
                                } else {
                                    0
                                }
                                | anc,
                            has_sibling_chain,
                            true,
                            sub.compound_count > 1,
                            sub.compound_count > 1 && has_sibling_chain,
                            sub.compound_count > 1,
                        )
                    }
                    _ => {
                        let extra_prev_all = if inner_has_subseq {
                            INV_HAS_ANCESTOR_PREV_ALL
                        } else {
                            0
                        };
                        let extra_prev_next = if inner_has_next {
                            INV_HAS_ANCESTOR_PREV_NEXT
                        } else {
                            0
                        };
                        (
                            INV_HAS_ANCESTOR | extra_prev_all | extra_prev_next,
                            false,
                            false,
                            true,
                            inner_has_subseq,
                            inner_has_next,
                        )
                    }
                };
            self.has_any_has_prev_all |= is_sib_all;
            self.has_any_has_prev_next |= is_sib_next;
            self.has_any_has_ancestor |= is_anc;
            self.has_any_has_ancestor_prev_all |= is_anc_prev_all;
            self.has_any_has_ancestor_prev_next |= is_anc_prev_next;

            let extra_has_flag = match scope {
                HasScope::Subject => 0,
                HasScope::DescendantSubtree => {
                    self.has_in_anc_subtree = true;
                    INV_HAS_SUBTREE
                }
                HasScope::Sibling {
                    subsequent,
                    with_descendant,
                } => {
                    self.has_in_sib_next |= !subsequent;
                    self.has_in_sib_subseq |= subsequent;
                    self.has_in_sib_desc |= with_descendant;
                    INV_HAS_SUBTREE
                }
            };
            let full_flag = flag | extra_has_flag;

            for comp in pool.iter_compounds(sub) {
                for sp in comp.iter_parts() {
                    self.record_has_part(sp, full_flag, scope, pool);
                }
            }
        }
    }

    fn record_has_part(
        &mut self,
        part: SimpleOp<'_>,
        has_flag: u32,
        scope: HasScope,
        pool: &SelectorPool,
    ) {
        match part {
            SimpleOp::Class(a) | SimpleOp::Id(a) | SimpleOp::Tag(a) => {
                self.add_atom_flag(a, has_flag);
            }
            SimpleOp::Attr { name, .. } => self.add_atom_flag(name, has_flag),
            SimpleOp::PseudoFlag(_)
            | SimpleOp::Enabled
            | SimpleOp::Link
            | SimpleOp::AnyLink
            | SimpleOp::Visited
            | SimpleOp::Dir(_) => {
                self.has_pseudos |= pseudo_invalidation_bits(part);
            }
            SimpleOp::Is(inner)
            | SimpleOp::Where(inner)
            | SimpleOp::Not(inner)
            | SimpleOp::Has(inner)
            | SimpleOp::HostFn(inner)
            | SimpleOp::NthChildOf { list: inner, .. } => {
                let _ = scope;
                for sub in inner {
                    if sub.valid {
                        for comp in pool.iter_compounds(sub) {
                            for sp in comp.iter_parts() {
                                self.record_has_part(sp, has_flag, scope, pool);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn record_compound_descendant(&mut self, parts_words: &[u32], pool: &SelectorPool) {
        let mut pos = 0usize;
        while let Some((part, step)) = pool.decode_op(parts_words, pos) {
            pos += step;
            match part {
                SimpleOp::Universal | SimpleOp::Root | SimpleOp::Host | SimpleOp::Scope => {
                    self.descendant_universal = true;
                    self.any_descendant_non_pseudo = true;
                }
                SimpleOp::HostFn(inner) => {
                    self.descendant_universal = true;
                    self.any_descendant_non_pseudo = true;
                    for sub in inner {
                        for comp in pool.iter_compounds(sub) {
                            self.record_compound_descendant(comp.parts_words, pool);
                        }
                    }
                }
                SimpleOp::Class(a) => {
                    self.add_atom_flag(a, INV_DESC_CLASS);
                    self.any_descendant_non_pseudo = true;
                }
                SimpleOp::Attr { name, .. } => {
                    self.add_atom_flag(name, INV_DESC_ATTR);
                    self.any_descendant_non_pseudo = true;
                }
                SimpleOp::Tag(a) => {
                    self.add_atom_flag(a, INV_DESC_TAG);
                    self.any_descendant_non_pseudo = true;
                }
                SimpleOp::Id(a) => {
                    self.add_atom_flag(a, INV_DESC_ID);
                    self.any_descendant_non_pseudo = true;
                }
                SimpleOp::Lang(_) => self.descendant_lang = true,
                SimpleOp::PseudoFlag(_)
                | SimpleOp::Enabled
                | SimpleOp::Link
                | SimpleOp::AnyLink
                | SimpleOp::Visited
                | SimpleOp::Dir(_) => {
                    if matches!(part, SimpleOp::Dir(_)) {
                        self.descendant_dir = true;
                    }
                    self.descendant_pseudos |= pseudo_invalidation_bits(part);
                }
                SimpleOp::Is(inner) | SimpleOp::Where(inner) | SimpleOp::Not(inner) => {
                    for sub in inner {
                        for comp in pool.iter_compounds(sub) {
                            self.record_compound_descendant(comp.parts_words, pool);
                        }
                    }
                }
                SimpleOp::Has(inner) => {
                    self.record_has_list(inner, pool, HasScope::DescendantSubtree);
                }
                SimpleOp::NthChildOf { from_end, list, .. } => {
                    self.record_nth_of_list(list, pool, from_end, true);
                }
                _ => {}
            }
        }
    }

    fn record_compound_sibling(
        &mut self,
        parts_words: &[u32],
        pool: &SelectorPool,
        subsequent: bool,
        with_descendant: bool,
    ) {
        let dir = if subsequent {
            SiblingDir::Subseq
        } else {
            SiblingDir::Next
        };
        self.record_compound_sibling_dir(parts_words, pool, dir, with_descendant);
    }

    fn record_compound_sibling_dir(
        &mut self,
        parts_words: &[u32],
        pool: &SelectorPool,
        dir: SiblingDir,
        with_descendant: bool,
    ) {
        let (cls_bit, attr_bit) = match dir {
            SiblingDir::Subseq => {
                let extra = if with_descendant {
                    INV_SIB_SUBSEQ_DESC
                } else {
                    0
                };
                (INV_SIB_SUBSEQ_CLASS | extra, INV_SIB_SUBSEQ_ATTR | extra)
            }
            SiblingDir::Next => {
                let extra = if with_descendant {
                    INV_SIB_NEXT_DESC
                } else {
                    0
                };
                (INV_SIB_NEXT_CLASS | extra, INV_SIB_NEXT_ATTR | extra)
            }
            SiblingDir::PrevAll => {
                let extra = if with_descendant {
                    INV_SIB_PREV_DESC
                } else {
                    0
                };
                (INV_SIB_PREV_ALL | extra, INV_SIB_PREV_ALL | extra)
            }
        };
        let mut pos = 0usize;
        while let Some((part, step)) = pool.decode_op(parts_words, pos) {
            pos += step;
            match part {
                SimpleOp::Class(a) => self.add_atom_flag(a, cls_bit),
                SimpleOp::Attr { name, .. } => self.add_atom_flag(name, attr_bit),
                SimpleOp::Id(a) | SimpleOp::Tag(a) => self.add_atom_flag(a, cls_bit),
                SimpleOp::PseudoFlag(_)
                | SimpleOp::Enabled
                | SimpleOp::Link
                | SimpleOp::AnyLink
                | SimpleOp::Visited
                | SimpleOp::Dir(_) => {
                    let mask = pseudo_invalidation_bits(part);
                    match dir {
                        SiblingDir::Subseq => {
                            self.sibling_subseq_pseudos |= mask;
                            if with_descendant {
                                self.sibling_subseq_desc_pseudos |= mask;
                            }
                        }
                        SiblingDir::Next => {
                            self.sibling_next_pseudos |= mask;
                            if with_descendant {
                                self.sibling_next_desc_pseudos |= mask;
                            }
                        }
                        SiblingDir::PrevAll => {
                            self.sibling_prev_all_pseudos |= mask;
                            if with_descendant {
                                self.sibling_prev_all_desc_pseudos |= mask;
                            }
                        }
                    }
                    if matches!(part, SimpleOp::Dir(_)) {
                        self.descendant_dir = true;
                        match dir {
                            SiblingDir::Subseq => {
                                self.sibling_dir_subseq = true;
                                self.sibling_dir_subseq_desc |= with_descendant;
                            }
                            SiblingDir::Next => {
                                self.sibling_dir_next = true;
                                self.sibling_dir_next_desc |= with_descendant;
                            }
                            SiblingDir::PrevAll => {
                                self.sibling_dir_prev_all = true;
                                self.sibling_dir_prev_all_desc |= with_descendant;
                            }
                        }
                    }
                }
                SimpleOp::Is(inner)
                | SimpleOp::Where(inner)
                | SimpleOp::Not(inner)
                | SimpleOp::HostFn(inner) => {
                    for sub in inner {
                        for comp in pool.iter_compounds(sub) {
                            self.record_compound_sibling_dir(
                                comp.parts_words,
                                pool,
                                dir,
                                with_descendant,
                            );
                        }
                    }
                }
                SimpleOp::Has(inner) => {
                    let subsequent = matches!(dir, SiblingDir::Subseq);
                    self.record_has_list(
                        inner,
                        pool,
                        HasScope::Sibling {
                            subsequent,
                            with_descendant,
                        },
                    );
                }
                SimpleOp::NthChildOf { from_end, list, .. } => {
                    self.record_nth_of_list(list, pool, from_end, with_descendant);
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
enum SiblingDir {
    Next,
    Subseq,
    PrevAll,
}

#[derive(Clone, Copy)]
enum HasScope {
    Subject,
    DescendantSubtree,
    Sibling {
        subsequent: bool,
        with_descendant: bool,
    },
}

#[inline]
const fn pseudo_invalidation_bits(part: SimpleOp<'_>) -> u32 {
    match part {
        SimpleOp::PseudoFlag(mask) => mask,
        SimpleOp::Enabled => PseudoState::ENABLED | PseudoState::DISABLED,
        SimpleOp::Link => PseudoState::LINK | PseudoState::VISITED,
        SimpleOp::AnyLink => PseudoState::LINK,
        SimpleOp::Visited => PseudoState::VISITED,
        SimpleOp::Dir(_) => PseudoState::RTL,
        _ => 0,
    }
}
