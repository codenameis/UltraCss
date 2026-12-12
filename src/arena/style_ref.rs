use crate::color::{CssColor, Rgba8};
use crate::i18n::logical::WritingModeKey;
use crate::registry::{
    PROP_BACKGROUND_COLOR, PROP_COLOR, PROP_CONTAINER_NAME, PROP_CONTAINER_TYPE, PROP_FONT_SIZE,
    PropertyId, descriptor, keyword_str,
};
use crate::selector::PseudoElement;
use crate::values::{ComputedValue, ShadowLayer};

use super::cold::{ColdInherited, CustomVarPair};
use super::handle::{
    DAMAGE_COMPOSITE, DAMAGE_CONTAINER, DAMAGE_LAYOUT, DAMAGE_PAINT, NodeStyleHandle,
};
use super::mod_arena::StyleArena;

const DEFAULT_FONT_PX: f32 = 16.0;

/// Zero-copy view over `box-shadow` layers avoiding `Vec` heap allocation in steady state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShadowSlice<'a> {
    Empty,
    Single(ShadowLayer),
    Multi(&'a [ShadowLayer]),
}

impl<'a> ShadowSlice<'a> {
    #[inline]
    pub const fn is_empty(self) -> bool {
        matches!(self, Self::Empty)
    }

    #[inline]
    pub const fn len(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Single(_) => 1,
            Self::Multi(s) => s.len(),
        }
    }

    #[inline]
    pub fn iter(self) -> ShadowSliceIter<'a> {
        ShadowSliceIter {
            inner: self,
            idx: 0,
        }
    }

    pub fn to_vec(self) -> Vec<ShadowLayer> {
        match self {
            Self::Empty => Vec::new(),
            Self::Single(s) => vec![s],
            Self::Multi(s) => s.to_vec(),
        }
    }
}

/// Iterator over a [`ShadowSlice`].
pub struct ShadowSliceIter<'a> {
    inner: ShadowSlice<'a>,
    idx: usize,
}

impl<'a> Iterator for ShadowSliceIter<'a> {
    type Item = ShadowLayer;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self.inner {
            ShadowSlice::Empty => None,
            ShadowSlice::Single(layer) if self.idx == 0 => {
                self.idx = 1;
                Some(layer)
            }
            ShadowSlice::Single(_) => None,
            ShadowSlice::Multi(slice) => {
                let item = slice.get(self.idx).copied()?;
                self.idx += 1;
                Some(item)
            }
        }
    }
}

/// Zero-copy iterator over interned `font-family` fallback names in [`StyleArena`].
pub struct FontFamilyIter<'a> {
    arena: &'a StyleArena,
    str_ids: &'a [u32],
    pos: usize,
}

impl<'a> FontFamilyIter<'a> {
    pub(crate) fn new(arena: &'a StyleArena, str_ids: &'a [u32]) -> Self {
        Self {
            arena,
            str_ids,
            pos: 0,
        }
    }
}

impl<'a> Iterator for FontFamilyIter<'a> {
    type Item = &'a str;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let id = *self.str_ids.get(self.pos)?;
        self.pos += 1;
        Some(self.arena.get_string(id))
    }
}

/// Borrowed typed view over a single node's (or pseudo-element's) computed CSS properties.
#[derive(Clone, Copy)]
pub struct ComputedStyleRef<'a> {
    pub(crate) arena: &'a StyleArena,
    pub(crate) node_id: Option<usize>,
    pub(crate) inherited_id: u32,
    pub(crate) non_inherited_id: u32,
    pub(crate) handle: NodeStyleHandle,
    pub(crate) pseudo_state_hi: u16,
}

impl<'a> ComputedStyleRef<'a> {
    #[inline]
    pub const fn inherited_id(self) -> u32 {
        self.inherited_id
    }

    #[inline]
    pub const fn non_inherited_id(self) -> u32 {
        self.non_inherited_id
    }

    #[inline]
    pub const fn rule_node_id(self) -> u32 {
        self.handle.rule_node_id()
    }

    #[inline]
    pub const fn handle(self) -> NodeStyleHandle {
        self.handle
    }

    #[inline]
    pub const fn pseudo_state(self) -> u32 {
        ((self.pseudo_state_hi as u32) << 16) | (self.handle.pseudo_state() as u32)
    }

    #[inline]
    pub fn pseudo_state_u32(self) -> u32 {
        self.pseudo_state()
    }

    #[inline]
    pub const fn damage_flags(self) -> u8 {
        self.handle.damage_flags()
    }

    #[inline]
    pub const fn has_layout_damage(self) -> bool {
        (self.handle.damage_flags() & DAMAGE_LAYOUT) != 0
    }

    #[inline]
    pub const fn has_paint_damage(self) -> bool {
        (self.handle.damage_flags() & DAMAGE_PAINT) != 0
    }

    #[inline]
    pub const fn has_composite_damage(self) -> bool {
        (self.handle.damage_flags() & DAMAGE_COMPOSITE) != 0
    }

    #[inline]
    pub const fn has_container_damage(self) -> bool {
        (self.handle.damage_flags() & DAMAGE_CONTAINER) != 0
    }

    #[inline]
    pub fn get(self, pid: PropertyId) -> ComputedValue {
        self.arena
            .get_computed_for_pair(self.inherited_id, self.non_inherited_id, pid)
    }

    #[inline]
    pub fn color(self) -> Rgba8 {
        match self.get(PROP_COLOR) {
            ComputedValue::Color(CssColor::Rgba(c)) => c,
            _ => Rgba8::BLACK,
        }
    }

    #[inline]
    pub fn background_color(self) -> Rgba8 {
        match self.get(PROP_BACKGROUND_COLOR) {
            ComputedValue::Color(CssColor::Rgba(c)) => c,
            ComputedValue::Color(CssColor::CurrentColor) => self.color(),
            ComputedValue::Keyword(idx) => {
                if let Some(desc) = descriptor(PROP_BACKGROUND_COLOR)
                    && keyword_str(desc, idx)
                        .is_some_and(|kw| kw.eq_ignore_ascii_case("currentcolor"))
                {
                    self.color()
                } else {
                    Rgba8::TRANSPARENT
                }
            }
            _ => Rgba8::TRANSPARENT,
        }
    }

    #[inline]
    pub fn font_size_px(self) -> f32 {
        match self.get(PROP_FONT_SIZE) {
            ComputedValue::LengthPx(px) if px.is_finite() && px > 0.0 => px,
            _ => DEFAULT_FONT_PX,
        }
    }

    #[inline]
    pub fn box_shadow_layers(self) -> ShadowSlice<'a> {
        self.arena.box_shadow_slice(self.non_inherited_id)
    }

    #[inline]
    pub fn effective_lang(self) -> &'a str {
        let id = self
            .arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(0, |h| h.effective_lang_str_id);
        self.arena.get_string(id)
    }

    #[inline]
    pub fn effective_lang_id(self) -> u32 {
        self.arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(0, |h| h.effective_lang_str_id)
    }

    #[inline]
    pub fn font_family_names(self) -> FontFamilyIter<'a> {
        let sid = self
            .arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(0, |h| h.font_family_slice_id);
        self.arena.font_family_iter(sid)
    }

    #[inline]
    pub fn writing_mode_key(self) -> WritingModeKey {
        self.arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(WritingModeKey::HORIZONTAL_LTR, |h| h.writing_mode_key())
    }

    #[inline]
    pub fn i18n_bits(self) -> u32 {
        self.arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(0, |h| h.i18n_bits())
    }

    #[inline]
    pub fn cold_inherited(self) -> &'a ColdInherited {
        let cid = self
            .arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(0, |h| h.cold_inh_id);
        self.arena.get_cold_inherited(cid)
    }

    #[inline]
    pub fn container_type(self) -> u16 {
        match self.get(PROP_CONTAINER_TYPE) {
            ComputedValue::Keyword(k) => k,
            _ => 0,
        }
    }

    #[inline]
    pub fn is_size_container(self) -> bool {
        let ctype = self.container_type();
        // `container-type` keywords: 0="normal", 1="size", 2="inline-size", 3="scroll-state"
        ctype == 1 || ctype == 2
    }

    #[inline]
    pub fn container_name(self) -> &'a str {
        match self.get(PROP_CONTAINER_NAME) {
            ComputedValue::InternedText(tid) => self.arena.get_string(tid),
            _ => "",
        }
    }

    #[inline]
    pub fn custom_vars(self) -> &'a [CustomVarPair] {
        let env_id = self
            .arena
            .hot_inherited
            .get(self.inherited_id as usize)
            .map_or(0, |h| h.custom_env_id);
        self.arena.custom_env_slice(env_id)
    }

    #[inline]
    pub fn pseudo_style(self, pseudo: PseudoElement) -> Option<ComputedStyleRef<'a>> {
        let nid = self.node_id?;
        let (pi, pni) = self.arena.pseudo_style(pseudo, nid as u32)?;
        let handle = self.handle.with_ids(pi, pni).ok()?;
        Some(ComputedStyleRef {
            arena: self.arena,
            node_id: None,
            inherited_id: pi,
            non_inherited_id: pni,
            handle,
            pseudo_state_hi: self.pseudo_state_hi,
        })
    }

    #[inline]
    pub fn before(self) -> Option<ComputedStyleRef<'a>> {
        self.pseudo_style(PseudoElement::Before)
    }

    #[inline]
    pub fn after(self) -> Option<ComputedStyleRef<'a>> {
        self.pseudo_style(PseudoElement::After)
    }
}
