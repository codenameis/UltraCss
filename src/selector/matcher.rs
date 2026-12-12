use super::bloom::AncestorBloom;
use super::bytecode::{AttrOp, Combinator, CompoundView, Selector, SelectorPool, SimpleOp};
use super::view::{DomDirectionality, ElementView, PseudoState};

const MAX_HAS_VISIT: usize = 4096;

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
    let mut t_exhausted = false;
    if r0 != "*" {
        if !r0.eq_ignore_ascii_case(t0) {
            return false;
        }
    } else if let Some(next_r) = r_subs.next() {
        if !advance_until_subtag(next_r, Some(t0), &mut t_subs) {
            return false;
        }
        t_exhausted = true;
    }
    let _ = t_exhausted;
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
#[inline]
pub fn matches_selector<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    selector: &Selector,
    elem: E,
    bloom: AncestorBloom,
) -> bool {
    matches_selector_with_scope(pool, selector, elem, bloom, None)
}

/// Evaluates whether a compiled [`Selector`] matches `elem` relative to an optional `@scope` root `node_id`.
#[inline]
pub fn matches_selector_with_scope<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    selector: &Selector,
    elem: E,
    bloom: AncestorBloom,
    scope_root_id: Option<u64>,
) -> bool {
    if !selector.valid || !bloom.might_contain(selector.required_bloom) {
        return false;
    }
    matches_words_rtl(pool, pool.selector_words(selector), elem, scope_root_id)
}

fn matches_words_rtl<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    words: &[u32],
    elem: E,
    scope_root_id: Option<u64>,
) -> bool {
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
    if !matches_compound(pool, comp, elem, scope_root_id) {
        return false;
    }
    let rest = words.get(total..).unwrap_or(&[]);
    if rest.is_empty() {
        return matches_terminal_combinator(comb, elem, scope_root_id);
    }
    match comb {
        Combinator::None => true,
        Combinator::Child => elem
            .parent()
            .is_some_and(|p| matches_words_rtl(pool, rest, p, scope_root_id)),
        Combinator::Descendant => {
            let mut cur = elem.parent();
            while let Some(p) = cur {
                if matches_words_rtl(pool, rest, p, scope_root_id) {
                    return true;
                }
                cur = p.parent();
            }
            false
        }
        Combinator::NextSibling => elem
            .prev_sibling()
            .is_some_and(|s| matches_words_rtl(pool, rest, s, scope_root_id)),
        Combinator::SubsequentSibling => {
            let mut cur = elem.prev_sibling();
            while let Some(s) = cur {
                if matches_words_rtl(pool, rest, s, scope_root_id) {
                    return true;
                }
                cur = s.prev_sibling();
            }
            false
        }
    }
}

fn matches_compound<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    comp: CompoundView<'_>,
    elem: E,
    scope_root_id: Option<u64>,
) -> bool {
    for part in comp.iter_parts() {
        let ok = match part {
            SimpleOp::Universal => true,
            SimpleOp::Tag(a) => elem.tag_atom() == a,
            SimpleOp::Id(a) => elem.id_atom() == a,
            SimpleOp::Class(a) => elem.class_atoms().contains(&a),
            SimpleOp::PseudoFlag(flag) => elem.pseudo_state().has(flag),
            SimpleOp::Root | SimpleOp::Host => elem.is_root(),
            SimpleOp::HostFn(list) => {
                elem.is_root()
                    && !list.is_empty()
                    && list.iter().all(|s| s.valid)
                    && list.iter().any(|s| {
                        matches_words_rtl(pool, pool.selector_words(s), elem, scope_root_id)
                    })
            }
            SimpleOp::Scope => match scope_root_id {
                Some(rid) => elem.node_id() == rid,
                None => elem.is_root(),
            },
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
            SimpleOp::NthChildOf {
                a,
                b,
                from_end,
                list,
            } => matches_nth_child_of(pool, list, elem, scope_root_id, a, b, from_end),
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
                .any(|s| s.valid && matches_has_selector(pool, s, elem, scope_root_id)),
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
                s.valid && matches_words_rtl(pool, pool.selector_words(s), elem, scope_root_id)
            }),
            SimpleOp::Not(list) => {
                !list.is_empty()
                    && list.iter().all(|s| s.valid)
                    && !list.iter().any(|s| {
                        matches_words_rtl(pool, pool.selector_words(s), elem, scope_root_id)
                    })
            }
            SimpleOp::Unsupported => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn matches_terminal_combinator<'a, E: ElementView<'a>>(
    comb: Combinator,
    elem: E,
    scope_root_id: Option<u64>,
) -> bool {
    match comb {
        Combinator::None => true,
        Combinator::Child => {
            scope_root_id.is_some_and(|rid| elem.parent().is_some_and(|p| p.node_id() == rid))
        }
        Combinator::Descendant => {
            let Some(rid) = scope_root_id else {
                return false;
            };
            let mut cur = elem.parent();
            while let Some(p) = cur {
                if p.node_id() == rid {
                    return true;
                }
                cur = p.parent();
            }
            false
        }
        Combinator::NextSibling => {
            scope_root_id.is_some_and(|rid| elem.prev_sibling().is_some_and(|s| s.node_id() == rid))
        }
        Combinator::SubsequentSibling => {
            let Some(rid) = scope_root_id else {
                return false;
            };
            let mut cur = elem.prev_sibling();
            while let Some(s) = cur {
                if s.node_id() == rid {
                    return true;
                }
                cur = s.prev_sibling();
            }
            false
        }
    }
}

fn match_an_plus_b(index: usize, count: usize, a: i32, b: i32, from_end: bool) -> bool {
    let idx_usize = if from_end {
        count.saturating_sub(index).saturating_add(1)
    } else {
        index
    };
    match_an_plus_b_pos(idx_usize, a, b)
}

fn match_an_plus_b_pos(idx_usize: usize, a: i32, b: i32) -> bool {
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

fn matches_nth_child_of<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    list: &[Selector],
    elem: E,
    scope_root_id: Option<u64>,
    a: i32,
    b: i32,
    from_end: bool,
) -> bool {
    let matches_list = |node: E| -> bool {
        list.iter()
            .any(|s| s.valid && matches_words_rtl(pool, pool.selector_words(s), node, scope_root_id))
    };
    if !matches_list(elem) {
        return false;
    }
    let mut pos = 1usize;
    let mut sib = if from_end {
        elem.next_sibling()
    } else {
        elem.prev_sibling()
    };
    let mut steps = 0usize;
    while let Some(node) = sib
        && steps < MAX_HAS_VISIT
    {
        steps += 1;
        if matches_list(node) {
            pos += 1;
        }
        sib = if from_end {
            node.next_sibling()
        } else {
            node.prev_sibling()
        };
    }
    match_an_plus_b_pos(pos, a, b)
}

fn matches_has_words_rtl<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    words: &[u32],
    elem: E,
    anchor_id: u64,
    scope_root_id: Option<u64>,
) -> bool {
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
    if !matches_compound(pool, comp, elem, scope_root_id) {
        return false;
    }
    let rest = words.get(total..).unwrap_or(&[]);
    if rest.is_empty() {
        return match comb {
            Combinator::Child => elem.parent().is_some_and(|p| p.node_id() == anchor_id),
            Combinator::Descendant | Combinator::None => {
                let mut cur = elem.parent();
                while let Some(p) = cur {
                    if p.node_id() == anchor_id {
                        return true;
                    }
                    cur = p.parent();
                }
                false
            }
            Combinator::NextSibling => elem
                .prev_sibling()
                .is_some_and(|s| s.node_id() == anchor_id),
            Combinator::SubsequentSibling => {
                let mut cur = elem.prev_sibling();
                while let Some(s) = cur {
                    if s.node_id() == anchor_id {
                        return true;
                    }
                    cur = s.prev_sibling();
                }
                false
            }
        };
    }
    match comb {
        Combinator::None => false,
        Combinator::Child => elem
            .parent()
            .is_some_and(|p| matches_has_words_rtl(pool, rest, p, anchor_id, scope_root_id)),
        Combinator::Descendant => {
            let mut cur = elem.parent();
            while let Some(p) = cur {
                if p.node_id() == anchor_id {
                    break;
                }
                if matches_has_words_rtl(pool, rest, p, anchor_id, scope_root_id) {
                    return true;
                }
                cur = p.parent();
            }
            false
        }
        Combinator::NextSibling => elem
            .prev_sibling()
            .is_some_and(|s| matches_has_words_rtl(pool, rest, s, anchor_id, scope_root_id)),
        Combinator::SubsequentSibling => {
            let mut cur = elem.prev_sibling();
            while let Some(s) = cur {
                if s.node_id() == anchor_id {
                    break;
                }
                if matches_has_words_rtl(pool, rest, s, anchor_id, scope_root_id) {
                    return true;
                }
                cur = s.prev_sibling();
            }
            false
        }
    }
}

fn matches_has_selector<'a, E: ElementView<'a>>(
    pool: &SelectorPool,
    sel: &Selector,
    anchor: E,
    scope_root_id: Option<u64>,
) -> bool {
    let words = pool.selector_words(sel);
    if words.is_empty() {
        return false;
    }
    let anchor_id = anchor.node_id();
    let leftmost = sel.leftmost_combinator;
    let check_candidate =
        |cand: E| matches_has_words_rtl(pool, words, cand, anchor_id, scope_root_id);

    let needs_descend = sel.compound_count > 1
        && pool
            .iter_compounds(sel)
            .take(usize::from(sel.compound_count.saturating_sub(1)))
            .any(|c| {
                matches!(
                    c.combinator_to_left,
                    Combinator::Descendant | Combinator::Child
                )
            });

    match leftmost {
        Combinator::NextSibling if sel.compound_count == 1 => {
            anchor.next_sibling().is_some_and(check_candidate)
        }
        Combinator::NextSibling | Combinator::SubsequentSibling => {
            let sib = anchor.next_sibling();
            if needs_descend {
                let stop_parent = anchor.parent().map(|p| p.node_id());
                scan_has_subtree(sib, stop_parent, check_candidate)
            } else {
                scan_has_siblings(sib, check_candidate)
            }
        }
        Combinator::Child => {
            let child = anchor.first_child();
            if sel.compound_count > 1 && needs_descend {
                scan_has_subtree(child, Some(anchor.node_id()), check_candidate)
            } else {
                scan_has_siblings(child, check_candidate)
            }
        }
        Combinator::Descendant | Combinator::None => scan_has_subtree(
            anchor.first_child(),
            Some(anchor.node_id()),
            check_candidate,
        ),
    }
}

fn scan_has_siblings<'a, E: ElementView<'a>>(
    first: Option<E>,
    check_candidate: impl Fn(E) -> bool,
) -> bool {
    let mut visited = 0usize;
    let mut cur = first;
    while let Some(node) = cur {
        if visited >= MAX_HAS_VISIT {
            break;
        }
        visited += 1;
        if check_candidate(node) {
            return true;
        }
        cur = node.next_sibling();
    }
    false
}

fn scan_has_subtree<'a, E: ElementView<'a>>(
    first: Option<E>,
    stop_parent_id: Option<u64>,
    check_candidate: impl Fn(E) -> bool,
) -> bool {
    let Some(mut cur) = first else {
        return false;
    };
    let mut visited = 0usize;
    while visited < MAX_HAS_VISIT {
        visited += 1;
        if check_candidate(cur) {
            return true;
        }
        if let Some(child) = cur.first_child() {
            cur = child;
            continue;
        }
        loop {
            if let Some(next) = cur.next_sibling() {
                cur = next;
                break;
            }
            let Some(p) = cur.parent() else {
                return false;
            };
            if Some(p.node_id()) == stop_parent_id {
                return false;
            }
            cur = p;
        }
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
        AttrOp::Includes => {
            !expected.is_empty() && actual.split_whitespace().any(|w| eq(w, expected))
        }
        AttrOp::DashMatch => {
            eq(actual, expected)
                || actual.get(..expected.len()).is_some_and(|prefix| {
                    eq(prefix, expected) && actual.as_bytes().get(expected.len()) == Some(&b'-')
                })
        }
        AttrOp::Prefix => {
            !expected.is_empty()
                && actual
                    .get(..expected.len())
                    .is_some_and(|p| eq(p, expected))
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
                crate::tokenizer::contains_ascii_ci(actual.as_bytes(), expected.as_bytes())
            } else {
                actual.contains(expected)
            }
        }
    }
}
