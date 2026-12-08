const BLOOM_BIT_MASK: u32 = 127;
const MIX_A: u32 = 0x9E37_79B9;
const MIX_B: u32 = 0x85EB_CA6B;
const MIX_C: u32 = 0xC2B2_AE35;

/// Fast 128-bit ancestor Bloom filter (`3` hash probes) cutting false-positive descendant rejections
/// dramatically while staying inline across two 64-bit registers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct AncestorBloom(pub u128);

impl AncestorBloom {
    #[inline(always)]
    pub const fn new() -> Self {
        Self(0)
    }

    #[inline(always)]
    pub const fn mask_for_atom(atom: u32) -> u128 {
        let h1 = (atom.wrapping_mul(MIX_A) >> 25) & BLOOM_BIT_MASK;
        let h2 = (atom.wrapping_mul(MIX_B) >> 25) & BLOOM_BIT_MASK;
        let h3 = (atom.wrapping_mul(MIX_C) >> 25) & BLOOM_BIT_MASK;
        (1u128 << h1) | (1u128 << h2) | (1u128 << h3)
    }

    #[inline(always)]
    pub const fn insert_atom(self, atom: u32) -> Self {
        Self(self.0 | Self::mask_for_atom(atom))
    }

    #[inline(always)]
    pub const fn might_contain(self, required_mask: u128) -> bool {
        (self.0 & required_mask) == required_mask
    }

    #[inline(always)]
    pub const fn low(self) -> u64 {
        self.0 as u64
    }

    #[inline(always)]
    pub const fn high(self) -> u64 {
        (self.0 >> 64) as u64
    }
}
