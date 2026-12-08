mod at_rules;
mod decls;
mod index;
mod stylesheet;

use crate::bytecode::DeclBlock;
use crate::registry::PropertyId;
use crate::selector::Selector;

pub use crate::invalidation::InvalidationIndex;
pub use crate::media::{MediaActiveMask, MediaEnv, MediaType, eval_media_query};
pub use crate::selector::{CascadeOrigin, UNLAYERED_LAYER};
pub use at_rules::eval_supports_condition;
pub(crate) use decls::parse_inline_declarations;
pub use index::CsrIndex;
pub use stylesheet::Stylesheet;

/// Maximum nested rule / at-rule recursion depth tolerated before emitting a syntax diagnostic.
pub const MAX_PARSE_DEPTH: usize = 64;
/// Sentinel used inside [`RuleFastHeader`] when `media_idx` or `container_idx` is absent.
pub(crate) const HEADER_NONE_IDX: u16 = u16::MAX;

pub(crate) const RULE_FLAG_HAS_IMPORTANT: u16 = 1 << 0;
pub(crate) const RULE_FLAG_HAS_EARLY_PROPS: u16 = 1 << 1;
pub(crate) const RULE_FLAG_HAS_CUSTOM_PROPS: u16 = 1 << 2;
pub(crate) const RULE_FLAG_USES_VAR: u16 = 1 << 3;
pub(crate) const RULE_FLAG_USES_CQ_UNITS: u16 = 1 << 4;
pub(crate) const RULE_FLAG_USES_ROOT_FONT_UNITS: u16 = 1 << 5;
pub(crate) const RULE_FLAG_USES_LOGICAL: u16 = 1 << 6;
pub(crate) const RULE_FLAG_HAS_REVERT: u16 = 1 << 7;

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Stylesheet>();
};

const _: () = {
    assert!(core::mem::size_of::<RuleFastHeader>() == 16);
};

/// 16-byte dense selector header stored in cache-linear prefilter arrays alongside [`Stylesheet::rules`].
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct RuleFastHeader {
    pub bloom_lo: u64,
    pub pseudo_mask: u16,
    pub flags: u16,
    pub media_idx: u16,
    pub container_idx: u16,
}

impl Default for RuleFastHeader {
    fn default() -> Self {
        Self {
            bloom_lo: 0,
            pseudo_mask: 0,
            flags: 0,
            media_idx: HEADER_NONE_IDX,
            container_idx: HEADER_NONE_IDX,
        }
    }
}

/// Single `--custom-property: value` entry referencing [`crate::bytecode::DeclarationPool::text`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct CustomDecl {
    pub name_atom: u32,
    pub val_off: u32,
    pub val_len: u16,
    pub important: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct InlineCustomSpan {
    pub name_off: u32,
    pub name_len: u16,
    pub val_off: u32,
    pub val_len: u16,
    pub important: bool,
}

/// Compiled style rule stored in [`Stylesheet`].
#[derive(Clone, Debug)]
pub(crate) struct CssRule {
    pub selector: Selector,
    pub decls: DeclBlock,
    pub custom_start: u32,
    pub custom_len: u16,
    pub origin: CascadeOrigin,
    pub layer_order: u16,
    pub media_idx: Option<u16>,
    pub container_idx: Option<u16>,
    pub flags: u16,
    pub cascade_normal_key: u64,
    pub cascade_imp_key: u64,
}

/// Single keyframe stop parsed inside an `@keyframes` rule.
#[derive(Clone, Debug)]
pub struct KeyframeStop {
    pub selector: String,
    pub decls: DeclBlock,
}

/// Structured `@keyframes` rule retaining parsed stops and declarations.
#[derive(Clone, Debug)]
pub struct KeyframesRule {
    pub name: String,
    pub stops: Vec<KeyframeStop>,
}

/// Structured `@font-face` rule descriptor metadata including `unicode-range` and Fonts L4 variable axes.
#[derive(Clone, Debug)]
pub struct FontFaceRule {
    pub font_family: String,
    pub src: String,
    pub font_weight: String,
    pub font_style: String,
    pub font_display: String,
    pub unicode_ranges: Vec<(u32, u32)>,
    pub weight_range: (f32, f32),
    pub stretch_range: (f32, f32),
    pub style_oblique_deg: Option<(f32, f32)>,
}

impl Default for FontFaceRule {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            src: String::new(),
            font_weight: String::new(),
            font_style: String::new(),
            font_display: String::new(),
            unicode_ranges: Vec::new(),
            weight_range: (400.0, 400.0),
            stretch_range: (100.0, 100.0),
            style_oblique_deg: None,
        }
    }
}

/// Structured `@container` rule tracking query condition, optional container name, and contained rules.
#[derive(Clone, Debug)]
pub struct ContainerRule {
    pub name: Option<String>,
    pub query: String,
    pub rule_range: (usize, usize),
    pub parent_container: Option<u16>,
}

/// Checks if a property ID represents a layout-affecting property (for 2-stage Damage gating).
#[inline(always)]
pub fn is_layout_damage_prop(pid: PropertyId) -> bool {
    let idx = pid.0 as usize;
    let word = idx / 64;
    let bit = idx % 64;
    crate::registry::LAYOUT_DAMAGE_MASK
        .get(word)
        .is_some_and(|&mask| (mask & (1u64 << bit)) != 0)
}
