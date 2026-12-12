#[path = "build_logical.rs"]
mod build_logical;
#[path = "build_shorthands.rs"]
mod build_shorthands;
#[path = "build_tables.rs"]
mod build_tables;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use build_shorthands::{build_shorthands, build_vendor_aliases};
use build_tables::{PropSpec, build_properties};

const FLAG_INHERITED: u8 = 1 << 0;
const FLAG_LAYOUT_DAMAGE: u8 = 1 << 1;
const FLAG_HOT_SCALAR: u8 = 1 << 2;
const FLAG_COMPOSITE_DAMAGE: u8 = 1 << 3;
const FLAG_I18N_PACK: u8 = 1 << 4;
const FLAG_COLD_INH: u8 = 1 << 5;

const SG_HOT_INH_BITFIELD: u8 = 0;
const SG_HOT_NON_INH_BITFIELD: u8 = 1;
const SG_HOT_INH_SCALAR: u8 = 2;
const SG_HOT_NON_INH_SCALAR: u8 = 3;
const SG_COLD_BASE: u8 = 4;
const SG_HOT_INH_I18N: u8 = 20;
const SG_COLD_INH_SUBARENA: u8 = 21;

const MPH_BUCKETS: usize = 256;
const MPH_SLOTS: usize = 1024;
const MPH_KIND_SHORTHAND: u16 = 1 << 14;
const MPH_KIND_ALIAS: u16 = 1 << 15;
const MPH_EMPTY: u16 = u16::MAX;

const COMPOSITE_PROPS: &[&str] = &[
    "opacity",
    "transform",
    "transform-origin",
    "translate",
    "scale",
    "rotate",
    "filter",
    "backdrop-filter",
    "clip-path",
    "will-change",
    "mix-blend-mode",
];

const I18N_PACK_ORDER: &[(&str, u8)] = &[
    ("direction", 1),
    ("writing-mode", 3),
    ("text-orientation", 2),
    ("word-break", 3),
    ("line-break", 3),
    ("overflow-wrap", 2),
    ("hyphens", 2),
    ("ruby-position", 2),
    ("ruby-align", 2),
    ("text-combine-upright", 3),
    ("text-align", 3),
];

const COLD_INH_PROPS: &[&str] = &[
    "text-emphasis-style",
    "text-emphasis-color",
    "text-emphasis-position",
    "text-emphasis-skip",
    "quotes",
    "hyphenate-character",
    "hyphenate-limit-chars",
    "hyphenate-limit-zone",
    "hyphenate-limit-lines",
    "hyphenate-limit-last",
    "hanging-punctuation",
    "font-variant-east-asian",
    "font-language-override",
    "font-feature-settings",
    "font-variation-settings",
    "font-synthesis-weight",
    "font-synthesis-style",
    "font-synthesis-small-caps",
    "font-synthesis-position",
    "list-style-type",
];

struct StringPool {
    bytes: Vec<u8>,
    intern: BTreeMap<String, (u16, u16)>,
}

impl StringPool {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            intern: BTreeMap::new(),
        }
    }

    fn add(&mut self, s: &str) -> (u16, u16) {
        if let Some(&span) = self.intern.get(s) {
            return span;
        }
        let off = u16::try_from(self.bytes.len()).expect("string pool exceeded u16::MAX");
        let len = u16::try_from(s.len()).expect("string exceeded u16::MAX");
        self.bytes.extend_from_slice(s.as_bytes());
        self.intern.insert(s.to_owned(), (off, len));
        (off, len)
    }
}

fn prop_const_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 12);
    if name.starts_with('-') {
        out.push_str("PROP_VENDOR_");
    } else {
        out.push_str("PROP_");
    }
    for ch in name.trim_start_matches('-').chars() {
        if ch == '-' {
            out.push('_');
        } else {
            out.push(ch.to_ascii_uppercase());
        }
    }
    out
}

fn bits_needed(count: usize) -> u8 {
    let mut b = 1u8;
    while (1usize << b) < count.max(2) {
        b += 1;
    }
    b
}

#[inline]
fn mph_hashes_ascii_lower(name: &str) -> (u64, u64) {
    let mut h1 = 0xCBF2_9CE4_8422_2325u64;
    let mut h2 = 0x9E37_79B9_7F4A_7C15u64;
    for &b in name.as_bytes() {
        let lb = b.to_ascii_lowercase();
        h1 ^= u64::from(lb);
        h1 = h1.wrapping_mul(0x0100_0000_01B3);
        h2 = h2.wrapping_mul(0x517C_C1B7_2722_0A95)
            ^ u64::from(lb).wrapping_mul(0x94D0_49BB_1331_11EB);
    }
    (h1, h2)
}

#[inline]
fn mph_slot(h1: u64, h2: u64, seed: u16) -> usize {
    let mixed = h2.wrapping_add(u64::from(seed).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ (h1.rotate_left(u32::from(seed & 31)));
    let final_h = mixed.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    ((final_h ^ (final_h >> 30)) as usize) & (MPH_SLOTS - 1)
}

fn format_byte_slice(bytes: &[u8]) -> String {
    let mut out = String::from("&[\n");
    for chunk in bytes.chunks(16) {
        out.push_str("    ");
        for b in chunk {
            let _ = write!(out, "0x{b:02x}, ");
        }
        out.push('\n');
    }
    out.push(']');
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_tables.rs");
    println!("cargo:rerun-if-changed=build_shorthands.rs");
    println!("cargo:rerun-if-changed=build_logical.rs");

    let props: Vec<PropSpec> = build_properties();
    assert!(
        props.len() >= 450,
        "Expected >= 450 longhands, got {}",
        props.len()
    );
    assert!(
        props.len() <= 512,
        "Expected <= 512 longhands for 512-bit masks, got {}",
        props.len()
    );

    let mut name_to_id: BTreeMap<&str, u16> = BTreeMap::new();
    for (idx, p) in props.iter().enumerate() {
        assert!(
            name_to_id.insert(p.name, idx as u16).is_none(),
            "Duplicate longhand property: {}",
            p.name
        );
    }

    let shorthands = build_shorthands();
    assert!(
        shorthands.len() >= 80,
        "Expected >= 80 shorthands, got {}",
        shorthands.len()
    );
    let mut sh_to_id: BTreeMap<&str, u16> = BTreeMap::new();
    for (idx, sh) in shorthands.iter().enumerate() {
        assert!(
            !name_to_id.contains_key(sh.name),
            "Shorthand overlaps longhand: {}",
            sh.name
        );
        assert!(
            sh_to_id.insert(sh.name, idx as u16).is_none(),
            "Duplicate shorthand: {}",
            sh.name
        );
        for &target in sh.targets {
            assert!(
                name_to_id.contains_key(target),
                "Shorthand `{}` references unknown longhand `{}`",
                sh.name,
                target
            );
        }
    }

    let aliases = build_vendor_aliases();
    assert!(
        aliases.len() >= 150,
        "Expected >= 150 vendor aliases, got {}",
        aliases.len()
    );
    let mut alias_seen: BTreeSet<&str> = BTreeSet::new();
    for &(alias, canonical) in &aliases {
        assert!(alias_seen.insert(alias), "Duplicate vendor alias: {alias}");
        assert!(
            !name_to_id.contains_key(alias) && !sh_to_id.contains_key(alias),
            "Alias overlaps canonical: {alias}"
        );
        assert!(
            name_to_id.contains_key(canonical) || sh_to_id.contains_key(canonical),
            "Vendor alias `{alias}` references unknown canonical `{canonical}`"
        );
    }

    let i18n_shift_map: BTreeMap<&str, (u8, u16)> = {
        let mut m = BTreeMap::new();
        let mut shift = 0u16;
        for &(name, bits) in I18N_PACK_ORDER {
            assert!(name_to_id.contains_key(name), "Missing i18n prop `{name}`");
            m.insert(name, (bits, shift));
            shift += u16::from(bits);
        }
        assert!(shift <= 27, "i18n pack exceeded 27 bits: {shift}");
        m
    };

    let cold_inh_map: BTreeMap<&str, u16> = {
        let mut m = BTreeMap::new();
        for (slot, &name) in COLD_INH_PROPS.iter().enumerate() {
            assert!(
                name_to_id.contains_key(name),
                "Missing cold inh prop `{name}`"
            );
            m.insert(name, slot as u16);
        }
        m
    };

    let composite_set: BTreeSet<&str> = COMPOSITE_PROPS.iter().copied().collect();

    let mut name_pool = StringPool::new();
    let mut kw_pool = StringPool::new();
    let mut kw_entry_map: BTreeMap<&str, u16> = BTreeMap::new();
    let mut kw_entries: Vec<(u16, u16)> = Vec::new();
    let mut kw_list: Vec<u16> = Vec::new();

    let mut initial_map: BTreeMap<&str, u16> = BTreeMap::new();
    let mut initial_spans: Vec<(u16, u16)> = Vec::new();

    let mut inh_bit_cursor: u16 = 0;
    let mut non_inh_bit_cursor: u16 = 0;
    let mut inh_scalar_cursor: u8 = 0;
    let mut non_inh_scalar_cursor: u8 = 0;
    let mut cold_group_counts = [0u16; 16];
    let mut cold_group_slot_pids: [Vec<u16>; 16] = Default::default();
    let mut cold_group_inh_slots: [Vec<(u16, u16)>; 16] = Default::default();
    let mut hot_inh_scalar_pids: Vec<u16> = Vec::new();
    let mut hot_non_inh_scalar_pids: Vec<u16> = Vec::new();
    let mut hot_inh_i18n_props: Vec<u16> = Vec::new();
    let mut cold_inh_slot_pids = vec![0u16; COLD_INH_PROPS.len()];

    let mut layout_mask = [0u64; 8];
    let mut composite_mask = [0u64; 8];
    let mut inh_mask = [0u64; 8];

    struct EmitDesc {
        grammar_id: u8,
        flags: u8,
        storage_group: u8,
        bit_width: u8,
        bit_offset: u16,
        initial_idx: u16,
        kw_start: u16,
        kw_len: u16,
        name_off: u16,
        name_len: u16,
    }

    let mut descs = Vec::with_capacity(props.len());
    for (idx, p) in props.iter().enumerate() {
        let word = idx / 64;
        let bit = idx % 64;
        if p.layout_damage {
            layout_mask[word] |= 1u64 << bit;
        }
        let is_composite = composite_set.contains(p.name);
        if is_composite {
            composite_mask[word] |= 1u64 << bit;
        }
        if p.inherited {
            inh_mask[word] |= 1u64 << bit;
        }

        let (name_off, name_len) = name_pool.add(p.name);
        let initial_idx = if let Some(&id) = initial_map.get(p.initial) {
            id
        } else {
            let span = name_pool.add(p.initial);
            let id = u16::try_from(initial_spans.len()).expect("initial_spans overflow");
            initial_spans.push(span);
            initial_map.insert(p.initial, id);
            id
        };

        let kw_start = u16::try_from(kw_list.len()).expect("kw_list overflow");
        for &kw_str in p.keywords {
            let entry_id = if let Some(&eid) = kw_entry_map.get(kw_str) {
                eid
            } else {
                let span = kw_pool.add(kw_str);
                let eid = u16::try_from(kw_entries.len()).expect("kw_entries overflow");
                kw_entries.push(span);
                kw_entry_map.insert(kw_str, eid);
                eid
            };
            kw_list.push(entry_id);
        }
        let kw_len = u16::try_from(p.keywords.len()).expect("kw_len overflow");

        let mut flags = 0u8;
        if p.inherited {
            flags |= FLAG_INHERITED;
        }
        if p.layout_damage {
            flags |= FLAG_LAYOUT_DAMAGE;
        }
        if p.hot_scalar {
            flags |= FLAG_HOT_SCALAR;
        }
        if is_composite {
            flags |= FLAG_COMPOSITE_DAMAGE;
        }

        let pid_u16 = idx as u16;
        let (storage_group, bit_width, bit_offset) =
            if let Some(&(bw, bo)) = i18n_shift_map.get(p.name) {
                flags |= FLAG_I18N_PACK;
                hot_inh_i18n_props.push(pid_u16);
                (SG_HOT_INH_I18N, bw, bo)
            } else if let Some(&cold_slot) = cold_inh_map.get(p.name) {
                flags |= FLAG_COLD_INH;
                cold_inh_slot_pids[cold_slot as usize] = pid_u16;
                (SG_COLD_INH_SUBARENA, 0u8, cold_slot)
            } else if p.cold_group < 16 {
                let g = p.cold_group as usize;
                let local_slot = cold_group_counts[g];
                cold_group_counts[g] += 1;
                cold_group_slot_pids[g].push(pid_u16);
                if p.inherited {
                    cold_group_inh_slots[g].push((local_slot, pid_u16));
                }
                (SG_COLD_BASE + p.cold_group, 0u8, local_slot)
            } else if p.hot_scalar {
                if p.inherited {
                    let s = inh_scalar_cursor;
                    inh_scalar_cursor += 1;
                    hot_inh_scalar_pids.push(pid_u16);
                    (SG_HOT_INH_SCALAR, s, 0u16)
                } else {
                    let s = non_inh_scalar_cursor;
                    non_inh_scalar_cursor += 1;
                    hot_non_inh_scalar_pids.push(pid_u16);
                    (SG_HOT_NON_INH_SCALAR, s, 0u16)
                }
            } else {
                let width = bits_needed(p.keywords.len());
                if p.inherited {
                    let off = inh_bit_cursor;
                    inh_bit_cursor += u16::from(width);
                    assert!(
                        inh_bit_cursor <= 512,
                        "HotInherited bitfield exceeded 512 bits"
                    );
                    (SG_HOT_INH_BITFIELD, width, off)
                } else {
                    let off = non_inh_bit_cursor;
                    non_inh_bit_cursor += u16::from(width);
                    assert!(
                        non_inh_bit_cursor <= 512,
                        "HotNonInherited bitfield exceeded 512 bits"
                    );
                    (SG_HOT_NON_INH_BITFIELD, width, off)
                }
            };

        descs.push(EmitDesc {
            grammar_id: p.grammar as u8,
            flags,
            storage_group,
            bit_width,
            bit_offset,
            initial_idx,
            kw_start,
            kw_len,
            name_off,
            name_len,
        });
    }

    let inh_kw_words = (inh_bit_cursor as usize).div_ceil(64).max(1);
    let non_inh_kw_words = (non_inh_bit_cursor as usize).div_ceil(64).max(1);

    let mut longhand_sorted: Vec<u16> = (0..props.len() as u16).collect();
    longhand_sorted.sort_by_key(|&id| props[id as usize].name);

    // Shorthands
    let mut sh_targets: Vec<u16> = Vec::new();
    struct EmitShorthand {
        name_off: u16,
        name_len: u16,
        targets_start: u16,
        targets_len: u8,
        kind: u8,
    }
    let mut sh_descs = Vec::with_capacity(shorthands.len());
    for sh in &shorthands {
        let (name_off, name_len) = name_pool.add(sh.name);
        let targets_start = u16::try_from(sh_targets.len()).expect("sh_targets overflow");
        for &t in sh.targets {
            sh_targets.push(name_to_id[t]);
        }
        sh_descs.push(EmitShorthand {
            name_off,
            name_len,
            targets_start,
            targets_len: sh.targets.len() as u8,
            kind: sh.kind,
        });
    }
    let mut sh_sorted: Vec<u16> = (0..shorthands.len() as u16).collect();
    sh_sorted.sort_by_key(|&id| shorthands[id as usize].name);

    // Vendor aliases sorted lexicographically
    let mut sorted_aliases = aliases;
    sorted_aliases.sort_by_key(|&(alias, _)| alias);
    struct EmitAlias {
        name_off: u16,
        name_len: u16,
        target_id: u16,
        is_shorthand: u8,
    }
    let mut alias_descs = Vec::with_capacity(sorted_aliases.len());
    for &(alias, canonical) in &sorted_aliases {
        let (name_off, name_len) = name_pool.add(alias);
        let (target_id, is_shorthand) = if let Some(&id) = name_to_id.get(canonical) {
            (id, 0u8)
        } else {
            (sh_to_id[canonical], 1u8)
        };
        alias_descs.push(EmitAlias {
            name_off,
            name_len,
            target_id,
            is_shorthand,
        });
    }

    // Build Minimal Perfect Hash over canonical longhands + shorthands + vendor aliases
    struct MphEntry {
        name_off: u16,
        name_len: u16,
        encoded: u16,
        h1: u64,
        h2: u64,
    }
    let mut mph_entries = Vec::with_capacity(descs.len() + sh_descs.len() + alias_descs.len());
    for (id, d) in descs.iter().enumerate() {
        let (h1, h2) = mph_hashes_ascii_lower(props[id].name);
        mph_entries.push(MphEntry {
            name_off: d.name_off,
            name_len: d.name_len,
            encoded: id as u16,
            h1,
            h2,
        });
    }
    for (id, s) in sh_descs.iter().enumerate() {
        let (h1, h2) = mph_hashes_ascii_lower(shorthands[id].name);
        mph_entries.push(MphEntry {
            name_off: s.name_off,
            name_len: s.name_len,
            encoded: MPH_KIND_SHORTHAND | (id as u16),
            h1,
            h2,
        });
    }
    for (idx, a) in alias_descs.iter().enumerate() {
        let (h1, h2) = mph_hashes_ascii_lower(sorted_aliases[idx].0);
        let sh_bit = if a.is_shorthand != 0 {
            MPH_KIND_SHORTHAND
        } else {
            0
        };
        mph_entries.push(MphEntry {
            name_off: a.name_off,
            name_len: a.name_len,
            encoded: MPH_KIND_ALIAS | sh_bit | a.target_id,
            h1,
            h2,
        });
    }

    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); MPH_BUCKETS];
    for (i, e) in mph_entries.iter().enumerate() {
        buckets[(e.h1 as usize) & (MPH_BUCKETS - 1)].push(i);
    }
    let mut bucket_order: Vec<usize> = (0..MPH_BUCKETS).collect();
    bucket_order.sort_by(|&a, &b| buckets[b].len().cmp(&buckets[a].len()));

    let mut mph_disp = vec![0u16; MPH_BUCKETS];
    let mut mph_targets = vec![MPH_EMPTY; MPH_SLOTS];
    let mut mph_name_spans = vec![(0u16, 0u16); MPH_SLOTS];

    for b in bucket_order {
        let items = &buckets[b];
        if items.is_empty() {
            continue;
        }
        let mut found_seed = None;
        let mut trial_slots = Vec::with_capacity(items.len());
        'seed_loop: for seed in 0..u16::MAX {
            trial_slots.clear();
            for &ei in items {
                let e = &mph_entries[ei];
                let slot = mph_slot(e.h1, e.h2, seed);
                if mph_targets[slot] != MPH_EMPTY || trial_slots.contains(&slot) {
                    continue 'seed_loop;
                }
                trial_slots.push(slot);
            }
            found_seed = Some(seed);
            break;
        }
        let seed = found_seed.expect("MPH seed search failed");
        mph_disp[b] = seed;
        for (&ei, &slot) in items.iter().zip(trial_slots.iter()) {
            let e = &mph_entries[ei];
            mph_targets[slot] = e.encoded;
            mph_name_spans[slot] = (e.name_off, e.name_len);
        }
    }

    // Generate Rust code
    let mut code = String::with_capacity(72 * 1024);
    let _ = writeln!(code, "pub const LONGHAND_COUNT: usize = {};", descs.len());
    let _ = writeln!(
        code,
        "pub const SHORTHAND_COUNT: usize = {};",
        sh_descs.len()
    );
    let _ = writeln!(
        code,
        "pub const VENDOR_ALIAS_COUNT: usize = {};",
        alias_descs.len()
    );
    let _ = writeln!(
        code,
        "pub const HOT_INH_SCALAR_COUNT: usize = {inh_scalar_cursor};"
    );
    let _ = writeln!(
        code,
        "pub const HOT_NON_INH_SCALAR_COUNT: usize = {non_inh_scalar_cursor};"
    );
    let _ = writeln!(code, "pub const HOT_INH_KW_WORDS: usize = {inh_kw_words};");
    let _ = writeln!(
        code,
        "pub const HOT_NON_INH_KW_WORDS: usize = {non_inh_kw_words};"
    );
    let _ = writeln!(
        code,
        "pub const COLD_INH_PROP_COUNT: usize = {};",
        COLD_INH_PROPS.len()
    );

    let _ = writeln!(code, "pub mod i18n_bits {{");
    for (&name, &(bw, bo)) in &i18n_shift_map {
        let ident = prop_const_ident(name).replacen("PROP_", "", 1);
        let _ = writeln!(code, "    pub const {ident}_SHIFT: u8 = {bo};");
        let _ = writeln!(code, "    pub const {ident}_WIDTH: u8 = {bw};");
    }
    let _ = writeln!(code, "}}");

    let _ = writeln!(
        code,
        "pub static NAME_BLOB: &[u8] = {};",
        format_byte_slice(&name_pool.bytes)
    );
    let _ = writeln!(
        code,
        "pub static KEYWORD_BLOB: &[u8] = {};",
        format_byte_slice(&kw_pool.bytes)
    );

    let _ = writeln!(code, "pub static KEYWORD_ENTRIES: &[(u16, u16)] = &[");
    for &(off, len) in &kw_entries {
        let _ = writeln!(code, "    ({off}, {len}),");
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static KEYWORD_LIST: &[u16] = &[");
    for chunk in kw_list.chunks(16) {
        code.push_str("    ");
        for &id in chunk {
            let _ = write!(code, "{id}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static INITIAL_SPANS: &[(u16, u16)] = &[");
    for &(off, len) in &initial_spans {
        let _ = writeln!(code, "    ({off}, {len}),");
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static LAYOUT_DAMAGE_MASK: [u64; 8] = [");
    for w in layout_mask {
        let _ = writeln!(code, "    0x{w:016x},");
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static COMPOSITE_DAMAGE_MASK: [u64; 8] = [");
    for w in composite_mask {
        let _ = writeln!(code, "    0x{w:016x},");
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static INHERITED_MASK: [u64; 8] = [");
    for w in inh_mask {
        let _ = writeln!(code, "    0x{w:016x},");
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static DESCRIPTORS: [PropertyDescriptor; LONGHAND_COUNT] = ["
    );
    for d in &descs {
        let _ = writeln!(
            code,
            "    PropertyDescriptor {{ grammar_id: {}, flags: {}, storage_group: {}, bit_width: {}, bit_offset: {}, initial_idx: {}, keyword_slice_start: {}, keyword_slice_len: {}, name_offset: {}, name_len: {} }},",
            d.grammar_id,
            d.flags,
            d.storage_group,
            d.bit_width,
            d.bit_offset,
            d.initial_idx,
            d.kw_start,
            d.kw_len,
            d.name_off,
            d.name_len
        );
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static LONGHAND_SORTED: [u16; LONGHAND_COUNT] = ["
    );
    for chunk in longhand_sorted.chunks(16) {
        code.push_str("    ");
        for &id in chunk {
            let _ = write!(code, "{id}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static SHORTHAND_TARGETS: &[u16] = &[");
    for chunk in sh_targets.chunks(16) {
        code.push_str("    ");
        for &id in chunk {
            let _ = write!(code, "{id}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static SHORTHANDS: [ShorthandDescriptor; SHORTHAND_COUNT] = ["
    );
    for s in &sh_descs {
        let _ = writeln!(
            code,
            "    ShorthandDescriptor {{ name_offset: {}, name_len: {}, targets_start: {}, targets_len: {}, kind: {} }},",
            s.name_off, s.name_len, s.targets_start, s.targets_len, s.kind
        );
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static SHORTHAND_SORTED: [u16; SHORTHAND_COUNT] = ["
    );
    for chunk in sh_sorted.chunks(16) {
        code.push_str("    ");
        for &id in chunk {
            let _ = write!(code, "{id}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static VENDOR_ALIASES: [VendorAliasDescriptor; VENDOR_ALIAS_COUNT] = ["
    );
    for a in &alias_descs {
        let _ = writeln!(
            code,
            "    VendorAliasDescriptor {{ name_offset: {}, name_len: {}, target_id: {}, is_shorthand: {}, _pad: 0 }},",
            a.name_off, a.name_len, a.target_id, a.is_shorthand
        );
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static MPH_DISP: [u16; {MPH_BUCKETS}] = [");
    for chunk in mph_disp.chunks(16) {
        code.push_str("    ");
        for &v in chunk {
            let _ = write!(code, "{v}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(code, "pub static MPH_TARGETS: [u16; {MPH_SLOTS}] = [");
    for chunk in mph_targets.chunks(16) {
        code.push_str("    ");
        for &v in chunk {
            let _ = write!(code, "{v}, ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let _ = writeln!(
        code,
        "pub static MPH_NAME_SPANS: [(u16, u16); {MPH_SLOTS}] = ["
    );
    for chunk in mph_name_spans.chunks(8) {
        code.push_str("    ");
        for &(off, len) in chunk {
            let _ = write!(code, "({off}, {len}), ");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "];");

    let mut prop_ident_seen: BTreeSet<String> = BTreeSet::new();
    let _ = writeln!(code, "pub mod props {{");
    let _ = writeln!(code, "    use super::PropertyId;");
    for (idx, p) in props.iter().enumerate() {
        let ident = prop_const_ident(p.name);
        assert!(
            prop_ident_seen.insert(ident.clone()),
            "Duplicate constant ident {ident}"
        );
        let _ = writeln!(
            code,
            "    pub const {ident}: PropertyId = PropertyId({idx});"
        );
    }
    let _ = writeln!(code, "}}");

    build_logical::emit_logical_tables(&mut code, &name_to_id, props.len());

    let mut hot_inh_kw_word_props = vec![Vec::<u16>::new(); inh_kw_words];
    let mut hot_non_inh_kw_word_props = vec![Vec::<u16>::new(); non_inh_kw_words];
    for (idx, d) in descs.iter().enumerate() {
        let pid_u16 = idx as u16;
        if d.storage_group == SG_HOT_INH_BITFIELD {
            let w0 = (d.bit_offset as usize) / 64;
            let w1 = (d.bit_offset as usize + d.bit_width as usize - 1) / 64;
            for slot in &mut hot_inh_kw_word_props[w0..=w1] {
                slot.push(pid_u16);
            }
        } else if d.storage_group == SG_HOT_NON_INH_BITFIELD {
            let w0 = (d.bit_offset as usize) / 64;
            let w1 = (d.bit_offset as usize + d.bit_width as usize - 1) / 64;
            for slot in &mut hot_non_inh_kw_word_props[w0..=w1] {
                slot.push(pid_u16);
            }
        }
    }
    let _ = writeln!(
        code,
        "pub static HOT_INH_KW_WORD_PROPS: [&[u16]; HOT_INH_KW_WORDS] = ["
    );
    for list in &hot_inh_kw_word_props {
        let _ = writeln!(code, "    &{list:?},");
    }
    let _ = writeln!(code, "];");
    let _ = writeln!(
        code,
        "pub static HOT_NON_INH_KW_WORD_PROPS: [&[u16]; HOT_NON_INH_KW_WORDS] = ["
    );
    for list in &hot_non_inh_kw_word_props {
        let _ = writeln!(code, "    &{list:?},");
    }
    let _ = writeln!(code, "];");
    let _ = writeln!(
        code,
        "pub static HOT_INH_I18N_PROPS: &[u16] = &{hot_inh_i18n_props:?};"
    );
    let _ = writeln!(
        code,
        "pub static HOT_INH_SCALAR_PIDS: [u16; HOT_INH_SCALAR_COUNT] = {hot_inh_scalar_pids:?};"
    );
    let _ = writeln!(
        code,
        "pub static HOT_NON_INH_SCALAR_PIDS: [u16; HOT_NON_INH_SCALAR_COUNT] = {hot_non_inh_scalar_pids:?};"
    );
    let _ = writeln!(
        code,
        "pub static COLD_INH_SLOT_PIDS: [u16; COLD_INH_PROP_COUNT] = {cold_inh_slot_pids:?};"
    );
    let _ = writeln!(code, "pub static COLD_GROUP_SLOT_PIDS: [&[u16]; 16] = [");
    for list in &cold_group_slot_pids {
        let _ = writeln!(code, "    &{list:?},");
    }
    let _ = writeln!(code, "];");
    let _ = writeln!(
        code,
        "pub static COLD_GROUP_INH_SLOTS: [&[(u16, u16)]; 16] = ["
    );
    for list in &cold_group_inh_slots {
        let _ = writeln!(code, "    &{list:?},");
    }
    let _ = writeln!(code, "];");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    fs::write(out_dir.join("generated_tables.rs"), code).expect("write generated_tables.rs");
}
