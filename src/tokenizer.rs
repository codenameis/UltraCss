use std::borrow::Cow;

/// Compact token kind tag for zero-copy CSS Syntax Level 3 scanning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TokenKind {
    Ident,
    AtKeyword,
    Hash,
    String,
    Number,
    Dimension,
    Percentage,
    Function,
    Url,
    Colon,
    Semicolon,
    Comma,
    Slash,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Delim,
    Whitespace,
}

/// 12-byte token referencing source spans with zero heap allocation per token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: u32,
    pub len: u16,
    pub unit_len: u16,
}

impl Token {
    /// Extracts the raw slice from `src` for this token.
    #[inline(always)]
    pub fn slice<'a>(&self, src: &'a str) -> &'a str {
        let s = self.start as usize;
        let e = s.saturating_add(self.len as usize);
        src.get(s..e).unwrap_or("")
    }

    /// Extracts numeric part without unit for [`TokenKind::Dimension`] or [`TokenKind::Percentage`].
    #[inline(always)]
    pub fn number_str<'a>(&self, src: &'a str) -> &'a str {
        let full = self.slice(src);
        let split = full.len().saturating_sub(self.unit_len as usize);
        full.get(..split).unwrap_or("")
    }

    /// Extracts unit suffix for [`TokenKind::Dimension`].
    #[inline(always)]
    pub fn unit_str<'a>(&self, src: &'a str) -> &'a str {
        let full = self.slice(src);
        let split = full.len().saturating_sub(self.unit_len as usize);
        full.get(split..).unwrap_or("")
    }

    /// Extracts function name (excluding trailing `(`) for [`TokenKind::Function`].
    #[inline(always)]
    pub fn func_name<'a>(&self, src: &'a str) -> &'a str {
        let full = self.slice(src);
        full.strip_suffix('(').unwrap_or(full)
    }
}

#[inline]
pub(crate) fn advance_escape(src: &str, bytes: &[u8], i: usize) -> usize {
    if i + 1 >= bytes.len() {
        return bytes.len();
    }
    let mut j = i + 1;
    let mut hex_count = 0usize;
    while j < bytes.len() && hex_count < 6 && bytes[j].is_ascii_hexdigit() {
        j += 1;
        hex_count += 1;
    }
    if hex_count > 0 {
        if j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        return j;
    }
    let ch_len = src
        .get(i + 1..)
        .and_then(|s| s.chars().next())
        .map_or(1, char::len_utf8);
    i + 1 + ch_len
}

pub(crate) fn decode_css_escape(src: &str, bytes: &[u8], i: usize, out: &mut String) -> usize {
    if i + 1 >= bytes.len() {
        return bytes.len();
    }
    let mut j = i + 1;
    let mut hex_val = 0u32;
    let mut hex_count = 0usize;
    while j < bytes.len() && hex_count < 6 && bytes[j].is_ascii_hexdigit() {
        let d = match bytes[j] {
            b'0'..=b'9' => (bytes[j] - b'0') as u32,
            b'a'..=b'f' => (bytes[j] - b'a' + 10) as u32,
            b'A'..=b'F' => (bytes[j] - b'A' + 10) as u32,
            _ => 0,
        };
        hex_val = (hex_val << 4) | d;
        j += 1;
        hex_count += 1;
    }
    if hex_count > 0 {
        let ch = if hex_val == 0 || (0xD800..=0xDFFF).contains(&hex_val) || hex_val > 0x10_FFFF {
            '\u{FFFD}'
        } else {
            char::from_u32(hex_val).unwrap_or('\u{FFFD}')
        };
        out.push(ch);
        if j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        return j;
    }
    if let Some(ch) = src.get(i + 1..).and_then(|s| s.chars().next()) {
        out.push(ch);
        return i + 1 + ch.len_utf8();
    }
    i + 1
}

pub(crate) fn unescape_css_ident(raw: &str) -> Cow<'_, str> {
    if !raw.contains('\\') {
        return Cow::Borrowed(raw);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = decode_css_escape(raw, bytes, i, &mut out);
        } else if let Some(ch) = raw.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    Cow::Owned(out)
}

#[inline(always)]
pub(crate) const fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80
}

const CSS_MATH_FNS: &[&str] = &[
    "calc", "min", "max", "clamp", "abs", "sign", "round", "mod", "rem", "sin", "cos", "tan",
    "asin", "acos", "atan", "atan2", "pow", "sqrt", "hypot", "log", "exp",
];

#[inline]
pub(crate) fn is_css_math_fn_name(name: &str) -> bool {
    CSS_MATH_FNS.iter().any(|f| name.eq_ignore_ascii_case(f))
}

#[inline]
pub(crate) fn contains_any_math_fn(bytes: &[u8]) -> bool {
    for (idx, &b) in bytes.iter().enumerate() {
        if b != b'(' || idx == 0 {
            continue;
        }
        let mut s = idx;
        while s > 0 && is_css_ident_byte(bytes[s - 1]) {
            s -= 1;
        }
        if let Ok(name) = core::str::from_utf8(&bytes[s..idx])
            && is_css_math_fn_name(name)
        {
            return true;
        }
    }
    false
}

#[inline]
pub(crate) fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len()
        && haystack
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

pub fn split_top_level_ws(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut start: Option<usize> = None;
    let mut in_quote: Option<u8> = None;
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b == b'\\' {
            if start.is_none() {
                start = Some(idx);
            }
            idx = advance_escape(s, bytes, idx);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                    in_quote = Some(b);
                }
                b'(' => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                    depth_paren += 1;
                }
                b')' => depth_paren = depth_paren.saturating_sub(1),
                b'[' => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                    depth_bracket += 1;
                }
                b']' => depth_bracket = depth_bracket.saturating_sub(1),
                b if b.is_ascii_whitespace() && depth_paren == 0 && depth_bracket == 0 => {
                    if let Some(st) = start.take()
                        && let Some(slice) = s.get(st..idx)
                    {
                        out.push(slice);
                    }
                }
                _ => {
                    if start.is_none() {
                        start = Some(idx);
                    }
                }
            }
        }
        idx += if b >= 0x80 { utf8_char_len(s, idx) } else { 1 };
    }
    if let Some(st) = start
        && let Some(tail) = s.get(st..)
    {
        out.push(tail);
    }
    out
}

#[inline(always)]
pub(crate) fn utf8_char_len(src: &str, i: usize) -> usize {
    src.get(i..)
        .and_then(|s| s.chars().next())
        .map_or(1, char::len_utf8)
}

#[inline(always)]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

#[inline(always)]
fn is_ident_continue(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit() || b == b'-'
}

fn scan_ident(src: &str, bytes: &[u8], mut i: usize) -> usize {
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
        if i < bytes.len() && bytes[i] == b'-' {
            i += 1;
        }
    }
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = advance_escape(src, bytes, i);
            continue;
        }
        if b >= 0x80 {
            i += utf8_char_len(src, i);
        } else if is_ident_continue(b) {
            i += 1;
        } else {
            break;
        }
    }
    i
}

fn starts_ident(bytes: &[u8], i: usize) -> bool {
    let Some(&b0) = bytes.get(i) else {
        return false;
    };
    if is_ident_start(b0) || b0 == b'\\' {
        return true;
    }
    if b0 == b'-' {
        let b1 = bytes.get(i + 1).copied().unwrap_or(0);
        return is_ident_start(b1) || b1 == b'-' || b1 == b'\\';
    }
    false
}

fn starts_number(bytes: &[u8], i: usize) -> bool {
    let Some(&b0) = bytes.get(i) else {
        return false;
    };
    if b0.is_ascii_digit() {
        return true;
    }
    if b0 == b'.' {
        return bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
    }
    if b0 == b'+' || b0 == b'-' {
        let b1 = bytes.get(i + 1).copied().unwrap_or(0);
        if b1.is_ascii_digit() {
            return true;
        }
        if b1 == b'.' {
            return bytes.get(i + 2).is_some_and(u8::is_ascii_digit);
        }
    }
    false
}

fn scan_number(bytes: &[u8], mut i: usize) -> usize {
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i + 1 < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut e_pos = i + 1;
        if e_pos < bytes.len() && (bytes[e_pos] == b'+' || bytes[e_pos] == b'-') {
            e_pos += 1;
        }
        if e_pos < bytes.len() && bytes[e_pos].is_ascii_digit() {
            i = e_pos;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

/// Tokenizes CSS source text into `out`, preserving zero-copy spans and stripping comments.
pub fn tokenize(src: &str, out: &mut Vec<Token>) {
    out.clear();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        // Skip comments
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Collapse whitespace
        if b.is_ascii_whitespace() {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_tok(out, TokenKind::Whitespace, start, i - start, 0);
            continue;
        }
        // Strings
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i = advance_escape(src, bytes, i);
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                if bytes[i] >= 0x80 {
                    i += utf8_char_len(src, i);
                } else {
                    i += 1;
                }
            }
            push_tok(out, TokenKind::String, start, i - start, 0);
            continue;
        }
        // Hash
        if b == b'#' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i = advance_escape(src, bytes, i);
                } else if bytes[i] >= 0x80 {
                    i += utf8_char_len(src, i);
                } else if is_ident_continue(bytes[i]) {
                    i += 1;
                } else {
                    break;
                }
            }
            push_tok(out, TokenKind::Hash, start, i - start, 0);
            continue;
        }
        // Numbers, percentages, dimensions
        if starts_number(bytes, i) {
            let start = i;
            let num_end = scan_number(bytes, i);
            if num_end < len && bytes[num_end] == b'%' {
                i = num_end + 1;
                push_tok(out, TokenKind::Percentage, start, i - start, 1);
            } else if starts_ident(bytes, num_end) {
                let dim_end = scan_ident(src, bytes, num_end);
                let unit_len = dim_end - num_end;
                i = dim_end;
                push_tok(out, TokenKind::Dimension, start, i - start, unit_len);
            } else {
                i = num_end;
                push_tok(out, TokenKind::Number, start, i - start, 0);
            }
            continue;
        }
        // At-keyword
        if b == b'@' && starts_ident(bytes, i + 1) {
            let start = i;
            i = scan_ident(src, bytes, i + 1);
            push_tok(out, TokenKind::AtKeyword, start, i - start, 0);
            continue;
        }
        // Identifiers / functions / url(...)
        if starts_ident(bytes, i) {
            let start = i;
            let end = scan_ident(src, bytes, i);
            if end < len && bytes[end] == b'(' {
                let ident = src.get(start..end).unwrap_or("");
                if ident.eq_ignore_ascii_case("url") {
                    let mut depth = 1u32;
                    let mut p = end + 1;
                    while p < len && depth > 0 {
                        if bytes[p] == b'"' || bytes[p] == b'\'' {
                            let q = bytes[p];
                            p += 1;
                            while p < len && bytes[p] != q {
                                if bytes[p] == b'\\' {
                                    p = advance_escape(src, bytes, p);
                                } else if bytes[p] >= 0x80 {
                                    p += utf8_char_len(src, p);
                                } else {
                                    p += 1;
                                }
                            }
                            if p < len {
                                p += 1;
                            }
                        } else if bytes[p] == b'\\' {
                            p = advance_escape(src, bytes, p);
                        } else if bytes[p] == b'(' {
                            depth += 1;
                            p += 1;
                        } else if bytes[p] == b')' {
                            depth -= 1;
                            p += 1;
                        } else if bytes[p] >= 0x80 {
                            p += utf8_char_len(src, p);
                        } else {
                            p += 1;
                        }
                    }
                    i = p;
                    push_tok(out, TokenKind::Url, start, i - start, 0);
                } else {
                    i = end + 1;
                    push_tok(out, TokenKind::Function, start, i - start, 0);
                }
            } else {
                i = end;
                push_tok(out, TokenKind::Ident, start, i - start, 0);
            }
            continue;
        }

        let step = if b >= 0x80 { utf8_char_len(src, i) } else { 1 };
        let kind = match b {
            b':' => TokenKind::Colon,
            b';' => TokenKind::Semicolon,
            b',' => TokenKind::Comma,
            b'/' => TokenKind::Slash,
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            _ => TokenKind::Delim,
        };
        push_tok(out, kind, i, step, 0);
        i += step;
    }
}

/// Length unit code for relative dimensions deferred until cascade/layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum RelLengthUnit {
    Rem = 0,
    Em = 1,
    Vw = 2,
    Vh = 3,
    Ch = 4,
    Rch = 5,
    Ex = 6,
    Rex = 7,
    Ic = 8,
    Ric = 9,
    Cap = 10,
    Rcap = 11,
    Lh = 12,
    Rlh = 13,
    Vmin = 14,
    Vmax = 15,
    Cqw = 16,
    Cqh = 17,
    Cqi = 18,
    Cqb = 19,
    Cqmin = 20,
    Cqmax = 21,
}

impl RelLengthUnit {
    #[inline(always)]
    pub const fn from_u16(v: u16) -> Self {
        match v {
            0 => Self::Rem,
            1 => Self::Em,
            2 => Self::Vw,
            3 => Self::Vh,
            4 => Self::Ch,
            5 => Self::Rch,
            6 => Self::Ex,
            7 => Self::Rex,
            8 => Self::Ic,
            9 => Self::Ric,
            10 => Self::Cap,
            11 => Self::Rcap,
            12 => Self::Lh,
            13 => Self::Rlh,
            14 => Self::Vmin,
            15 => Self::Vmax,
            16 => Self::Cqw,
            17 => Self::Cqh,
            18 => Self::Cqi,
            19 => Self::Cqb,
            20 => Self::Cqmin,
            _ => Self::Cqmax,
        }
    }

    #[inline]
    pub fn from_str_unit(unit: &str) -> Option<Self> {
        let bytes = unit.as_bytes();
        if bytes.len() < 2 || bytes.len() > 6 {
            return None;
        }
        let mut low = [0u8; 6];
        for (dst, &src) in low.iter_mut().zip(bytes.iter()) {
            if !src.is_ascii() {
                return None;
            }
            *dst = src.to_ascii_lowercase();
        }
        match &low[..bytes.len()] {
            b"rem" => Some(Self::Rem),
            b"em" => Some(Self::Em),
            b"vw" | b"svw" | b"lvw" | b"dvw" => Some(Self::Vw),
            b"vh" | b"svh" | b"lvh" | b"dvh" => Some(Self::Vh),
            b"vmin" | b"svmin" | b"lvmin" | b"dvmin" => Some(Self::Vmin),
            b"vmax" | b"svmax" | b"lvmax" | b"dvmax" => Some(Self::Vmax),
            b"ch" => Some(Self::Ch),
            b"rch" => Some(Self::Rch),
            b"ex" => Some(Self::Ex),
            b"rex" => Some(Self::Rex),
            b"ic" => Some(Self::Ic),
            b"ric" => Some(Self::Ric),
            b"cap" => Some(Self::Cap),
            b"rcap" => Some(Self::Rcap),
            b"lh" => Some(Self::Lh),
            b"rlh" => Some(Self::Rlh),
            b"cqw" => Some(Self::Cqw),
            b"cqh" => Some(Self::Cqh),
            b"cqi" => Some(Self::Cqi),
            b"cqb" => Some(Self::Cqb),
            b"cqmin" => Some(Self::Cqmin),
            b"cqmax" => Some(Self::Cqmax),
            _ => None,
        }
    }

    #[inline(always)]
    pub const fn is_root_font_relative(self) -> bool {
        matches!(
            self,
            Self::Rem | Self::Rch | Self::Rex | Self::Ric | Self::Rcap | Self::Rlh
        )
    }

    #[inline(always)]
    pub const fn is_container_relative(self) -> bool {
        matches!(
            self,
            Self::Cqw | Self::Cqh | Self::Cqi | Self::Cqb | Self::Cqmin | Self::Cqmax
        )
    }
}

/// Zero-allocation stack ASCII lowercasing utility (`None` if `s.len() > N`).
#[inline]
pub(crate) fn ascii_lower_buf<'a, const N: usize>(
    s: &str,
    buf: &'a mut [u8; N],
) -> Option<&'a str> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len > N {
        return None;
    }
    for (dst, &src) in buf.iter_mut().zip(bytes.iter()) {
        *dst = src.to_ascii_lowercase();
    }
    core::str::from_utf8(buf.get(..len)?).ok()
}

/// Splits `s` at the first top-level occurrence of `needle` outside `(...)`, quotes, and escapes.
pub(crate) fn split_once_top_level(s: &str, needle: char) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c == needle && depth == 0 => {
                return Some((s.get(..idx)?, s.get(idx + c.len_utf8()..)?));
            }
            _ => {}
        }
    }
    None
}

#[inline(always)]
fn push_tok(out: &mut Vec<Token>, kind: TokenKind, start: usize, len: usize, unit_len: usize) {
    let start_u32 = u32::try_from(start).unwrap_or(u32::MAX);
    let len_u16 = u16::try_from(len).unwrap_or(u16::MAX);
    let unit_u16 = u16::try_from(unit_len).unwrap_or(u16::MAX);
    out.push(Token {
        kind,
        start: start_u32,
        len: len_u16,
        unit_len: unit_u16,
    });
}
