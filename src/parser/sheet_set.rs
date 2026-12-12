use crate::error::CssError;
use crate::selector::CascadeOrigin;

use super::Stylesheet;
use super::index::StagingBuckets;

/// Opaque monotonic handle identifying a registered source sheet within [`StyleSheetSet`].
///
/// Removed handles are never reused; passing a stale handle to [`StyleSheetSet::replace`] or
/// [`StyleSheetSet::remove`] safely returns `false`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SheetHandle(u64);

#[derive(Clone, Debug)]
struct SheetEntry {
    handle: SheetHandle,
    origin: CascadeOrigin,
    source: String,
}

/// Host container managing multiple CSS sources with handle-based partial replacement/removal
/// and lazy rebuild into a unified immutable [`Stylesheet`].
#[derive(Clone, Debug, Default)]
pub struct StyleSheetSet {
    entries: Vec<SheetEntry>,
    next_handle: u64,
    compiled: Stylesheet,
    dirty: bool,
}

impl StyleSheetSet {
    /// Creates an empty [`StyleSheetSet`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an author-origin CSS sheet and returns its stable [`SheetHandle`].
    pub fn add(&mut self, css: &str) -> SheetHandle {
        self.add_with_origin(css, CascadeOrigin::Author)
    }

    /// Appends a CSS sheet tagged with an explicit [`CascadeOrigin`] and returns its [`SheetHandle`].
    pub fn add_with_origin(&mut self, css: &str, origin: CascadeOrigin) -> SheetHandle {
        let id = self.next_handle;
        self.next_handle = id.saturating_add(1);
        let handle = SheetHandle(id);
        self.entries.push(SheetEntry {
            handle,
            origin,
            source: css.to_owned(),
        });
        self.dirty = true;
        handle
    }

    /// Replaces the CSS text of the sheet identified by `handle`, preserving insertion order and origin.
    /// Returns `false` if `handle` does not match an active sheet.
    pub fn replace(&mut self, handle: SheetHandle, css: &str) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|e| e.handle == handle) else {
            return false;
        };
        if entry.source != css {
            css.clone_into(&mut entry.source);
            self.dirty = true;
        }
        true
    }

    /// Removes the sheet identified by `handle`. Returns `false` if `handle` is unknown or already removed.
    pub fn remove(&mut self, handle: SheetHandle) -> bool {
        let Some(pos) = self.entries.iter().position(|e| e.handle == handle) else {
            return false;
        };
        self.entries.remove(pos);
        self.dirty = true;
        true
    }

    /// Number of active CSS sheets registered in this set.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no sheets remain registered.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` when queued mutations have not yet been rebuilt into [`Self::compiled`].
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Returns the compiled immutable [`Stylesheet`], rebuilding lazily if pending edits exist.
    pub fn compiled(&mut self) -> &Stylesheet {
        if self.dirty {
            self.rebuild();
        }
        &self.compiled
    }

    /// Returns parse diagnostics from the up-to-date compiled stylesheet.
    pub fn diagnostics(&mut self) -> &[CssError] {
        self.compiled().diagnostics()
    }

    fn rebuild(&mut self) {
        let atoms = core::mem::take(&mut self.compiled.atoms);
        let mut next = Stylesheet::new_with_atoms(atoms);
        let mut tok_buf = Vec::with_capacity(32);
        let mut staging = StagingBuckets::default();
        for entry in &self.entries {
            next.append_source_into_staging(
                &entry.source,
                entry.origin,
                &mut tok_buf,
                &mut staging,
            );
        }
        next.finalize_staging(&mut staging);
        self.compiled = next;
        self.dirty = false;
    }
}
