<div align="center">

# UltraCSS (`ultracss`)

**초경량·임베디드 친화적 순수 Rust CSS 파싱, 셀렉터 매칭, 캐스케이드 및 증분 무효화 엔진**

[![Rust Edition](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](https://www.rust-lang.org/)
[![Unsafe Forbidden](https://img.shields.io/badge/unsafe-forbidden%20%28%23!%5Bforbid(unsafe__code)%5D%29-success.svg)](#아키텍처)
[![Runtime Dependencies](https://img.shields.io/badge/dependencies-1%20(thiserror)-blue.svg)](./Cargo.toml)
[![Targets](https://img.shields.io/badge/targets-Native%20%7C%20wasm32-informational.svg)](#빌드-프로파일-및-검증)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-lightgrey.svg)](#라이선스)

[English](./README.md) | **한국어**

</div>

---

## 개요

**UltraCSS**는 네이티브 GUI 툴킷, 자체 `wgpu`/CPU 렌더러, 레이아웃 엔진, WebAssembly 호스트에 직접 임베딩할 수 있도록 설계된 순수 Rust CSS 엔진 라이브러리입니다.

특정 DOM 구조나 GC, 렌더링 백엔드에 강하게 결합된 브라우저 엔진과 달리, `ultracss`는 호스트와의 경계를 단 두 개의 경량 트레이트(`ElementView<'a>`, `FontMetricsProvider`)로 격리하며 모든 계산 결과를 캐시 친화적이고 중복 제거된 연속 메모리 아레나에 저장합니다.

### 설계 우선순위

1. **CSS 명세 호환성** — 표준 W3C/SVG 롱핸드 `499`종, 쇼트핸드 `95`종, 벤더 별칭 `212`종 지원 및 Mozilla Stylo 레퍼런스 동작 기반 정합성 확보.
2. **상호작용·재계산 속도** — 아톰별 CSR 무효화 클로저, 무할당(`Zero-Arc`) Rule Tree, 에폭 기반 형제 스타일 공유, `RestyleBuffer` 재사용을 통한 정상 상태(steady-state) 힙 할당 제로화.
3. **초기 로드 속도 및 초소형 메모리** — 컴파일 타임 최소 완전 해싱(MPH), 엔진 핫패스 내 `HashMap`/`HashSet` 전면 배제, 12바이트 비트패킹 `NodeStyleHandle`, Hot/Cold 슬랩 분리.
4. **이식성과 안전성** — `#![forbid(unsafe_code)]`, CPU 전용 intrinsic 및 `#[repr(packed)]` 미사용, 런타임 단일 의존성(`thiserror`).

---

## 아키텍처

```mermaid
flowchart TB
    CSS["CSS 소스 (UA / User / Author)"] --> Parse
    Build["build.rs (컴파일 타임 MPH 레지스트리 및 LUT 생성)"] --> Parse

    subgraph Parse ["1. 파싱 및 CSR 인덱싱 파이프라인 (Send + Sync Stylesheet)"]
        Tok["무할당 토크나이저 및 선언 바이트코드"]
        LogicalOrder["논리/물리 상대 순서 보존 역순 중복제거"]
        CSR["CSR 셀렉터 인덱스 및 SelectorPool"]
        InvMap["아톰별 InvalidationMap 비트마스크"]
        Tok --> LogicalOrder --> CSR
        CSR --> InvMap
    end

    HostDOM["호스트 DOM (ElementView + AncestorBloom)"] --> Cascade
    FontMetrics["호스트 텍스트 셰이퍼 (FontMetricsProvider)"] --> Cascade
    CSR --> Cascade

    subgraph Cascade ["2. 캐스케이드 및 증분 엔진 (StyleEngine)"]
        Topo["O(N) 위상 정렬 및 웨이브 깊이 계산"]
        Share["4-Way SharingCache 및 정확한 AncestorChainId"]
        RuleTree["Zero-Arc RuleTree (CustomVarOnly 빠른 경로)"]
        TwoPhase["2-Phase 논리 캐스케이드 (WritingModeKey + LUT)"]
        CQ["Kleene 3값 @container 및 2-Pass 재평가 루프"]
        Topo --> Share --> RuleTree --> TwoPhase --> CQ
    end

    Cascade --> Arena

    subgraph Arena ["3. 중복 제거 스타일 아레나 (StyleArena)"]
        Handle["12바이트 NodeStyleHandle (inherited / non_inh / rule / pseudo / damage)"]
        Hot["HotInherited / HotNonInherited 비트필드 + 27b i18n"]
        Cold["ColdInherited 서브 아레나, CustomVarPair 및 가상 요소 슬랩"]
    end

    Arena --> Out["ComputedStyleRef + DAMAGE_* 플래그 -> 호스트 레이아웃 / GPU 렌더러"]
```

### 핵심 알고리즘 및 자료구조

- **12바이트 `NodeStyleHandle` (`#[repr(C)] [u32; 3]`, 4바이트 정렬):** 노드당 `inherited_id`(24b), `non_inherited_id`(24b), `rule_node_id`(24b), `pseudo_state`(16b), `damage_flags`(8b)를 패딩 없이 자연 정렬로 압축 저장합니다.
- **무-`HashMap` 연속 슬랩 인덱싱:** `AtomTable`, `BucketIndex`, CSR 인덱스(`CsrIndex`), 조상 체인 공유 테이블 모두 `Vec` 기반 개방 주소/연속 배열 구조로 구현되어 SipHash 오버헤드와 포인터 체이싱을 제거합니다.
- **논리/물리 선언 순서 보존 및 2-Phase Early Cascade:** 바이트코드 컴파일 시 동일한 `(PropertyId, important)`에 대해서만 중복 제거해 `margin-left`와 `margin-inline-start` 간 상대적 우선순위를 100% 보존합니다. 실행 시 Early 프로퍼티(`writing-mode`, `direction`, `text-orientation`, `color`, `font-size`, `font-family`, `font-weight`, `line-height`)를 먼저 확정해 4비트 `WritingModeKey`로 `LOGICAL_TO_PHYSICAL` 테이블을 분기 없이 인덱싱합니다.
- **건전한(Sound) 스타일 공유 (`AncestorChainId` + `SharingCache`):** 정렬된 조상 태그·클래스·가상상태, `DomDirectionality`, 유효 상속 `lang`, 구조적 형제 플래그, 인라인 스타일 여부, `cq*` 단위 사용 여부, 양자화된 `@container` 비트마스크(`[u64; 4]`)를 함께 키잉해 오공유를 차단합니다.
- **Kleene 3값 논리 기반 `@container` 및 2-Pass 계약:** 컨테이너 요소의 계산된 `writing-mode`로 물리 축(`Option<f32>`)과 논리 축(`inline-size`/`block-size`, `cqi`/`cqb`)을 매핑하며, 미측정(`None`) 축 부정 조건(`not (width > 500px)`)은 Kleene 3값 논리에 따라 `Unknown` → 비매칭으로 평가합니다.
- **정밀 Damage Diff:** 워드 단위 XOR과 역방향 룩업 테이블로 `DAMAGE_PAINT`, `DAMAGE_LAYOUT`, `DAMAGE_COMPOSITE`, `DAMAGE_CONTAINER`를 정밀 분리하여 컴포지트 전용 변경(`opacity`, `transform`, `filter`, `clip-path`) 시 레이아웃 재계산 없이 GPU 유니폼만 패치할 수 있습니다.

---

## 모듈 구성

```text
UltraCss/
├── build.rs                 # 컴파일 타임 MPH 레지스트리 및 역방향 LUT 코드 생성
├── build_tables.rs          # 표준 CSS 프로퍼티 명세 (롱핸드 499종)
├── build_shorthands.rs      # 쇼트핸드 전개 및 벤더 프리픽스 별칭 212종
├── build_logical.rs         # 10종 WritingModeKey 논리-물리 매핑 테이블
├── Cargo.toml               # 순수 라이브러리 매니페스트 (런타임 단일 의존성: thiserror)
├── rust-toolchain.toml      # Rust 툴체인 및 wasm32-unknown-unknown 타겟 정의
└── src/
    ├── lib.rs               # 크레이트 루트 (#![forbid(unsafe_code)]) 및 공개 API
    ├── error.rs             # 명시적 CssError 에러 타입 (구문, 용량 한계, 깊이 제한)
    ├── tokenizer.rs         # 무할당 CSS 토크나이저
    ├── bytecode.rs          # 사전 컴파일된 선언 바이트코드 풀 및 값 태그
    ├── registry.rs          # MPH 프로퍼티/쇼트핸드 조회 및 역방향 디스크립터
    ├── media.rs             # @media 쿼리 평가 및 256비트 MediaActiveMask
    ├── var_eval.rs          # CSS 커스텀 프로퍼티 var() 치환, 순환 참조 및 IACVT
    ├── calc.rs              # calc() / min() / max() / clamp() 혼합 단위 수식 평가
    ├── calc_linear.rs       # 선형 수식 고속 정규화 경로
    ├── invalidation.rs      # DomMutation 델타 클로저 및 에폭 기반 중복 방문 제거
    ├── invalidation_map.rs  # 아톰별 CSR 의존성 비트마스크 및 :has(~) 역전파 인덱스
    ├── arena/               # NodeStyleHandle, Hot/Cold 슬랩, BucketIndex 및 라이브 GC
    ├── cascade/             # StyleEngine, AncestorChain, RuleTree, Container, Diff
    ├── color/               # CSS Color 4 색공간 (oklab, oklch, lab, lch) 및 color-mix()
    ├── i18n/                # 쓰기 방향, 논리 프로퍼티 LUT, FontMetricsProvider, @counter-style
    ├── parser/              # Origin/@layer/@supports/@container/@font-face 파서
    ├── selector/            # AtomTable, 128비트 AncestorBloom, Level 4 매처 및 ElementView
    └── values/              # 값 문법 검증, 쇼트핸드 전개 및 직렬화
```

---

## CSS 명세 지원 범위

| 영역 | 지원 기능 |
| :--- | :--- |
| **프로퍼티 레지스트리** | 표준 W3C/SVG 롱핸드 `499`종, 쇼트핸드 `95`종, 벤더 별칭 `212`종 (컴파일 타임 MPH) |
| **Selectors Level 4** | `:is()`, `:where()`, `:not()`, `:has()` (자손·형제 결합자 포함), `:nth-child(... of ...)`, `:lang()` (RFC 4647 확장 매칭), `:dir()`, `HOST_LOCAL_ATOM_BIT` |
| **캐스케이드 및 변수** | UA / User / Author Origin, `@layer`, `!important`, `revert` / `revert-layer`, `--*` 커스텀 프로퍼티, `var()` 폴백·순환 감지 및 IACVT(`unset`) |
| **조건부 규칙** | `@media` (`width`, `height`, `prefers-color-scheme`, `prefers-contrast`, `forced-colors`, `color-gamut`), `@supports`, `@container` (이름/타입, 범위·논리 질의, `cq*` 단위) |
| **값, 수식 및 Color 4** | `calc()`, `min()`, `max()`, `clamp()`, `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color-mix()`, `currentcolor`, 확장 폰트 단위 (`em`, `rem`, `ex`, `rex`, `cap`, `rcap`, `ch`, `rch`, `ic`, `ric`, `lh`, `rlh`) |
| **다국어 조판 (i18n)** | 5종 `writing-mode` x `ltr`/`rtl`, 물리/논리 선언 순서 보존, `unicode-bidi`, 루비 `display`, 비쿼팅 CJK `font-family` 정규화, `@font-face` `unicode-range`, 프리셋 `@counter-style` |
| **증분 무효화** | `DomMutation` 이벤트(`ClassDelta`, `AttrDelta`, `PseudoDelta`, `InlineStyle`, `CustomVarOnly`, `Children`) 및 무할당 `RestyleBuffer` |

---

## 검증된 레퍼런스 수치

> 아래 성능·패리티 수치는 순수 크레이트 분리 직전 10,000노드 Material Design 3 기준 씬 및 Mozilla Stylo `0.25.0` Servo 모드 패리티 하네스에서 실측된 값입니다.

| 지표 | 실측 결과 |
| :--- | :--- |
| **10,000노드 스타일 힙 점유량** | **192.67 KB** (`197,293 B`, 형제 스타일 공유율 `98.91%`) |
| **정상 상태 증분 리스타일** | **힙 할당 0회** (`RestyleBuffer` 및 에폭 재사용) |
| **WASM 바이너리 (`wasm32`, `wasm-opt -Oz`)** | **397,135 B** (`~387.8 KB`, C ABI 벤치 모듈 기준) |
| **Stylo 호환성 패리티** | **11 / 11 패리티 스위트 통과** (Origin, Layer, 논리 프로퍼티, i18n, Color 4, calc, 쿼리) |
| **순수 크레이트 테스트 스위트** | **56 / 56 단위·통합 테스트 통과** (`release` 프로파일) |

---

## 시작하기

### 1. 의존성 추가

```toml
[dependencies]
ultracss = { git = "https://github.com/codenameis/UltraCss" }
```

### 2. 호스트 DOM 및 렌더러 연동 예시

호스트 DOM 노드 커서에 `ultracss::ElementView<'a>`를 구현(필요 시 텍스트 셰이퍼에 `ultracss::FontMetricsProvider` 구현)한 뒤 초기 계산 및 `DomMutation` 기반 증분 갱신을 호출합니다.

```rust
use ultracss::{
    ElementView, MediaEnv, StyleEngine, Stylesheet,
    cascade::RestyleBuffer,
    invalidation::DomMutation,
    selector::PseudoState,
};

// 1. 스타일시트를 1회 파싱합니다 (Stylesheet는 Send + Sync).
let sheet = Stylesheet::parse(
    r#"
    .card { color: rgb(24, 24, 27); opacity: 1; }
    .card:hover { opacity: 0.75; }
    "#,
);
let env = MediaEnv::default();

// 2. ElementView<'a> 구현체를 통해 전체 DOM 트리의 초기 스타일을 계산합니다.
let mut engine = StyleEngine::new();
let mut arena = engine.compute_tree(node_count, |id| dom.get(id), &sheet, &env)?;

// 3. 추가 힙 할당 없이 계산된 스타일을 조회합니다.
if let Some(style) = arena.computed_style(node_id) {
    let fg_rgba = style.color();
    let font_px = style.font_size_px();
    let before_pseudo = style.before();
}

// 4. DOM 변이 시 영향받은 서브트리만 증분 재계산하고 damage 플래그를 확인합니다.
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
    // 레이아웃 재계산 없이 GPU 컴포지터 유니폼만 패치할 수 있습니다.
}
```

---

## 빌드 프로파일 및 검증

`Cargo.toml`은 네이티브/임베디드용 `[profile.release]`(`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`)와 WebAssembly용 `[profile.wasm-release]`(`inherits = "release"`, `opt-level = "s"`) 프로파일을 제공합니다.

```bash
# 정적 린트 검증
cargo clippy --all-targets -- -D warnings

# 라이브러리 단위 테스트
cargo test --lib --release

# WebAssembly 타겟 컴파일 확인
cargo check --target wasm32-unknown-unknown --profile wasm-release
```

---

## 라이선스

본 프로젝트는 다음 두 라이선스 중 하나를 선택하여 사용할 수 있습니다.

- Apache License, Version 2.0
- MIT License
