use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Clone, Copy)]
enum Side {
    Top = 0,
    Right = 1,
    Bottom = 2,
    Left = 3,
}

#[derive(Clone, Copy)]
struct LogicalSides {
    b_start: Side,
    b_end: Side,
    i_start: Side,
    i_end: Side,
    vertical_inline: bool,
}

const LOGICAL_SIDES_TABLE: [LogicalSides; 10] = [
    // (wm, dir): 0=horizontal-tb, 1=vertical-rl, 2=vertical-lr, 3=sideways-rl, 4=sideways-lr
    LogicalSides {
        b_start: Side::Top,
        b_end: Side::Bottom,
        i_start: Side::Left,
        i_end: Side::Right,
        vertical_inline: false,
    },
    LogicalSides {
        b_start: Side::Top,
        b_end: Side::Bottom,
        i_start: Side::Right,
        i_end: Side::Left,
        vertical_inline: false,
    },
    LogicalSides {
        b_start: Side::Right,
        b_end: Side::Left,
        i_start: Side::Top,
        i_end: Side::Bottom,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Right,
        b_end: Side::Left,
        i_start: Side::Bottom,
        i_end: Side::Top,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Left,
        b_end: Side::Right,
        i_start: Side::Top,
        i_end: Side::Bottom,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Left,
        b_end: Side::Right,
        i_start: Side::Bottom,
        i_end: Side::Top,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Right,
        b_end: Side::Left,
        i_start: Side::Top,
        i_end: Side::Bottom,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Right,
        b_end: Side::Left,
        i_start: Side::Bottom,
        i_end: Side::Top,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Left,
        b_end: Side::Right,
        i_start: Side::Bottom,
        i_end: Side::Top,
        vertical_inline: true,
    },
    LogicalSides {
        b_start: Side::Left,
        b_end: Side::Right,
        i_start: Side::Top,
        i_end: Side::Bottom,
        vertical_inline: true,
    },
];

pub(crate) fn emit_logical_tables(
    code: &mut String,
    name_to_id: &BTreeMap<&str, u16>,
    prop_count: usize,
) {
    struct LogicalMapping {
        logical_name: &'static str,
        resolve: fn(LogicalSides) -> &'static str,
        group: u8,
    }

    const fn box4_side(s: Side, names: [&'static str; 4]) -> &'static str {
        names[s as usize]
    }
    const fn corner4_name(b: Side, i: Side, names: [&'static str; 4]) -> &'static str {
        let idx = match (b, i) {
            (Side::Top, Side::Left) | (Side::Left, Side::Top) => 0,
            (Side::Top, Side::Right) | (Side::Right, Side::Top) => 1,
            (Side::Bottom, Side::Right) | (Side::Right, Side::Bottom) => 2,
            _ => 3,
        };
        names[idx]
    }

    let mappings: &[LogicalMapping] = &[
        LogicalMapping {
            logical_name: "margin-block-start",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    ["margin-top", "margin-right", "margin-bottom", "margin-left"],
                )
            },
            group: 1,
        },
        LogicalMapping {
            logical_name: "margin-block-end",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    ["margin-top", "margin-right", "margin-bottom", "margin-left"],
                )
            },
            group: 1,
        },
        LogicalMapping {
            logical_name: "margin-inline-start",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    ["margin-top", "margin-right", "margin-bottom", "margin-left"],
                )
            },
            group: 1,
        },
        LogicalMapping {
            logical_name: "margin-inline-end",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    ["margin-top", "margin-right", "margin-bottom", "margin-left"],
                )
            },
            group: 1,
        },
        LogicalMapping {
            logical_name: "padding-block-start",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    [
                        "padding-top",
                        "padding-right",
                        "padding-bottom",
                        "padding-left",
                    ],
                )
            },
            group: 2,
        },
        LogicalMapping {
            logical_name: "padding-block-end",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    [
                        "padding-top",
                        "padding-right",
                        "padding-bottom",
                        "padding-left",
                    ],
                )
            },
            group: 2,
        },
        LogicalMapping {
            logical_name: "padding-inline-start",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    [
                        "padding-top",
                        "padding-right",
                        "padding-bottom",
                        "padding-left",
                    ],
                )
            },
            group: 2,
        },
        LogicalMapping {
            logical_name: "padding-inline-end",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    [
                        "padding-top",
                        "padding-right",
                        "padding-bottom",
                        "padding-left",
                    ],
                )
            },
            group: 2,
        },
        LogicalMapping {
            logical_name: "inset-block-start",
            resolve: |s| box4_side(s.b_start, ["top", "right", "bottom", "left"]),
            group: 3,
        },
        LogicalMapping {
            logical_name: "inset-block-end",
            resolve: |s| box4_side(s.b_end, ["top", "right", "bottom", "left"]),
            group: 3,
        },
        LogicalMapping {
            logical_name: "inset-inline-start",
            resolve: |s| box4_side(s.i_start, ["top", "right", "bottom", "left"]),
            group: 3,
        },
        LogicalMapping {
            logical_name: "inset-inline-end",
            resolve: |s| box4_side(s.i_end, ["top", "right", "bottom", "left"]),
            group: 3,
        },
        LogicalMapping {
            logical_name: "inline-size",
            resolve: |s| if s.vertical_inline { "height" } else { "width" },
            group: 4,
        },
        LogicalMapping {
            logical_name: "block-size",
            resolve: |s| if s.vertical_inline { "width" } else { "height" },
            group: 4,
        },
        LogicalMapping {
            logical_name: "min-inline-size",
            resolve: |s| {
                if s.vertical_inline {
                    "min-height"
                } else {
                    "min-width"
                }
            },
            group: 5,
        },
        LogicalMapping {
            logical_name: "min-block-size",
            resolve: |s| {
                if s.vertical_inline {
                    "min-width"
                } else {
                    "min-height"
                }
            },
            group: 5,
        },
        LogicalMapping {
            logical_name: "max-inline-size",
            resolve: |s| {
                if s.vertical_inline {
                    "max-height"
                } else {
                    "max-width"
                }
            },
            group: 6,
        },
        LogicalMapping {
            logical_name: "max-block-size",
            resolve: |s| {
                if s.vertical_inline {
                    "max-width"
                } else {
                    "max-height"
                }
            },
            group: 6,
        },
        LogicalMapping {
            logical_name: "border-block-start-width",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    [
                        "border-top-width",
                        "border-right-width",
                        "border-bottom-width",
                        "border-left-width",
                    ],
                )
            },
            group: 7,
        },
        LogicalMapping {
            logical_name: "border-block-end-width",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    [
                        "border-top-width",
                        "border-right-width",
                        "border-bottom-width",
                        "border-left-width",
                    ],
                )
            },
            group: 7,
        },
        LogicalMapping {
            logical_name: "border-inline-start-width",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    [
                        "border-top-width",
                        "border-right-width",
                        "border-bottom-width",
                        "border-left-width",
                    ],
                )
            },
            group: 7,
        },
        LogicalMapping {
            logical_name: "border-inline-end-width",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    [
                        "border-top-width",
                        "border-right-width",
                        "border-bottom-width",
                        "border-left-width",
                    ],
                )
            },
            group: 7,
        },
        LogicalMapping {
            logical_name: "border-block-start-style",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    [
                        "border-top-style",
                        "border-right-style",
                        "border-bottom-style",
                        "border-left-style",
                    ],
                )
            },
            group: 8,
        },
        LogicalMapping {
            logical_name: "border-block-end-style",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    [
                        "border-top-style",
                        "border-right-style",
                        "border-bottom-style",
                        "border-left-style",
                    ],
                )
            },
            group: 8,
        },
        LogicalMapping {
            logical_name: "border-inline-start-style",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    [
                        "border-top-style",
                        "border-right-style",
                        "border-bottom-style",
                        "border-left-style",
                    ],
                )
            },
            group: 8,
        },
        LogicalMapping {
            logical_name: "border-inline-end-style",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    [
                        "border-top-style",
                        "border-right-style",
                        "border-bottom-style",
                        "border-left-style",
                    ],
                )
            },
            group: 8,
        },
        LogicalMapping {
            logical_name: "border-block-start-color",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    [
                        "border-top-color",
                        "border-right-color",
                        "border-bottom-color",
                        "border-left-color",
                    ],
                )
            },
            group: 9,
        },
        LogicalMapping {
            logical_name: "border-block-end-color",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    [
                        "border-top-color",
                        "border-right-color",
                        "border-bottom-color",
                        "border-left-color",
                    ],
                )
            },
            group: 9,
        },
        LogicalMapping {
            logical_name: "border-inline-start-color",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    [
                        "border-top-color",
                        "border-right-color",
                        "border-bottom-color",
                        "border-left-color",
                    ],
                )
            },
            group: 9,
        },
        LogicalMapping {
            logical_name: "border-inline-end-color",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    [
                        "border-top-color",
                        "border-right-color",
                        "border-bottom-color",
                        "border-left-color",
                    ],
                )
            },
            group: 9,
        },
        LogicalMapping {
            logical_name: "border-start-start-radius",
            resolve: |s| {
                corner4_name(
                    s.b_start,
                    s.i_start,
                    [
                        "border-top-left-radius",
                        "border-top-right-radius",
                        "border-bottom-right-radius",
                        "border-bottom-left-radius",
                    ],
                )
            },
            group: 10,
        },
        LogicalMapping {
            logical_name: "border-start-end-radius",
            resolve: |s| {
                corner4_name(
                    s.b_start,
                    s.i_end,
                    [
                        "border-top-left-radius",
                        "border-top-right-radius",
                        "border-bottom-right-radius",
                        "border-bottom-left-radius",
                    ],
                )
            },
            group: 10,
        },
        LogicalMapping {
            logical_name: "border-end-end-radius",
            resolve: |s| {
                corner4_name(
                    s.b_end,
                    s.i_end,
                    [
                        "border-top-left-radius",
                        "border-top-right-radius",
                        "border-bottom-right-radius",
                        "border-bottom-left-radius",
                    ],
                )
            },
            group: 10,
        },
        LogicalMapping {
            logical_name: "border-end-start-radius",
            resolve: |s| {
                corner4_name(
                    s.b_end,
                    s.i_start,
                    [
                        "border-top-left-radius",
                        "border-top-right-radius",
                        "border-bottom-right-radius",
                        "border-bottom-left-radius",
                    ],
                )
            },
            group: 10,
        },
        LogicalMapping {
            logical_name: "corner-start-start-shape",
            resolve: |s| {
                corner4_name(
                    s.b_start,
                    s.i_start,
                    [
                        "corner-top-left-shape",
                        "corner-top-right-shape",
                        "corner-bottom-right-shape",
                        "corner-bottom-left-shape",
                    ],
                )
            },
            group: 11,
        },
        LogicalMapping {
            logical_name: "corner-start-end-shape",
            resolve: |s| {
                corner4_name(
                    s.b_start,
                    s.i_end,
                    [
                        "corner-top-left-shape",
                        "corner-top-right-shape",
                        "corner-bottom-right-shape",
                        "corner-bottom-left-shape",
                    ],
                )
            },
            group: 11,
        },
        LogicalMapping {
            logical_name: "corner-end-end-shape",
            resolve: |s| {
                corner4_name(
                    s.b_end,
                    s.i_end,
                    [
                        "corner-top-left-shape",
                        "corner-top-right-shape",
                        "corner-bottom-right-shape",
                        "corner-bottom-left-shape",
                    ],
                )
            },
            group: 11,
        },
        LogicalMapping {
            logical_name: "corner-end-start-shape",
            resolve: |s| {
                corner4_name(
                    s.b_end,
                    s.i_start,
                    [
                        "corner-top-left-shape",
                        "corner-top-right-shape",
                        "corner-bottom-right-shape",
                        "corner-bottom-left-shape",
                    ],
                )
            },
            group: 11,
        },
        LogicalMapping {
            logical_name: "overflow-inline",
            resolve: |s| {
                if s.vertical_inline {
                    "overflow-y"
                } else {
                    "overflow-x"
                }
            },
            group: 12,
        },
        LogicalMapping {
            logical_name: "overflow-block",
            resolve: |s| {
                if s.vertical_inline {
                    "overflow-x"
                } else {
                    "overflow-y"
                }
            },
            group: 12,
        },
        LogicalMapping {
            logical_name: "overscroll-behavior-inline",
            resolve: |s| {
                if s.vertical_inline {
                    "overscroll-behavior-y"
                } else {
                    "overscroll-behavior-x"
                }
            },
            group: 13,
        },
        LogicalMapping {
            logical_name: "overscroll-behavior-block",
            resolve: |s| {
                if s.vertical_inline {
                    "overscroll-behavior-x"
                } else {
                    "overscroll-behavior-y"
                }
            },
            group: 13,
        },
        LogicalMapping {
            logical_name: "scroll-margin-block-start",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    [
                        "scroll-margin-top",
                        "scroll-margin-right",
                        "scroll-margin-bottom",
                        "scroll-margin-left",
                    ],
                )
            },
            group: 14,
        },
        LogicalMapping {
            logical_name: "scroll-margin-block-end",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    [
                        "scroll-margin-top",
                        "scroll-margin-right",
                        "scroll-margin-bottom",
                        "scroll-margin-left",
                    ],
                )
            },
            group: 14,
        },
        LogicalMapping {
            logical_name: "scroll-margin-inline-start",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    [
                        "scroll-margin-top",
                        "scroll-margin-right",
                        "scroll-margin-bottom",
                        "scroll-margin-left",
                    ],
                )
            },
            group: 14,
        },
        LogicalMapping {
            logical_name: "scroll-margin-inline-end",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    [
                        "scroll-margin-top",
                        "scroll-margin-right",
                        "scroll-margin-bottom",
                        "scroll-margin-left",
                    ],
                )
            },
            group: 14,
        },
        LogicalMapping {
            logical_name: "scroll-padding-block-start",
            resolve: |s| {
                box4_side(
                    s.b_start,
                    [
                        "scroll-padding-top",
                        "scroll-padding-right",
                        "scroll-padding-bottom",
                        "scroll-padding-left",
                    ],
                )
            },
            group: 15,
        },
        LogicalMapping {
            logical_name: "scroll-padding-block-end",
            resolve: |s| {
                box4_side(
                    s.b_end,
                    [
                        "scroll-padding-top",
                        "scroll-padding-right",
                        "scroll-padding-bottom",
                        "scroll-padding-left",
                    ],
                )
            },
            group: 15,
        },
        LogicalMapping {
            logical_name: "scroll-padding-inline-start",
            resolve: |s| {
                box4_side(
                    s.i_start,
                    [
                        "scroll-padding-top",
                        "scroll-padding-right",
                        "scroll-padding-bottom",
                        "scroll-padding-left",
                    ],
                )
            },
            group: 15,
        },
        LogicalMapping {
            logical_name: "scroll-padding-inline-end",
            resolve: |s| {
                box4_side(
                    s.i_end,
                    [
                        "scroll-padding-top",
                        "scroll-padding-right",
                        "scroll-padding-bottom",
                        "scroll-padding-left",
                    ],
                )
            },
            group: 15,
        },
        LogicalMapping {
            logical_name: "contain-intrinsic-inline-size",
            resolve: |s| {
                if s.vertical_inline {
                    "contain-intrinsic-height"
                } else {
                    "contain-intrinsic-width"
                }
            },
            group: 16,
        },
        LogicalMapping {
            logical_name: "contain-intrinsic-block-size",
            resolve: |s| {
                if s.vertical_inline {
                    "contain-intrinsic-width"
                } else {
                    "contain-intrinsic-height"
                }
            },
            group: 16,
        },
    ];

    let physical_groups: &[(&str, u8)] = &[
        ("margin-top", 1),
        ("margin-right", 1),
        ("margin-bottom", 1),
        ("margin-left", 1),
        ("padding-top", 2),
        ("padding-right", 2),
        ("padding-bottom", 2),
        ("padding-left", 2),
        ("top", 3),
        ("right", 3),
        ("bottom", 3),
        ("left", 3),
        ("width", 4),
        ("height", 4),
        ("min-width", 5),
        ("min-height", 5),
        ("max-width", 6),
        ("max-height", 6),
        ("border-top-width", 7),
        ("border-right-width", 7),
        ("border-bottom-width", 7),
        ("border-left-width", 7),
        ("border-top-style", 8),
        ("border-right-style", 8),
        ("border-bottom-style", 8),
        ("border-left-style", 8),
        ("border-top-color", 9),
        ("border-right-color", 9),
        ("border-bottom-color", 9),
        ("border-left-color", 9),
        ("border-top-left-radius", 10),
        ("border-top-right-radius", 10),
        ("border-bottom-right-radius", 10),
        ("border-bottom-left-radius", 10),
        ("corner-top-left-shape", 11),
        ("corner-top-right-shape", 11),
        ("corner-bottom-right-shape", 11),
        ("corner-bottom-left-shape", 11),
        ("overflow-x", 12),
        ("overflow-y", 12),
        ("overscroll-behavior-x", 13),
        ("overscroll-behavior-y", 13),
        ("scroll-margin-top", 14),
        ("scroll-margin-right", 14),
        ("scroll-margin-bottom", 14),
        ("scroll-margin-left", 14),
        ("scroll-padding-top", 15),
        ("scroll-padding-right", 15),
        ("scroll-padding-bottom", 15),
        ("scroll-padding-left", 15),
        ("contain-intrinsic-width", 16),
        ("contain-intrinsic-height", 16),
    ];

    let mut logical_slot_by_prop = vec![0xFFu8; prop_count];
    let mut logical_group_by_prop = vec![0xFFu8; prop_count];
    for &(phys_name, grp) in physical_groups {
        let pid = name_to_id[phys_name] as usize;
        logical_group_by_prop[pid] = grp;
    }

    let logical_count = mappings.len();
    let mut table = [[0u16; 64]; 10];
    for (slot_idx, m) in mappings.iter().enumerate() {
        let l_pid = name_to_id[m.logical_name] as usize;
        logical_slot_by_prop[l_pid] = slot_idx as u8;
        logical_group_by_prop[l_pid] = m.group;
        for (wm_idx, &sides) in LOGICAL_SIDES_TABLE.iter().enumerate() {
            let target_name = (m.resolve)(sides);
            table[wm_idx][slot_idx] = name_to_id[target_name];
        }
    }

    let _ = writeln!(
        code,
        "pub const LOGICAL_PROP_COUNT: usize = {logical_count};"
    );
    let _ = writeln!(
        code,
        "pub static LOGICAL_SLOT_BY_PROP: [u8; LONGHAND_COUNT] = ["
    );
    for chunk in logical_slot_by_prop.chunks(16) {
        code.push_str("    ");
        for &v in chunk {
            let _ = write!(code, "{v}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static LOGICAL_GROUP_BY_PROP: [u8; LONGHAND_COUNT] = ["
    );
    for chunk in logical_group_by_prop.chunks(16) {
        code.push_str("    ");
        for &v in chunk {
            let _ = write!(code, "{v}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static LOGICAL_TO_PHYSICAL: [[u16; LOGICAL_PROP_COUNT]; 10] = ["
    );
    for row in &table {
        code.push_str("    [\n");
        for chunk in row[..logical_count].chunks(16) {
            code.push_str("        ");
            for &id in chunk {
                let _ = write!(code, "{id}, ");
            }
            code.push('\n');
        }
        code.push_str("    ],\n");
    }
    let _ = writeln!(code, "];");
}
