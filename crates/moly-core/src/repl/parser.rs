//! Hybrid statement + flat Pratt (precedence-climbing) expression parser for
//! Moly OS's Rust-Lite hardware REPL, bounded to `MAX_PARSE_DEPTH` (32) levels.
//!
//! Supports optional trailing semicolons, `{ ... }` blocks, `let [mut]`,
//! `if/else`, `for i in a..b`, `while`, `loop`, `break`, `spawn("name", { ... })`,
//! and namespaced calls like `gpio::set(8, 1)` or `uart1::send_hex("AA 55")`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::repl::ast::{BinOp, Expr, Stmt, UnOp};
use crate::repl::lexer::{ParseError, SpannedToken, Token};

const MAX_PARSE_DEPTH: u8 = 32;

pub fn parse(tokens: &[SpannedToken]) -> Result<Vec<Stmt>, ParseError> {
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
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
    depth: u8,
}

impl<'a> Parser<'a> {
    fn enter_nested(&mut self) -> Result<(), ParseError> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.err("maximum syntax nesting depth (32) exceeded"));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave_nested(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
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
        self.enter_nested()?;
        let res = (|| {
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
        })();
        self.leave_nested();
        res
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

    /// Flat Pratt / precedence-climbing expression parser (O(1) stack across all 9
    /// binary operator levels instead of 11 deep recursive-descent frames per `(`).
    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        self.parse_expr_bp(1)
    }

    fn peek_binop(&self) -> Option<(BinOp, u8)> {
        match self.peek()? {
            Token::OrOr => Some((BinOp::Or, 1)),
            Token::AndAnd => Some((BinOp::And, 2)),
            Token::EqEq => Some((BinOp::Eq, 3)),
            Token::BangEq => Some((BinOp::Ne, 3)),
            Token::Lt => Some((BinOp::Lt, 3)),
            Token::Le => Some((BinOp::Le, 3)),
            Token::Gt => Some((BinOp::Gt, 3)),
            Token::Ge => Some((BinOp::Ge, 3)),
            Token::Pipe => Some((BinOp::BitOr, 4)),
            Token::Caret => Some((BinOp::BitXor, 5)),
            Token::Amp => Some((BinOp::BitAnd, 6)),
            Token::Shl => Some((BinOp::Shl, 7)),
            Token::Shr => Some((BinOp::Shr, 7)),
            Token::Plus => Some((BinOp::Add, 8)),
            Token::Minus => Some((BinOp::Sub, 8)),
            Token::Star => Some((BinOp::Mul, 9)),
            Token::Slash => Some((BinOp::Div, 9)),
            Token::Percent => Some((BinOp::Mod, 9)),
            _ => None,
        }
    }

    fn parse_expr_bp(&mut self, min_bp: u8) -> Result<Expr, ParseError> {
        self.enter_nested()?;
        let res = (|| {
            let mut lhs = self.parse_unary()?;
            while let Some((op, prec)) = self.peek_binop() {
                if prec < min_bp {
                    break;
                }
                self.pos += 1;
                let rhs = self.parse_expr_bp(prec + 1)?;
                lhs = Expr::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            }
            Ok(lhs)
        })();
        self.leave_nested();
        res
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let mut ops: [UnOp; 8] = [UnOp::Neg; 8];
        let mut count = 0usize;
        loop {
            let op = match self.peek() {
                Some(Token::Minus) => UnOp::Neg,
                Some(Token::Bang) => UnOp::Not,
                Some(Token::Tilde) => UnOp::BitNot,
                _ => break,
            };
            if count >= ops.len() {
                return Err(self.err("too many chained unary operators"));
            }
            ops[count] = op;
            count += 1;
            self.pos += 1;
        }
        let mut expr = self.parse_primary()?;
        for i in (0..count).rev() {
            expr = Expr::Unary {
                op: ops[i],
                expr: Box::new(expr),
            };
        }
        Ok(expr)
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
