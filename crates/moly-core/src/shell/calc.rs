//! Pure `no_std`, FPU-free recursive-descent arithmetic evaluator for `calc`.

use alloc::format;
use alloc::string::String;

const SCALE: i128 = 1_000_000;

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Result<i128, &'static str> {
        let mut lhs = self.parse_term()?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    let rhs = self.parse_term()?;
                    lhs = lhs.checked_add(rhs).ok_or("numeric overflow")?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    let rhs = self.parse_term()?;
                    lhs = lhs.checked_sub(rhs).ok_or("numeric overflow")?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_term(&mut self) -> Result<i128, &'static str> {
        let mut lhs = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    lhs = lhs.checked_mul(rhs).ok_or("numeric overflow")? / SCALE;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0 {
                        return Err("division by zero");
                    }
                    lhs = lhs.checked_mul(SCALE).ok_or("numeric overflow")? / rhs;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0 {
                        return Err("modulo by zero");
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<i128, &'static str> {
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                let v = self.parse_unary()?;
                v.checked_neg().ok_or("numeric overflow")
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<i128, &'static str> {
        match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                let val = self.parse_expr()?;
                if self.peek() != Some(b')') {
                    return Err("missing closing ')'");
                }
                self.pos += 1;
                Ok(val)
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => self.parse_number(),
            Some(_) => Err("unexpected token"),
            None => Err("unexpected end of expression"),
        }
    }

    fn parse_number(&mut self) -> Result<i128, &'static str> {
        self.skip_ws();
        let mut int_part: i128 = 0;
        let mut frac_part: i128 = 0;
        let mut frac_scale: i128 = SCALE;
        let mut saw_digit = false;

        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            saw_digit = true;
            let d = (self.bytes[self.pos] - b'0') as i128;
            int_part = int_part
                .checked_mul(10)
                .and_then(|v| v.checked_add(d))
                .ok_or("number too large")?;
            self.pos += 1;
        }

        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                saw_digit = true;
                let d = (self.bytes[self.pos] - b'0') as i128;
                if frac_scale >= 10 {
                    frac_scale /= 10;
                    frac_part += d * frac_scale;
                }
                self.pos += 1;
            }
        }

        if !saw_digit {
            return Err("invalid number");
        }

        int_part
            .checked_mul(SCALE)
            .and_then(|v| v.checked_add(frac_part))
            .ok_or("number too large")
    }
}

pub fn eval(expr: &str) -> Result<String, &'static str> {
    let mut parser = Parser::new(expr);
    let val = parser.parse_expr()?;
    if parser.peek().is_some() {
        return Err("unexpected trailing characters");
    }
    let neg = val < 0;
    let abs = if neg { val.wrapping_neg() as u128 } else { val as u128 };
    let whole = abs / (SCALE as u128);
    let frac = abs % (SCALE as u128);
    let sign = if neg { "-" } else { "" };
    if frac == 0 {
        Ok(format!("{}{}", sign, whole))
    } else {
        let mut frac_str = format!("{:06}", frac);
        while frac_str.ends_with('0') {
            frac_str.pop();
        }
        Ok(format!("{}{}.{}", sign, whole, frac_str))
    }
}
