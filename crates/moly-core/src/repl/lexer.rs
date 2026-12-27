//! Minimal lexer for Moly OS's Rust-Lite hardware REPL.

use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    // Keywords
    Let,
    Mut,
    If,
    Else,
    For,
    In,
    While,
    Loop,
    Break,
    Fn,
    Return,
    Try,
    Catch,
    Spawn,
    True,
    False,

    // Literals & identifiers
    Ident(String),
    Int(i64),
    Str(String),

    // Punctuation & operators
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Semi,
    ColonColon, // ::
    DotDot,     // ..

    Eq,         // =
    EqEq,       // ==
    Bang,       // !
    BangEq,     // !=
    Lt,         // <
    Le,         // <=
    Gt,         // >
    Ge,         // >=
    AndAnd,     // &&
    OrOr,       // ||
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,        // &
    Pipe,       // |
    Caret,      // ^
    Tilde,      // ~
    Shl,        // <<
    Shr,        // >>
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, &'static str> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < bytes.len() {
        let c = bytes[i];

        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment: `// ...` or `# ...`
        if (c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/') || c == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // String literal with \r \n \t \\ \" \xHH escapes (UTF-8 clean)
        if c == b'"' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let ch = bytes[i];
                if ch == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                if ch == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err("unterminated escape sequence");
                    }
                    match bytes[i] {
                        b'n' => {
                            s.push('\n');
                            i += 1;
                        }
                        b'r' => {
                            s.push('\r');
                            i += 1;
                        }
                        b't' => {
                            s.push('\t');
                            i += 1;
                        }
                        b'\\' => {
                            s.push('\\');
                            i += 1;
                        }
                        b'"' => {
                            s.push('"');
                            i += 1;
                        }
                        b'x' => {
                            if i + 2 >= bytes.len() {
                                return Err("invalid \\xHH escape");
                            }
                            let hi = hex_val(bytes[i + 1]).ok_or("invalid \\xHH escape")?;
                            let lo = hex_val(bytes[i + 2]).ok_or("invalid \\xHH escape")?;
                            s.push(((hi << 4) | lo) as char);
                            i += 3;
                        }
                        _ => {
                            if let Some(esc_ch) = input[i..].chars().next() {
                                s.push('\\');
                                s.push(esc_ch);
                                i += esc_ch.len_utf8();
                            } else {
                                return Err("unterminated escape sequence");
                            }
                        }
                    }
                } else if ch < 0x80 {
                    s.push(ch as char);
                    i += 1;
                } else {
                    // Preserve multi-byte UTF-8 characters (Chinese, Japanese, emoji, etc.)
                    let utf8_ch = input[i..].chars().next().ok_or("invalid UTF-8 in string")?;
                    s.push(utf8_ch);
                    i += utf8_ch.len_utf8();
                }
            }
            if !closed {
                return Err("unterminated string literal");
            }
            out.push(Token::Str(s));
            continue;
        }

        // Integer literal (decimal, 0x hex, 0b binary, with optional `_`)
        if c.is_ascii_digit() {
            let mut radix = 10i64;
            if c == b'0' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'x' || bytes[i + 1] == b'X' {
                    radix = 16;
                    i += 2;
                } else if bytes[i + 1] == b'b' || bytes[i + 1] == b'B' {
                    radix = 2;
                    i += 2;
                }
            }
            let mut val: i64 = 0;
            let mut digits = 0usize;
            while i < bytes.len() {
                let ch = bytes[i];
                if ch == b'_' {
                    i += 1;
                    continue;
                }
                let d = match radix {
                    16 => hex_val(ch),
                    2 => match ch {
                        b'0' => Some(0),
                        b'1' => Some(1),
                        _ => None,
                    },
                    _ => {
                        if ch.is_ascii_digit() {
                            Some(ch - b'0')
                        } else {
                            None
                        }
                    }
                };
                match d {
                    Some(n) => {
                        val = val
                            .checked_mul(radix)
                            .and_then(|v| v.checked_add(n as i64))
                            .ok_or("integer literal overflow")?;
                        digits += 1;
                        i += 1;
                    }
                    None => break,
                }
            }
            if digits == 0 {
                return Err("invalid integer literal");
            }
            out.push(Token::Int(val));
            continue;
        }

        // Identifiers & keywords
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &input[start..i];
            let tok = match word {
                "let" => Token::Let,
                "mut" => Token::Mut,
                "if" => Token::If,
                "else" => Token::Else,
                "for" => Token::For,
                "in" => Token::In,
                "while" => Token::While,
                "loop" => Token::Loop,
                "break" => Token::Break,
                "fn" => Token::Fn,
                "return" => Token::Return,
                "try" => Token::Try,
                "catch" => Token::Catch,
                "spawn" => Token::Spawn,
                "true" => Token::True,
                "false" => Token::False,
                _ => Token::Ident(String::from(word)),
            };
            out.push(tok);
            continue;
        }

        // Two-character operators
        let next = bytes.get(i + 1).copied();
        match (c, next) {
            (b':', Some(b':')) => {
                out.push(Token::ColonColon);
                i += 2;
            }
            (b'.', Some(b'.')) => {
                out.push(Token::DotDot);
                i += 2;
            }
            (b'=', Some(b'=')) => {
                out.push(Token::EqEq);
                i += 2;
            }
            (b'!', Some(b'=')) => {
                out.push(Token::BangEq);
                i += 2;
            }
            (b'<', Some(b'<')) => {
                out.push(Token::Shl);
                i += 2;
            }
            (b'>', Some(b'>')) => {
                out.push(Token::Shr);
                i += 2;
            }
            (b'<', Some(b'=')) => {
                out.push(Token::Le);
                i += 2;
            }
            (b'>', Some(b'=')) => {
                out.push(Token::Ge);
                i += 2;
            }
            (b'&', Some(b'&')) => {
                out.push(Token::AndAnd);
                i += 2;
            }
            (b'|', Some(b'|')) => {
                out.push(Token::OrOr);
                i += 2;
            }
            (b'&', _) => {
                out.push(Token::Amp);
                i += 1;
            }
            (b'|', _) => {
                out.push(Token::Pipe);
                i += 1;
            }
            (b'^', _) => {
                out.push(Token::Caret);
                i += 1;
            }
            (b'~', _) => {
                out.push(Token::Tilde);
                i += 1;
            }
            (b'(', _) => {
                out.push(Token::LParen);
                i += 1;
            }
            (b')', _) => {
                out.push(Token::RParen);
                i += 1;
            }
            (b'{', _) => {
                out.push(Token::LBrace);
                i += 1;
            }
            (b'}', _) => {
                out.push(Token::RBrace);
                i += 1;
            }
            (b',', _) => {
                out.push(Token::Comma);
                i += 1;
            }
            (b';', _) => {
                out.push(Token::Semi);
                i += 1;
            }
            (b'=', _) => {
                out.push(Token::Eq);
                i += 1;
            }
            (b'!', _) => {
                out.push(Token::Bang);
                i += 1;
            }
            (b'<', _) => {
                out.push(Token::Lt);
                i += 1;
            }
            (b'>', _) => {
                out.push(Token::Gt);
                i += 1;
            }
            (b'+', _) => {
                out.push(Token::Plus);
                i += 1;
            }
            (b'-', _) => {
                out.push(Token::Minus);
                i += 1;
            }
            (b'*', _) => {
                out.push(Token::Star);
                i += 1;
            }
            (b'/', _) => {
                out.push(Token::Slash);
                i += 1;
            }
            (b'%', _) => {
                out.push(Token::Percent);
                i += 1;
            }
            _ => return Err("unexpected character"),
        }
    }

    Ok(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
