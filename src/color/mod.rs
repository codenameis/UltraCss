mod mix;
mod parse;
mod relative;
mod spaces;

use core::fmt::Write as _;

/// Maximum nested color-function recursion depth (`light-dark`, `color-mix`, relative colors).
pub const MAX_COLOR_DEPTH: usize = 32;

const INV_U8_MAX: f32 = 1.0 / 255.0;

/// Packed RGBA8 color (`0xRRGGBBAA` in big-endian byte layout or `(r << 24) | (g << 16) | (b << 8) | a`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Rgba8(pub u32);

impl Rgba8 {
    pub const TRANSPARENT: Self = Self(0x0000_0000);
    pub const BLACK: Self = Self(0x0000_00FF);
    pub const WHITE: Self = Self(0xFFFF_FFFF);

    #[inline(always)]
    pub const fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32))
    }

    #[inline(always)]
    pub const fn r(self) -> u8 {
        ((self.0 >> 24) & 0xFF) as u8
    }

    #[inline(always)]
    pub const fn g(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    #[inline(always)]
    pub const fn b(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    #[inline(always)]
    pub const fn a(self) -> u8 {
        (self.0 & 0xFF) as u8
    }

    #[inline(always)]
    pub fn to_f32_rgba(self) -> [f32; 4] {
        [
            self.r() as f32 * INV_U8_MAX,
            self.g() as f32 * INV_U8_MAX,
            self.b() as f32 * INV_U8_MAX,
            self.a() as f32 * INV_U8_MAX,
        ]
    }

    /// Formats color in canonical CSS notation (`#rrggbb` when opaque or `rgba(...)`).
    pub fn write_css(&self, out: &mut String) {
        if self.a() == u8::MAX {
            let _ = write!(out, "#{:02x}{:02x}{:02x}", self.r(), self.g(), self.b());
        } else {
            let alpha = (self.a() as f32) * INV_U8_MAX;
            let _ = write!(
                out,
                "rgba({}, {}, {}, {:.3})",
                self.r(),
                self.g(),
                self.b(),
                alpha
            );
        }
    }
}

/// CSS Color 4 resolved value supporting `currentcolor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CssColor {
    Rgba(Rgba8),
    CurrentColor,
}

impl CssColor {
    #[inline(always)]
    pub const fn resolve(self, current_color: Rgba8) -> Rgba8 {
        match self {
            Self::Rgba(c) => c,
            Self::CurrentColor => current_color,
        }
    }

    pub fn write_css(&self, out: &mut String) {
        match self {
            Self::Rgba(c) => c.write_css(out),
            Self::CurrentColor => out.push_str("currentcolor"),
        }
    }
}

/// Evaluation context passed to CSS Color 4/5 parsers for `currentcolor` and `light-dark()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColorEvalContext {
    pub current_color: Option<Rgba8>,
    pub is_dark: bool,
}

/// Returns `true` if `raw` explicitly references CSS `currentcolor` (for deferred resolution).
pub fn uses_current_color(raw: &str) -> bool {
    crate::tokenizer::contains_ascii_ci(raw.as_bytes(), b"currentcolor")
}

/// Returns `true` if `raw` contains CSS Color 5 `light-dark(...)`.
pub fn uses_light_dark(raw: &str) -> bool {
    crate::tokenizer::contains_ascii_ci(raw.as_bytes(), b"light-dark(")
}

/// Returns `true` if `raw` depends on element cascade state (`currentcolor` or `light-dark()`).
pub fn uses_deferred_color(raw: &str) -> bool {
    uses_current_color(raw) || uses_light_dark(raw)
}

/// Parses any CSS Color 4/5 expression, preserving `CssColor::CurrentColor` when standalone.
pub fn parse_css_color(raw: &str) -> Option<CssColor> {
    parse::parse_css_color_inner(raw, ColorEvalContext::default(), 0)
}

/// Parses any CSS Color 4/5 expression and resolves `currentcolor` (including inside `color-mix()`).
pub fn parse_css_color_with_current(raw: &str, current_color: Rgba8) -> Option<CssColor> {
    parse::parse_css_color_inner(
        raw,
        ColorEvalContext {
            current_color: Some(current_color),
            is_dark: false,
        },
        0,
    )
}

/// Parses any CSS Color 4/5 expression using full [`ColorEvalContext`] (`currentcolor` + dark-mode bit).
pub fn parse_css_color_with_ctx(raw: &str, ctx: ColorEvalContext) -> Option<CssColor> {
    parse::parse_css_color_inner(raw, ctx, 0)
}

pub(super) use crate::tokenizer::split_once_top_level as split_once_top;

pub(super) fn split_color_slash(s: &str) -> Option<(&str, Option<&str>)> {
    match split_once_top(s, '/') {
        None => Some((s, None)),
        Some((l, r)) => {
            let rt = r.trim();
            if rt.is_empty() || split_once_top(rt, '/').is_some() {
                return None;
            }
            Some((l, Some(rt)))
        }
    }
}

pub(super) fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if start > 0 || !tail.is_empty() {
        out.push(tail);
    }
    out
}

/// Sorted W3C CSS Color 4 named color table (lowercase).
static NAMED_COLORS: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8_ffff),
    ("antiquewhite", 0xfaeb_d7ff),
    ("aqua", 0x00ff_ffff),
    ("aquamarine", 0x7fff_d4ff),
    ("azure", 0xf0ff_ffff),
    ("beige", 0xf5f5_dcff),
    ("bisque", 0xffe4_c4ff),
    ("black", 0x0000_00ff),
    ("blanchedalmond", 0xffeb_cdff),
    ("blue", 0x0000_ffff),
    ("blueviolet", 0x8a2b_e2ff),
    ("brown", 0xa52a_2aff),
    ("burlywood", 0xdeb8_87ff),
    ("cadetblue", 0x5f9e_a0ff),
    ("chartreuse", 0x7fff_00ff),
    ("chocolate", 0xd269_1eff),
    ("coral", 0xff7f_50ff),
    ("cornflowerblue", 0x6495_edff),
    ("cornsilk", 0xfff8_dcff),
    ("crimson", 0xdc14_3cff),
    ("cyan", 0x00ff_ffff),
    ("darkblue", 0x0000_8bff),
    ("darkcyan", 0x008b_8bff),
    ("darkgoldenrod", 0xb886_0bff),
    ("darkgray", 0xa9a9_a9ff),
    ("darkgreen", 0x0064_00ff),
    ("darkgrey", 0xa9a9_a9ff),
    ("darkkhaki", 0xbdb7_6bff),
    ("darkmagenta", 0x8b00_8bff),
    ("darkolivegreen", 0x556b_2fff),
    ("darkorange", 0xff8c_00ff),
    ("darkorchid", 0x9932_ccff),
    ("darkred", 0x8b00_00ff),
    ("darksalmon", 0xe996_7aff),
    ("darkseagreen", 0x8fbc_8fff),
    ("darkslateblue", 0x483d_8bff),
    ("darkslategray", 0x2f4f_4fff),
    ("darkslategrey", 0x2f4f_4fff),
    ("darkturquoise", 0x00ce_d1ff),
    ("darkviolet", 0x9400_d3ff),
    ("deeppink", 0xff14_93ff),
    ("deepskyblue", 0x00bf_ffff),
    ("dimgray", 0x6969_69ff),
    ("dimgrey", 0x6969_69ff),
    ("dodgerblue", 0x1e90_ffff),
    ("firebrick", 0xb222_22ff),
    ("floralwhite", 0xfffa_f0ff),
    ("forestgreen", 0x228b_22ff),
    ("fuchsia", 0xff00_ffff),
    ("gainsboro", 0xdcdc_dcff),
    ("ghostwhite", 0xf8f8_ffff),
    ("gold", 0xffd7_00ff),
    ("goldenrod", 0xdaa5_20ff),
    ("gray", 0x8080_80ff),
    ("green", 0x0080_00ff),
    ("greenyellow", 0xadff_2fff),
    ("grey", 0x8080_80ff),
    ("honeydew", 0xf0ff_f0ff),
    ("hotpink", 0xff69_b4ff),
    ("indianred", 0xcd5c_5cff),
    ("indigo", 0x4b00_82ff),
    ("ivory", 0xffff_f0ff),
    ("khaki", 0xf0e6_8cff),
    ("lavender", 0xe6e6_faff),
    ("lavenderblush", 0xfff0_f5ff),
    ("lawngreen", 0x7cfc_00ff),
    ("lemonchiffon", 0xfffa_cdff),
    ("lightblue", 0xadd8_e6ff),
    ("lightcoral", 0xf080_80ff),
    ("lightcyan", 0xe0ff_ffff),
    ("lightgoldenrodyellow", 0xfafa_d2ff),
    ("lightgray", 0xd3d3_d3ff),
    ("lightgreen", 0x90ee_90ff),
    ("lightgrey", 0xd3d3_d3ff),
    ("lightpink", 0xffb6_c1ff),
    ("lightsalmon", 0xffa0_7aff),
    ("lightseagreen", 0x20b2_aaff),
    ("lightskyblue", 0x87ce_faff),
    ("lightslategray", 0x7788_99ff),
    ("lightslategrey", 0x7788_99ff),
    ("lightsteelblue", 0xb0c4_deff),
    ("lightyellow", 0xffff_e0ff),
    ("lime", 0x00ff_00ff),
    ("limegreen", 0x32cd_32ff),
    ("linen", 0xfaf0_e6ff),
    ("magenta", 0xff00_ffff),
    ("maroon", 0x8000_00ff),
    ("mediumaquamarine", 0x66cd_aaff),
    ("mediumblue", 0x0000_cdff),
    ("mediumorchid", 0xba55_d3ff),
    ("mediumpurple", 0x9370_dbff),
    ("mediumseagreen", 0x3cb3_71ff),
    ("mediumslateblue", 0x7b68_eeff),
    ("mediumspringgreen", 0x00fa_9aff),
    ("mediumturquoise", 0x48d1_ccff),
    ("mediumvioletred", 0xc715_85ff),
    ("midnightblue", 0x1919_70ff),
    ("mintcream", 0xf5ff_faff),
    ("mistyrose", 0xffe4_e1ff),
    ("moccasin", 0xffe4_b5ff),
    ("navajowhite", 0xffde_adff),
    ("navy", 0x0000_80ff),
    ("oldlace", 0xfdf5_e6ff),
    ("olive", 0x8080_00ff),
    ("olivedrab", 0x6b8e_23ff),
    ("orange", 0xffa5_00ff),
    ("orangered", 0xff45_00ff),
    ("orchid", 0xda70_d6ff),
    ("palegoldenrod", 0xeee8_aaff),
    ("palegreen", 0x98fb_98ff),
    ("paleturquoise", 0xafee_eeff),
    ("palevioletred", 0xdb70_93ff),
    ("papayawhip", 0xffef_d5ff),
    ("peachpuff", 0xffda_b9ff),
    ("peru", 0xcd85_3fff),
    ("pink", 0xffc0_cbff),
    ("plum", 0xdda0_ddff),
    ("powderblue", 0xb0e0_e6ff),
    ("purple", 0x8000_80ff),
    ("rebeccapurple", 0x6633_99ff),
    ("red", 0xff00_00ff),
    ("rosybrown", 0xbc8f_8fff),
    ("royalblue", 0x4169_e1ff),
    ("saddlebrown", 0x8b45_13ff),
    ("salmon", 0xfa80_72ff),
    ("sandybrown", 0xf4a4_60ff),
    ("seagreen", 0x2e8b_57ff),
    ("seashell", 0xfff5_eeff),
    ("sienna", 0xa052_2dff),
    ("silver", 0xc0c0_c0ff),
    ("skyblue", 0x87ce_ebff),
    ("slateblue", 0x6a5a_cdff),
    ("slategray", 0x7080_90ff),
    ("slategrey", 0x7080_90ff),
    ("snow", 0xfffa_faff),
    ("springgreen", 0x00ff_7fff),
    ("steelblue", 0x4682_b4ff),
    ("tan", 0xd2b4_8cff),
    ("teal", 0x0080_80ff),
    ("thistle", 0xd8bf_d8ff),
    ("tomato", 0xff63_47ff),
    ("turquoise", 0x40e0_d0ff),
    ("violet", 0xee82_eeff),
    ("wheat", 0xf5de_b3ff),
    ("white", 0xffff_ffff),
    ("whitesmoke", 0xf5f5_f5ff),
    ("yellow", 0xffff_00ff),
    ("yellowgreen", 0x9acd_32ff),
];

pub(super) fn lookup_named_color(name: &str) -> Option<Rgba8> {
    let idx = NAMED_COLORS
        .binary_search_by(|&(cand, _)| {
            let lb = cand.as_bytes();
            let rb = name.as_bytes();
            let common = lb.len().min(rb.len());
            let mut i = 0usize;
            while i < common {
                let ord = lb[i].cmp(&rb[i].to_ascii_lowercase());
                if ord != core::cmp::Ordering::Equal {
                    return ord;
                }
                i += 1;
            }
            lb.len().cmp(&rb.len())
        })
        .ok()?;
    Some(Rgba8(NAMED_COLORS[idx].1))
}
