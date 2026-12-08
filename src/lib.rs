#![forbid(unsafe_code)]
//! UltraCSS: zero-bloat CSS engine with 16-byte static descriptors and sparse arenas.

pub mod arena;
pub mod bytecode;
pub mod calc;
pub mod calc_linear;
pub mod cascade;
pub mod color;
pub mod error;
pub mod i18n;
pub mod invalidation;
mod invalidation_map;
pub mod media;
pub mod parser;
pub mod registry;
pub mod selector;
pub mod tokenizer;
pub mod values;
pub(crate) mod var_eval;

pub use arena::{
    ColdInherited, ComputedStyleRef, DAMAGE_COMPOSITE, DAMAGE_CONTAINER, DAMAGE_LAYOUT, DAMAGE_NONE,
    DAMAGE_PAINT, FontFamilyIter, HANDLE_ID_MAX, NodeStyleHandle, PseudoEntry, RULE_NODE_UNSHARED,
    RuleTreeNode, ShadowSlice, StyleArena,
};
pub use cascade::{CascadeStats, StyleEngine, has_layout_damage, prop_causes_layout};
pub use color::{CssColor, Rgba8};
pub use error::CssError;
pub use values::ShadowLayer;
pub use i18n::{
    FontMetrics, FontMetricsProvider, NoopFontMetrics, WritingModeKey, format_counter,
    lookup_counter_style, resolve_logical_property,
};
pub use invalidation::{
    DomMutation, InvalidationMap, RestyleReport, collect_dirty_closure,
    collect_mutations_closure_with_scratch,
};
pub use media::{ColorGamut, MediaActiveMask, MediaEnv, MediaType, PrefersContrast};
pub use parser::{CascadeOrigin, InvalidationIndex, Stylesheet};
pub use registry::{PropertyId, lookup_longhand, lookup_shorthand, resolve_property_name};
pub use selector::{
    AncestorBloom, AtomTable, ContainerSize, DomDirectionality, ElementView, HOST_LOCAL_ATOM_BIT,
    PseudoState, SelectorPool, is_host_local_atom, matches_rfc4647_extended,
};
pub use values::ComputedValue;
