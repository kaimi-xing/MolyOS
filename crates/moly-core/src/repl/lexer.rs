//! Minimal lexer for Moly OS's Rust-Lite hardware REPL (with 1-based line tracking).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError {
    pub line: u16,
    pub msg: &'static str,
}

impl ParseError {
    #[inline]
    pub const fn new(line: u16, msg: &'static str) -> Self {
        Self { line, msg }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.msg)
        } else {
            write!(f, "{}", self.msg)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpannedToken {
    pub token: Token,
    pub line: u16,
}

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
    PlusEq,     // +=
    MinusEq,    // -=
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

pub fn tokenize(input: &str) -> Result<Vec<SpannedToken>, ParseError> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut line: u16 = 1;
    let mut out = Vec::new();

    while i < bytes.len() {
        let c = bytes[i];

        if c.is_ascii_whitespace() {
            if c == b'\n' {
                line = line.saturating_add(1);
            }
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

        let tok_line = line;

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
                if ch == b'\n' {
                    line = line.saturating_add(1);
                }
                if ch == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err(ParseError::new(tok_line, "unterminated escape sequence"));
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
                                return Err(ParseError::new(tok_line, "invalid \\xHH escape"));
                            }
                            let hi = hex_val(bytes[i + 1])
                                .ok_or(ParseError::new(tok_line, "invalid \\xHH escape"))?;
                            let lo = hex_val(bytes[i + 2])
                                .ok_or(ParseError::new(tok_line, "invalid \\xHH escape"))?;
                            s.push(((hi << 4) | lo) as char);
                            i += 3;
                        }
                        _ => {
                            if let Some(esc_ch) = input[i..].chars().next() {
                                s.push('\\');
                                s.push(esc_ch);
                                i += esc_ch.len_utf8();
                            } else {
                                return Err(ParseError::new(tok_line, "unterminated escape sequence"));
                            }
                        }
                    }
                } else if ch < 0x80 {
                    s.push(ch as char);
                    i += 1;
                } else {
                    // Preserve multi-byte UTF-8 characters (Chinese, Japanese, emoji, etc.)
                    let utf8_ch = input[i..]
                        .chars()
                        .next()
                        .ok_or(ParseError::new(tok_line, "invalid UTF-8 in string"))?;
                    s.push(utf8_ch);
                    i += utf8_ch.len_utf8();
                }
            }
            if !closed {
                return Err(ParseError::new(tok_line, "unterminated string literal"));
            }
            out.push(SpannedToken {
                token: Token::Str(s),
                line: tok_line,
            });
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
                            .ok_or(ParseError::new(tok_line, "integer literal overflow"))?;
                        digits += 1;
                        i += 1;
                    }
                    None => break,
                }
            }
            if digits == 0 {
                return Err(ParseError::new(tok_line, "invalid integer literal"));
            }
            out.push(SpannedToken {
                token: Token::Int(val),
                line: tok_line,
            });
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
            out.push(SpannedToken {
                token: tok,
                line: tok_line,
            });
            continue;
        }

        // Two-character & single-character operators
        let next = bytes.get(i + 1).copied();
        let (tok, step) = match (c, next) {
            (b':', Some(b':')) => (Token::ColonColon, 2),
            (b'.', Some(b'.')) => (Token::DotDot, 2),
            (b'=', Some(b'=')) => (Token::EqEq, 2),
            (b'+', Some(b'=')) => (Token::PlusEq, 2),
            (b'-', Some(b'=')) => (Token::MinusEq, 2),
            (b'!', Some(b'=')) => (Token::BangEq, 2),
            (b'<', Some(b'<')) => (Token::Shl, 2),
            (b'>', Some(b'>')) => (Token::Shr, 2),
            (b'<', Some(b'=')) => (Token::Le, 2),
            (b'>', Some(b'=')) => (Token::Ge, 2),
            (b'&', Some(b'&')) => (Token::AndAnd, 2),
            (b'|', Some(b'|')) => (Token::OrOr, 2),
            (b'&', _) => (Token::Amp, 1),
            (b'|', _) => (Token::Pipe, 1),
            (b'^', _) => (Token::Caret, 1),
            (b'~', _) => (Token::Tilde, 1),
            (b'(', _) => (Token::LParen, 1),
            (b')', _) => (Token::RParen, 1),
            (b'{', _) => (Token::LBrace, 1),
            (b'}', _) => (Token::RBrace, 1),
            (b',', _) => (Token::Comma, 1),
            (b';', _) => (Token::Semi, 1),
            (b'=', _) => (Token::Eq, 1),
            (b'!', _) => (Token::Bang, 1),
            (b'<', _) => (Token::Lt, 1),
            (b'>', _) => (Token::Gt, 1),
            (b'+', _) => (Token::Plus, 1),
            (b'-', _) => (Token::Minus, 1),
            (b'*', _) => (Token::Star, 1),
            (b'/', _) => (Token::Slash, 1),
            (b'%', _) => (Token::Percent, 1),
            _ => return Err(ParseError::new(tok_line, "unexpected character")),
        };
        out.push(SpannedToken {
            token: tok,
            line: tok_line,
        });
        i += step;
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
