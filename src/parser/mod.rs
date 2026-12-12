mod at_rules;
mod decls;
mod font_face;
mod index;
mod layers;
mod mask_table;
mod nesting;
mod property_eval;
mod property_rule;
mod scope_import;
mod sheet_set;
mod stylesheet;

use crate::bytecode::DeclBlock;
use crate::registry::PropertyId;
use crate::selector::Selector;

pub use crate::invalidation_map::InvalidationIndex;
pub use crate::media::{
    MediaActiveMask, MediaEnv, MediaQueryEntry, MediaType, PointerAccuracy, eval_media_query,
};
pub use crate::selector::{CascadeOrigin, UNLAYERED_LAYER};
pub use at_rules::eval_supports_condition;
pub(crate) use decls::parse_inline_declarations;
pub use font_face::parse_font_face_src;
pub use index::CsrIndex;
pub(crate) use mask_table::MaskTable;
pub use property_rule::{
    PropertySyntax, RegisteredProperty, SyntaxComponent, SyntaxMultiplier, SyntaxType,
    parse_syntax_descriptor, validate_and_compute_registered_value,
};
pub(crate) use property_rule::{needs_element_context_for_registered_value, parse_property_rule};
pub(crate) use scope_import::{MAX_SCOPE_ANCESTOR_HOPS, parse_import_rule, parse_scope_rule};
pub use sheet_set::{SheetHandle, StyleSheetSet};
pub use stylesheet::Stylesheet;

/// Maximum nested rule / at-rule recursion depth tolerated before emitting a syntax diagnostic.
pub const MAX_PARSE_DEPTH: usize = 64;
/// Sentinel used inside [`RuleFastHeader`] when `media_idx` or `container_idx` is absent.
pub const HEADER_NONE_IDX: u16 = u16::MAX;

pub const RULE_FLAG_HAS_IMPORTANT: u16 = 1 << 0;
pub const RULE_FLAG_HAS_EARLY_PROPS: u16 = 1 << 1;
pub const RULE_FLAG_HAS_CUSTOM_PROPS: u16 = 1 << 2;
pub const RULE_FLAG_USES_VAR: u16 = 1 << 3;
pub const RULE_FLAG_USES_CQ_UNITS: u16 = 1 << 4;
pub const RULE_FLAG_USES_ROOT_FONT_UNITS: u16 = 1 << 5;
pub const RULE_FLAG_USES_LOGICAL: u16 = 1 << 6;
pub const RULE_FLAG_HAS_REVERT: u16 = 1 << 7;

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
pub struct RuleFastHeader {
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
pub struct CustomDecl {
    pub name_atom: u32,
    pub val_off: u32,
    pub val_len: u16,
    pub important: bool,
}

/// Compiled style rule stored in [`Stylesheet`].
#[derive(Clone, Debug)]
pub struct CssRule {
    pub selector: Selector,
    pub decls: DeclBlock,
    pub custom_start: u32,
    pub custom_len: u16,
    pub origin: CascadeOrigin,
    pub layer_order: u16,
    pub source_order: u32,
    pub media_idx: Option<u16>,
    pub container_idx: Option<u16>,
    pub scope_idx: Option<u16>,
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

impl KeyframeStop {
    /// Parses comma-separated keyframe stop offsets (`from`, `to`, or `<pct>%`) into `[0.0, 1.0]`.
    pub fn parsed_offsets(&self) -> Vec<f32> {
        let mut out = Vec::new();
        for raw in self.selector.split(',') {
            let tok = raw.trim();
            if tok.eq_ignore_ascii_case("from") {
                out.push(0.0);
            } else if tok.eq_ignore_ascii_case("to") {
                out.push(1.0);
            } else if let Some(num_str) = tok.strip_suffix('%')
                && let Ok(pct) = num_str.parse::<f32>()
                && pct.is_finite()
            {
                out.push((pct * 0.01).clamp(0.0, 1.0));
            }
        }
        out
    }
}

/// Structured `@keyframes` rule retaining parsed stops and declarations.
#[derive(Clone, Debug)]
pub struct KeyframesRule {
    pub name: String,
    pub stops: Vec<KeyframeStop>,
}

/// Single structured entry parsed from a `@font-face` `src` descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontFaceSrc {
    Url {
        url: String,
        format: Option<String>,
        tech: Vec<String>,
    },
    Local(String),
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
    /// Percentage multiplier from `ascent-override` (`None` means `normal`).
    pub ascent_override: Option<f32>,
    /// Percentage multiplier from `descent-override` (`None` means `normal`).
    pub descent_override: Option<f32>,
    /// Percentage multiplier from `line-gap-override` (`None` means `normal`).
    pub line_gap_override: Option<f32>,
}

impl FontFaceRule {
    /// Parses `self.src` into structured [`FontFaceSrc`] entries (`url(...)` / `local(...)`).
    pub fn parsed_src(&self) -> Vec<FontFaceSrc> {
        parse_font_face_src(&self.src)
    }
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
            ascent_override: None,
            descent_override: None,
            line_gap_override: None,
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

/// Parsed `@import` rule metadata collected without performing file or network I/O.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportRule {
    pub url: String,
    pub layer: Option<String>,
    pub supports: Option<String>,
    pub media: Option<String>,
}

/// Parsed `@scope` rule capturing root selector list, optional limit selector list,
/// enclosing parent scope, and rule index range.
#[derive(Clone, Debug)]
pub struct ScopeRule {
    pub start: Option<Vec<Selector>>,
    pub end: Option<Vec<Selector>>,
    pub parent_scope: Option<u16>,
    pub rule_range: (usize, usize),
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
