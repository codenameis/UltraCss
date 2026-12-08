use crate::arena::{NodeStyleHandle, StyleArena};
use crate::selector::ElementView;

use super::container_index::CONTAINER_BITSET_WORDS;

pub(crate) const MAX_SHARED_CLASSES: usize = 8;
const CHAIN_SLOTS: usize = 4096;
const CHAIN_MASK: usize = CHAIN_SLOTS - 1;
const SHARING_SLOTS: usize = 256;
const SHARING_SETS: usize = SHARING_SLOTS / 4;
pub(crate) const UNSHARED_CHAIN_ID: u32 = u32::MAX;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AncestorChainEntry {
    pub parent_chain_id: u32,
    pub relevant_attr_hash: u64,
    pub lang_str_id: u32,
    pub tag_atom: u32,
    pub id_atom: u32,
    pub classes: [u32; MAX_SHARED_CLASSES],
    pub pseudo_state: u16,
    pub dir: u8,
    pub class_count: u8,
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
}

impl Default for AncestorChainTable {
    fn default() -> Self {
        Self {
            epoch: 1,
            slots: vec![ChainSlot::default(); CHAIN_SLOTS],
            entries: Vec::with_capacity(256),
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
    }

    pub fn intern_node<'a, E: ElementView<'a>>(
        &mut self,
        parent_chain_id: u32,
        elem: E,
        relevant_attrs: &[u32],
        lang_str_id: u32,
        container_masks: [u64; CONTAINER_BITSET_WORDS],
    ) -> u32 {
        if parent_chain_id == UNSHARED_CHAIN_ID || elem.class_atoms().len() > MAX_SHARED_CLASSES {
            return UNSHARED_CHAIN_ID;
        }
        let mut classes = [0u32; MAX_SHARED_CLASSES];
        let cs = elem.class_atoms();
        classes[..cs.len()].copy_from_slice(cs);
        let entry = AncestorChainEntry {
            parent_chain_id,
            relevant_attr_hash: elem.relevant_attr_hash(relevant_attrs),
            lang_str_id,
            tag_atom: elem.tag_atom(),
            id_atom: elem.id_atom(),
            classes,
            pseudo_state: elem.pseudo_state().0,
            dir: elem.directionality() as u8,
            class_count: cs.len() as u8,
            container_masks,
        };
        let h = hash_chain_entry(&entry);
        let mut idx = (h as usize) & CHAIN_MASK;
        for _ in 0..CHAIN_SLOTS {
            let slot = self.slots[idx];
            if slot.epoch != self.epoch {
                let id = self.entries.len() as u32;
                self.entries.push(entry);
                self.slots[idx] = ChainSlot {
                    epoch: self.epoch,
                    entry_idx: id,
                    hash: h,
                };
                return id;
            }
            if slot.hash == h && self.entries[slot.entry_idx as usize] == entry {
                return slot.entry_idx;
            }
            idx = (idx + 1) & CHAIN_MASK;
        }
        UNSHARED_CHAIN_ID
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SharingKey {
    pub ancestor_chain_id: u32,
    pub relevant_attr_hash: u64,
    pub struct_sig: u64,
    pub container_masks: [u64; CONTAINER_BITSET_WORDS],
    pub lang_hash: u64,
    pub set_base: usize,
    pub classes: [u32; MAX_SHARED_CLASSES],
    pub tag_atom: u32,
    pub parent_inh_id: u32,
    pub parent_non_inh_id: u32,
    pub prev_sib_tag: u32,
    pub next_sib_tag: u32,
    pub pseudo_state: u16,
    pub dir: u8,
    pub struct_flags: u8,
    pub class_count: u8,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SharingSlot {
    pub ancestor_chain_id: u32,
    pub relevant_attr_hash: u64,
    pub struct_sig: u64,
    pub container_masks: [u64; CONTAINER_BITSET_WORDS],
    pub lang_hash: u64,
    pub classes: [u32; MAX_SHARED_CLASSES],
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
    pub class_count: u8,
    pub valid_epoch: u32,
}

/// 4-way set-associative epoch-gated Style Sharing Cache inside `CascadeScratch`.
pub(crate) struct SharingCache {
    epoch: u32,
    slots: Vec<SharingSlot>,
}

impl Default for SharingCache {
    fn default() -> Self {
        Self {
            epoch: 1,
            slots: vec![SharingSlot::default(); SHARING_SLOTS],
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
    ) -> Option<SharingKey> {
        if ancestor_chain_id == UNSHARED_CHAIN_ID
            || has_overflow_containers
            || elem.id_atom() != 0
            || elem.is_root()
            || elem.inline_style().is_some()
            || elem.container_size().is_some()
        {
            return None;
        }
        let class_slice = elem.class_atoms();
        if class_slice.len() > MAX_SHARED_CLASSES {
            return None;
        }
        let mut classes = [0u32; MAX_SHARED_CLASSES];
        classes[..class_slice.len()].copy_from_slice(class_slice);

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
            ^ container_masks[0]
            ^ container_masks[1].rotate_left(13)
            ^ container_masks[2].rotate_left(29)
            ^ container_masks[3].rotate_left(47)
            ^ lang_hash
            ^ (u64::from(ancestor_chain_id).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        for &c in class_slice {
            h ^= u64::from(c).wrapping_mul(0x517C_C1B7_2722_0A95);
        }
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
            class_count: class_slice.len() as u8,
        })
    }

    #[inline]
    pub fn lookup(&self, key: &SharingKey) -> Option<&SharingSlot> {
        let base = key.set_base;
        for i in 0..4 {
            let slot = &self.slots[base + i];
            if slot.valid_epoch == self.epoch
                && slot.ancestor_chain_id == key.ancestor_chain_id
                && slot.tag_atom == key.tag_atom
                && slot.class_count == key.class_count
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
                && slot.classes[..key.class_count as usize]
                    == key.classes[..key.class_count as usize]
            {
                return Some(slot);
            }
        }
        None
    }

    #[inline]
    pub fn insert(
        &mut self,
        key: &SharingKey,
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
        self.slots[target] = SharingSlot {
            ancestor_chain_id: key.ancestor_chain_id,
            relevant_attr_hash: key.relevant_attr_hash,
            struct_sig: key.struct_sig,
            container_masks: key.container_masks,
            lang_hash: key.lang_hash,
            classes: key.classes,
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
            class_count: key.class_count,
            valid_epoch: self.epoch,
        };
    }
}

fn hash_chain_entry(e: &AncestorChainEntry) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0100_0000_01B3);
    };
    mix(&mut h, u64::from(e.parent_chain_id));
    mix(&mut h, e.relevant_attr_hash);
    mix(&mut h, u64::from(e.lang_str_id));
    mix(&mut h, (u64::from(e.tag_atom) << 32) | u64::from(e.id_atom));
    mix(
        &mut h,
        u64::from(e.pseudo_state) | (u64::from(e.dir) << 16) | (u64::from(e.class_count) << 24),
    );
    for &m in &e.container_masks {
        mix(&mut h, m);
    }
    for &c in &e.classes[..e.class_count as usize] {
        mix(&mut h, u64::from(c));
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
