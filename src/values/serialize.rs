use core::fmt::Write as _;

use super::{ComputedValue, ShadowLayer};
use crate::registry::{PropertyDescriptor, keyword_str};

const ROUND_EPSILON: f32 = 1e-3;
const FLOAT_NUM_EPSILON: f32 = 1e-4;

fn write_shadow_layer(layer: ShadowLayer, out: &mut String) {
    if layer.inset {
        out.push_str("inset ");
    }
    let _ = write!(
        out,
        "{:.1}px {:.1}px {:.1}px {:.1}px ",
        layer.offset_x, layer.offset_y, layer.blur, layer.spread
    );
    layer.color.write_css(out);
}

/// Serializes any [`ComputedValue`] back to valid canonical CSS text for round-trip fidelity.
pub fn serialize_computed_value<'a>(
    desc: &PropertyDescriptor,
    val: ComputedValue,
    text_lookup: impl Fn(u32) -> &'a str,
    out: &mut String,
) {
    serialize_computed_value_with_shadows(desc, val, text_lookup, |_| &[], out);
}

/// Serializes any [`ComputedValue`] including arena-interned multi-layer shadow spans.
pub(crate) fn serialize_computed_value_with_shadows<'a>(
    desc: &PropertyDescriptor,
    val: ComputedValue,
    text_lookup: impl Fn(u32) -> &'a str,
    shadow_lookup: impl Fn(u32) -> &'a [ShadowLayer],
    out: &mut String,
) {
    match val {
        ComputedValue::Keyword(idx) => {
            if let Some(kw) = keyword_str(desc, idx) {
                out.push_str(kw);
            } else {
                out.push_str("initial");
            }
        }
        ComputedValue::Auto => out.push_str("auto"),
        ComputedValue::NoneVal => out.push_str("none"),
        ComputedValue::Normal => out.push_str("normal"),
        ComputedValue::LengthPx(px) => {
            if (px - px.round()).abs() < ROUND_EPSILON {
                let _ = write!(out, "{}px", px.round() as i32);
            } else {
                let _ = write!(out, "{px:.2}px");
            }
        }
        ComputedValue::Percentage(p) => {
            if (p - p.round()).abs() < ROUND_EPSILON {
                let _ = write!(out, "{}%", p.round() as i32);
            } else {
                let _ = write!(out, "{p:.2}%");
            }
        }
        ComputedValue::LengthPct { px, pct } => {
            let _ = write!(out, "calc({px:.2}px + {pct:.2}%)");
        }
        ComputedValue::Number(n) => {
            if (n - n.round()).abs() < FLOAT_NUM_EPSILON {
                let _ = write!(out, "{}", n.round() as i32);
            } else {
                let _ = write!(out, "{n:.3}");
            }
        }
        ComputedValue::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        ComputedValue::Color(c) => c.write_css(out),
        ComputedValue::AngleDeg(d) => {
            let _ = write!(out, "{d:.2}deg");
        }
        ComputedValue::TimeMs(ms) => {
            let _ = write!(out, "{ms:.1}ms");
        }
        ComputedValue::Ratio(a, b) => {
            let _ = write!(out, "{a} / {b}");
        }
        ComputedValue::Shadow(layer) => {
            write_shadow_layer(layer, out);
        }
        ComputedValue::ShadowList(list_id) => {
            let layers = shadow_lookup(list_id);
            if layers.is_empty() {
                out.push_str("none");
            } else {
                for (i, &layer) in layers.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_shadow_layer(layer, out);
                }
            }
        }
        ComputedValue::InternedText(id) => {
            out.push_str(text_lookup(id));
        }
    }
}
