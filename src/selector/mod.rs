pub mod atom;
pub mod bloom;
pub mod bytecode;
pub mod matcher;
pub mod parse;
mod parse_pseudo;
pub mod view;

pub use atom::{AtomTable, HOST_LOCAL_ATOM_BIT, is_host_local_atom};
pub use bloom::AncestorBloom;
pub use bytecode::{
    AttrOp, CascadeOrigin, Combinator, CompoundView, PSEUDO_ELEMENT_SLOTS, PseudoElement, Selector,
    SelectorPool, SimpleOp, UNLAYERED_LAYER, pack_cascade_key, pack_cascade_key_with_origin,
    pack_specificity,
};
pub use matcher::{matches_rfc4647_extended, matches_selector, matches_selector_with_scope};
pub(crate) use parse::parse_relative_selector_list_into;
pub use parse::{MAX_SELECTOR_DEPTH, parse_selector_list_into};
pub use view::{ContainerSize, DomDirectionality, ElementView, PseudoState};
