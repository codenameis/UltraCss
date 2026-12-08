use super::decls::{
    find_matching_brace, scan_decl_or_nested, scan_prelude_end, skip_ws,
    split_declaration_with_tokens,
};
use super::font_face::parse_font_face_body;
use super::index::StagingBuckets;
use super::layers::is_valid_layer_path;
use super::{
    ContainerRule, KeyframeStop, KeyframesRule, Stylesheet, parse_import_rule, parse_property_rule,
    parse_scope_rule,
};
use crate::bytecode::{DeclBlock, DeclarationPool};
use crate::selector::{AtomTable, CascadeOrigin, SelectorPool, parse_selector_list_into};
use crate::tokenizer::{Token, utf8_char_len};
use crate::values::compile_declaration;

impl Stylesheet {
    #[expect(clippy::too_many_arguments)]
    pub(super) fn parse_at_rule(
        &mut self,
        src: &str,
        bytes: &[u8],
        pos: usize,
        end: usize,
        origin: CascadeOrigin,
        layer_order: u16,
        media_idx: Option<u16>,
        container_idx: Option<u16>,
        scope_idx: Option<u16>,
        parent_selector: &str,
        depth: usize,
        allow_import: &mut bool,
        tok_buf: &mut Vec<Token>,
        staging: &mut StagingBuckets,
    ) -> usize {
        let (delim, next_pos) = scan_prelude_end(src, bytes, pos, end);
        let header = src.get(pos..next_pos).unwrap_or("").trim();

        match delim {
            Some(b';') => {
                if let Some(rest) = strip_at_kw(header, "@layer") {
                    let names: Vec<&str> = rest.split(',').map(str::trim).collect();
                    if !names.is_empty() && names.iter().all(|name| is_valid_layer_path(name)) {
                        for layer_name in names {
                            let _ = self.layer_trees[origin as usize]
                                .intern_path(layer_order, layer_name);
                        }
                    }
                } else if strip_at_kw(header, "@import").is_some() {
                    if *allow_import && let Some(imp) = parse_import_rule(header) {
                        if let Some(ref layer_name) = imp.layer {
                            if layer_name.is_empty() {
                                let _ = self.layer_trees[origin as usize]
                                    .alloc_anonymous(layer_order);
                            } else {
                                let _ = self.layer_trees[origin as usize]
                                    .intern_path(layer_order, layer_name);
                            }
                        }
                        self.imports.push(imp);
                    }
                } else if strip_at_kw(header, "@charset").is_none() {
                    *allow_import = false;
                }
                (next_pos + 1).min(end)
            }
            Some(b'{') => {
                *allow_import = false;
                let body_start = next_pos + 1;
                let body_end = find_matching_brace(src, bytes, body_start, end).unwrap_or(end);
                if let Some(rest) = strip_at_kw(header, "@layer") {
                    let layer_name = rest.trim();
                    let next_layer = if layer_name.is_empty() {
                        Some(self.layer_trees[origin as usize].alloc_anonymous(layer_order))
                    } else {
                        self.layer_trees[origin as usize].intern_path(layer_order, layer_name)
                    };
                    if let Some(new_layer) = next_layer {
                        self.parse_at_rule_body(
                            src,
                            bytes,
                            body_start,
                            body_end,
                            origin,
                            new_layer,
                            media_idx,
                            container_idx,
                            scope_idx,
                            parent_selector,
                            depth,
                            tok_buf,
                            staging,
                        );
                    }
                } else if let Some(q_raw) = strip_at_kw(header, "@media") {
                    let q = q_raw.trim();
                    let new_media = Some(self.intern_media_with_parent(q, media_idx));
                    self.parse_at_rule_body(
                        src,
                        bytes,
                        body_start,
                        body_end,
                        origin,
                        layer_order,
                        new_media,
                        container_idx,
                        scope_idx,
                        parent_selector,
                        depth,
                        tok_buf,
                        staging,
                    );
                } else if let Some(cond_raw) = strip_at_kw(header, "@supports") {
                    let cond = cond_raw.trim();
                    if eval_supports_condition(cond, &mut self.atoms, tok_buf) {
                        self.parse_at_rule_body(
                            src,
                            bytes,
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
                    }
                } else if strip_at_kw(header, "@keyframes").is_some()
                    || strip_at_kw(header, "@-webkit-keyframes").is_some()
                {
                    let name = header.split_whitespace().nth(1).unwrap_or("").to_owned();
                    if !name.is_empty() {
                        let kf_rule = self.parse_keyframes_body(
                            src,
                            bytes,
                            body_start,
                            body_end,
                            name.clone(),
                            tok_buf,
                        );
                        self.keyframes.push(name);
                        self.keyframe_rules.push(kf_rule);
                    }
                } else if strip_at_kw(header, "@font-face").is_some() {
                    let ff = parse_font_face_body(src, bytes, body_start, body_end, tok_buf);
                    self.font_faces.push(ff);
                } else if strip_at_kw(header, "@property").is_some() {
                    let body = src.get(body_start..body_end).unwrap_or("");
                    if let Some(mut prop_rule) = parse_property_rule(header, body, tok_buf) {
                        prop_rule.name_atom = self.atoms.intern(&prop_rule.name);
                        prop_rule.media_idx = media_idx;
                        if let Some(pos) = self.registered_properties.iter().position(|existing| {
                            existing.name_atom == prop_rule.name_atom
                                && existing.media_idx == prop_rule.media_idx
                        }) {
                            self.registered_properties.remove(pos);
                        }
                        self.registered_properties.push(prop_rule);
                    }
                } else if strip_at_kw(header, "@scope").is_some() {
                    let r0 = self.rules.len();
                    if let Some(mut s_rule) = parse_scope_rule(
                        header,
                        parent_selector,
                        scope_idx,
                        r0,
                        &mut self.atoms,
                        &mut self.selector_pool,
                    ) {
                        if s_rule.start.is_none() && !parent_selector.is_empty() {
                            let parsed = parse_selector_list_into(
                                parent_selector,
                                &mut self.atoms,
                                &mut self.selector_pool,
                            );
                            if !parsed.is_empty() && parsed.iter().any(|s| s.valid) {
                                s_rule.start = Some(parsed);
                            }
                        }
                        if let Some(ref starts) = s_rule.start {
                            for sel in starts {
                                self.invalidation
                                    .record_scope_selector(sel, &self.selector_pool);
                            }
                        }
                        if let Some(ref ends) = s_rule.end {
                            for sel in ends {
                                self.invalidation
                                    .record_scope_selector(sel, &self.selector_pool);
                            }
                        }
                        let next_s_idx = (self.scope_rules.len() < u16::MAX as usize).then(|| {
                            let idx = self.scope_rules.len() as u16;
                            self.scope_rules.push(s_rule);
                            idx
                        });
                        self.parse_block(
                            src,
                            bytes,
                            body_start,
                            body_end,
                            origin,
                            layer_order,
                            media_idx,
                            container_idx,
                            next_s_idx.or(scope_idx),
                            parent_selector,
                            depth + 1,
                            tok_buf,
                            staging,
                        );
                        if let Some(s_idx) = next_s_idx
                            && let Some(sr) = self.scope_rules.get_mut(s_idx as usize)
                        {
                            sr.rule_range.1 = self.rules.len();
                        }
                    }
                } else if let Some(raw_hdr_rest) = strip_at_kw(header, "@container") {
                    let raw_header = raw_hdr_rest.trim();
                    let (name, query) = parse_container_header(raw_header);
                    let r0 = self.rules.len();
                    let next_c_idx = (self.container_rules.len() < u16::MAX as usize).then(|| {
                        let idx = self.container_rules.len() as u16;
                        self.container_rules.push(ContainerRule {
                            name,
                            query,
                            rule_range: (r0, r0),
                            parent_container: container_idx,
                        });
                        idx
                    });
                    self.parse_at_rule_body(
                        src,
                        bytes,
                        body_start,
                        body_end,
                        origin,
                        layer_order,
                        media_idx,
                        next_c_idx.or(container_idx),
                        scope_idx,
                        parent_selector,
                        depth,
                        tok_buf,
                        staging,
                    );
                    if let Some(c_idx) = next_c_idx
                        && let Some(cr) = self.container_rules.get_mut(c_idx as usize)
                    {
                        cr.rule_range.1 = self.rules.len();
                    }
                }
                (body_end + 1).min(end)
            }
            _ => (next_pos + 1).min(end),
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn parse_at_rule_body(
        &mut self,
        src: &str,
        bytes: &[u8],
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
        if parent_selector.is_empty() {
            self.parse_block(
                src,
                bytes,
                body_start,
                body_end,
                origin,
                layer_order,
                media_idx,
                container_idx,
                scope_idx,
                "",
                depth + 1,
                tok_buf,
                staging,
            );
        } else {
            self.parse_qualified_rule(
                src,
                bytes,
                parent_selector,
                body_start,
                body_end,
                origin,
                layer_order,
                media_idx,
                container_idx,
                scope_idx,
                "",
                depth + 1,
                tok_buf,
                staging,
            );
        }
    }

    pub(super) fn parse_keyframes_body(
        &mut self,
        src: &str,
        bytes: &[u8],
        mut p: usize,
        end: usize,
        name: String,
        tok_buf: &mut Vec<Token>,
    ) -> KeyframesRule {
        let mut stops = Vec::new();
        while p < end {
            p = skip_ws(bytes, p, end);
            if p >= end {
                break;
            }
            let (delim, next_pos) = scan_prelude_end(src, bytes, p, end);
            if delim != Some(b'{') {
                p = (next_pos + 1).min(end);
                continue;
            }
            let sel = src.get(p..next_pos).unwrap_or("").trim().to_owned();
            let b_start = next_pos + 1;
            let b_end = find_matching_brace(src, bytes, b_start, end).unwrap_or(end);
            let word_start = self.pool.words.len() as u32;
            let mut dp = b_start;
            while dp < b_end {
                dp = skip_ws(bytes, dp, b_end);
                if dp >= b_end {
                    break;
                }
                if let Some((false, d_end)) = scan_decl_or_nested(src, bytes, dp, b_end) {
                    let d_str = src.get(dp..d_end).unwrap_or("");
                    self.parse_single_declaration(d_str, tok_buf);
                    dp = (d_end + 1).min(b_end);
                } else {
                    let d_str = src.get(dp..b_end).unwrap_or("");
                    self.parse_single_declaration(d_str, tok_buf);
                    break;
                }
            }
            let word_len = self.pool.words.len().saturating_sub(word_start as usize) as u16;
            stops.push(KeyframeStop {
                selector: sel,
                decls: DeclBlock {
                    word_start,
                    word_len,
                },
            });
            p = (b_end + 1).min(end);
        }
        KeyframesRule { name, stops }
    }
}

fn parse_container_header(raw: &str) -> (Option<String>, String) {
    let t = raw.trim();
    if t.is_empty() {
        return (None, String::new());
    }
    let Some(idx) = t.bytes().position(|b| b.is_ascii_whitespace() || b == b'(') else {
        return (None, t.to_owned());
    };
    if t.as_bytes()[idx] == b'(' {
        return (None, t.to_owned());
    }
    let first = &t[..idx];
    let rest = t[idx..].trim_start();
    if rest.is_empty()
        || first.eq_ignore_ascii_case("not")
        || first.eq_ignore_ascii_case("and")
        || first.eq_ignore_ascii_case("or")
        || first.eq_ignore_ascii_case("none")
    {
        (None, t.to_owned())
    } else {
        (Some(first.to_owned()), rest.to_owned())
    }
}

/// Evaluates real `@supports` conditions (`not (...)`, `(...) and (...)`, `(...) or (...)`, `(prop: val)`, `selector(...)`).
pub fn eval_supports_condition(raw: &str, atoms: &mut AtomTable, tok_buf: &mut Vec<Token>) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(or_terms) = split_supports_keyword(s, "or") {
        return or_terms
            .iter()
            .any(|t| eval_supports_condition(t, atoms, tok_buf));
    }
    if let Some(and_terms) = split_supports_keyword(s, "and") {
        return and_terms
            .iter()
            .all(|t| eval_supports_condition(t, atoms, tok_buf));
    }
    if let Some(rest) = strip_leading_kw(s, "not") {
        return !eval_supports_condition(rest, atoms, tok_buf);
    }
    if let Some(inner) = strip_ci_fn(s, "selector(") {
        let mut scratch_sel = SelectorPool::new();
        let sels = parse_selector_list_into(inner.trim(), atoms, &mut scratch_sel);
        return !sels.is_empty() && sels.iter().all(|sel| sel.valid);
    }
    let inner = strip_outer_parens(s);
    if inner != s {
        if let Some((name, val, _)) = split_declaration_with_tokens(inner, tok_buf) {
            let mut scratch_pool = DeclarationPool::new();
            return compile_declaration(name, val, false, &mut scratch_pool).is_ok();
        }
        return eval_supports_condition(inner, atoms, tok_buf);
    }
    if let Some((name, val, _)) = split_declaration_with_tokens(s, tok_buf) {
        let mut scratch_pool = DeclarationPool::new();
        return compile_declaration(name, val, false, &mut scratch_pool).is_ok();
    }
    false
}

fn strip_leading_kw<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let head = s.get(..kw.len())?;
    if !head.eq_ignore_ascii_case(kw) {
        return None;
    }
    let rest = s.get(kw.len()..)?;
    if rest.starts_with(char::is_whitespace) || rest.starts_with('(') {
        Some(rest.trim())
    } else {
        None
    }
}

fn strip_outer_parens(s: &str) -> &str {
    let t = s.trim();
    if !(t.starts_with('(') && t.ends_with(')')) {
        return t;
    }
    let mut depth = 0usize;
    let b = t.as_bytes();
    for (idx, &ch) in b.iter().enumerate() {
        match ch {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + 1 < b.len() {
                    return t;
                }
            }
            _ => {}
        }
    }
    t.get(1..t.len().saturating_sub(1)).map_or(t, str::trim)
}

fn split_supports_keyword<'a>(s: &'a str, kw: &str) -> Option<Vec<&'a str>> {
    let mut parts = Vec::new();
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && i + kw.len() <= bytes.len() => {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')';
                let next_ok = bytes
                    .get(i + kw.len())
                    .is_some_and(|&c| c.is_ascii_whitespace() || c == b'(');
                if prev_ok
                    && next_ok
                    && s.get(i..i + kw.len())
                        .is_some_and(|w| w.eq_ignore_ascii_case(kw))
                {
                    parts.push(s.get(start..i).unwrap_or("").trim());
                    i += kw.len();
                    start = i;
                    continue;
                }
            }
            _ => {}
        }
        i += if bytes[i] >= 0x80 {
            utf8_char_len(s, i)
        } else {
            1
        };
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(s.get(start..).unwrap_or("").trim());
    Some(parts)
}

#[inline]
fn strip_at_kw<'a>(header: &'a str, kw: &str) -> Option<&'a str> {
    let rest = header.get(kw.len()..)?;
    if !header.get(..kw.len())?.eq_ignore_ascii_case(kw) {
        return None;
    }
    match rest.as_bytes().first().copied() {
        None => Some(rest),
        Some(b) if b.is_ascii_whitespace() || matches!(b, b'(' | b'"' | b'\'' | b':') => {
            Some(rest)
        }
        Some(_) => None,
    }
}

#[inline]
fn strip_ci_fn<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() <= prefix.len() || !s.get(..prefix.len())?.eq_ignore_ascii_case(prefix) {
        return None;
    }
    s.get(prefix.len()..)?.strip_suffix(')')
}

