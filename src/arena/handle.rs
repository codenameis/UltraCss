use core::mem::{align_of, size_of};

use crate::error::CssError;

/// Maximum addressable 24-bit index inside [`NodeStyleHandle`] slabs (`16,777,214`).
pub const HANDLE_ID_MAX: u32 = 0x00FF_FFFE;
/// Sentinel `rule_node_id` indicating an unshared inline-style / unique rule path.
pub const RULE_NODE_UNSHARED: u32 = 0x00FF_FFFF;

const ID_MASK_24: u32 = 0x00FF_FFFF;
const BYTE_MASK: u32 = 0xFF;
const SHIFT_BYTE_24: u32 = 24;
const SHIFT_HIGH_BYTE: u32 = 8;

/// Zero damage flags.
pub const DAMAGE_NONE: u8 = 0;
/// Visual paint damage (`color`, `background`, `border-color`, `box-shadow`, SVG paint).
pub const DAMAGE_PAINT: u8 = 1 << 0;
/// Box geometry / layout damage (`width`, `margin`, `display`, `writing-mode`, typography).
pub const DAMAGE_LAYOUT: u8 = 1 << 1;
/// Compositor-only transform/opacity/filter/clip damage (GPU uniform patch without layout/glyph rebuild).
pub const DAMAGE_COMPOSITE: u8 = 1 << 2;
/// Container-query state damage affecting descendant `@container` subtrees.
pub const DAMAGE_CONTAINER: u8 = 1 << 3;

/// Fixed 12-byte bit-packed handle storing `(inherited_id: 24b, non_inherited_id: 24b,
/// rule_node_id: 24b, pseudo_state: 16b, damage_flags: 8b)`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeStyleHandle([u32; 3]);

const _: () = assert!(size_of::<NodeStyleHandle>() == 12);
const _: () = assert!(align_of::<NodeStyleHandle>() == 4);

impl NodeStyleHandle {
    /// Constructs a validated 12-byte handle, returning `Err(CssError::ArenaCapacityExceeded)`
    /// if any ID exceeds its 24-bit addressable range.
    #[inline]
    pub fn try_new(
        inherited_id: u32,
        non_inherited_id: u32,
        rule_node_id: u32,
        pseudo_state: u16,
        damage_flags: u8,
    ) -> Result<Self, CssError> {
        if inherited_id > HANDLE_ID_MAX {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "hot_inherited",
                limit: HANDLE_ID_MAX,
            });
        }
        if non_inherited_id > HANDLE_ID_MAX {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "hot_non_inherited",
                limit: HANDLE_ID_MAX,
            });
        }
        if rule_node_id > HANDLE_ID_MAX && rule_node_id != RULE_NODE_UNSHARED {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "rule_tree",
                limit: HANDLE_ID_MAX,
            });
        }
        let p_lo = u32::from(pseudo_state) & BYTE_MASK;
        let p_hi = (u32::from(pseudo_state) >> SHIFT_HIGH_BYTE) & BYTE_MASK;
        let w0 = (inherited_id & ID_MASK_24) | (p_lo << SHIFT_BYTE_24);
        let w1 = (non_inherited_id & ID_MASK_24) | (p_hi << SHIFT_BYTE_24);
        let w2 = (rule_node_id & ID_MASK_24) | (u32::from(damage_flags) << SHIFT_BYTE_24);
        Ok(Self([w0, w1, w2]))
    }

    #[inline(always)]
    pub const fn inherited_id(self) -> u32 {
        self.0[0] & ID_MASK_24
    }

    #[inline(always)]
    pub const fn non_inherited_id(self) -> u32 {
        self.0[1] & ID_MASK_24
    }

    #[inline(always)]
    pub const fn rule_node_id(self) -> u32 {
        self.0[2] & ID_MASK_24
    }

    #[inline(always)]
    pub const fn pseudo_state(self) -> u16 {
        let lo = (self.0[0] >> SHIFT_BYTE_24) & BYTE_MASK;
        let hi = (self.0[1] >> SHIFT_BYTE_24) & BYTE_MASK;
        (lo | (hi << SHIFT_HIGH_BYTE)) as u16
    }

    #[inline(always)]
    pub const fn damage_flags(self) -> u8 {
        (self.0[2] >> SHIFT_BYTE_24) as u8
    }

    #[inline]
    pub fn with_ids(self, inherited_id: u32, non_inherited_id: u32) -> Result<Self, CssError> {
        Self::try_new(
            inherited_id,
            non_inherited_id,
            self.rule_node_id(),
            self.pseudo_state(),
            self.damage_flags(),
        )
    }
}
