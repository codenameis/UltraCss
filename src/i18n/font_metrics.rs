const CSS_CH_RATIO: f32 = 0.5;
const CSS_IC_RATIO: f32 = 1.0;
const CSS_EX_RATIO: f32 = 0.5;
const CSS_CAP_RATIO: f32 = 0.7;
const CSS_DEFAULT_LINE_HEIGHT_RATIO: f32 = 1.2;
const CSS_DEFAULT_FONT_SIZE_PX: f32 = 16.0;

/// Font metrics resolved from an external font shaper or CSS Values 4 defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ch_advance_px: f32,
    pub ic_advance_px: f32,
    pub x_height_px: f32,
    pub cap_height_px: f32,
    pub line_height_px: f32,
}

impl Default for FontMetrics {
    fn default() -> Self {
        fallback_font_metrics(
            CSS_DEFAULT_FONT_SIZE_PX,
            CSS_DEFAULT_FONT_SIZE_PX * CSS_DEFAULT_LINE_HEIGHT_RATIO,
        )
    }
}

/// Optional host callback allowing external text shapers (`fontdue`/`cosmic-text`/`parley`)
/// to supply measured `ch`, `ic`, `ex`, `cap`, and `lh` metrics without adding dependencies to `ultracss`.
pub trait FontMetricsProvider {
    fn metrics(
        &self,
        _font_families: &[&str],
        _font_size_px: f32,
        _font_weight: f32,
        _is_vertical: bool,
    ) -> Option<FontMetrics> {
        None
    }
}

/// Zero-cost default [`FontMetricsProvider`] always selecting CSS Values 4 spec fallbacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopFontMetrics;

impl FontMetricsProvider for NoopFontMetrics {}

/// Computes sanitized CSS Values Level 4 fallback metrics when no host shaper supplies real glyph bounds.
#[inline]
pub fn fallback_font_metrics(font_size_px: f32, line_height_px: f32) -> FontMetrics {
    let fs = if font_size_px.is_finite() && font_size_px > 0.0 {
        font_size_px
    } else {
        CSS_DEFAULT_FONT_SIZE_PX
    };
    let lh = if line_height_px.is_finite() && line_height_px > 0.0 {
        line_height_px
    } else {
        fs * CSS_DEFAULT_LINE_HEIGHT_RATIO
    };
    FontMetrics {
        ch_advance_px: fs * CSS_CH_RATIO,
        ic_advance_px: fs * CSS_IC_RATIO,
        x_height_px: fs * CSS_EX_RATIO,
        cap_height_px: fs * CSS_CAP_RATIO,
        line_height_px: lh,
    }
}

/// Resolves validated [`FontMetrics`] by calling `provider` and replacing non-finite/non-positive
/// axes individually with CSS Values 4 fallback ratios.
#[inline]
pub fn resolve_font_metrics(
    provider: &dyn FontMetricsProvider,
    font_families: &[&str],
    font_size_px: f32,
    font_weight: f32,
    line_height_px: f32,
    is_vertical: bool,
) -> FontMetrics {
    let fb = fallback_font_metrics(font_size_px, line_height_px);
    let Some(m) = provider.metrics(font_families, font_size_px, font_weight, is_vertical) else {
        return fb;
    };
    FontMetrics {
        ch_advance_px: sanitize_pos(m.ch_advance_px, fb.ch_advance_px),
        ic_advance_px: sanitize_pos(m.ic_advance_px, fb.ic_advance_px),
        x_height_px: sanitize_pos(m.x_height_px, fb.x_height_px),
        cap_height_px: sanitize_pos(m.cap_height_px, fb.cap_height_px),
        line_height_px: sanitize_pos(m.line_height_px, fb.line_height_px),
    }
}

#[inline(always)]
fn sanitize_pos(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        fallback
    }
}
