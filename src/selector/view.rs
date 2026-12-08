use super::bloom::AncestorBloom;

/// Interactive pseudo-state bitflags tracked per DOM node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct PseudoState(pub u16);

impl PseudoState {
    pub const HOVER: u16 = 1 << 0;
    pub const ACTIVE: u16 = 1 << 1;
    pub const FOCUS: u16 = 1 << 2;
    pub const FOCUS_VISIBLE: u16 = 1 << 3;
    pub const DISABLED: u16 = 1 << 4;
    pub const CHECKED: u16 = 1 << 5;
    pub const FOCUS_WITHIN: u16 = 1 << 6;
    pub const ENABLED: u16 = 1 << 7;
    pub const LINK: u16 = 1 << 8;
    pub const VISITED: u16 = 1 << 9;
    pub const RTL: u16 = 1 << 10;

    #[inline(always)]
    pub const fn has(self, flag: u16) -> bool {
        (self.0 & flag) != 0
    }

    #[inline(always)]
    pub fn set(&mut self, flag: u16, on: bool) {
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
        const MAX_SIBLING_SCAN: usize = 65_536;
        let tag = self.tag_atom();
        let mut count = 1usize;
        let mut cur = self.prev_sibling();
        let mut steps = 0usize;
        while let Some(s) = cur
            && steps < MAX_SIBLING_SCAN
        {
            if s.tag_atom() == tag {
                count += 1;
            }
            cur = s.prev_sibling();
            steps += 1;
        }
        count
    }

    fn type_sibling_count(self) -> usize {
        const MAX_SIBLING_SCAN: usize = 65_536;
        let tag = self.tag_atom();
        let mut count = 1usize;
        let mut cur = self.prev_sibling();
        let mut steps = 0usize;
        while let Some(s) = cur
            && steps < MAX_SIBLING_SCAN
        {
            if s.tag_atom() == tag {
                count += 1;
            }
            cur = s.prev_sibling();
            steps += 1;
        }
        let mut next = self.next_sibling();
        steps = 0;
        while let Some(s) = next
            && steps < MAX_SIBLING_SCAN
        {
            if s.tag_atom() == tag {
                count += 1;
            }
            next = s.next_sibling();
            steps += 1;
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
