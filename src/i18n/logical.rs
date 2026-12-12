use crate::registry::{
    LOGICAL_GROUP_BY_PROP, LOGICAL_SLOT_BY_PROP, LOGICAL_TO_PHYSICAL, PROP_CAPTION_SIDE,
    PROP_CLEAR, PROP_FLOAT, PROP_RESIZE, PROP_TEXT_ALIGN, PropertyId, descriptor, find_keyword,
    keyword_str,
};

const NO_LOGICAL_SLOT: u8 = 0xFF;
const WRITING_MODE_MAX: u8 = 4;

/// 4-bit `(writing-mode, direction)` lookup key (`0..10`) driving branchless logical mapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct WritingModeKey(u8);

impl WritingModeKey {
    /// Horizontal top-to-bottom + left-to-right default key.
    pub const HORIZONTAL_LTR: Self = Self(0);

    /// Constructs a validated 4-bit key from discrete `writing-mode` (`0..=4`) and `rtl` flag.
    #[inline(always)]
    pub const fn from_mode_dir(writing_mode: u8, rtl: bool) -> Self {
        let wm = if writing_mode > WRITING_MODE_MAX {
            0
        } else {
            writing_mode
        };
        Self((wm << 1) | (rtl as u8))
    }

    /// Raw packed index in `0..10`.
    #[inline(always)]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Raw writing-mode enum (`0=horizontal-tb`, `1=vertical-rl`, `2=vertical-lr`, `3=sideways-rl`, `4=sideways-lr`).
    #[inline(always)]
    pub const fn writing_mode(self) -> u8 {
        self.0 >> 1
    }

    /// Whether `direction == rtl`.
    #[inline(always)]
    pub const fn is_rtl(self) -> bool {
        (self.0 & 1) != 0
    }

    /// Whether block-flow / inline axes are rotated (`vertical-*` or `sideways-*`).
    #[inline(always)]
    pub const fn is_vertical(self) -> bool {
        self.writing_mode() != 0
    }
}

/// Maps any logical CSS property ID to its physical [`PropertyId`] under `key` branchlessly via `.rodata`.
#[inline(always)]
pub fn resolve_logical_property(key: WritingModeKey, pid: PropertyId) -> PropertyId {
    let slot = LOGICAL_SLOT_BY_PROP
        .get(pid.0 as usize)
        .copied()
        .unwrap_or(NO_LOGICAL_SLOT);
    if slot == NO_LOGICAL_SLOT {
        return pid;
    }
    PropertyId(LOGICAL_TO_PHYSICAL[key.index()][slot as usize])
}

/// Returns the equivalence group ID connecting logical and physical properties on the same axis/box.
#[inline(always)]
pub fn logical_group_id(pid: PropertyId) -> Option<u8> {
    let grp = LOGICAL_GROUP_BY_PROP
        .get(pid.0 as usize)
        .copied()
        .unwrap_or(NO_LOGICAL_SLOT);
    (grp != NO_LOGICAL_SLOT).then_some(grp)
}

/// Resolves flow-relative keyword indices (`float`, `clear`, `resize`, `caption-side`, `text-align`)
/// into their physical / parent-resolved keyword indices under `key`.
#[inline]
pub fn resolve_logical_keyword(
    key: WritingModeKey,
    pid: PropertyId,
    kw_idx: u16,
    parent_rtl: bool,
) -> u16 {
    if pid != PROP_FLOAT
        && pid != PROP_CLEAR
        && pid != PROP_RESIZE
        && pid != PROP_CAPTION_SIDE
        && pid != PROP_TEXT_ALIGN
    {
        return kw_idx;
    }
    let Some(desc) = descriptor(pid) else {
        return kw_idx;
    };
    let Some(kw) = keyword_str(desc, kw_idx) else {
        return kw_idx;
    };

    let target_name: Option<&str> = if pid == PROP_FLOAT || pid == PROP_CLEAR {
        match kw {
            "inline-start" => Some(if key.is_rtl() { "right" } else { "left" }),
            "inline-end" => Some(if key.is_rtl() { "left" } else { "right" }),
            _ => None,
        }
    } else if pid == PROP_RESIZE {
        match kw {
            "inline" => Some(if key.is_vertical() {
                "vertical"
            } else {
                "horizontal"
            }),
            "block" => Some(if key.is_vertical() {
                "horizontal"
            } else {
                "vertical"
            }),
            _ => None,
        }
    } else if pid == PROP_CAPTION_SIDE {
        match kw {
            "block-start" => Some("top"),
            "block-end" => Some("bottom"),
            _ => None,
        }
    } else {
        // PROP_TEXT_ALIGN: `start` and `end` stay logical in computed values per CSS Text Level 3;
        // cascade callers use `resolve_text_align_match_parent` for `match-parent`.
        match kw {
            "match-parent" => Some(if parent_rtl { "right" } else { "left" }),
            _ => None,
        }
    };

    target_name
        .and_then(|name| find_keyword(desc, name))
        .unwrap_or(kw_idx)
}

/// Resolves CSS `text-align: match-parent` against parent computed `text-align` and `direction`
/// per CSS Text Level 3 and Stylo computed-value semantics.
#[inline]
pub fn resolve_text_align_match_parent(parent_ta_kw: u16, parent_rtl: bool, is_root: bool) -> u16 {
    let Some(desc) = descriptor(PROP_TEXT_ALIGN) else {
        return parent_ta_kw;
    };
    if is_root {
        return find_keyword(desc, "start").unwrap_or(parent_ta_kw);
    }
    let Some(parent_kw) = keyword_str(desc, parent_ta_kw) else {
        return parent_ta_kw;
    };
    match parent_kw {
        "start" => {
            find_keyword(desc, if parent_rtl { "right" } else { "left" }).unwrap_or(parent_ta_kw)
        }
        "end" => {
            find_keyword(desc, if parent_rtl { "left" } else { "right" }).unwrap_or(parent_ta_kw)
        }
        _ => parent_ta_kw,
    }
}
