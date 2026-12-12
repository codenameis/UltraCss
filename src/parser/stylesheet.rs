use core::sync::atomic::{AtomicU64, Ordering};

use super::decls::{
    find_matching_brace, scan_decl_or_nested, scan_prelude_end, skip_ws,
    split_declaration_with_tokens, strip_comments,
};
use super::index::{
    CsrQueryKey, PseudoRuleIndex, StagingBuckets, collect_from_csr_group, finalize_group,
    finalize_pseudo_buckets,
};
use super::layers::LayerTree;
use super::nesting::{qualify_scope_relative_parent, resolve_nested_selector};
use super::{
    ContainerRule, CsrIndex, CssRule, CustomDecl, FontFaceRule, ImportRule, KeyframesRule,
    MAX_PARSE_DEPTH, PropertySyntax, RegisteredProperty, RuleFastHeader, ScopeRule, SyntaxType,
};
use crate::bytecode::{DeclBlock, DeclarationPool, ValueTag};
use crate::error::CssError;
use crate::invalidation_map::InvalidationMap;
use crate::media::{MediaActiveMask, MediaEnv, MediaQueryEntry, eval_media_query};
use crate::mem_report::{MemoryBreakdown, string_bytes, vec_bytes};
use crate::registry::{PropertyId, props};
use crate::selector::{
    AtomTable, CascadeOrigin, PSEUDO_ELEMENT_SLOTS, PseudoElement, UNLAYERED_LAYER,
    pack_cascade_key_with_origin, parse_relative_selector_list_into, parse_selector_list_into,
};
use crate::tokenizer::Token;
use crate::values::{compile_declaration, parse_font_family_list};

/// Parsed, indexed immutable CSR stylesheet supporting `@layer`, `@media`, `@container`,
/// `@keyframes`, `@font-face`, `@supports`, custom properties, and resilient error recovery.
#[derive(Clone, Debug)]
pub struct Stylesheet {
    pub(crate) atoms: AtomTable,
    pub(crate) selector_pool: crate::selector::SelectorPool,
    pub(crate) pool: DeclarationPool,
    pub(crate) rules: Vec<CssRule>,
    pub(crate) rule_headers: Vec<RuleFastHeader>,
    pub(crate) rule_pseudo_mask_hi: Vec<u16>,
    pub(crate) rule_bloom_hi: Vec<u64>,
    pub(crate) rule_normal_masks: Vec<[u64; 8]>,
    pub(crate) rule_imp_masks: Vec<[u64; 8]>,
    pub(crate) custom_decls: Vec<CustomDecl>,
    pub(crate) media_queries: Vec<MediaQueryEntry>,
    pub(crate) keyframes: Vec<String>,
    pub(crate) keyframe_rules: Vec<KeyframesRule>,
    pub(crate) font_faces: Vec<FontFaceRule>,
    pub(crate) registered_properties: Vec<RegisteredProperty>,
    pub(crate) imports: Vec<ImportRule>,
    pub(crate) scope_rules: Vec<ScopeRule>,
    pub(crate) scoped_rule_indices: Vec<u32>,
    pub(crate) container_rules: Vec<ContainerRule>,
    pub(super) layer_trees: [LayerTree; 3],
    pub(super) rule_layer_nodes: Vec<u16>,
    pub(crate) sheet_id: u64,
    pub(crate) container_gen: u64,
    pub(crate) by_id: CsrIndex,
    pub(crate) by_class: CsrIndex,
    pub(crate) by_tag: CsrIndex,
    pub(crate) universal: Vec<u32>,
    pub(crate) pseudo_buckets: [PseudoRuleIndex; PSEUDO_ELEMENT_SLOTS],
    pub(crate) struct_by_id: CsrIndex,
    pub(crate) struct_by_class: CsrIndex,
    pub(crate) struct_by_tag: CsrIndex,
    pub(crate) struct_universal: Vec<u32>,
    pub(crate) attr_selector_atoms: Vec<u32>,
    pub(crate) invalidation: InvalidationMap,
    pub(crate) skipped_declarations: usize,
    pub(crate) diagnostics: Vec<CssError>,
    pub(super) next_source_order: u32,
}

impl Default for Stylesheet {
    fn default() -> Self {
        Self::new()
    }
}

static NEXT_SHEET_ID: AtomicU64 = AtomicU64::new(1);

impl Stylesheet {
    pub fn new() -> Self {
        Self::new_with_atoms(AtomTable::new())
    }

    pub(super) fn new_with_atoms(atoms: AtomTable) -> Self {
        Self {
            atoms,
            selector_pool: crate::selector::SelectorPool::new(),
            pool: DeclarationPool::new(),
            rules: Vec::new(),
            rule_headers: Vec::new(),
            rule_pseudo_mask_hi: Vec::new(),
            rule_bloom_hi: Vec::new(),
            rule_normal_masks: Vec::new(),
            rule_imp_masks: Vec::new(),
            custom_decls: Vec::new(),
            media_queries: Vec::new(),
            keyframes: Vec::new(),
            keyframe_rules: Vec::new(),
            font_faces: Vec::new(),
            registered_properties: Vec::new(),
            imports: Vec::new(),
            scope_rules: Vec::new(),
            scoped_rule_indices: Vec::new(),
            container_rules: Vec::new(),
            layer_trees: Default::default(),
            rule_layer_nodes: Vec::new(),
            sheet_id: NEXT_SHEET_ID.fetch_add(1, Ordering::Relaxed),
            container_gen: 0,
            by_id: CsrIndex::default(),
            by_class: CsrIndex::default(),
            by_tag: CsrIndex::default(),
            universal: Vec::new(),
            pseudo_buckets: Default::default(),
            struct_by_id: CsrIndex::default(),
            struct_by_class: CsrIndex::default(),
            struct_by_tag: CsrIndex::default(),
            struct_universal: Vec::new(),
            attr_selector_atoms: Vec::new(),
            invalidation: InvalidationMap::default(),
            skipped_declarations: 0,
            diagnostics: Vec::new(),
            next_source_order: 0,
        }
    }

    pub fn parse(src: &str) -> Self {
        let mut sheet = Self::new();
        sheet.append_source(src);
        sheet
    }

    pub fn parse_sources(sources: &[&str]) -> Self {
        let mut sheet = Self::new();
        let mut tok_buf = Vec::with_capacity(32);
        let mut staging = StagingBuckets::default();
        for src in sources {
            sheet.append_source_into_staging(
                src,
                CascadeOrigin::Author,
                &mut tok_buf,
                &mut staging,
            );
        }
        sheet.finalize_staging(&mut staging);
        sheet
    }

    pub fn append_source(&mut self, src: &str) {
        self.append_source_with_origin(src, CascadeOrigin::Author);
    }

    /// Appends CSS source statements tagged with an explicit [`CascadeOrigin`] and finalizes CSR indices.
    pub fn append_source_with_origin(&mut self, src: &str, origin: CascadeOrigin) {
        let mut tok_buf = Vec::with_capacity(32);
        let mut staging = StagingBuckets::default();
        self.append_source_into_staging(src, origin, &mut tok_buf, &mut staging);
        self.finalize_staging(&mut staging);
    }

    pub(super) fn append_source_into_staging(
        &mut self,
        src: &str,
        origin: CascadeOrigin,
        tok_buf: &mut Vec<Token>,
        staging: &mut StagingBuckets,
    ) {
        let cleaned = strip_comments(src);
        let bytes = cleaned.as_bytes();
        self.parse_block(
            &cleaned,
            bytes,
            0,
            bytes.len(),
            origin,
            0,
            None,
            None,
            None,
            "",
            0,
            tok_buf,
            staging,
        );
    }

    /// Parses optional User-Agent, User, and Author stylesheets into one unified [`Stylesheet`].
    pub fn parse_with_origins(
        ua_css: Option<&str>,
        user_css: Option<&str>,
        author_css: Option<&str>,
    ) -> Self {
        let mut sheet = Self::new();
        let mut tok_buf = Vec::with_capacity(32);
        let mut staging = StagingBuckets::default();
        if let Some(ua) = ua_css {
            sheet.append_source_into_staging(
                ua,
                CascadeOrigin::UserAgent,
                &mut tok_buf,
                &mut staging,
            );
        }
        if let Some(user) = user_css {
            sheet.append_source_into_staging(user, CascadeOrigin::User, &mut tok_buf, &mut staging);
        }
        if let Some(author) = author_css {
            sheet.append_source_into_staging(
                author,
                CascadeOrigin::Author,
                &mut tok_buf,
                &mut staging,
            );
        }
        sheet.finalize_staging(&mut staging);
        sheet
    }

    #[inline]
    pub fn atoms(&self) -> &AtomTable {
        &self.atoms
    }

    #[inline]
    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// Returns a named breakdown of heap bytes allocated by this [`Stylesheet`].
    pub fn memory_breakdown(&self) -> MemoryBreakdown {
        let pool_words = vec_bytes(&self.pool.words);
        let pool_text = vec_bytes(&self.pool.text);
        let pool_other = self
            .pool
            .heap_bytes()
            .saturating_sub(pool_words)
            .saturating_sub(pool_text);

        let pseudo_bytes: usize = self
            .pseudo_buckets
            .iter()
            .map(PseudoRuleIndex::heap_bytes)
            .sum();
        let csr_indexes = self
            .by_id
            .heap_bytes()
            .saturating_add(self.by_class.heap_bytes())
            .saturating_add(self.by_tag.heap_bytes())
            .saturating_add(pseudo_bytes)
            .saturating_add(self.struct_by_id.heap_bytes())
            .saturating_add(self.struct_by_class.heap_bytes())
            .saturating_add(self.struct_by_tag.heap_bytes());

        let other = self.other_heap_bytes().saturating_add(pool_other);

        MemoryBreakdown {
            entries: vec![
                ("rules", vec_bytes(&self.rules)),
                ("rule_headers", vec_bytes(&self.rule_headers)),
                ("rule_normal_masks", vec_bytes(&self.rule_normal_masks)),
                ("rule_imp_masks", vec_bytes(&self.rule_imp_masks)),
                ("pool.words", pool_words),
                ("pool.text", pool_text),
                ("custom_decls", vec_bytes(&self.custom_decls)),
                ("selector_pool", self.selector_pool.heap_bytes()),
                ("atoms", self.atoms.heap_bytes()),
                ("csr_indexes", csr_indexes),
                ("other", other),
            ],
        }
    }

    /// Returns the total heap bytes allocated by this [`Stylesheet`].
    pub fn heap_bytes(&self) -> usize {
        self.memory_breakdown().total()
    }

    fn other_heap_bytes(&self) -> usize {
        let media_inner: usize = self
            .media_queries
            .iter()
            .map(|m| string_bytes(&m.query))
            .sum();
        let keyframes_inner: usize = self.keyframes.iter().map(string_bytes).sum();
        let keyframe_rules_inner: usize = self
            .keyframe_rules
            .iter()
            .map(|kr| {
                let stops_inner: usize = kr.stops.iter().map(|s| string_bytes(&s.selector)).sum();
                string_bytes(&kr.name)
                    .saturating_add(vec_bytes(&kr.stops))
                    .saturating_add(stops_inner)
            })
            .sum();
        let font_faces_inner: usize = self
            .font_faces
            .iter()
            .map(|ff| {
                string_bytes(&ff.font_family)
                    .saturating_add(string_bytes(&ff.src))
                    .saturating_add(string_bytes(&ff.font_weight))
                    .saturating_add(string_bytes(&ff.font_style))
                    .saturating_add(string_bytes(&ff.font_display))
                    .saturating_add(vec_bytes(&ff.unicode_ranges))
            })
            .sum();
        let reg_props_inner: usize = self
            .registered_properties
            .iter()
            .map(|rp| {
                let syn_bytes = match &rp.syntax {
                    PropertySyntax::Universal => 0,
                    PropertySyntax::Components(c) => {
                        let kw_bytes: usize = c
                            .iter()
                            .map(|comp| match &comp.kind {
                                SyntaxType::Keyword(k) => string_bytes(k),
                                _ => 0,
                            })
                            .sum();
                        vec_bytes(c).saturating_add(kw_bytes)
                    }
                };
                string_bytes(&rp.name)
                    .saturating_add(rp.initial_value.as_ref().map_or(0, string_bytes))
                    .saturating_add(syn_bytes)
            })
            .sum();
        let imports_inner: usize = self
            .imports
            .iter()
            .map(|imp| {
                string_bytes(&imp.url)
                    .saturating_add(imp.layer.as_ref().map_or(0, string_bytes))
                    .saturating_add(imp.supports.as_ref().map_or(0, string_bytes))
                    .saturating_add(imp.media.as_ref().map_or(0, string_bytes))
            })
            .sum();
        let scope_inner: usize = self
            .scope_rules
            .iter()
            .map(|sr| {
                sr.start
                    .as_ref()
                    .map_or(0, vec_bytes)
                    .saturating_add(sr.end.as_ref().map_or(0, vec_bytes))
            })
            .sum();
        let container_inner: usize = self
            .container_rules
            .iter()
            .map(|cr| {
                cr.name
                    .as_ref()
                    .map_or(0, string_bytes)
                    .saturating_add(string_bytes(&cr.query))
            })
            .sum();
        let diag_inner: usize = self
            .diagnostics
            .iter()
            .map(|err| match err {
                CssError::UnknownProperty(s)
                | CssError::VarCycle(s)
                | CssError::UnsupportedSelector(s) => string_bytes(s),
                CssError::InvalidValue { property, value } => {
                    string_bytes(property).saturating_add(string_bytes(value))
                }
                CssError::Syntax { .. } | CssError::ArenaCapacityExceeded { .. } => 0,
            })
            .sum();

        vec_bytes(&self.universal)
            .saturating_add(vec_bytes(&self.struct_universal))
            .saturating_add(vec_bytes(&self.rule_pseudo_mask_hi))
            .saturating_add(vec_bytes(&self.rule_bloom_hi))
            .saturating_add(vec_bytes(&self.media_queries))
            .saturating_add(media_inner)
            .saturating_add(vec_bytes(&self.keyframes))
            .saturating_add(keyframes_inner)
            .saturating_add(vec_bytes(&self.keyframe_rules))
            .saturating_add(keyframe_rules_inner)
            .saturating_add(vec_bytes(&self.font_faces))
            .saturating_add(font_faces_inner)
            .saturating_add(vec_bytes(&self.registered_properties))
            .saturating_add(reg_props_inner)
            .saturating_add(vec_bytes(&self.imports))
            .saturating_add(imports_inner)
            .saturating_add(vec_bytes(&self.scope_rules))
            .saturating_add(scope_inner)
            .saturating_add(vec_bytes(&self.scoped_rule_indices))
            .saturating_add(vec_bytes(&self.container_rules))
            .saturating_add(container_inner)
            .saturating_add(vec_bytes(&self.rule_layer_nodes))
            .saturating_add(vec_bytes(&self.attr_selector_atoms))
            .saturating_add(vec_bytes(&self.diagnostics))
            .saturating_add(diag_inner)
    }

    #[inline]
    pub fn rule_container_idx(&self, rule_idx: usize) -> Option<u16> {
        self.rules.get(rule_idx).and_then(|r| r.container_idx)
    }

    #[inline]
    pub fn rule_flags(&self, rule_idx: usize) -> u16 {
        self.rules.get(rule_idx).map_or(0, |r| r.flags)
    }

    pub fn rule_decl_property_ids(&self, rule_idx: usize) -> impl Iterator<Item = PropertyId> + '_ {
        let block = self
            .rules
            .get(rule_idx)
            .map_or(DeclBlock::default(), |r| r.decls);
        self.pool.iter_block(block).map(|(pid, _, _, _, _)| pid)
    }

    /// Returns parsed normalized `font-family` names from the winning declaration in rule `rule_idx`.
    pub fn rule_first_font_family_names(&self, rule_idx: usize) -> Vec<String> {
        let Some(rule) = self.rules.get(rule_idx) else {
            return Vec::new();
        };
        for (pid, _, tag, payload, extra) in self.pool.iter_block(rule.decls) {
            if pid == props::PROP_FONT_FAMILY
                && matches!(tag, ValueTag::RawSlice | ValueTag::VarSlice)
                && let Some(&off) = extra.first()
            {
                let raw = self.pool.text_slice(off, payload);
                return parse_font_family_list(raw);
            }
        }
        Vec::new()
    }

    #[inline]
    pub fn font_faces(&self) -> &[FontFaceRule] {
        &self.font_faces
    }

    #[inline]
    pub fn registered_properties(&self) -> &[RegisteredProperty] {
        &self.registered_properties
    }

    #[inline]
    pub fn imports(&self) -> &[ImportRule] {
        &self.imports
    }

    #[inline]
    pub fn scope_rules(&self) -> &[ScopeRule] {
        &self.scope_rules
    }

    #[inline]
    pub(crate) fn has_scoped_rules(&self) -> bool {
        !self.scoped_rule_indices.is_empty()
    }

    #[inline]
    pub fn container_rules(&self) -> &[ContainerRule] {
        &self.container_rules
    }

    #[inline]
    pub fn keyframes(&self) -> &[KeyframesRule] {
        &self.keyframe_rules
    }

    /// Returns the stylesheet declaration bytecode pool (used to decode [`KeyframesRule`] stops).
    #[inline]
    pub fn declaration_pool(&self) -> &DeclarationPool {
        &self.pool
    }

    #[inline]
    pub fn invalidation(&self) -> &InvalidationMap {
        &self.invalidation
    }

    #[inline]
    pub fn diagnostics(&self) -> &[CssError] {
        &self.diagnostics
    }

    #[inline]
    pub fn skipped_declarations(&self) -> usize {
        self.skipped_declarations
    }

    #[inline]
    pub fn has_structural_rules(&self) -> bool {
        !self.struct_universal.is_empty()
            || !self.struct_by_tag.is_empty()
            || !self.struct_by_class.is_empty()
            || !self.struct_by_id.is_empty()
    }

    pub fn is_media_active(&self, media_idx: Option<u16>, env: &MediaEnv) -> bool {
        let mut cur = media_idx;
        let mut steps = 0usize;
        while let Some(idx) = cur
            && steps <= self.media_queries.len()
        {
            let Some(entry) = self.media_queries.get(idx as usize) else {
                return true;
            };
            if !eval_media_query(&entry.query, env) {
                return false;
            }
            cur = entry.parent;
            steps += 1;
        }
        true
    }

    pub fn active_media_mask(&self, env: &MediaEnv) -> MediaActiveMask {
        MediaActiveMask::evaluate_entries(&self.media_queries, env)
    }

    #[inline]
    pub fn custom_decls_slice(&self, rule: &CssRule) -> &[CustomDecl] {
        let s = rule.custom_start as usize;
        let e = s
            .saturating_add(rule.custom_len as usize)
            .min(self.custom_decls.len());
        self.custom_decls.get(s..e).unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn has_pseudo_rules(&self, pe: PseudoElement) -> bool {
        pe.slot_index()
            .is_some_and(|slot| !self.pseudo_buckets[slot].is_empty())
    }

    pub(crate) fn collect_rule_candidates_into(
        &self,
        pe: PseudoElement,
        id_atom: u32,
        classes: &[u32],
        tag_atom: u32,
        out: &mut Vec<u32>,
    ) {
        let (by_id, by_class, by_tag, univ) = match pe.slot_index() {
            Some(slot) => {
                let b = &self.pseudo_buckets[slot];
                (&b.by_id, &b.by_class, &b.by_tag, &b.universal)
            }
            None => (&self.by_id, &self.by_class, &self.by_tag, &self.universal),
        };
        let key = CsrQueryKey {
            id_atom,
            classes,
            tag_atom,
        };
        collect_from_csr_group(by_id, by_class, by_tag, univ, key, out);
    }

    pub(crate) fn collect_structural_candidates_into(
        &self,
        id_atom: u32,
        classes: &[u32],
        tag_atom: u32,
        out: &mut Vec<u32>,
    ) {
        let key = CsrQueryKey {
            id_atom,
            classes,
            tag_atom,
        };
        collect_from_csr_group(
            &self.struct_by_id,
            &self.struct_by_class,
            &self.struct_by_tag,
            &self.struct_universal,
            key,
            out,
        );
    }

    pub(super) fn finalize_staging(&mut self, staging: &mut StagingBuckets) {
        let pmaps = [
            self.layer_trees[CascadeOrigin::UserAgent as usize].priority_map(),
            self.layer_trees[CascadeOrigin::User as usize].priority_map(),
            self.layer_trees[CascadeOrigin::Author as usize].priority_map(),
        ];
        for (rule, &node_id) in self.rules.iter_mut().zip(self.rule_layer_nodes.iter()) {
            let pmap = &pmaps[rule.origin as usize];
            let layer_order = pmap
                .get(node_id as usize)
                .copied()
                .unwrap_or(UNLAYERED_LAYER);
            rule.layer_order = layer_order;
            rule.cascade_normal_key = pack_cascade_key_with_origin(
                false,
                rule.origin,
                layer_order,
                rule.selector.specificity,
                rule.source_order,
            );
            rule.cascade_imp_key = pack_cascade_key_with_origin(
                true,
                rule.origin,
                layer_order,
                rule.selector.specificity,
                rule.source_order,
            );
        }
        if self.invalidation.descendant_lang {
            let _ = self.atoms.intern_lower("lang");
        }
        if self.invalidation.descendant_dir
            || self.invalidation.sibling_dir_next
            || self.invalidation.sibling_dir_subseq
            || self.invalidation.sibling_dir_prev_all
            || (self.invalidation.has_pseudos & crate::selector::PseudoState::RTL) != 0
        {
            let _ = self.atoms.intern_lower("dir");
        }
        let atom_count = self.atoms.len();
        finalize_group(
            &mut staging.normal,
            atom_count,
            &mut self.by_id,
            &mut self.by_class,
            &mut self.by_tag,
            &mut self.universal,
        );
        finalize_pseudo_buckets(&mut staging.pseudos, atom_count, &mut self.pseudo_buckets);
        finalize_group(
            &mut staging.structural,
            atom_count,
            &mut self.struct_by_id,
            &mut self.struct_by_class,
            &mut self.struct_by_tag,
            &mut self.struct_universal,
        );
        self.container_gen = self.container_gen.wrapping_add(1);
    }

    pub(super) fn intern_media_with_parent(&mut self, query: &str, parent: Option<u16>) -> u16 {
        let trimmed = query.trim();
        if let Some(pos) = self
            .media_queries
            .iter()
            .position(|m| m.parent == parent && m.query == trimmed)
        {
            return pos as u16;
        }
        let idx = self.media_queries.len().min(u16::MAX as usize) as u16;
        self.media_queries.push(MediaQueryEntry {
            query: trimmed.to_owned(),
            parent,
        });
        idx
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn parse_block(
        &mut self,
        src: &str,
        bytes: &[u8],
        mut pos: usize,
        end: usize,
        origin: CascadeOrigin,
        layer_order: u16,
        media_idx: Option<u16>,
        container_idx: Option<u16>,
        scope_idx: Option<u16>,
        parent_selector: &str,
        depth: usize,
        tok_buf: &mut Vec<Token>,
        staging: &mut StagingBuckets,
    ) {
        if depth >= MAX_PARSE_DEPTH {
            self.diagnostics.push(CssError::Syntax {
                offset: pos,
                reason: "maximum stylesheet nesting depth exceeded",
            });
            return;
        }
        let mut allow_import = depth == 0 && parent_selector.is_empty();
        while pos < end {
            pos = skip_ws(bytes, pos, end);
            if pos >= end {
                break;
            }
            if bytes[pos] == b';' || bytes[pos] == b'}' {
                pos += 1;
                continue;
            }
            if bytes[pos] == b'@' {
                pos = self.parse_at_rule(
                    src,
                    bytes,
                    pos,
                    end,
                    origin,
                    layer_order,
                    media_idx,
                    container_idx,
                    scope_idx,
                    parent_selector,
                    depth,
                    &mut allow_import,
                    tok_buf,
                    staging,
                );
                continue;
            }

            let (delim, next_pos) = scan_prelude_end(src, bytes, pos, end);
            match delim {
                Some(b'{') => {
                    allow_import = false;
                    let prelude = src.get(pos..next_pos).unwrap_or("").trim();
                    let body_start = next_pos + 1;
                    let body_end = find_matching_brace(src, bytes, body_start, end).unwrap_or(end);
                    self.parse_qualified_rule(
                        src,
                        bytes,
                        prelude,
                        body_start,
                        body_end,
                        origin,
                        layer_order,
                        media_idx,
                        container_idx,
                        scope_idx,
                        parent_selector,
                        depth,
                        tok_buf,
                        staging,
                    );
                    pos = (body_end + 1).min(end);
                }
                _ => {
                    if scope_idx.is_some() {
                        pos = self.parse_scope_bare_decls(
                            src,
                            bytes,
                            pos,
                            end,
                            origin,
                            layer_order,
                            media_idx,
                            container_idx,
                            scope_idx,
                            tok_buf,
                            staging,
                        );
                    } else {
                        pos = (next_pos + 1).min(end);
                    }
                }
            }
        }
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn parse_qualified_rule(
        &mut self,
        src: &str,
        bytes: &[u8],
        prelude: &str,
        body_start: usize,
        body_end: usize,
        origin: CascadeOrigin,
        layer_order: u16,
        media_idx: Option<u16>,
        container_idx: Option<u16>,
        scope_idx: Option<u16>,
        parent_selector: &str,
        depth: usize,
        tok_buf: &mut Vec<Token>,
        staging: &mut StagingBuckets,
    ) {
        if depth >= MAX_PARSE_DEPTH {
            self.diagnostics.push(CssError::Syntax {
                offset: body_start,
                reason: "maximum selector nesting depth exceeded",
            });
            return;
        }
        let effective_sel = if parent_selector.is_empty() {
            prelude.to_owned()
        } else if scope_idx.is_some() {
            let qualified_parent = qualify_scope_relative_parent(parent_selector);
            resolve_nested_selector(&qualified_parent, prelude)
        } else {
            resolve_nested_selector(parent_selector, prelude)
        };

        let selectors = if scope_idx.is_some() {
            parse_relative_selector_list_into(
                &effective_sel,
                &mut self.atoms,
                &mut self.selector_pool,
            )
        } else {
            parse_selector_list_into(&effective_sel, &mut self.atoms, &mut self.selector_pool)
        };
        let has_valid_selector = selectors.iter().any(|s| s.valid);
        if selectors.iter().any(|s| !s.valid) && contains_vendor_pseudo_element(&effective_sel) {
            self.diagnostics
                .push(CssError::UnsupportedSelector(effective_sel.clone()));
        }
        let mut word_start = self.pool.words.len();
        let mut custom_start = self.custom_decls.len();

        let mut p = body_start;
        while p < body_end {
            p = skip_ws(bytes, p, body_end);
            if p >= body_end {
                break;
            }
            if bytes[p] == b';' {
                p += 1;
                continue;
            }
            if bytes[p] == b'@' {
                self.flush_qualified_decls(
                    &selectors,
                    has_valid_selector,
                    word_start,
                    custom_start,
                    origin,
                    layer_order,
                    media_idx,
                    container_idx,
                    scope_idx,
                    staging,
                );
                let mut nested_allow_import = false;
                p = self.parse_at_rule(
                    src,
                    bytes,
                    p,
                    body_end,
                    origin,
                    layer_order,
                    media_idx,
                    container_idx,
                    scope_idx,
                    &effective_sel,
                    depth + 1,
                    &mut nested_allow_import,
                    tok_buf,
                    staging,
                );
                word_start = self.pool.words.len();
                custom_start = self.custom_decls.len();
                continue;
            }
            if let Some((is_nested, end_idx)) = scan_decl_or_nested(src, bytes, p, body_end) {
                if is_nested {
                    self.flush_qualified_decls(
                        &selectors,
                        has_valid_selector,
                        word_start,
                        custom_start,
                        origin,
                        layer_order,
                        media_idx,
                        container_idx,
                        scope_idx,
                        staging,
                    );
                    let n_start = end_idx + 1;
                    let n_end =
                        find_matching_brace(src, bytes, n_start, body_end).unwrap_or(body_end);
                    let nested_prelude = src.get(p..end_idx).unwrap_or("").trim();
                    if has_valid_selector {
                        self.parse_qualified_rule(
                            src,
                            bytes,
                            nested_prelude,
                            n_start,
                            n_end,
                            origin,
                            layer_order,
                            media_idx,
                            container_idx,
                            scope_idx,
                            &effective_sel,
                            depth + 1,
                            tok_buf,
                            staging,
                        );
                    }
                    word_start = self.pool.words.len();
                    custom_start = self.custom_decls.len();
                    p = (n_end + 1).min(body_end);
                    continue;
                }
                let decl_str = src.get(p..end_idx).unwrap_or("");
                self.parse_single_declaration(decl_str, tok_buf);
                p = (end_idx + 1).min(body_end);
            } else {
                let decl_str = src.get(p..body_end).unwrap_or("");
                self.parse_single_declaration(decl_str, tok_buf);
                break;
            }
        }

        self.flush_qualified_decls(
            &selectors,
            has_valid_selector,
            word_start,
            custom_start,
            origin,
            layer_order,
            media_idx,
            container_idx,
            scope_idx,
            staging,
        );
    }

    pub(super) fn parse_single_declaration(&mut self, raw: &str, tok_buf: &mut Vec<Token>) {
        if raw.trim().is_empty() {
            return;
        }
        let Some((name, val, important)) = split_declaration_with_tokens(raw, tok_buf) else {
            self.diagnostics.push(CssError::Syntax {
                offset: 0,
                reason: "malformed CSS declaration",
            });
            self.skipped_declarations += 1;
            return;
        };
        if name.starts_with("--") {
            let name_atom = self.atoms.intern(name);
            let (val_off, val_len, truncated) = self.pool.push_text_checked(val);
            if truncated {
                self.diagnostics.push(CssError::Syntax {
                    offset: 0,
                    reason: "custom property value exceeded u16 capacity",
                });
            }
            self.custom_decls.push(CustomDecl {
                name_atom,
                val_off,
                val_len,
                important,
            });
            return;
        }
        if let Err(err) = compile_declaration(name, val, important, &mut self.pool) {
            self.diagnostics.push(err);
            self.skipped_declarations += 1;
        }
    }
}

fn contains_vendor_pseudo_element(sel: &str) -> bool {
    let bytes = sel.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = i.saturating_add(2);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            let rest = &bytes[i + 2..];
            if [b"-webkit-".as_slice(), b"-moz-", b"-ms-", b"-o-"]
                .iter()
                .any(|p| rest.get(..p.len()).is_some_and(|w| w.eq_ignore_ascii_case(p)))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}
