use super::decls::{
    finalize_rule_decls_winner_first, find_matching_brace, scan_decl_or_nested, scan_prelude_end,
    skip_ws, split_declaration_with_tokens, strip_comments,
};
use super::index::{
    StagingBuckets, collect_attr_atoms, finalize_group, group_for_pseudo, index_rule_into_group,
    subject_pseudo_mask,
};
use super::{
    ContainerRule, CsrIndex, CssRule, CustomDecl, FontFaceRule, HEADER_NONE_IDX, KeyframesRule,
    MAX_PARSE_DEPTH, RULE_FLAG_HAS_CUSTOM_PROPS, RuleFastHeader,
};
use crate::bytecode::{DeclBlock, DeclarationPool, ValueTag};
use crate::cascade::container_index::ContainerIntervalIndex;
use crate::error::CssError;
use crate::invalidation::InvalidationMap;
use crate::media::{MediaActiveMask, MediaEnv, eval_media_query};
use crate::registry::{PropertyId, props};
use crate::selector::{
    AtomTable, CascadeOrigin, PseudoElement, Selector, UNLAYERED_LAYER,
    pack_cascade_key_with_origin, parse_selector_list_into,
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
    pub(crate) rule_bloom_hi: Vec<u64>,
    pub(crate) rule_normal_masks: Vec<[u64; 8]>,
    pub(crate) rule_imp_masks: Vec<[u64; 8]>,
    pub(crate) custom_decls: Vec<CustomDecl>,
    pub(crate) media_queries: Vec<String>,
    pub(crate) keyframes: Vec<String>,
    pub(crate) keyframe_rules: Vec<KeyframesRule>,
    pub(crate) font_faces: Vec<FontFaceRule>,
    pub(crate) container_rules: Vec<ContainerRule>,
    pub(crate) container_index: ContainerIntervalIndex,
    pub(crate) layers: Vec<String>,
    pub(crate) by_id: CsrIndex,
    pub(crate) by_class: CsrIndex,
    pub(crate) by_tag: CsrIndex,
    pub(crate) universal: Vec<u32>,
    pub(crate) before_by_id: CsrIndex,
    pub(crate) before_by_class: CsrIndex,
    pub(crate) before_by_tag: CsrIndex,
    pub(crate) before_universal: Vec<u32>,
    pub(crate) after_by_id: CsrIndex,
    pub(crate) after_by_class: CsrIndex,
    pub(crate) after_by_tag: CsrIndex,
    pub(crate) after_universal: Vec<u32>,
    pub(crate) struct_by_id: CsrIndex,
    pub(crate) struct_by_class: CsrIndex,
    pub(crate) struct_by_tag: CsrIndex,
    pub(crate) struct_universal: Vec<u32>,
    pub(crate) attr_selector_atoms: Vec<u32>,
    pub(crate) invalidation: InvalidationMap,
    pub(crate) skipped_declarations: usize,
    pub(crate) diagnostics: Vec<CssError>,
    next_source_order: u32,
}

impl Default for Stylesheet {
    fn default() -> Self {
        Self::new()
    }
}

impl Stylesheet {
    pub fn new() -> Self {
        Self {
            atoms: AtomTable::new(),
            selector_pool: crate::selector::SelectorPool::new(),
            pool: DeclarationPool::new(),
            rules: Vec::new(),
            rule_headers: Vec::new(),
            rule_bloom_hi: Vec::new(),
            rule_normal_masks: Vec::new(),
            rule_imp_masks: Vec::new(),
            custom_decls: Vec::new(),
            media_queries: Vec::new(),
            keyframes: Vec::new(),
            keyframe_rules: Vec::new(),
            font_faces: Vec::new(),
            container_rules: Vec::new(),
            container_index: ContainerIntervalIndex::default(),
            layers: Vec::new(),
            by_id: CsrIndex::default(),
            by_class: CsrIndex::default(),
            by_tag: CsrIndex::default(),
            universal: Vec::new(),
            before_by_id: CsrIndex::default(),
            before_by_class: CsrIndex::default(),
            before_by_tag: CsrIndex::default(),
            before_universal: Vec::new(),
            after_by_id: CsrIndex::default(),
            after_by_class: CsrIndex::default(),
            after_by_tag: CsrIndex::default(),
            after_universal: Vec::new(),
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
        for src in sources {
            sheet.append_source(src);
        }
        sheet
    }

    pub fn append_source(&mut self, src: &str) {
        self.append_source_with_origin(src, CascadeOrigin::Author);
    }

    /// Appends CSS source statements tagged with an explicit [`CascadeOrigin`] and finalizes CSR indices.
    pub fn append_source_with_origin(&mut self, src: &str, origin: CascadeOrigin) {
        let cleaned = strip_comments(src);
        let bytes = cleaned.as_bytes();
        let mut tok_buf = Vec::with_capacity(32);
        let mut staging = StagingBuckets::default();
        self.parse_block(
            &cleaned,
            bytes,
            0,
            bytes.len(),
            origin,
            UNLAYERED_LAYER,
            None,
            None,
            "",
            0,
            &mut tok_buf,
            &mut staging,
        );
        self.finalize_staging(&mut staging);
    }

    /// Parses optional User-Agent, User, and Author stylesheets into one unified [`Stylesheet`].
    pub fn parse_with_origins(
        ua_css: Option<&str>,
        user_css: Option<&str>,
        author_css: Option<&str>,
    ) -> Self {
        let mut sheet = Self::new();
        if let Some(ua) = ua_css {
            sheet.append_source_with_origin(ua, CascadeOrigin::UserAgent);
        }
        if let Some(user) = user_css {
            sheet.append_source_with_origin(user, CascadeOrigin::User);
        }
        if let Some(author) = author_css {
            sheet.append_source_with_origin(author, CascadeOrigin::Author);
        }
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

    #[inline]
    pub fn rule_container_idx(&self, rule_idx: usize) -> Option<u16> {
        self.rules.get(rule_idx).and_then(|r| r.container_idx)
    }

    /// Returns `true` when rule `rule_idx` contains any `var(...)` declaration reference.
    #[inline]
    pub fn rule_uses_var(&self, rule_idx: usize) -> bool {
        self.rules
            .get(rule_idx)
            .is_some_and(|r| (r.flags & crate::parser::RULE_FLAG_USES_VAR) != 0)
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
    pub fn container_rules(&self) -> &[ContainerRule] {
        &self.container_rules
    }

    #[inline]
    pub fn keyframes(&self) -> &[KeyframesRule] {
        &self.keyframe_rules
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
        let Some(idx) = media_idx else {
            return true;
        };
        let Some(query) = self.media_queries.get(idx as usize) else {
            return true;
        };
        eval_media_query(query, env)
    }

    pub fn active_media_mask(&self, env: &MediaEnv) -> MediaActiveMask {
        MediaActiveMask::evaluate(&self.media_queries, env)
    }

    #[inline]
    pub(crate) fn custom_decls_slice(&self, rule: &CssRule) -> &[CustomDecl] {
        let s = rule.custom_start as usize;
        let e = s
            .saturating_add(rule.custom_len as usize)
            .min(self.custom_decls.len());
        self.custom_decls.get(s..e).unwrap_or(&[])
    }

    pub(crate) fn collect_rule_candidates_into(
        &self,
        pe: PseudoElement,
        id_atom: u32,
        classes: &[u32],
        tag_atom: u32,
        out: &mut Vec<u32>,
    ) {
        let (by_id, by_class, by_tag, univ) = match pe {
            PseudoElement::None => (&self.by_id, &self.by_class, &self.by_tag, &self.universal),
            PseudoElement::Before => (
                &self.before_by_id,
                &self.before_by_class,
                &self.before_by_tag,
                &self.before_universal,
            ),
            PseudoElement::After => (
                &self.after_by_id,
                &self.after_by_class,
                &self.after_by_tag,
                &self.after_universal,
            ),
        };
        if id_atom != 0 {
            out.extend_from_slice(by_id.get(id_atom));
        }
        for &cls in classes {
            out.extend_from_slice(by_class.get(cls));
        }
        if tag_atom != 0 {
            out.extend_from_slice(by_tag.get(tag_atom));
        }
        out.extend_from_slice(univ);
    }

    pub(crate) fn collect_structural_candidates_into(
        &self,
        id_atom: u32,
        classes: &[u32],
        tag_atom: u32,
        out: &mut Vec<u32>,
    ) {
        if id_atom != 0 {
            out.extend_from_slice(self.struct_by_id.get(id_atom));
        }
        for &cls in classes {
            out.extend_from_slice(self.struct_by_class.get(cls));
        }
        if tag_atom != 0 {
            out.extend_from_slice(self.struct_by_tag.get(tag_atom));
        }
        out.extend_from_slice(&self.struct_universal);
    }

    fn finalize_staging(&mut self, staging: &mut StagingBuckets) {
        if self.invalidation.descendant_lang {
            let _ = self.atoms.intern_lower("lang");
        }
        if self.invalidation.descendant_dir {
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
        finalize_group(
            &mut staging.before,
            atom_count,
            &mut self.before_by_id,
            &mut self.before_by_class,
            &mut self.before_by_tag,
            &mut self.before_universal,
        );
        finalize_group(
            &mut staging.after,
            atom_count,
            &mut self.after_by_id,
            &mut self.after_by_class,
            &mut self.after_by_tag,
            &mut self.after_universal,
        );
        finalize_group(
            &mut staging.structural,
            atom_count,
            &mut self.struct_by_id,
            &mut self.struct_by_class,
            &mut self.struct_by_tag,
            &mut self.struct_universal,
        );
        self.container_index = ContainerIntervalIndex::build(&self.container_rules);
    }

    pub(super) fn intern_layer(&mut self, name: &str) -> u16 {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return UNLAYERED_LAYER;
        }
        if let Some(pos) = self.layers.iter().position(|l| l == trimmed) {
            return (pos as u16).min(UNLAYERED_LAYER - 1);
        }
        let idx = (self.layers.len() as u16).min(UNLAYERED_LAYER - 1);
        self.layers.push(trimmed.to_owned());
        idx
    }

    pub(super) fn intern_media(&mut self, query: &str) -> u16 {
        let trimmed = query.trim();
        if let Some(pos) = self.media_queries.iter().position(|m| m == trimmed) {
            return pos as u16;
        }
        let idx = self.media_queries.len() as u16;
        self.media_queries.push(trimmed.to_owned());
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
                    depth,
                    tok_buf,
                    staging,
                );
                continue;
            }

            let (delim, next_pos) = scan_prelude_end(src, bytes, pos, end);
            match delim {
                Some(b'{') => {
                    let prelude = src.get(pos..next_pos).unwrap_or("").trim();
                    let body_start = next_pos + 1;
                    let body_end =
                        find_matching_brace(src, bytes, body_start, end).unwrap_or(end);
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
                        parent_selector,
                        depth,
                        tok_buf,
                        staging,
                    );
                    pos = (body_end + 1).min(end);
                }
                _ => pos = (next_pos + 1).min(end),
            }
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn parse_qualified_rule(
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
        } else if prelude.contains('&') {
            prelude.replace('&', parent_selector)
        } else {
            format!("{parent_selector} {prelude}")
        };

        let selectors =
            parse_selector_list_into(&effective_sel, &mut self.atoms, &mut self.selector_pool);
        let word_start = self.pool.words.len();
        let custom_start = self.custom_decls.len();
        let mut nested_rules: Vec<(usize, usize, usize, usize)> = Vec::new();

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
            if let Some((is_nested, end_idx)) = scan_decl_or_nested(src, bytes, p, body_end) {
                if is_nested {
                    let n_start = end_idx + 1;
                    let n_end = find_matching_brace(src, bytes, n_start, body_end)
                        .unwrap_or(body_end);
                    nested_rules.push((p, end_idx, n_start, n_end));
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

        let mut flags = 0u16;
        let has_valid_selector = selectors.iter().any(|s| s.valid);
        let (word_len, custom_len, normal_mask, imp_mask) = if has_valid_selector {
            let fin = finalize_rule_decls_winner_first(
                &mut self.pool,
                word_start,
                &mut self.custom_decls,
                custom_start,
                &mut flags,
                &mut staging.decl_spans,
                &mut staging.decl_words,
            );
            (fin.word_len, fin.custom_len, fin.normal_mask, fin.imp_mask)
        } else {
            self.pool.words.truncate(word_start);
            self.custom_decls.truncate(custom_start);
            (0, 0, [0u64; 8], [0u64; 8])
        };
        if custom_len > 0 {
            flags |= RULE_FLAG_HAS_CUSTOM_PROPS;
        }

        if (word_len > 0 || custom_len > 0) && has_valid_selector {
            let word_start_u32 = u32::try_from(word_start).unwrap_or(u32::MAX);
            let custom_start_u32 = u32::try_from(custom_start).unwrap_or(u32::MAX);
            for sel in selectors {
                if !sel.valid {
                    continue;
                }
                let source_order = self.next_source_order;
                self.next_source_order = self.next_source_order.saturating_add(1);
                let rule_idx = self.rules.len() as u32;
                let spec = sel.specificity;
                let pe = sel.pseudo_element;
                let bloom_lo = sel.required_bloom as u64;
                let bloom_hi = (sel.required_bloom >> 64) as u64;
                let pseudo_mask = subject_pseudo_mask(&sel, &self.selector_pool);
                collect_attr_atoms(&sel, &self.selector_pool, &mut self.attr_selector_atoms);
                self.rule_headers.push(RuleFastHeader {
                    bloom_lo,
                    pseudo_mask,
                    flags,
                    media_idx: media_idx.unwrap_or(HEADER_NONE_IDX),
                    container_idx: container_idx.unwrap_or(HEADER_NONE_IDX),
                });
                self.rule_bloom_hi.push(bloom_hi);
                self.rule_normal_masks.push(normal_mask);
                self.rule_imp_masks.push(imp_mask);
                let rule = CssRule {
                    selector: sel,
                    decls: DeclBlock {
                        word_start: word_start_u32,
                        word_len,
                    },
                    custom_start: custom_start_u32,
                    custom_len,
                    origin,
                    layer_order,
                    media_idx,
                    container_idx,
                    flags,
                    cascade_normal_key: pack_cascade_key_with_origin(
                        false,
                        origin,
                        layer_order,
                        spec,
                        source_order,
                    ),
                    cascade_imp_key: pack_cascade_key_with_origin(
                        true,
                        origin,
                        layer_order,
                        spec,
                        source_order,
                    ),
                };
                self.index_rule(rule_idx, pe, &rule.selector, staging);
                self.rules.push(rule);
            }
        }

        for (p_start, p_end, n_start, n_end) in nested_rules {
            let nested_prelude = src.get(p_start..p_end).unwrap_or("").trim();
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
                &effective_sel,
                depth + 1,
                tok_buf,
                staging,
            );
        }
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
            let (val_off, val_len) = self.pool.push_text(val);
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

    fn index_rule(
        &mut self,
        rule_idx: u32,
        pe: PseudoElement,
        sel: &Selector,
        staging: &mut StagingBuckets,
    ) {
        self.invalidation.record_selector(sel, &self.selector_pool);
        if sel.uses_structural {
            index_rule_into_group(rule_idx, sel, &self.selector_pool, &mut staging.structural);
        }
        let group = group_for_pseudo(pe, staging);
        index_rule_into_group(rule_idx, sel, &self.selector_pool, group);
    }
}
