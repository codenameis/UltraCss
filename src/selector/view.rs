use super::bloom::AncestorBloom;

/// Interactive pseudo-state bitflags tracked per DOM node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct PseudoState(pub u32);

impl PseudoState {
    pub const HOVER: u32 = 1 << 0;
    pub const ACTIVE: u32 = 1 << 1;
    pub const FOCUS: u32 = 1 << 2;
    pub const FOCUS_VISIBLE: u32 = 1 << 3;
    pub const DISABLED: u32 = 1 << 4;
    pub const CHECKED: u32 = 1 << 5;
    pub const FOCUS_WITHIN: u32 = 1 << 6;
    pub const ENABLED: u32 = 1 << 7;
    pub const LINK: u32 = 1 << 8;
    pub const VISITED: u32 = 1 << 9;
    pub const RTL: u32 = 1 << 10;
    pub const PLACEHOLDER_SHOWN: u32 = 1 << 11;
    pub const INDETERMINATE: u32 = 1 << 12;
    pub const READ_ONLY: u32 = 1 << 13;
    pub const READ_WRITE: u32 = 1 << 14;
    pub const REQUIRED: u32 = 1 << 15;
    pub const VALID: u32 = 1 << 16;
    pub const INVALID: u32 = 1 << 17;
    pub const OPEN: u32 = 1 << 18;
    pub const MODAL: u32 = 1 << 19;

    #[inline(always)]
    pub const fn has(self, flag: u32) -> bool {
        (self.0 & flag) != 0
    }

    #[inline(always)]
    pub fn set(&mut self, flag: u32, on: bool) {
        if on {
            self.0 |= flag;
        } else {
            self.0 &= !flag;
        }
    }
}

/// Physical axis container measurements (`None` = unknown axis per CSS Containment Level 3).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContainerSize {
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// Resolved DOM element directionality for Selectors Level 4 `:dir(ltr|rtl)`,
/// independent of CSS `direction`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DomDirectionality {
    #[default]
    Ltr = 0,
    Rtl = 1,
}

/// Read-only DOM element view passed to selector matching and cascade without coupling `ultracss`
/// to any concrete DOM storage or layout engine.
pub trait ElementView<'a>: Copy {
    fn node_id(self) -> u64;
    fn tag_atom(self) -> u32;
    fn id_atom(self) -> u32;
    fn class_atoms(self) -> &'a [u32];
    fn attr_value(self, name_atom: u32) -> Option<&'a str>;

    fn inline_style(self) -> Option<&'a str> {
        None
    }

    fn lang(self) -> Option<&'a str> {
        None
    }

    fn directionality(self) -> DomDirectionality {
        if self.pseudo_state().has(PseudoState::RTL) {
            DomDirectionality::Rtl
        } else {
            DomDirectionality::Ltr
        }
    }

    fn container_size(self) -> Option<ContainerSize> {
        None
    }

    fn relevant_attr_hash(self, relevant_atoms: &[u32]) -> u64;
    fn pseudo_state(self) -> PseudoState;
    fn is_root(self) -> bool;
    fn is_empty(self) -> bool;
    fn child_index(self) -> usize;
    fn sibling_count(self) -> usize;

    fn type_index(self) -> usize {
        let tag = self.tag_atom();
        let mut count = 1usize;
        let mut cur = self.prev_sibling();
        while let Some(s) = cur {
            if s.tag_atom() == tag {
                count += 1;
            }
            cur = s.prev_sibling();
        }
        count
    }

    fn type_sibling_count(self) -> usize {
        let tag = self.tag_atom();
        let mut count = 1usize;
        let mut cur = self.prev_sibling();
        while let Some(s) = cur {
            if s.tag_atom() == tag {
                count += 1;
            }
            cur = s.prev_sibling();
        }
        let mut next = self.next_sibling();
        while let Some(s) = next {
            if s.tag_atom() == tag {
                count += 1;
            }
            next = s.next_sibling();
        }
        count
    }

    fn parent(self) -> Option<Self>;
    fn prev_sibling(self) -> Option<Self>;

    fn next_sibling(self) -> Option<Self> {
        None
    }

    fn first_child(self) -> Option<Self> {
        None
    }

    fn parent_bloom(self) -> AncestorBloom;
}
