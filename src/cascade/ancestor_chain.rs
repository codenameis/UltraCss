use crate::arena::{NodeStyleHandle, StyleArena};
use crate::selector::ElementView;

use super::container_index::CONTAINER_BITSET_WORDS;

const CHAIN_SLOTS: usize = 4096;
const CHAIN_MASK: usize = CHAIN_SLOTS - 1;
const SHARING_SLOTS: usize = 256;
const SHARING_SETS: usize = SHARING_SLOTS / 4;
const CLASS_POOL_INIT_CAP: usize = 128;
pub(crate) const UNSHARED_CHAIN_ID: u32 = u32::MAX;

#[derive(Clone, Copy, Default)]
pub(crate) struct AncestorChainEntry {
    pub parent_chain_id: u32,
    pub relevant_attr_hash: u64,
    pub class_hash: u64,
    pub lang_str_id: u32,
    pub tag_atom: u32,
    pub id_atom: u32,
    pub class_start: u32,
    pub class_len: u16,
    pub pseudo_state: u16,
    pub dir: u8,
    pub container_masks: [u64; CONTAINER_BITSET_WORDS],
}

#[derive(Clone, Copy, Default)]
struct ChainSlot {
    epoch: u32,
    entry_idx: u32,
    hash: u64,
}

/// Ephemeral epoch-reused exact ancestor chain interner stored inside `CascadeScratch`
/// (0 bytes persisted in [`StyleArena`], O(1) pass reset via `epoch += 1`).
pub(crate) struct AncestorChainTable {
    epoch: u32,
    slots: Vec<ChainSlot>,
    entries: Vec<AncestorChainEntry>,
    class_pool: Vec<u32>,
}

impl Default for AncestorChainTable {
    fn default() -> Self {
        Self {
            epoch: 1,
            slots: vec![ChainSlot::default(); CHAIN_SLOTS],
            entries: Vec::with_capacity(256),
            class_pool: Vec::with_capacity(CLASS_POOL_INIT_CAP),
        }
    }
}

impl AncestorChainTable {
    pub fn begin_pass(&mut self) {
        self.epoch = self.epoch.wrapping_add(1).max(1);
        if self.epoch == 1 {
            for s in &mut self.slots {
                s.epoch = 0;
            }
        }
        self.entries.clear();
        self.entries.push(AncestorChainEntry::default());
        self.class_pool.clear();
    }

    pub fn intern_node<'a, E: ElementView<'a>>(
        &mut self,
        parent_chain_id: u32,
        elem: E,
        relevant_attrs: &[u32],
        lang_str_id: u32,
        container_masks: [u64; CONTAINER_BITSET_WORDS],
    ) -> u32 {
        if parent_chain_id == UNSHARED_CHAIN_ID {
            return UNSHARED_CHAIN_ID;
        }
        let cs = elem.class_atoms();
        let class_len = cs.len().min(u16::MAX as usize);
        let cs_trimmed = &cs[..class_len];
        let class_hash = hash_u32_slice_64(cs_trimmed);
        let relevant_attr_hash = elem.relevant_attr_hash(relevant_attrs);
        let tag_atom = elem.tag_atom();
        let id_atom = elem.id_atom();
        let pseudo_state = elem.pseudo_state().0;
        let dir = elem.directionality() as u8;
        let h = hash_chain_fields(
            parent_chain_id,
            relevant_attr_hash,
            class_hash,
            lang_str_id,
            tag_atom,
            id_atom,
            pseudo_state,
            dir,
            class_len as u16,
            &container_masks,
        );
        let mut idx = (h as usize) & CHAIN_MASK;
        for _ in 0..CHAIN_SLOTS {
            let slot = self.slots[idx];
            if slot.epoch != self.epoch {
                let class_start = self.class_pool.len() as u32;
                self.class_pool.extend_from_slice(cs_trimmed);
                let id = self.entries.len() as u32;
                self.entries.push(AncestorChainEntry {
                    parent_chain_id,
                    relevant_attr_hash,
                    class_hash,
                    lang_str_id,
                    tag_atom,
                    id_atom,
                    class_start,
                    class_len: class_len as u16,
                    pseudo_state,
                    dir,
                    container_masks,
                });
                self.slots[idx] = ChainSlot {
                    epoch: self.epoch,
                    entry_idx: id,
                    hash: h,
                };
                return id;
            }
            let ex = &self.entries[slot.entry_idx as usize];
            if slot.hash == h
                && ex.parent_chain_id == parent_chain_id
                && ex.relevant_attr_hash == relevant_attr_hash
                && ex.class_hash == class_hash
                && ex.lang_str_id == lang_str_id
                && ex.tag_atom == tag_atom
                && ex.id_atom == id_atom
                && ex.pseudo_state == pseudo_state
                && ex.dir == dir
                && usize::from(ex.class_len) == class_len
                && ex.container_masks == container_masks
                && self
                    .class_pool
                    .get(ex.class_start as usize..ex.class_start as usize + class_len)
                    == Some(cs_trimmed)
            {
                return slot.entry_idx;
            }
            idx = (idx + 1) & CHAIN_MASK;
        }
        UNSHARED_CHAIN_ID
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SharingKey<'a> {
    pub ancestor_chain_id: u32,
    pub relevant_attr_hash: u64,
    pub struct_sig: u64,
    pub container_masks: [u64; CONTAINER_BITSET_WORDS],
    pub lang_hash: u64,
    pub class_hash: u64,
    pub set_base: usize,
    pub classes: &'a [u32],
    pub tag_atom: u32,
    pub parent_inh_id: u32,
    pub parent_non_inh_id: u32,
    pub prev_sib_tag: u32,
    pub next_sib_tag: u32,
    pub pseudo_state: u16,
    pub dir: u8,
    pub struct_flags: u8,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SharingSlot {
    pub ancestor_chain_id: u32,
    pub relevant_attr_hash: u64,
    pub struct_sig: u64,
    pub container_masks: [u64; CONTAINER_BITSET_WORDS],
    pub lang_hash: u64,
    pub class_hash: u64,
    pub class_start: u32,
    pub class_len: u16,
    pub before_pair: Option<(u32, u32)>,
    pub after_pair: Option<(u32, u32)>,
    pub tag_atom: u32,
    pub parent_inh_id: u32,
    pub parent_non_inh_id: u32,
    pub prev_sib_tag: u32,
    pub next_sib_tag: u32,
    pub inherited_id: u32,
    pub non_inherited_id: u32,
    pub rule_node_id: u32,
    pub pseudo_state: u16,
    pub dir: u8,
    pub struct_flags: u8,
    pub valid_epoch: u32,
}

/// 4-way set-associative epoch-gated Style Sharing Cache inside `CascadeScratch`.
pub(crate) struct SharingCache {
    epoch: u32,
    slots: Vec<SharingSlot>,
    class_pool: Vec<u32>,
}

impl Default for SharingCache {
    fn default() -> Self {
        Self {
            epoch: 1,
            slots: vec![SharingSlot::default(); SHARING_SLOTS],
            class_pool: Vec::with_capacity(CLASS_POOL_INIT_CAP),
        }
    }
}

impl SharingCache {
    pub fn begin_pass(&mut self) {
        self.epoch = self.epoch.wrapping_add(1).max(1);
        if self.epoch == 1 {
            for s in &mut self.slots {
                s.valid_epoch = 0;
            }
        }
        self.class_pool.clear();
    }

    #[expect(clippy::too_many_arguments)]
    #[inline]
    pub fn build_key<'a, E: ElementView<'a>>(
        elem: E,
        ancestor_chain_id: u32,
        parent_handle: NodeStyleHandle,
        relevant_attrs: &[u32],
        struct_sig: u64,
        container_masks: [u64; CONTAINER_BITSET_WORDS],
        has_overflow_containers: bool,
        arena: &StyleArena,
    ) -> Option<SharingKey<'a>> {
        if ancestor_chain_id == UNSHARED_CHAIN_ID
            || has_overflow_containers
            || elem.id_atom() != 0
            || elem.is_root()
            || elem.inline_style().is_some()
            || elem.container_size().is_some()
        {
            return None;
        }
        let raw_classes = elem.class_atoms();
        let classes = &raw_classes[..raw_classes.len().min(u16::MAX as usize)];
        let class_hash = hash_u32_slice_64(classes);

        let tag_atom = elem.tag_atom();
        let relevant_attr_hash = elem.relevant_attr_hash(relevant_attrs);
        let pseudo_state = elem.pseudo_state().0;
        let dir = elem.directionality() as u8;
        let lang_hash = match elem.lang() {
            Some(l) => {
                let trimmed = l.trim();
                if trimmed.is_empty() {
                    0
                } else {
                    hash_str_64(trimmed)
                }
            }
            None => {
                let p_lang_id = arena
                    .hot_inherited
                    .get(parent_handle.inherited_id() as usize)
                    .map_or(0, |r| r.effective_lang_str_id);
                if p_lang_id == 0 {
                    0
                } else {
                    hash_str_64(arena.get_string(p_lang_id))
                }
            }
        };

        let child_idx = elem.child_index();
        let sib_count = elem.sibling_count();
        let prev = elem.prev_sibling();
        let next = elem.next_sibling();

        let struct_flags = u8::from(elem.is_empty())
            | (u8::from(child_idx == 1) << 1)
            | (u8::from(child_idx == sib_count) << 2)
            | (u8::from(prev.is_some()) << 3)
            | (u8::from(next.is_some()) << 4)
            | (u8::from(sib_count == 1) << 5);
        let prev_sib_tag = prev.map_or(0, |s| s.tag_atom());
        let next_sib_tag = next.map_or(0, |s| s.tag_atom());

        let mut h = relevant_attr_hash
            ^ struct_sig
            ^ class_hash
            ^ container_masks[0]
            ^ container_masks[1].rotate_left(13)
            ^ container_masks[2].rotate_left(29)
            ^ container_masks[3].rotate_left(47)
            ^ lang_hash
            ^ (u64::from(ancestor_chain_id).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        h ^= u64::from(tag_atom).wrapping_mul(0x2545_F491_4F6C_DD1D);
        h ^= u64::from(pseudo_state) | (u64::from(struct_flags) << 16) | (u64::from(dir) << 24);
        h ^= u64::from(parent_handle.inherited_id()) << 32;
        let set_base = ((h as usize) & (SHARING_SETS - 1)) * 4;

        Some(SharingKey {
            ancestor_chain_id,
            relevant_attr_hash,
            struct_sig,
            container_masks,
            lang_hash,
            class_hash,
            set_base,
            classes,
            tag_atom,
            parent_inh_id: parent_handle.inherited_id(),
            parent_non_inh_id: parent_handle.non_inherited_id(),
            prev_sib_tag,
            next_sib_tag,
            pseudo_state,
            dir,
            struct_flags,
        })
    }

    #[inline]
    pub fn lookup(&self, key: &SharingKey<'_>) -> Option<&SharingSlot> {
        let base = key.set_base;
        for i in 0..4 {
            let slot = &self.slots[base + i];
            if slot.valid_epoch == self.epoch
                && slot.ancestor_chain_id == key.ancestor_chain_id
                && slot.tag_atom == key.tag_atom
                && slot.class_hash == key.class_hash
                && usize::from(slot.class_len) == key.classes.len()
                && slot.pseudo_state == key.pseudo_state
                && slot.dir == key.dir
                && slot.struct_flags == key.struct_flags
                && slot.parent_inh_id == key.parent_inh_id
                && slot.parent_non_inh_id == key.parent_non_inh_id
                && slot.lang_hash == key.lang_hash
                && slot.prev_sib_tag == key.prev_sib_tag
                && slot.next_sib_tag == key.next_sib_tag
                && slot.relevant_attr_hash == key.relevant_attr_hash
                && slot.struct_sig == key.struct_sig
                && slot.container_masks == key.container_masks
                && self
                    .class_pool
                    .get(slot.class_start as usize..slot.class_start as usize + key.classes.len())
                    == Some(key.classes)
            {
                return Some(slot);
            }
        }
        None
    }

    #[inline]
    pub fn insert(
        &mut self,
        key: &SharingKey<'_>,
        inherited_id: u32,
        non_inherited_id: u32,
        rule_node_id: u32,
        before_pair: Option<(u32, u32)>,
        after_pair: Option<(u32, u32)>,
    ) {
        let base = key.set_base;
        let mut target = base;
        for i in 0..4 {
            if self.slots[base + i].valid_epoch != self.epoch {
                target = base + i;
                break;
            }
        }
        let class_start = self.class_pool.len() as u32;
        self.class_pool.extend_from_slice(key.classes);
        self.slots[target] = SharingSlot {
            ancestor_chain_id: key.ancestor_chain_id,
            relevant_attr_hash: key.relevant_attr_hash,
            struct_sig: key.struct_sig,
            container_masks: key.container_masks,
            lang_hash: key.lang_hash,
            class_hash: key.class_hash,
            class_start,
            class_len: key.classes.len() as u16,
            before_pair,
            after_pair,
            tag_atom: key.tag_atom,
            parent_inh_id: key.parent_inh_id,
            parent_non_inh_id: key.parent_non_inh_id,
            prev_sib_tag: key.prev_sib_tag,
            next_sib_tag: key.next_sib_tag,
            inherited_id,
            non_inherited_id,
            rule_node_id,
            pseudo_state: key.pseudo_state,
            dir: key.dir,
            struct_flags: key.struct_flags,
            valid_epoch: self.epoch,
        };
    }
}

#[expect(clippy::too_many_arguments)]
fn hash_chain_fields(
    parent_chain_id: u32,
    relevant_attr_hash: u64,
    class_hash: u64,
    lang_str_id: u32,
    tag_atom: u32,
    id_atom: u32,
    pseudo_state: u16,
    dir: u8,
    class_len: u16,
    container_masks: &[u64; CONTAINER_BITSET_WORDS],
) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0100_0000_01B3);
    };
    mix(&mut h, u64::from(parent_chain_id));
    mix(&mut h, relevant_attr_hash);
    mix(&mut h, class_hash);
    mix(&mut h, u64::from(lang_str_id));
    mix(&mut h, (u64::from(tag_atom) << 32) | u64::from(id_atom));
    mix(
        &mut h,
        u64::from(pseudo_state) | (u64::from(dir) << 16) | (u64::from(class_len) << 32),
    );
    for &m in container_masks {
        mix(&mut h, m);
    }
    h
}

#[inline]
fn hash_u32_slice_64(items: &[u32]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &v in items {
        h ^= u64::from(v);
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    h
}

#[inline]
pub(crate) fn hash_str_64(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in s.bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    h
}
