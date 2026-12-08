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

#[inline(always)]
pub(crate) fn advance_escape(src: &str, bytes: &[u8], i: usize) -> usize {
    if i + 1 >= bytes.len() {
        return bytes.len();
    }
    let ch_len = src
        .get(i + 1..)
        .and_then(|s| s.chars().next())
        .map_or(1, char::len_utf8);
    i + 1 + ch_len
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
