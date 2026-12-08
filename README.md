<div align="center">

# UltraCSS (`ultracss`)

**Zero-Bloat, Embeddable Pure-Rust CSS Parsing, Matching, Cascade & Invalidation Engine**

[![Rust Edition](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](https://www.rust-lang.org/)
[![Unsafe Forbidden](https://img.shields.io/badge/unsafe-forbidden%20%28%23!%5Bforbid(unsafe__code)%5D%29-success.svg)](#architecture)
[![Runtime Dependencies](https://img.shields.io/badge/dependencies-1%20(thiserror)-blue.svg)](./Cargo.toml)
[![Targets](https://img.shields.io/badge/targets-Native%20%7C%20wasm32-informational.svg)](#build-profiles--verification)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-lightgrey.svg)](#license)

**English** | [한국어](./README.ko.md)

</div>

---

## Overview

**UltraCSS** is a pure-Rust, renderer-agnostic CSS engine designed to embed directly into native GUI toolkits, custom `wgpu` or CPU renderers, layout engines, and WebAssembly hosts.

Unlike monolithic browser engines that couple styling to a specific DOM representation, garbage collector, or rendering backend, `ultracss` isolates styling behind two lightweight host traits (`ElementView<'a>` and `FontMetricsProvider`) and packs all computed state into deduplicated, cache-friendly arena slabs.

### Design Priorities

1. **CSS Specification Compatibility** — Full property coverage across 499 canonical W3C/SVG longhands, 95 shorthands, and 212 vendor aliases, verified against Mozilla Stylo reference behavior.
2. **Steady-State Interaction Throughput** — Per-atom CSR invalidation closures, zero-`Arc` rule tree caching, epoch-based sibling style sharing, and `RestyleBuffer` reuse targeting zero heap allocations on steady-state interactive mutations.
3. **Fast Cold Boot & Low Footprint** — Compile-time Minimal Perfect Hashing (MPH), zero `HashMap`/`HashSet` usage in engine hot paths, 12-byte bit-packed `NodeStyleHandle`, and deduplicated hot/cold style slabs.
4. **Strict Portability & Memory Safety** — `#![forbid(unsafe_code)]`, zero CPU-specific intrinsics, no `#[repr(packed)]`, and single runtime dependency (`thiserror`).

---

## Architecture

```mermaid
flowchart TB
    CSS["CSS Source (UA / User / Author)"] --> Parse
    Build["build.rs (Compile-Time MPH Registry & LUTs)"] --> Parse

    subgraph Parse ["1. Compile & Index Pipeline (Send + Sync Stylesheet)"]
        Tok["Zero-Alloc Tokenizer & Decl Bytecode"]
        LogicalOrder["Logical-Safe Reverse Deduplication"]
        CSR["CSR Selector Index & Pre-Parsed SelectorPool"]
        InvMap["Per-Atom InvalidationMap Bitmasks"]
        Tok --> LogicalOrder --> CSR
        CSR --> InvMap
    end

    HostDOM["Host DOM (ElementView + AncestorBloom)"] --> Cascade
    FontMetrics["Host Text Shaper (FontMetricsProvider)"] --> Cascade
    CSR --> Cascade

    subgraph Cascade ["2. Cascade & Incremental Engine (StyleEngine)"]
        Topo["O(N) Topological Pass & Wave Depth Ordering"]
        Share["4-Way SharingCache & Exact AncestorChainId"]
        RuleTree["Zero-Arc Arena RuleTree (CustomVarOnly Bypass)"]
        TwoPhase["2-Phase Logical Cascade (WritingMode + LUTs)"]
        CQ["Kleene 3-Valued @container & 2-Pass Loop"]
        Topo --> Share --> RuleTree --> TwoPhase --> CQ
    end

    Cascade --> Arena

    subgraph Arena ["3. Deduplicated Memory Arena (StyleArena)"]
        Handle["12-Byte NodeStyleHandle (id / id / rule / pseudo / damage)"]
        Hot["HotInherited & HotNonInherited Bitfields + 27b i18n"]
        Cold["ColdInherited Sub-Arena, CustomVarPair & Pseudo Slabs"]
    end

    Arena --> Out["ComputedStyleRef + DAMAGE_* Flags -> Host Layout / GPU Renderer"]
```

### Key Algorithmic Mechanisms

- **12-Byte `NodeStyleHandle` (`#[repr(C)] [u32; 3]`, 4-byte aligned):** Stores 24-bit `inherited_id`, 24-bit `non_inherited_id`, 24-bit `rule_node_id`, 16-bit `pseudo_state`, and 8-bit `damage_flags` per DOM node.
- **Zero-`HashMap` Flat Indexing:** All atom tables (`AtomTable`), style interning buckets (`BucketIndex`), CSR rule lookup tables (`CsrIndex`), and ancestor sharing tables use open-addressed or contiguous `Vec`-backed slabs to eliminate SipHash overhead and pointer chasing.
- **Logical-Safe Bytecode & 2-Phase Early Cascade:** Reverse declaration deduplication drops only earlier declarations of the exact same `(PropertyId, important)` pair, preserving relative declaration order between physical (`margin-left`) and logical (`margin-inline-start`) properties. At cascade time, early properties (`writing-mode`, `direction`, `text-orientation`, `color`, `font-size`, `font-family`, `font-weight`, `line-height`) resolve first to compute a 4-bit `WritingModeKey`, indexing branchlessly into `LOGICAL_TO_PHYSICAL`.
- **Sound Subtree & Ancestor Equivalence Sharing:** `AncestorChainTable` and `SharingCache` key the ordered ancestor tags/classes/pseudo-states, `DomDirectionality`, effective inherited `lang`, structural sibling flags, inline-style status, `cq*` runtime usage, and quantized `@container` match bitmasks (`[u64; 4]`) to avoid false sharing.
- **Kleene 3-Valued `@container` & 2-Pass Evaluation:** Physical axes (`Option<f32>`) map dynamically onto logical axes (`inline-size`/`block-size`, `cqi`/`cqb`) using the container element's computed `writing-mode`. Negation over unknown container dimensions (`not (width > 500px)`) strictly follows Kleene 3-valued logic (`Unknown -> non-matching`).
- **Precision Damage Diffing:** Word-wise XOR plus reverse property lookup separates `DAMAGE_PAINT`, `DAMAGE_LAYOUT`, `DAMAGE_COMPOSITE`, and `DAMAGE_CONTAINER`, allowing GPU hosts to patch compositor-only animations (`opacity`, `transform`, `filter`, `clip-path`) without layout rebuilds.

---

## Module Structure

```text
UltraCss/
├── build.rs                 # Generates MPH property/shorthand/alias tables & LUTs
├── build_tables.rs          # Canonical property specifications (499 longhands)
├── build_shorthands.rs      # Shorthand expansion & 212 vendor alias definitions
├── build_logical.rs         # 10-way writing-mode logical-to-physical mapping LUT
├── Cargo.toml               # Pure library manifest (single dependency: thiserror)
├── rust-toolchain.toml      # Toolchain & wasm32-unknown-unknown target pin
└── src/
    ├── lib.rs               # Crate root (#![forbid(unsafe_code)]) and public exports
    ├── error.rs             # Explicit CssError variants (syntax, capacity, limits)
    ├── tokenizer.rs         # Zero-allocation CSS tokenizer
    ├── bytecode.rs          # Pre-compiled declaration pool & compact value tags
    ├── registry.rs          # MPH property/shorthand lookup & reverse descriptors
    ├── media.rs             # @media feature evaluation & 256-bit MediaActiveMask
    ├── var_eval.rs          # CSS custom property var() expansion, cycles & IACVT
    ├── calc.rs              # Full calc() / min() / max() / clamp() math evaluator
    ├── calc_linear.rs       # Normalized linear-calc fast path
    ├── invalidation.rs      # DomMutation closures & iterative epoch marking
    ├── invalidation_map.rs  # Per-atom CSR dependency bitmasks & :has(~) indexing
    ├── arena/               # NodeStyleHandle, Hot/Cold slabs, BucketIndex & live GC
    ├── cascade/             # StyleEngine, AncestorChain, RuleTree, Container, Diff
    ├── color/               # CSS Color 4 spaces (oklab, oklch, lab, lch) & color-mix()
    ├── i18n/                # Writing modes, logical LUTs, FontMetricsProvider, @counter-style
    ├── parser/              # Origin/layer/@supports/@container/@font-face stylesheet parser
    ├── selector/            # AtomTable, 128-bit AncestorBloom, Level 4 matcher & ElementView
    └── values/              # Value grammar validation, shorthand expansion & serialization
```

---

## CSS Feature Coverage

| Category | Supported Capabilities |
| :--- | :--- |
| **Properties** | `499` canonical W3C/SVG longhands, `95` shorthands, `212` vendor-prefixed aliases via MPH lookup |
| **Selectors L4** | `:is()`, `:where()`, `:not()`, `:has()` (descendant & sibling combinators), `:nth-child(... of ...)`, `:lang()` (RFC 4647 extended), `:dir()`, `HOST_LOCAL_ATOM_BIT` |
| **Cascade & Variables** | UA / User / Author origins, `@layer`, `!important`, `revert` / `revert-layer`, `--*` custom properties, `var()` fallbacks, cycle detection & IACVT (`unset`) |
| **Conditional Rules** | `@media` (`width`, `height`, `prefers-color-scheme`, `prefers-contrast`, `forced-colors`, `color-gamut`), `@supports`, `@container` (name/type, range & logical queries, `cq*` units) |
| **Values & Color 4** | `calc()`, `min()`, `max()`, `clamp()`, `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color-mix()`, `currentcolor`, extended font units (`em`, `rem`, `ex`, `rex`, `cap`, `rcap`, `ch`, `rch`, `ic`, `ric`, `lh`, `rlh`) |
| **Internationalization** | All 5 `writing-mode` keywords x `ltr`/`rtl`, physical/logical order preservation, `unicode-bidi`, ruby `display` values, unquoted CJK `font-family` normalization, `@font-face` `unicode-range`, preset `@counter-style` |
| **Incremental Restyle** | Explicit `DomMutation` events (`ClassDelta`, `AttrDelta`, `PseudoDelta`, `InlineStyle`, `CustomVarOnly`, `Children`) + non-allocating `RestyleBuffer` |

---

## Reference Benchmarks & Guarantees

> Measured on the reference 10,000-node Material Design 3 benchmark scene and Mozilla Stylo `0.25.0` Servo-mode parity suite prior to standalone repository extraction.

| Metric | Measured Result |
| :--- | :--- |
| **10k Nodes Style Heap Footprint** | **192.67 KB** (`197,293 B`, `98.91%` sibling sharing hit rate) |
| **Steady-State Incremental Restyle** | **0 heap allocations** (`RestyleBuffer` + epoch reuse) |
| **WASM Size (`wasm32`, `wasm-opt -Oz`)** | **397,135 B** (`~387.8 KB` optimized C ABI benchmark module) |
| **Stylo Compatibility Parity** | **11 / 11 parity suites passing** (origins, layers, logical props, i18n, colors, calc, queries) |
| **Standalone Crate Test Suite** | **56 / 56 unit & integration tests passing** (`release` profile) |

---

## Getting Started

### 1. Add Dependency

```toml
[dependencies]
ultracss = { git = "https://github.com/codenameis/UltraCss" }
```

### 2. Integrate with Your Host DOM & Renderer

Implement `ultracss::ElementView<'a>` on your tree node cursor (and optionally `ultracss::FontMetricsProvider` on your text shaper), compute initial styles, and drive incremental updates via `DomMutation`:

```rust
use ultracss::{
    ElementView, MediaEnv, StyleEngine, Stylesheet,
    cascade::RestyleBuffer,
    invalidation::DomMutation,
    selector::PseudoState,
};

// 1. Parse stylesheet once (Stylesheet is Send + Sync)
let sheet = Stylesheet::parse(
    r#"
    .card { color: rgb(24, 24, 27); opacity: 1; }
    .card:hover { opacity: 0.75; }
    "#,
);
let env = MediaEnv::default();

// 2. Compute full tree styles via your ElementView<'a> implementation
let mut engine = StyleEngine::new();
let mut arena = engine.compute_tree(node_count, |id| dom.get(id), &sheet, &env)?;

// 3. Query deduplicated computed styles without heap allocation
if let Some(style) = arena.computed_style(node_id) {
    let fg_rgba = style.color();
    let font_px = style.font_size_px();
    let before_pseudo = style.before();
}

// 4. Incrementally restyle invalidated subtrees and inspect damage flags
let mut restyle_buf = RestyleBuffer::with_capacity(64);
let summary = engine.restyle_mutations_into(
    &[DomMutation::PseudoChanged {
        node: node_id,
        flipped_mask: PseudoState::HOVER,
    }],
    |id| dom.get(id),
    &sheet,
    &env,
    &mut arena,
    &mut restyle_buf,
)?;

if summary.composite_only {
    // Patch GPU uniforms directly without rebuilding layout boxes
}
```

---

## Build Profiles & Verification

`Cargo.toml` defines tuned release profiles for both native desktop/embedded targets (`[profile.release]` with `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`) and WebAssembly (`[profile.wasm-release]` inheriting `release` with `opt-level = "s"`).

```bash
# Static lint check
cargo clippy --all-targets -- -D warnings

# Library unit tests
cargo test --lib --release

# WebAssembly target check
cargo check --target wasm32-unknown-unknown --profile wasm-release
```

---

## License

Licensed under either of:

- Apache License, Version 2.0
- MIT License

at your option.
