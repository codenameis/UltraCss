use crate::selector::UNLAYERED_LAYER;
use crate::values::parse_css_wide_code;

#[derive(Clone, Debug)]
struct LayerNode {
    name: Option<String>,
    children: Vec<u16>,
}

/// Per-origin hierarchical CSS cascade layer tree (`@layer`) supporting named dotted paths,
/// nested anonymous layers, and post-order DFS cascade priority resolution.
#[derive(Clone, Debug)]
pub(super) struct LayerTree {
    nodes: Vec<LayerNode>,
}

impl Default for LayerTree {
    fn default() -> Self {
        Self {
            nodes: vec![LayerNode {
                name: None,
                children: Vec::new(),
            }],
        }
    }
}

impl LayerTree {
    /// Interns a valid `<layer-name>` (e.g. `base` or `framework.reset`) relative to `parent`.
    pub(super) fn intern_path(&mut self, parent: u16, raw_path: &str) -> Option<u16> {
        let trimmed = raw_path.trim();
        if !is_valid_layer_path(trimmed) {
            return None;
        }
        let mut cur = parent;
        for seg in trimmed.split('.') {
            let existing = self.nodes.get(cur as usize).and_then(|node| {
                node.children.iter().copied().find(|&cid| {
                    self.nodes
                        .get(cid as usize)
                        .and_then(|child| child.name.as_deref())
                        == Some(seg)
                })
            });
            cur = if let Some(cid) = existing {
                cid
            } else {
                let idx_usize = self.nodes.len();
                if idx_usize >= u16::MAX as usize {
                    return None;
                }
                let cid = idx_usize as u16;
                self.nodes.push(LayerNode {
                    name: Some(seg.to_owned()),
                    children: Vec::new(),
                });
                if let Some(p) = self.nodes.get_mut(cur as usize) {
                    p.children.push(cid);
                }
                cid
            };
        }
        Some(cur)
    }

    /// Allocates a unique anonymous `@layer { ... }` child slot under `parent`.
    pub(super) fn alloc_anonymous(&mut self, parent: u16) -> u16 {
        let idx_usize = self.nodes.len();
        if idx_usize >= u16::MAX as usize {
            return parent;
        }
        let cid = idx_usize as u16;
        self.nodes.push(LayerNode {
            name: None,
            children: Vec::new(),
        });
        if let Some(p) = self.nodes.get_mut(parent as usize) {
            p.children.push(cid);
        }
        cid
    }

    /// Computes a mapping from staging node ID to cascade priority (`0..UNLAYERED_LAYER`),
    /// where nested sub-layers sort before their parent layer and node `0` maps to `UNLAYERED_LAYER`.
    pub(super) fn priority_map(&self) -> Vec<u16> {
        let mut map = vec![UNLAYERED_LAYER; self.nodes.len()];
        let Some(root) = self.nodes.first() else {
            return map;
        };
        let mut stack: Vec<(u16, bool)> = Vec::with_capacity(self.nodes.len());
        for &cid in root.children.iter().rev() {
            stack.push((cid, false));
        }
        let mut next_prio = 0u16;
        while let Some((nid, expanded)) = stack.pop() {
            if expanded {
                if let Some(slot) = map.get_mut(nid as usize) {
                    *slot = next_prio.min(UNLAYERED_LAYER - 1);
                }
                next_prio = next_prio.saturating_add(1);
            } else {
                stack.push((nid, true));
                if let Some(node) = self.nodes.get(nid as usize) {
                    for &cid in node.children.iter().rev() {
                        stack.push((cid, false));
                    }
                }
            }
        }
        map
    }
}

/// Validates `<layer-name> = <ident> [ '.' <ident> ]*` without CSS-wide keywords or whitespace.
pub(super) fn is_valid_layer_path(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    t.split('.').all(is_valid_layer_ident)
}

fn is_valid_layer_ident(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    if bytes.is_empty() || parse_css_wide_code(seg).is_some() {
        return false;
    }
    if bytes[0].is_ascii_digit()
        || (bytes[0] == b'-' && bytes.get(1).is_some_and(u8::is_ascii_digit))
    {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b >= 0x80 || b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
