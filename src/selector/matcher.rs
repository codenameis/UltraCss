use super::bloom::AncestorBloom;
use super::bytecode::{AttrOp, Combinator, CompoundView, PseudoElement, Selector, SelectorPool, SimpleOp};
use super::view::{DomDirectionality, ElementView, PseudoState};

const MAX_HAS_VISIT: usize = 4096;
const MAX_MATCH_STEPS: usize = 65_536;

/// Zero-allocation RFC 4647 §3.3.2 extended filtering matcher supporting comma-separated range lists
/// and `*` wildcard subtags (ASCII case-insensitive).
pub fn matches_rfc4647_extended(lang_tag: &str, range_list: &str) -> bool {
    let tag_clean = lang_tag.trim();
    if tag_clean.is_empty() {
        return false;
    }
    range_list
        .split(',')
        .any(|r| match_single_rfc4647_range(tag_clean, r))
}

fn match_single_rfc4647_range(lang_tag: &str, raw_range: &str) -> bool {
    let range = raw_range.trim().trim_matches('"').trim_matches('\'').trim();
    if range.is_empty() {
        return false;
    }
    if range == "*" {
        return true;
    }
    let mut r_subs = range.split('-').filter(|s| !s.is_empty());
    let mut t_subs = lang_tag.split('-').filter(|s| !s.is_empty());
    let Some(r0) = r_subs.next() else {
        return false;
    };
    let Some(t0) = t_subs.next() else {
        return false;
    };
    if r0 != "*" {
        if !r0.eq_ignore_ascii_case(t0) {
            return false;
        }
    } else if let Some(next_r) = r_subs.next()
        && !advance_until_subtag(next_r, Some(t0), &mut t_subs)
    {
        return false;
    }
    for r_sub in r_subs {
        if r_sub == "*" {
            continue;
        }
        if !advance_until_subtag(r_sub, None, &mut t_subs) {
            return false;
        }
    }
    true
}

fn advance_until_subtag<'a>(
    target: &str,
    first_opt: Option<&'a str>,
    iter: &mut impl Iterator<Item = &'a str>,
) -> bool {
    if target == "*" {
        return true;
    }
    if let Some(first) = first_opt {
        if first.eq_ignore_ascii_case(target) {
            return true;
        }
        if first.len() == 1 {
            return false;
        }
    }
    for ts in iter.by_ref() {
        if ts.eq_ignore_ascii_case(target) {
            return true;
        }
        // RFC 4647 §3.3.2 step 3c: stop before crossing a single-char extension singleton
        if ts.len() == 1 {
            return false;
        }
    }
    false
}

/// Evaluates whether a compiled [`Selector`] matches `elem` using 128-bit Bloom pre-filtering
/// and right-to-left bytecode execution inside `pool`.
#[derive(Clone, Copy)]
struct HasScope {
    anchor_id: u64,
    anchor_parent_id: Option<u64>,
    leftmost: Combinator,
}

#[inline]
pub fn matches_selector<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    selector: &Selector,
    elem: E,
    bloom: AncestorBloom,
) -> bool {
    if !selector.valid || !bloom.might_contain(selector.required_bloom) {
        return false;
    }
    let mut steps = 0usize;
    matches_words_rtl_scoped(pool, pool.selector_words(selector), elem, None, &mut steps)
}

fn matches_words_rtl_scoped<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    words: &[u32],
    elem: E,
    scope: Option<HasScope>,
    steps: &mut usize,
) -> bool {
    if *steps >= MAX_MATCH_STEPS {
        return false;
    }
    *steps += 1;
    let Some(&hdr) = words.first() else {
        return false;
    };
    let comb = Combinator::from_u8((hdr & 0xFF) as u8);
    let total = ((hdr >> 16) as usize).max(1).min(words.len());
    let parts_words = words.get(1..total).unwrap_or(&[]);
    let comp = CompoundView {
        pool,
        combinator_to_left: comb,
        parts_words,
    };
    if !matches_compound(pool, comp, elem) {
        return false;
    }
    let rest = words.get(total..).unwrap_or(&[]);
    if rest.is_empty() {
        return match scope {
            None => true,
            Some(sc) => verify_has_anchor_link(elem, sc),
        };
    }
    let stop_ancestor = |node_id: u64| -> bool {
        let Some(sc) = scope else {
            return false;
        };
        match sc.leftmost {
            Combinator::Child | Combinator::Descendant | Combinator::None => node_id == sc.anchor_id,
            Combinator::NextSibling | Combinator::SubsequentSibling => {
                sc.anchor_parent_id.is_some_and(|pid| node_id == pid)
            }
        }
    };
    let stop_sibling = |node_id: u64| -> bool {
        let Some(sc) = scope else {
            return false;
        };
        matches!(
            sc.leftmost,
            Combinator::NextSibling | Combinator::SubsequentSibling
        ) && node_id == sc.anchor_id
    };
    match comb {
        Combinator::None => scope.is_none_or(|sc| verify_has_anchor_link(elem, sc)),
        Combinator::Child => elem
            .parent()
            .is_some_and(|p| !stop_ancestor(p.node_id()) && matches_words_rtl_scoped(pool, rest, p, scope, steps)),
        Combinator::Descendant => {
            let mut cur = elem.parent();
            while let Some(p) = cur
                && *steps < MAX_MATCH_STEPS
            {
                if stop_ancestor(p.node_id()) {
                    break;
                }
                if matches_words_rtl_scoped(pool, rest, p, scope, steps) {
                    return true;
                }
                cur = p.parent();
            }
            false
        }
        Combinator::NextSibling => elem
            .prev_sibling()
            .is_some_and(|s| !stop_sibling(s.node_id()) && matches_words_rtl_scoped(pool, rest, s, scope, steps)),
        Combinator::SubsequentSibling => {
            let mut cur = elem.prev_sibling();
            while let Some(s) = cur
                && *steps < MAX_MATCH_STEPS
            {
                if stop_sibling(s.node_id()) {
                    break;
                }
                if matches_words_rtl_scoped(pool, rest, s, scope, steps) {
                    return true;
                }
                cur = s.prev_sibling();
            }
            false
        }
    }
}

fn verify_has_anchor_link<'a, E: ElementView<'a>>(elem: E, sc: HasScope) -> bool {
    match sc.leftmost {
        Combinator::Child => elem.parent().is_some_and(|p| p.node_id() == sc.anchor_id),
        Combinator::Descendant | Combinator::None => {
            let mut cur = elem.parent();
            let mut steps = 0usize;
            while let Some(p) = cur
                && steps < MAX_MATCH_STEPS
            {
                if p.node_id() == sc.anchor_id {
                    return true;
                }
                cur = p.parent();
                steps += 1;
            }
            false
        }
        Combinator::NextSibling => elem.prev_sibling().is_some_and(|s| s.node_id() == sc.anchor_id),
        Combinator::SubsequentSibling => {
            let mut cur = elem.prev_sibling();
            let mut steps = 0usize;
            while let Some(s) = cur
                && steps < MAX_MATCH_STEPS
            {
                if s.node_id() == sc.anchor_id {
                    return true;
                }
                cur = s.prev_sibling();
                steps += 1;
            }
            false
        }
    }
}

fn matches_compound<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    comp: CompoundView<'_>,
    elem: E,
) -> bool {
    for part in comp.iter_parts() {
        let ok = match part {
            SimpleOp::Universal => true,
            SimpleOp::Tag(a) => elem.tag_atom() == a,
            SimpleOp::Id(a) => elem.id_atom() == a,
            SimpleOp::Class(a) => elem.class_atoms().contains(&a),
            SimpleOp::PseudoFlag(flag) => elem.pseudo_state().has(flag),
            SimpleOp::Root | SimpleOp::Host => elem.is_root(),
            SimpleOp::Empty => elem.is_empty(),
            SimpleOp::FirstChild => elem.child_index() == 1,
            SimpleOp::LastChild => elem.child_index() == elem.sibling_count(),
            SimpleOp::OnlyChild => elem.sibling_count() == 1,
            SimpleOp::FirstOfType => elem.type_index() == 1,
            SimpleOp::LastOfType => elem.type_index() == elem.type_sibling_count(),
            SimpleOp::OnlyOfType => elem.type_sibling_count() == 1,
            SimpleOp::NthChild { a, b, from_end } => {
                match_an_plus_b(elem.child_index(), elem.sibling_count(), a, b, from_end)
            }
            SimpleOp::NthOfType { a, b, from_end } => {
                match_an_plus_b(elem.type_index(), elem.type_sibling_count(), a, b, from_end)
            }
            SimpleOp::Enabled => {
                elem.pseudo_state().has(PseudoState::ENABLED)
                    && !elem.pseudo_state().has(PseudoState::DISABLED)
            }
            SimpleOp::Link => {
                elem.pseudo_state().has(PseudoState::LINK)
                    && !elem.pseudo_state().has(PseudoState::VISITED)
            }
            SimpleOp::AnyLink => elem.pseudo_state().has(PseudoState::LINK),
            SimpleOp::Visited => elem.pseudo_state().has(PseudoState::VISITED),
            SimpleOp::Dir(want_rtl) => {
                (elem.directionality() == DomDirectionality::Rtl) == want_rtl
            }
            SimpleOp::Lang(target_list) => {
                let mut cur = Some(elem);
                let mut found = false;
                let mut steps = 0usize;
                while let Some(node) = cur
                    && steps < 65_536
                {
                    if let Some(actual) = node.lang() {
                        found = matches_rfc4647_extended(actual, target_list);
                        break;
                    }
                    cur = node.parent();
                    steps += 1;
                }
                found
            }
            SimpleOp::Has(list) => list
                .iter()
                .any(|s| s.valid && s.pseudo_element == PseudoElement::None && matches_has_selector(pool, s, elem)),
            SimpleOp::Attr {
                name,
                op,
                value,
                case_insensitive,
            } => match elem.attr_value(name) {
                None => false,
                Some(actual) => match_attr(op, actual, value, case_insensitive),
            },
            SimpleOp::Is(list) | SimpleOp::Where(list) => list.iter().any(|s| {
                let mut steps = 0usize;
                s.valid
                    && s.pseudo_element == PseudoElement::None
                    && matches_words_rtl_scoped(pool, pool.selector_words(s), elem, None, &mut steps)
            }),
            SimpleOp::Not(list) => !list.iter().any(|s| {
                let mut steps = 0usize;
                s.valid
                    && s.pseudo_element == PseudoElement::None
                    && matches_words_rtl_scoped(pool, pool.selector_words(s), elem, None, &mut steps)
            }),
            SimpleOp::Unsupported => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn match_an_plus_b(index: usize, count: usize, a: i32, b: i32, from_end: bool) -> bool {
    let idx_usize = if from_end {
        count.saturating_sub(index).saturating_add(1)
    } else {
        index
    };
    match i32::try_from(idx_usize) {
        Ok(idx) if idx > 0 => match (a, idx.checked_sub(b)) {
            (0, _) => idx == b,
            (_, None) => false,
            (_, Some(0)) => true,
            (a_val, Some(diff)) => {
                if (diff > 0) != (a_val > 0) {
                    false
                } else if a_val == -1 {
                    true
                } else {
                    diff.checked_rem(a_val) == Some(0)
                }
            }
        },
        _ => false,
    }
}

fn matches_has_selector<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    sel: &Selector,
    anchor: E,
) -> bool {
    let words = pool.selector_words(sel);
    if words.is_empty() {
        return false;
    }
    let leftmost = sel.leftmost_combinator;
    let scope = Some(HasScope {
        anchor_id: anchor.node_id(),
        anchor_parent_id: anchor.parent().map(|p| p.node_id()),
        leftmost,
    });
    let mut check_candidate = |cand: E| -> bool {
        let mut steps = 0usize;
        matches_words_rtl_scoped(pool, words, cand, scope, &mut steps)
    };
    let mut visited = 0usize;
    match leftmost {
        Combinator::Child => {
            if sel.compound_count == 1 {
                let mut child = anchor.first_child();
                while let Some(c) = child
                    && visited < MAX_HAS_VISIT
                {
                    visited += 1;
                    if check_candidate(c) {
                        return true;
                    }
                    child = c.next_sibling();
                }
                false
            } else {
                scan_subtree_cursor(anchor, &mut visited, &mut check_candidate)
            }
        }
        Combinator::Descendant | Combinator::None => {
            scan_subtree_cursor(anchor, &mut visited, &mut check_candidate)
        }
        Combinator::NextSibling => {
            if sel.compound_count == 1 {
                return anchor.next_sibling().is_some_and(check_candidate);
            }
            let last_rtl = usize::from(sel.compound_count).saturating_sub(1);
            let has_inner_sibling = pool
                .iter_compounds(sel)
                .take(last_rtl)
                .any(|c| {
                    matches!(
                        c.combinator_to_left,
                        Combinator::NextSibling | Combinator::SubsequentSibling
                    )
                });
            let mut sib = anchor.next_sibling();
            if !has_inner_sibling {
                return sib.is_some_and(|ns| {
                    visited += 1;
                    check_candidate(ns)
                        || scan_subtree_cursor(ns, &mut visited, &mut check_candidate)
                });
            }
            while let Some(s) = sib
                && visited < MAX_HAS_VISIT
            {
                visited += 1;
                if check_candidate(s)
                    || scan_subtree_cursor(s, &mut visited, &mut check_candidate)
                {
                    return true;
                }
                sib = s.next_sibling();
            }
            false
        }
        Combinator::SubsequentSibling => {
            let descend = sel.compound_count > 1;
            let mut sib = anchor.next_sibling();
            while let Some(s) = sib
                && visited < MAX_HAS_VISIT
            {
                visited += 1;
                if check_candidate(s) {
                    return true;
                }
                if descend && scan_subtree_cursor(s, &mut visited, &mut check_candidate) {
                    return true;
                }
                sib = s.next_sibling();
            }
            false
        }
    }
}

fn scan_subtree_cursor<'a, E: ElementView<'a>>(
    subtree_root: E,
    visited: &mut usize,
    check_candidate: &mut impl FnMut(E) -> bool,
) -> bool {
    let root_id = subtree_root.node_id();
    let mut cur_opt = subtree_root.first_child();
    while let Some(cur) = cur_opt
        && *visited < MAX_HAS_VISIT
    {
        *visited += 1;
        if check_candidate(cur) {
            return true;
        }
        if let Some(fc) = cur.first_child() {
            cur_opt = Some(fc);
            continue;
        }
        let mut cursor = Some(cur);
        cur_opt = loop {
            let Some(node) = cursor else {
                break None;
            };
            if let Some(ns) = node.next_sibling() {
                break Some(ns);
            }
            let Some(parent) = node.parent() else {
                break None;
            };
            if parent.node_id() == root_id {
                break None;
            }
            *visited += 1;
            if *visited >= MAX_HAS_VISIT {
                break None;
            }
            cursor = Some(parent);
        };
    }
    false
}

fn match_attr(op: AttrOp, actual: &str, expected: &str, ci: bool) -> bool {
    let eq = |a: &str, b: &str| {
        if ci {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    match op {
        AttrOp::Exists => true,
        AttrOp::Equals => eq(actual, expected),
        AttrOp::Includes => !expected.is_empty() && actual.split_whitespace().any(|w| eq(w, expected)),
        AttrOp::DashMatch => {
            eq(actual, expected)
                || actual.get(..expected.len()).is_some_and(|prefix| {
                    eq(prefix, expected) && actual.as_bytes().get(expected.len()) == Some(&b'-')
                })
        }
        AttrOp::Prefix => {
            !expected.is_empty() && actual.get(..expected.len()).is_some_and(|p| eq(p, expected))
        }
        AttrOp::Suffix => {
            !expected.is_empty()
                && actual
                    .len()
                    .checked_sub(expected.len())
                    .and_then(|start| actual.get(start..))
                    .is_some_and(|s| eq(s, expected))
        }
        AttrOp::Substring => {
            if expected.is_empty() {
                false
            } else if ci {
                actual
                    .as_bytes()
                    .windows(expected.len())
                    .any(|w| w.eq_ignore_ascii_case(expected.as_bytes()))
            } else {
                actual.contains(expected)
            }
        }
    }
}
