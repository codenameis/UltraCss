/// Counter numbering algorithm specified by CSS Counter Styles Level 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterStyleKind {
    Cyclic,
    Alphabetic,
    Numeric,
    Additive,
}

/// Static `.rodata` definition for a built-in multilingual `@counter-style` preset.
#[derive(Clone, Copy, Debug)]
pub struct CounterStylePreset {
    pub name: &'static str,
    pub kind: CounterStyleKind,
    pub symbols: &'static [&'static str],
    pub additive_weights: &'static [(i32, &'static str)],
    pub suffix: &'static str,
}

pub static COUNTER_STYLE_PRESETS: &[CounterStylePreset] = &[
    CounterStylePreset {
        name: "decimal",
        kind: CounterStyleKind::Numeric,
        symbols: &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "cjk-decimal",
        kind: CounterStyleKind::Numeric,
        symbols: &["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"],
        additive_weights: &[],
        suffix: "、",
    },
    CounterStylePreset {
        name: "arabic-indic",
        kind: CounterStyleKind::Numeric,
        symbols: &["٠", "١", "٢", "٣", "٤", "٥", "٦", "٧", "٨", "٩"],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "persian",
        kind: CounterStyleKind::Numeric,
        symbols: &["۰", "۱", "۲", "۳", "۴", "۵", "۶", "۷", "۸", "۹"],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "hiragana",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "あ", "い", "う", "え", "お", "か", "き", "く", "け", "こ", "さ", "し", "す", "せ",
            "そ", "た", "ち", "つ", "て", "と", "な", "に", "ぬ", "ね", "の", "は", "ひ", "ふ",
            "へ", "ほ", "ま", "み", "む", "め", "も", "や", "ゆ", "よ", "ら", "り", "る", "れ",
            "ろ", "わ", "ゐ", "ゑ", "を", "ん",
        ],
        additive_weights: &[],
        suffix: "、",
    },
    CounterStylePreset {
        name: "katakana",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク", "ケ", "コ", "サ", "シ", "ス", "セ",
            "ソ", "タ", "チ", "ツ", "テ", "ト", "ナ", "ニ", "ヌ", "ネ", "ノ", "ハ", "ヒ", "フ",
            "ヘ", "ホ", "マ", "ミ", "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ラ", "リ", "ル", "レ",
            "ロ", "ワ", "ヰ", "ヱ", "ヲ", "ン",
        ],
        additive_weights: &[],
        suffix: "、",
    },
    CounterStylePreset {
        name: "hangul",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "가", "나", "다", "라", "마", "바", "사", "아", "자", "차", "카", "타", "파", "하",
        ],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "hangul-consonant",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "ㄱ", "ㄴ", "ㄷ", "ㄹ", "ㅁ", "ㅂ", "ㅅ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
        ],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "korean-hangul-formal",
        kind: CounterStyleKind::Additive,
        symbols: &[],
        additive_weights: &[
            (9000, "구천"),
            (8000, "팔천"),
            (7000, "칠천"),
            (6000, "육천"),
            (5000, "오천"),
            (4000, "사천"),
            (3000, "삼천"),
            (2000, "이천"),
            (1000, "일천"),
            (900, "구백"),
            (800, "팔백"),
            (700, "칠백"),
            (600, "육백"),
            (500, "오백"),
            (400, "사백"),
            (300, "삼백"),
            (200, "이백"),
            (100, "일백"),
            (90, "구십"),
            (80, "팔십"),
            (70, "칠십"),
            (60, "육십"),
            (50, "오십"),
            (40, "사십"),
            (30, "삼십"),
            (20, "이십"),
            (10, "일십"),
            (9, "구"),
            (8, "팔"),
            (7, "칠"),
            (6, "육"),
            (5, "오"),
            (4, "사"),
            (3, "삼"),
            (2, "이"),
            (1, "일"),
            (0, "영"),
        ],
        suffix: ", ",
    },
    CounterStylePreset {
        name: "hebrew",
        kind: CounterStyleKind::Additive,
        symbols: &[],
        additive_weights: &[
            (400, "ת"),
            (300, "ש"),
            (200, "ר"),
            (100, "ק"),
            (90, "צ"),
            (80, "פ"),
            (70, "ע"),
            (60, "ס"),
            (50, "נ"),
            (40, "מ"),
            (30, "ל"),
            (20, "כ"),
            (10, "י"),
            (9, "ט"),
            (8, "ח"),
            (7, "ז"),
            (6, "ו"),
            (5, "ה"),
            (4, "ד"),
            (3, "ג"),
            (2, "ב"),
            (1, "א"),
        ],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "armenian",
        kind: CounterStyleKind::Additive,
        symbols: &[],
        additive_weights: &[
            (9000, "Ք"),
            (8000, "Փ"),
            (7000, "Ւ"),
            (6000, "Ց"),
            (5000, "Ր"),
            (4000, "Տ"),
            (3000, "Վ"),
            (2000, "Ս"),
            (1000, "Ռ"),
            (900, "Ջ"),
            (800, "Պ"),
            (700, "Չ"),
            (600, "Ո"),
            (500, "Շ"),
            (400, "Ն"),
            (300, "Յ"),
            (200, "Մ"),
            (100, "Ճ"),
            (90, "Ղ"),
            (80, "Ձ"),
            (70, "Հ"),
            (60, "Կ"),
            (50, "Ծ"),
            (40, "Խ"),
            (30, "Լ"),
            (20, "Ի"),
            (10, "Ժ"),
            (9, "Թ"),
            (8, "Ը"),
            (7, "Է"),
            (6, "Զ"),
            (5, "Ե"),
            (4, "Դ"),
            (3, "Գ"),
            (2, "Բ"),
            (1, "Ա"),
        ],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "georgian",
        kind: CounterStyleKind::Additive,
        symbols: &[],
        additive_weights: &[
            (10000, "ჵ"),
            (9000, "ჰ"),
            (8000, "ჯ"),
            (7000, "ჴ"),
            (6000, "ხ"),
            (5000, "ჭ"),
            (4000, "წ"),
            (3000, "ძ"),
            (2000, "ც"),
            (1000, "ჩ"),
            (900, "შ"),
            (800, "ყ"),
            (700, "ღ"),
            (600, "ქ"),
            (500, "ფ"),
            (400, "ჳ"),
            (300, "ტ"),
            (200, "ს"),
            (100, "რ"),
            (90, "ჟ"),
            (80, "პ"),
            (70, "ო"),
            (60, "ჲ"),
            (50, "ნ"),
            (40, "მ"),
            (30, "ლ"),
            (20, "კ"),
            (10, "ი"),
            (9, "თ"),
            (8, "ჱ"),
            (7, "ზ"),
            (6, "ვ"),
            (5, "ე"),
            (4, "დ"),
            (3, "გ"),
            (2, "ბ"),
            (1, "ა"),
        ],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "lower-greek",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "α", "β", "γ", "δ", "ε", "ζ", "η", "θ", "ι", "κ", "λ", "μ", "ν", "ξ", "ο", "π", "ρ",
            "σ", "τ", "υ", "φ", "χ", "ψ", "ω",
        ],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "lower-roman",
        kind: CounterStyleKind::Additive,
        symbols: &[],
        additive_weights: &[
            (1000, "m"),
            (900, "cm"),
            (500, "d"),
            (400, "cd"),
            (100, "c"),
            (90, "xc"),
            (50, "l"),
            (40, "xl"),
            (10, "x"),
            (9, "ix"),
            (5, "v"),
            (4, "iv"),
            (1, "i"),
        ],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "upper-roman",
        kind: CounterStyleKind::Additive,
        symbols: &[],
        additive_weights: &[
            (1000, "M"),
            (900, "CM"),
            (500, "D"),
            (400, "CD"),
            (100, "C"),
            (90, "XC"),
            (50, "L"),
            (40, "XL"),
            (10, "X"),
            (9, "IX"),
            (5, "V"),
            (4, "IV"),
            (1, "I"),
        ],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "lower-alpha",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
            "r", "s", "t", "u", "v", "w", "x", "y", "z",
        ],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "upper-alpha",
        kind: CounterStyleKind::Alphabetic,
        symbols: &[
            "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q",
            "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
        ],
        additive_weights: &[],
        suffix: ". ",
    },
    CounterStylePreset {
        name: "disc",
        kind: CounterStyleKind::Cyclic,
        symbols: &["•"],
        additive_weights: &[],
        suffix: " ",
    },
    CounterStylePreset {
        name: "circle",
        kind: CounterStyleKind::Cyclic,
        symbols: &["◦"],
        additive_weights: &[],
        suffix: " ",
    },
    CounterStylePreset {
        name: "square",
        kind: CounterStyleKind::Cyclic,
        symbols: &["▪"],
        additive_weights: &[],
        suffix: " ",
    },
    CounterStylePreset {
        name: "disclosure-open",
        kind: CounterStyleKind::Cyclic,
        symbols: &["▾"],
        additive_weights: &[],
        suffix: " ",
    },
    CounterStylePreset {
        name: "disclosure-closed",
        kind: CounterStyleKind::Cyclic,
        symbols: &["▸"],
        additive_weights: &[],
        suffix: " ",
    },
];

/// Looks up a built-in `.rodata` multilingual `@counter-style` preset by name.
#[inline]
pub fn lookup_counter_style(name: &str) -> Option<&'static CounterStylePreset> {
    let trimmed = name.trim();
    COUNTER_STYLE_PRESETS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(trimmed))
}

/// Formats integer `value` using the named `@counter-style` preset into `out`.
pub fn format_counter(style_name: &str, value: i32, out: &mut String) -> bool {
    let Some(preset) = lookup_counter_style(style_name) else {
        return false;
    };
    match preset.kind {
        CounterStyleKind::Cyclic => {
            if let Some(first) = preset.symbols.first() {
                let idx =
                    (value.saturating_sub(1)).rem_euclid(preset.symbols.len() as i32) as usize;
                out.push_str(preset.symbols.get(idx).copied().unwrap_or(first));
                return true;
            }
            false
        }
        CounterStyleKind::Numeric => format_numeric(preset.symbols, value, out),
        CounterStyleKind::Alphabetic => format_alphabetic(preset.symbols, value, out),
        CounterStyleKind::Additive => {
            format_additive(preset.additive_weights, preset.symbols, value, out)
        }
    }
}

fn format_numeric(digits: &[&str], value: i32, out: &mut String) -> bool {
    let base = digits.len() as u64;
    if base < 2 {
        return false;
    }
    if value < 0 {
        out.push('-');
    }
    let mut mag = value.unsigned_abs() as u64;
    let mut indices = [0usize; 32];
    let mut len = 0usize;
    loop {
        if len >= indices.len() {
            break;
        }
        indices[len] = (mag % base) as usize;
        len += 1;
        mag /= base;
        if mag == 0 {
            break;
        }
    }
    for &idx in indices[..len].iter().rev() {
        out.push_str(digits.get(idx).copied().unwrap_or("0"));
    }
    true
}

fn format_alphabetic(symbols: &[&str], value: i32, out: &mut String) -> bool {
    let base = symbols.len() as u64;
    if base == 0 || value <= 0 {
        return format_numeric(
            &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"],
            value,
            out,
        );
    }
    let mut v = value as u64;
    let mut indices = [0usize; 16];
    let mut len = 0usize;
    while v > 0 && len < indices.len() {
        v -= 1;
        indices[len] = (v % base) as usize;
        len += 1;
        v /= base;
    }
    for &idx in indices[..len].iter().rev() {
        if let Some(sym) = symbols.get(idx) {
            out.push_str(sym);
        }
    }
    true
}

fn format_additive(
    weights: &[(i32, &'static str)],
    fallback_digits: &[&str],
    value: i32,
    out: &mut String,
) -> bool {
    if value == 0
        && let Some(&(_, sym)) = weights.iter().find(|&&(w, _)| w == 0)
    {
        out.push_str(sym);
        return true;
    }
    if value <= 0 {
        let _ = fallback_digits;
        return format_numeric(
            &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"],
            value,
            out,
        );
    }
    let mut rem = value;
    for &(w, sym) in weights {
        if w <= 0 {
            continue;
        }
        while rem >= w {
            out.push_str(sym);
            rem -= w;
        }
    }
    rem == 0
}
