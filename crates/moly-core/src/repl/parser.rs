//! Recursive-descent parser for Moly OS's Rust-Lite hardware REPL.
//!
//! Supports optional trailing semicolons, `{ ... }` blocks, `let [mut]`,
//! `if/else`, `for i in a..b`, `while`, `loop`, `break`, `spawn("name", { ... })`,
//! and namespaced calls like `gpio::set(8, 1)` or `uart1::send_hex("AA 55")`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::repl::ast::{BinOp, Expr, Stmt, UnOp};
use crate::repl::lexer::{ParseError, SpannedToken, Token};

pub fn parse(tokens: &[SpannedToken]) -> Result<Vec<Stmt>, ParseError> {
    let mut p = Parser { tokens, pos: 0 };
    let mut stmts = Vec::new();
    while !p.is_eof() {
        p.skip_semis();
        if p.is_eof() {
            break;
        }
        stmts.push(p.parse_stmt()?);
        p.skip_semis();
    }
    Ok(stmts)
}

struct Parser<'a> {
    tokens: &'a [SpannedToken],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn is_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn current_line(&self) -> u16 {
        self.tokens
            .get(self.pos)
            .or_else(|| self.tokens.last())
            .map(|t| t.line)
            .unwrap_or(1)
    }

    fn err(&self, msg: &'static str) -> ParseError {
        ParseError::new(self.current_line(), msg)
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|t| &t.token)
    }

    fn peek_at(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.pos + offset).map(|t| &t.token)
    }

    fn advance(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).map(|t| t.token.clone());
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn skip_semis(&mut self) {
        while matches!(self.peek(), Some(Token::Semi)) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, expected: &Token, msg: &'static str) -> Result<(), ParseError> {
        if self.peek() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(msg))
        }
    }

    fn expect_ident(&mut self, msg: &'static str) -> Result<String, ParseError> {
        let line = self.current_line();
        match self.advance() {
            Some(Token::Ident(s)) => Ok(s),
            _ => Err(ParseError::new(line, msg)),
        }
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        self.expect(&Token::LBrace, "expected '{'")?;
        let mut stmts = Vec::new();
        while !self.is_eof() && !matches!(self.peek(), Some(Token::RBrace)) {
            self.skip_semis();
            if matches!(self.peek(), Some(Token::RBrace)) {
                break;
            }
            stmts.push(self.parse_stmt()?);
            self.skip_semis();
        }
        self.expect(&Token::RBrace, "expected '}'")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        match self.peek() {
            Some(Token::Let) => {
                self.pos += 1;
                if matches!(self.peek(), Some(Token::Mut)) {
                    self.pos += 1;
                }
                let name = self.expect_ident("expected variable name after 'let'")?;
                self.expect(&Token::Eq, "expected '=' in let statement")?;
                let expr = self.parse_expr()?;
                Ok(Stmt::Let { name, expr })
            }
            Some(Token::If) => self.parse_if(),
            Some(Token::For) => {
                self.pos += 1;
                let var = self.expect_ident("expected loop variable after 'for'")?;
                self.expect(&Token::In, "expected 'in' in for loop (e.g. for i in 0..5)")?;
                let start = self.parse_expr()?;
                self.expect(&Token::DotDot, "expected '..' range in for loop (e.g. 0..5)")?;
                let end = self.parse_expr()?;
                let body = self.parse_block()?;
                Ok(Stmt::ForRange {
                    var,
                    start,
                    end,
                    body,
                })
            }
            Some(Token::While) => {
                self.pos += 1;
                let cond = self.parse_expr()?;
                let body = self.parse_block()?;
                Ok(Stmt::While { cond, body })
            }
            Some(Token::Loop) => {
                self.pos += 1;
                let body = self.parse_block()?;
                Ok(Stmt::Loop { body })
            }
            Some(Token::Break) => {
                self.pos += 1;
                Ok(Stmt::Break)
            }
            Some(Token::Fn) => {
                self.pos += 1;
                let name = self.expect_ident("expected function name after 'fn'")?;
                self.expect(&Token::LParen, "expected '(' after function name")?;
                let mut params = Vec::new();
                while !self.is_eof() && !matches!(self.peek(), Some(Token::RParen)) {
                    params.push(self.expect_ident("expected parameter name")?);
                    if matches!(self.peek(), Some(Token::Comma)) {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                self.expect(&Token::RParen, "expected ')' after parameter list")?;
                let body = self.parse_block()?;
                Ok(Stmt::FnDef { name, params, body })
            }
            Some(Token::Return) => {
                self.pos += 1;
                if self.is_eof() || matches!(self.peek(), Some(Token::RBrace | Token::Semi)) {
                    Ok(Stmt::Return(None))
                } else {
                    Ok(Stmt::Return(Some(self.parse_expr()?)))
                }
            }
            Some(Token::Try) => {
                self.pos += 1;
                let try_body = self.parse_block()?;
                self.expect(&Token::Catch, "expected 'catch' after 'try { ... }'")?;
                let err_var = match self.peek() {
                    Some(Token::Ident(_)) => Some(self.expect_ident("expected error variable")?),
                    _ => None,
                };
                let catch_body = self.parse_block()?;
                Ok(Stmt::TryCatch {
                    try_body,
                    err_var,
                    catch_body,
                })
            }
            Some(Token::Spawn) => {
                self.pos += 1;
                self.expect(&Token::LParen, "expected '(' after 'spawn'")?;
                let name = self.parse_expr()?;
                self.expect(&Token::Comma, "expected ',' between task name and { block }")?;
                let body = self.parse_block()?;
                self.expect(&Token::RParen, "expected ')' after spawn block")?;
                Ok(Stmt::Spawn { name, body })
            }
            Some(Token::Ident(_))
                if matches!(
                    self.peek_at(1),
                    Some(Token::Eq | Token::PlusEq | Token::MinusEq)
                ) =>
            {
                let name = self.expect_ident("expected variable name")?;
                let op = self.advance();
                let rhs = self.parse_expr()?;
                let expr = match op {
                    Some(Token::PlusEq) => Expr::Binary {
                        op: BinOp::Add,
                        lhs: Box::new(Expr::Var(name.clone())),
                        rhs: Box::new(rhs),
                    },
                    Some(Token::MinusEq) => Expr::Binary {
                        op: BinOp::Sub,
                        lhs: Box::new(Expr::Var(name.clone())),
                        rhs: Box::new(rhs),
                    },
                    _ => rhs,
                };
                Ok(Stmt::Assign { name, expr })
            }
            _ => Ok(Stmt::Expr(self.parse_expr()?)),
        }
    }

    fn parse_if(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&Token::If, "expected 'if'")?;
        let cond = self.parse_expr()?;
        let then_body = self.parse_block()?;
        let else_body = if matches!(self.peek(), Some(Token::Else)) {
            self.pos += 1;
            if matches!(self.peek(), Some(Token::If)) {
                alloc::vec![self.parse_if()?]
            } else {
                self.parse_block()?
            }
        } else {
            Vec::new()
        };
        Ok(Stmt::If {
            cond,
            then_body,
            else_body,
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some(Token::OrOr)) {
            self.pos += 1;
            let rhs = self.parse_and()?;
            lhs = Expr::Binary {
                op: BinOp::Or,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_cmp()?;
        while matches!(self.peek(), Some(Token::AndAnd)) {
            self.pos += 1;
            let rhs = self.parse_cmp()?;
            lhs = Expr::Binary {
                op: BinOp::And,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_bitor()?;
        loop {
            let op = match self.peek() {
                Some(Token::EqEq) => BinOp::Eq,
                Some(Token::BangEq) => BinOp::Ne,
                Some(Token::Lt) => BinOp::Lt,
                Some(Token::Le) => BinOp::Le,
                Some(Token::Gt) => BinOp::Gt,
                Some(Token::Ge) => BinOp::Ge,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_bitor()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_bitor(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_bitxor()?;
        while matches!(self.peek(), Some(Token::Pipe)) {
            self.pos += 1;
            let rhs = self.parse_bitxor()?;
            lhs = Expr::Binary {
                op: BinOp::BitOr,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_bitand()?;
        while matches!(self.peek(), Some(Token::Caret)) {
            self.pos += 1;
            let rhs = self.parse_bitand()?;
            lhs = Expr::Binary {
                op: BinOp::BitXor,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_bitand(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_shift()?;
        while matches!(self.peek(), Some(Token::Amp)) {
            self.pos += 1;
            let rhs = self.parse_shift()?;
            lhs = Expr::Binary {
                op: BinOp::BitAnd,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Some(Token::Shl) => BinOp::Shl,
                Some(Token::Shr) => BinOp::Shr,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_add()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                Some(Token::Percent) => BinOp::Mod,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        match self.peek() {
            Some(Token::Minus) => {
                self.pos += 1;
                Ok(Expr::Unary {
                    op: UnOp::Neg,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            Some(Token::Bang) => {
                self.pos += 1;
                Ok(Expr::Unary {
                    op: UnOp::Not,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            Some(Token::Tilde) => {
                self.pos += 1;
                Ok(Expr::Unary {
                    op: UnOp::BitNot,
                    expr: Box::new(self.parse_unary()?),
                })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_call_args(&mut self) -> Result<Vec<Expr>, ParseError> {
        self.expect(&Token::LParen, "expected '('")?;
        let mut args = Vec::new();
        while !self.is_eof() && !matches!(self.peek(), Some(Token::RParen)) {
            // Allow bare `in` keyword inside call args for `gpio::mode(pin, in)`
            if matches!(self.peek(), Some(Token::In)) {
                self.pos += 1;
                args.push(Expr::Str(String::from("in")));
            } else {
                args.push(self.parse_expr()?);
            }
            if matches!(self.peek(), Some(Token::Comma)) {
                self.pos += 1;
            } else {
                break;
            }
        }
        self.expect(&Token::RParen, "expected ')'")?;
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let line = self.current_line();
        match self.advance() {
            Some(Token::Int(n)) => Ok(Expr::Int(n)),
            Some(Token::True) => Ok(Expr::Bool(true)),
            Some(Token::False) => Ok(Expr::Bool(false)),
            Some(Token::Str(s)) => Ok(Expr::Str(s)),
            Some(Token::LParen) => {
                let e = self.parse_expr()?;
                self.expect(&Token::RParen, "expected ')'")?;
                Ok(e)
            }
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::ColonColon)) {
                    self.pos += 1;
                    let func = self.expect_ident("expected function name after '::'")?;
                    let args = self.parse_call_args()?;
                    Ok(Expr::Call {
                        namespace: Some(name),
                        func,
                        args,
                    })
                } else if matches!(self.peek(), Some(Token::LParen)) {
                    let args = self.parse_call_args()?;
                    Ok(Expr::Call {
                        namespace: None,
                        func: name,
                        args,
                    })
                } else {
                    Ok(Expr::Var(name))
                }
            }
            _ => Err(ParseError::new(line, "expected expression")),
        }
    }
}
