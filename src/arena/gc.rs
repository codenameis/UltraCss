use crate::registry::{HOT_INH_SCALAR_COUNT, HOT_NON_INH_SCALAR_COUNT};
use crate::var_eval::INLINE_CUSTOM_NAME_BIT;

use super::cold::{
    ColdInhTag, CustomEnvSpan, CustomVarPair, RuleTreeNode, copy_cold_items_remapped,
    hash_cold_inherited, hash_custom_pairs, hash_length_pct, hash_shadow_layers,
    mark_cold_item_refs, remap_cold_pool_ref,
};
use super::handle::{HANDLE_ID_MAX, NodeStyleHandle, RULE_NODE_UNSHARED};
use super::hot::{
    KIND_INTERNED_TEXT, KIND_LENGTH_PCT, get_scalar_kind, hash_hot_inh, hash_hot_non_inh,
};
use super::index::{BucketIndex, hash_bytes, hash_u64_pair, hash_u32_slice};
use super::mod_arena::{StyleArena, hash_rule_node_key};

pub(crate) fn compact_live_impl(arena: &mut StyleArena) {
    let mut inh_live = vec![false; arena.hot_inherited.len()];
    let mut non_inh_live = vec![false; arena.hot_non_inherited.len()];
    let mut pseudo_live = vec![false; arena.pseudo_pairs.len()];

    if let Some(first) = inh_live.get_mut(0) {
        *first = true;
    }
    if let Some(first) = non_inh_live.get_mut(0) {
        *first = true;
    }
    for &h in &arena.handles {
        if let Some(b) = inh_live.get_mut(h.inherited_id() as usize) {
            *b = true;
        }
        if let Some(b) = non_inh_live.get_mut(h.non_inherited_id() as usize) {
            *b = true;
        }
    }
    for p in arena.before_nodes.iter().chain(arena.after_nodes.iter()) {
        if let Some(pl) = pseudo_live.get_mut(p.pair_idx as usize) {
            *pl = true;
            if let Some(&(bi, bni)) = arena.pseudo_pairs.get(p.pair_idx as usize) {
                if let Some(b) = inh_live.get_mut(bi as usize) {
                    *b = true;
                }
                if let Some(b) = non_inh_live.get_mut(bni as usize) {
                    *b = true;
                }
            }
        }
    }

    let mut inh_remap = vec![u32::MAX; arena.hot_inherited.len()];
    let mut new_hot_inh = Vec::new();
    for (old_id, &live) in inh_live.iter().enumerate() {
        if live {
            inh_remap[old_id] = new_hot_inh.len() as u32;
            new_hot_inh.push(arena.hot_inherited[old_id]);
        }
    }
    let mut non_inh_remap = vec![u32::MAX; arena.hot_non_inherited.len()];
    let mut new_hot_non_inh = Vec::new();
    for (old_id, &live) in non_inh_live.iter().enumerate() {
        if live {
            non_inh_remap[old_id] = new_hot_non_inh.len() as u32;
            new_hot_non_inh.push(arena.hot_non_inherited[old_id]);
        }
    }

    let mut str_live = vec![false; arena.string_spans.len()];
    if let Some(first) = str_live.get_mut(0) {
        *first = true;
    }

    let mut cenv_live = vec![false; arena.custom_envs.len()];
    let mut cold_inh_live = vec![false; arena.cold_inherited.len()];
    let mut fam_live = vec![false; arena.font_family_spans.len()];
    if let Some(first) = cenv_live.get_mut(0) {
        *first = true;
    }
    if let Some(first) = cold_inh_live.get_mut(0) {
        *first = true;
    }
    if let Some(first) = fam_live.get_mut(0) {
        *first = true;
    }
    for rec in &new_hot_inh {
        if let Some(b) = cenv_live.get_mut(rec.custom_env_id as usize) {
            *b = true;
        }
        if let Some(b) = cold_inh_live.get_mut(rec.cold_inh_id as usize) {
            *b = true;
        }
        if let Some(b) = fam_live.get_mut(rec.font_family_slice_id as usize) {
            *b = true;
        }
        if let Some(b) = str_live.get_mut(rec.effective_lang_str_id as usize) {
            *b = true;
        }
        for slot in 0..HOT_INH_SCALAR_COUNT {
            if get_scalar_kind(&rec.scalar_kinds, slot) == KIND_INTERNED_TEXT
                && let Some(b) = str_live.get_mut(rec.scalars[slot] as usize)
            {
                *b = true;
            }
        }
    }
    for rec in &new_hot_non_inh {
        for slot in 0..HOT_NON_INH_SCALAR_COUNT {
            if get_scalar_kind(&rec.scalar_kinds, slot) == KIND_INTERNED_TEXT
                && let Some(b) = str_live.get_mut(rec.scalars[slot] as usize)
            {
                *b = true;
            }
        }
    }

    for (cid, &live) in cenv_live.iter().enumerate() {
        if live {
            for pair in arena.custom_env_slice(cid as u32) {
                if (pair.name_atom & INLINE_CUSTOM_NAME_BIT) != 0
                    && let Some(b) = str_live.get_mut((pair.name_atom & !INLINE_CUSTOM_NAME_BIT) as usize)
                {
                    *b = true;
                }
                if let Some(b) = str_live.get_mut(pair.text_id as usize) {
                    *b = true;
                }
            }
        }
    }
    for (ci_id, &live) in cold_inh_live.iter().enumerate() {
        if live && let Some(ci) = arena.cold_inherited.get(ci_id) {
            for s in &ci.slots {
                if s.tag == ColdInhTag::InternedText
                    && let Some(b) = str_live.get_mut(s.a as usize)
                {
                    *b = true;
                }
            }
        }
    }
    for (fid, &live) in fam_live.iter().enumerate() {
        if live {
            for &sid in arena.font_family_span_ids(fid as u32) {
                if let Some(b) = str_live.get_mut(sid as usize) {
                    *b = true;
                }
            }
        }
    }

    let mut cold_rec_live: [Vec<bool>; 16] =
        core::array::from_fn(|g| vec![false; arena.cold_records[g].len()]);
    let mut mark_cold = |mask: u16, off: u32| {
        let mut pop = 0usize;
        for (g, group_live) in cold_rec_live.iter_mut().enumerate() {
            if (mask & (1u16 << g)) != 0 {
                if let Some(&rid) = arena.cold_pool.get(off as usize + pop)
                    && let Some(b) = group_live.get_mut(rid as usize)
                {
                    *b = true;
                }
                pop += 1;
            }
        }
    };
    for rec in &new_hot_inh {
        if rec.cold_active_mask != 0 {
            mark_cold(rec.cold_active_mask, rec.cold_pool_offset);
        }
    }
    for rec in &new_hot_non_inh {
        if rec.cold_active_mask != 0 {
            mark_cold(rec.cold_active_mask, rec.cold_pool_offset);
        }
    }

    let mut shadow_live = vec![false; arena.shadow_spans.len()];
    for (g, group_live) in cold_rec_live.iter().enumerate() {
        for (rid, &live) in group_live.iter().enumerate() {
            if !live {
                continue;
            }
            let (start, len) = arena.cold_records[g][rid];
            if let Some(words) = arena.cold_items.get(start as usize..start as usize + len as usize) {
                mark_cold_item_refs(words, &mut str_live, &mut shadow_live);
            }
        }
    }

    let mut str_remap = vec![u32::MAX; arena.string_spans.len()];
    let mut new_strings = Vec::new();
    let mut new_string_spans = Vec::new();
    let mut new_str_index = BucketIndex::default();
    for (old_id, &live) in str_live.iter().enumerate() {
        if !live {
            continue;
        }
        let s = arena.get_string(old_id as u32);
        let off = new_strings.len() as u32;
        let len = s.len().min(u16::MAX as usize) as u16;
        new_strings.extend_from_slice(&s.as_bytes()[..len as usize]);
        let nid = new_string_spans.len() as u32;
        str_remap[old_id] = nid;
        new_string_spans.push((off, len));
        new_str_index.push(hash_bytes(&s.as_bytes()[..len as usize]), nid);
    }

    let mut shadow_remap = vec![u32::MAX; arena.shadow_spans.len()];
    let mut new_shadow_layers = Vec::new();
    let mut new_shadow_spans = Vec::new();
    let mut new_shadow_index = BucketIndex::default();
    for (old_id, &live) in shadow_live.iter().enumerate() {
        if !live {
            continue;
        }
        let slice = arena.get_shadow_list(old_id as u32);
        let start = new_shadow_layers.len() as u32;
        let len = slice.len().min(u16::MAX as usize) as u16;
        new_shadow_layers.extend_from_slice(&slice[..len as usize]);
        let nid = new_shadow_spans.len() as u32;
        shadow_remap[old_id] = nid;
        new_shadow_spans.push((start, len));
        new_shadow_index.push(hash_shadow_layers(&slice[..len as usize]), nid);
    }

    let mut cold_inh_remap = vec![u16::MAX; arena.cold_inherited.len()];
    let mut new_cold_inh = Vec::new();
    let mut new_cold_inh_index = BucketIndex::default();
    for (old_id, &live) in cold_inh_live.iter().enumerate() {
        if !live {
            continue;
        }
        let mut rec = arena.cold_inherited[old_id];
        for s in &mut rec.slots {
            if s.tag == ColdInhTag::InternedText {
                let mapped = str_remap.get(s.a as usize).copied().unwrap_or(0);
                s.a = if mapped == u32::MAX { 0 } else { mapped };
            }
        }
        let nid = new_cold_inh.len() as u16;
        cold_inh_remap[old_id] = nid;
        new_cold_inh_index.push(hash_cold_inherited(&rec), u32::from(nid));
        new_cold_inh.push(rec);
    }

    let mut fam_remap = vec![u32::MAX; arena.font_family_spans.len()];
    let mut new_fam_items = Vec::new();
    let mut new_fam_spans = Vec::new();
    let mut new_fam_index = BucketIndex::default();
    for (old_id, &live) in fam_live.iter().enumerate() {
        if !live {
            continue;
        }
        let start = new_fam_items.len() as u32;
        for &sid in arena.font_family_span_ids(old_id as u32) {
            let mapped = str_remap.get(sid as usize).copied().unwrap_or(0);
            new_fam_items.push(if mapped == u32::MAX { 0 } else { mapped });
        }
        let slice = &new_fam_items[start as usize..];
        let nid = new_fam_spans.len() as u32;
        fam_remap[old_id] = nid;
        new_fam_spans.push((start, slice.len() as u16));
        new_fam_index.push(hash_u32_slice(slice), nid);
    }

    let mut cenv_remap = vec![u32::MAX; arena.custom_envs.len()];
    let mut new_custom_vars = Vec::new();
    let mut new_custom_envs = Vec::new();
    let mut new_cenv_index = BucketIndex::default();
    for (old_id, &live) in cenv_live.iter().enumerate() {
        if !live {
            continue;
        }
        let start = new_custom_vars.len() as u32;
        for pair in arena.custom_env_slice(old_id as u32) {
            let mapped_name = if (pair.name_atom & INLINE_CUSTOM_NAME_BIT) != 0 {
                let raw_sid = (pair.name_atom & !INLINE_CUSTOM_NAME_BIT) as usize;
                let remapped = str_remap.get(raw_sid).copied().unwrap_or(0);
                INLINE_CUSTOM_NAME_BIT | if remapped == u32::MAX { 0 } else { remapped }
            } else {
                pair.name_atom
            };
            let mapped_tid = str_remap.get(pair.text_id as usize).copied().unwrap_or(0);
            new_custom_vars.push(CustomVarPair {
                name_atom: mapped_name,
                text_id: if mapped_tid == u32::MAX { 0 } else { mapped_tid },
            });
        }
        let slice = &new_custom_vars[start as usize..];
        let nid = new_custom_envs.len() as u32;
        cenv_remap[old_id] = nid;
        new_custom_envs.push(CustomEnvSpan {
            start,
            len: slice.len() as u16,
        });
        new_cenv_index.push(hash_custom_pairs(slice), nid);
    }

    let mut cold_rec_remap: [Vec<u32>; 16] =
        core::array::from_fn(|g| vec![u32::MAX; arena.cold_records[g].len()]);
    let mut new_cold_items = Vec::new();
    let mut new_cold_records: [Vec<(u32, u16)>; 16] = Default::default();
    let mut new_cold_indexes: [BucketIndex; 16] = Default::default();
    for (g, group_live) in cold_rec_live.iter().enumerate() {
        for (old_id, &live) in group_live.iter().enumerate() {
            if !live {
                continue;
            }
            let (old_start, old_len) = arena.cold_records[g][old_id];
            let words = arena
                .cold_items
                .get(old_start as usize..old_start as usize + old_len as usize)
                .unwrap_or(&[]);
            let dst_start = new_cold_items.len() as u32;
            copy_cold_items_remapped(words, &str_remap, &shadow_remap, &mut new_cold_items);
            let dst_slice = &new_cold_items[dst_start as usize..];
            let nid = new_cold_records[g].len() as u32;
            cold_rec_remap[g][old_id] = nid;
            new_cold_records[g].push((dst_start, dst_slice.len() as u16));
            new_cold_indexes[g].push(hash_u32_slice(dst_slice), nid);
        }
    }

    let mut lp_live = vec![false; arena.length_pcts.len()];
    for rec in &new_hot_inh {
        for slot in 0..HOT_INH_SCALAR_COUNT {
            if get_scalar_kind(&rec.scalar_kinds, slot) == KIND_LENGTH_PCT
                && let Some(b) = lp_live.get_mut(rec.scalars[slot] as usize)
            {
                *b = true;
            }
        }
    }
    for rec in &new_hot_non_inh {
        for slot in 0..HOT_NON_INH_SCALAR_COUNT {
            if get_scalar_kind(&rec.scalar_kinds, slot) == KIND_LENGTH_PCT
                && let Some(b) = lp_live.get_mut(rec.scalars[slot] as usize)
            {
                *b = true;
            }
        }
    }

    let mut lp_remap = vec![u32::MAX; arena.length_pcts.len()];
    let mut new_length_pcts = Vec::new();
    let mut new_lp_index = BucketIndex::default();
    for (old_id, &live) in lp_live.iter().enumerate() {
        if !live {
            continue;
        }
        let (px, pct) = arena.length_pcts[old_id];
        let nid = new_length_pcts.len() as u32;
        lp_remap[old_id] = nid;
        new_length_pcts.push((px, pct));
        new_lp_index.push(hash_length_pct(px, pct), nid);
    }

    let mut new_cold_pool = Vec::new();
    let mut new_cold_pool_entries: Vec<(u16, u32, u8)> = Vec::new();
    let mut new_cold_pool_index = BucketIndex::default();

    for rec in &mut new_hot_inh {
        for slot in 0..HOT_INH_SCALAR_COUNT {
            let kind = get_scalar_kind(&rec.scalar_kinds, slot);
            if kind == KIND_LENGTH_PCT {
                let mapped = lp_remap.get(rec.scalars[slot] as usize).copied().unwrap_or(0);
                rec.scalars[slot] = if mapped == u32::MAX { 0 } else { mapped };
            } else if kind == KIND_INTERNED_TEXT {
                let mapped = str_remap.get(rec.scalars[slot] as usize).copied().unwrap_or(0);
                rec.scalars[slot] = if mapped == u32::MAX { 0 } else { mapped };
            }
        }
        let mapped_ce = cenv_remap.get(rec.custom_env_id as usize).copied().unwrap_or(0);
        rec.custom_env_id = if mapped_ce == u32::MAX { 0 } else { mapped_ce };
        let mapped_ci = cold_inh_remap.get(rec.cold_inh_id as usize).copied().unwrap_or(0);
        rec.cold_inh_id = if mapped_ci == u16::MAX { 0 } else { mapped_ci };
        let mapped_lang = str_remap.get(rec.effective_lang_str_id as usize).copied().unwrap_or(0);
        rec.effective_lang_str_id = if mapped_lang == u32::MAX { 0 } else { mapped_lang };
        let mapped_fam = fam_remap.get(rec.font_family_slice_id as usize).copied().unwrap_or(0);
        rec.font_family_slice_id = if mapped_fam == u32::MAX { 0 } else { mapped_fam };
        let (nm, noff) = remap_cold_pool_ref(
            rec.cold_active_mask,
            rec.cold_pool_offset,
            &arena.cold_pool,
            &cold_rec_remap,
            &mut new_cold_pool,
            &mut new_cold_pool_entries,
            &mut new_cold_pool_index,
        );
        rec.cold_active_mask = nm;
        rec.cold_pool_offset = noff;
    }
    for rec in &mut new_hot_non_inh {
        for slot in 0..HOT_NON_INH_SCALAR_COUNT {
            let kind = get_scalar_kind(&rec.scalar_kinds, slot);
            if kind == KIND_LENGTH_PCT {
                let mapped = lp_remap.get(rec.scalars[slot] as usize).copied().unwrap_or(0);
                rec.scalars[slot] = if mapped == u32::MAX { 0 } else { mapped };
            } else if kind == KIND_INTERNED_TEXT {
                let mapped = str_remap.get(rec.scalars[slot] as usize).copied().unwrap_or(0);
                rec.scalars[slot] = if mapped == u32::MAX { 0 } else { mapped };
            }
        }
        let (nm, noff) = remap_cold_pool_ref(
            rec.cold_active_mask,
            rec.cold_pool_offset,
            &arena.cold_pool,
            &cold_rec_remap,
            &mut new_cold_pool,
            &mut new_cold_pool_entries,
            &mut new_cold_pool_index,
        );
        rec.cold_active_mask = nm;
        rec.cold_pool_offset = noff;
    }

    let mut new_inh_index = BucketIndex::default();
    for (id, rec) in new_hot_inh.iter().enumerate() {
        new_inh_index.push(hash_hot_inh(rec), id as u32);
    }
    let mut new_non_inh_index = BucketIndex::default();
    for (id, rec) in new_hot_non_inh.iter().enumerate() {
        new_non_inh_index.push(hash_hot_non_inh(rec), id as u32);
    }

    // Compact live RuleTree nodes reachable from live handles
    let mut rn_live = vec![false; arena.rule_nodes.len()];
    if let Some(first) = rn_live.get_mut(0) {
        *first = true;
    }
    for &h in &arena.handles {
        let mut cur = h.rule_node_id();
        let mut steps = 0usize;
        while cur != RULE_NODE_UNSHARED && cur < arena.rule_nodes.len() as u32 && steps < arena.rule_nodes.len() {
            if rn_live[cur as usize] {
                break;
            }
            rn_live[cur as usize] = true;
            cur = arena.rule_nodes[cur as usize].parent;
            steps += 1;
        }
    }
    let mut rn_remap = vec![u32::MAX; arena.rule_nodes.len()];
    let mut new_rule_nodes = Vec::new();
    let mut new_rn_index = BucketIndex::default();
    for (old_id, &live) in rn_live.iter().enumerate() {
        if !live {
            continue;
        }
        let mut node = arena.rule_nodes[old_id];
        if old_id > 0 {
            let mp = rn_remap.get(node.parent as usize).copied().unwrap_or(0);
            node.parent = if mp == u32::MAX { 0 } else { mp };
        }
        if node.static_non_inh_id != u32::MAX {
            let mapped = non_inh_remap.get(node.static_non_inh_id as usize).copied().unwrap_or(u32::MAX);
            node.static_non_inh_id = mapped;
        }
        let nid = new_rule_nodes.len() as u32;
        rn_remap[old_id] = nid;
        new_rule_nodes.push(node);
        if nid > 0 {
            new_rn_index.push(hash_rule_node_key(node.parent, node.rule_idx, node.imp_pass), nid);
        }
    }
    if new_rule_nodes.is_empty() {
        new_rule_nodes.push(RuleTreeNode::default());
    }

    let mut pseudo_remap = vec![u32::MAX; arena.pseudo_pairs.len()];
    let mut new_pseudo_pairs = Vec::new();
    let mut new_pseudo_index = BucketIndex::default();
    for (old_id, &live) in pseudo_live.iter().enumerate() {
        if !live {
            continue;
        }
        let (old_i, old_ni) = arena.pseudo_pairs[old_id];
        let ni = inh_remap.get(old_i as usize).copied().unwrap_or(0);
        let nni = non_inh_remap.get(old_ni as usize).copied().unwrap_or(0);
        let nid = new_pseudo_pairs.len() as u32;
        pseudo_remap[old_id] = nid;
        new_pseudo_pairs.push((
            if ni == u32::MAX { 0 } else { ni },
            if nni == u32::MAX { 0 } else { nni },
        ));
        new_pseudo_index.push(
            hash_u64_pair(
                u64::from(new_pseudo_pairs[nid as usize].0),
                u64::from(new_pseudo_pairs[nid as usize].1),
            ),
            nid,
        );
    }

    for h in &mut arena.handles {
        let ni = inh_remap.get(h.inherited_id() as usize).copied().unwrap_or(0);
        let nni = non_inh_remap.get(h.non_inherited_id() as usize).copied().unwrap_or(0);
        let old_rn = h.rule_node_id();
        let nrn = if old_rn == RULE_NODE_UNSHARED {
            RULE_NODE_UNSHARED
        } else {
            let m = rn_remap.get(old_rn as usize).copied().unwrap_or(0);
            if m == u32::MAX { 0 } else { m }
        };
        if let Ok(updated) = NodeStyleHandle::try_new(
            (if ni == u32::MAX { 0 } else { ni }).min(HANDLE_ID_MAX),
            (if nni == u32::MAX { 0 } else { nni }).min(HANDLE_ID_MAX),
            nrn,
            h.pseudo_state(),
            h.damage_flags(),
        ) {
            *h = updated;
        }
    }
    for e in arena.before_nodes.iter_mut().chain(arena.after_nodes.iter_mut()) {
        let np = pseudo_remap.get(e.pair_idx as usize).copied().unwrap_or(0);
        e.pair_idx = if np == u32::MAX { 0 } else { np };
    }

    arena.hot_inherited = new_hot_inh;
    arena.hot_non_inherited = new_hot_non_inh;
    arena.cold_inherited = new_cold_inh;
    arena.cold_pool = new_cold_pool;
    arena.cold_items = new_cold_items;
    arena.cold_records = new_cold_records;
    arena.custom_vars = new_custom_vars;
    arena.custom_envs = new_custom_envs;
    arena.strings = new_strings;
    arena.string_spans = new_string_spans;
    arena.font_family_items = new_fam_items;
    arena.font_family_spans = new_fam_spans;
    arena.shadow_layers = new_shadow_layers;
    arena.shadow_spans = new_shadow_spans;
    arena.length_pcts = new_length_pcts;
    arena.pseudo_pairs = new_pseudo_pairs;
    arena.rule_nodes = new_rule_nodes;

    arena.string_index = new_str_index;
    arena.inh_index = new_inh_index;
    arena.non_inh_index = new_non_inh_index;
    arena.cold_inh_index = new_cold_inh_index;
    arena.font_family_index = new_fam_index;
    arena.custom_env_index = new_cenv_index;
    arena.pseudo_index = new_pseudo_index;
    arena.shadow_index = new_shadow_index;
    arena.length_pct_index = new_lp_index;
    arena.cold_pool_entries = new_cold_pool_entries;
    arena.cold_pool_index = new_cold_pool_index;
    arena.cold_indexes = new_cold_indexes;
    arena.rule_node_index = new_rn_index;

    arena.shrink_indexes();
}
