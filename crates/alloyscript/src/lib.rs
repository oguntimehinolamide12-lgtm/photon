//! AlloyScript — our own programming language.
//!
//! Bootstrap strategy (the same one Rust, Go and C# used): the first
//! compiler/interpreter is written in the host language (Rust). Once the
//! language is strong enough on its own terms, it becomes self-hosting.
//! Photon itself is written in Rust; AlloyScript writes Photon *apps*,
//! plugins and workflows from day one, and grows toward writing Photon.
//!
//! v0 surface: integers, strings (escapes + `${}` interpolation),
//! booleans, arrays, `let`/assignment, functions with closures and
//! recursion, `if`/`else`, `while`, `for`, `break`/`continue`, `&&`/`||`,
//! `import "path.as";`, and a small stdlib (`print`, `len`, `type`,
//! string/array/math helpers). Tree-walking interpreter, zero
//! dependencies, fuel + depth limited. See SPEC.md (frozen semantics).

pub mod format;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::rc::Rc;

// ───────────────────────────── Tokens ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Illegal(char),
    Eof,
    Ident(String),
    Int(i64),
    Str(String),
    Assign,
    Plus,
    Minus,
    Bang,
    Asterisk,
    Slash,
    Percent,
    Lt,
    Gt,
    LtEq,
    GtEq,
    EqEq,
    NotEq,
    Comma,
    Semicolon,
    Dot,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Function,
    Let,
    If,
    Else,
    Return,
    While,
    For,
    In,
    Break,
    Continue,
    Import,
    Try,
    Catch,
    AndAnd,
    OrOr,
    PipeGt,
    DotDot,
    DotDotEq,
    True,
    False,
}

fn lookup_ident(ident: &str) -> Token {
    match ident {
        "fn" => Token::Function,
        "let" => Token::Let,
        "if" => Token::If,
        "else" => Token::Else,
        "return" => Token::Return,
        "while" => Token::While,
        "for" => Token::For,
        "in" => Token::In,
        "break" => Token::Break,
        "continue" => Token::Continue,
        "import" => Token::Import,
        "try" => Token::Try,
        "catch" => Token::Catch,
        "true" => Token::True,
        "false" => Token::False,
        _ => Token::Ident(ident.to_string()),
    }
}

// ───────────────────────────── Lexer ─────────────────────────────

pub struct Lexer {
    input: Vec<char>,
    pos: usize,
    ch: char,
    line: usize,
    col: usize,
    tok_line: usize,
    tok_col: usize,
}

impl Lexer {
    pub fn new(input: &str) -> Self {
        let mut lexer = Lexer {
            input: input.chars().collect(),
            pos: 0,
            ch: '\0',
            line: 1,
            col: 0,
            tok_line: 1,
            tok_col: 1,
        };
        lexer.read_char();
        lexer
    }

    /// (line, col) of the most recently produced token, 1-based.
    pub fn token_span(&self) -> (usize, usize) {
        (self.tok_line, self.tok_col)
    }

    fn read_char(&mut self) {
        if self.ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        self.ch = if self.pos >= self.input.len() {
            '\0'
        } else {
            self.input[self.pos]
        };
        self.pos += 1;
    }

    fn peek_char(&self) -> char {
        if self.pos >= self.input.len() {
            '\0'
        } else {
            self.input[self.pos]
        }
    }

    pub fn next_token(&mut self) -> Token {
        self.skip_whitespace_and_comments();
        self.tok_line = self.line;
        self.tok_col = self.col;
        let tok = match self.ch {
            '=' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::EqEq
                } else {
                    Token::Assign
                }
            }
            '+' => Token::Plus,
            '-' => Token::Minus,
            '!' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::NotEq
                } else {
                    Token::Bang
                }
            }
            '*' => Token::Asterisk,
            '/' => Token::Slash,
            '%' => Token::Percent,
            '<' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::LtEq
                } else {
                    Token::Lt
                }
            }
            '>' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::GtEq
                } else {
                    Token::Gt
                }
            }
            ',' => Token::Comma,
            ';' => Token::Semicolon,
            '.' => {
                if self.peek_char() == '.' {
                    self.read_char();
                    if self.peek_char() == '=' {
                        self.read_char();
                        Token::DotDotEq
                    } else {
                        Token::DotDot
                    }
                } else {
                    Token::Dot
                }
            }
            '(' => Token::LParen,
            ')' => Token::RParen,
            '{' => Token::LBrace,
            '}' => Token::RBrace,
            '[' => Token::LBracket,
            ']' => Token::RBracket,
            '&' => {
                if self.peek_char() == '&' {
                    self.read_char();
                    Token::AndAnd
                } else {
                    Token::Illegal('&')
                }
            }
            '|' => {
                if self.peek_char() == '|' {
                    self.read_char();
                    Token::OrOr
                } else if self.peek_char() == '>' {
                    self.read_char();
                    Token::PipeGt
                } else {
                    Token::Illegal('|')
                }
            }
            '"' => Token::Str(self.read_string()),
            '\0' => Token::Eof,
            c if is_letter(c) => return lookup_ident(&self.read_identifier()),
            c if c.is_ascii_digit() => return Token::Int(self.read_number()),
            c => Token::Illegal(c),
        };
        self.read_char();
        tok
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            while self.ch.is_whitespace() {
                self.read_char();
            }
            if self.ch == '/' && self.peek_char() == '/' {
                while self.ch != '\n' && self.ch != '\0' {
                    self.read_char();
                }
            } else {
                break;
            }
        }
    }

    fn read_identifier(&mut self) -> String {
        let start = self.pos - 1;
        while is_letter(self.ch) || self.ch.is_ascii_digit() {
            self.read_char();
        }
        self.input[start..self.pos - 1].iter().collect()
    }

    fn read_number(&mut self) -> i64 {
        let start = self.pos - 1;
        while self.ch.is_ascii_digit() {
            self.read_char();
        }
        let text: String = self.input[start..self.pos - 1].iter().collect();
        text.parse().unwrap_or(0)
    }

    fn read_string(&mut self) -> String {
        // self.ch is the opening quote.
        self.read_char();
        let mut out = String::new();
        loop {
            match self.ch {
                '"' | '\0' => break,
                '\\' => {
                    self.read_char();
                    match self.ch {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        '\\' => out.push('\\'),
                        '"' => out.push('"'),
                        // Escaped dollar: sentinel so interpolation
                        // parsing can tell it from a real `${`.
                        '$' => out.push('\u{1}'),
                        other => out.push(other),
                    }
                    self.read_char();
                }
                c => {
                    out.push(c);
                    self.read_char();
                }
            }
        }
        out
    }
}

fn is_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

// ───────────────────────────── AST ─────────────────────────────

#[derive(Debug, Clone)]
pub enum Expr {
    Int(i64),
    Str(String),
    Bool(bool),
    Ident(String),
    Prefix(String, Box<Expr>),
    Infix(Box<Expr>, String, Box<Expr>),
    If {
        cond: Box<Expr>,
        consequence: Vec<Stmt>,
        alternative: Option<Vec<Stmt>>,
    },
    Fn {
        params: Vec<String>,
        body: Vec<Stmt>,
    },
    Call {
        function: Box<Expr>,
        args: Vec<Expr>,
    },
    Array(Vec<Expr>),
    Index {
        left: Box<Expr>,
        index: Box<Expr>,
    },
    Assign {
        name: String,
        value: Box<Expr>,
    },
    IndexAssign {
        target: Box<Expr>,
        index: Box<Expr>,
        value: Box<Expr>,
    },
    Interpolated(Vec<Expr>),
    Range {
        start: Box<Expr>,
        end: Box<Expr>,
        inclusive: bool,
    },
    Member {
        object: Box<Expr>,
        name: String,
    },
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        value: Expr,
        span: (usize, usize),
    },
    Return {
        value: Expr,
        span: (usize, usize),
    },
    Expr {
        value: Expr,
        span: (usize, usize),
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        span: (usize, usize),
    },
    For {
        name: String,
        iterable: Expr,
        body: Vec<Stmt>,
        span: (usize, usize),
    },
    Break {
        span: (usize, usize),
    },
    Continue {
        span: (usize, usize),
    },
    Import {
        path: String,
        alias: Option<String>,
        span: (usize, usize),
    },
    Try {
        body: Vec<Stmt>,
        catch_name: String,
        catch_body: Vec<Stmt>,
        span: (usize, usize),
    },
}

impl Stmt {
    pub fn span(&self) -> (usize, usize) {
        match self {
            Stmt::Let { span, .. }
            | Stmt::Return { span, .. }
            | Stmt::Expr { span, .. }
            | Stmt::While { span, .. }
            | Stmt::For { span, .. }
            | Stmt::Break { span }
            | Stmt::Continue { span }
            | Stmt::Import { span, .. }
            | Stmt::Try { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Program {
    pub stmts: Vec<Stmt>,
}

// ───────────────────────────── Parser ─────────────────────────────

#[derive(PartialEq, PartialOrd, Clone, Copy)]
enum Prec {
    Lowest,
    Assign,
    Pipe,
    Or,
    And,
    Equals,
    LessGreater,
    Sum,
    Product,
    Range,
    Prefix,
    Call,
}

fn token_prec(tok: &Token) -> Prec {
    match tok {
        Token::Assign => Prec::Assign,
        Token::PipeGt => Prec::Pipe,
        Token::OrOr => Prec::Or,
        Token::AndAnd => Prec::And,
        Token::EqEq | Token::NotEq => Prec::Equals,
        Token::Lt | Token::Gt | Token::LtEq | Token::GtEq => Prec::LessGreater,
        Token::Plus | Token::Minus => Prec::Sum,
        Token::Asterisk | Token::Slash | Token::Percent => Prec::Product,
        Token::DotDot | Token::DotDotEq => Prec::Range,
        Token::LParen | Token::LBracket | Token::Dot => Prec::Call,
        _ => Prec::Lowest,
    }
}

pub struct Parser {
    lexer: Lexer,
    cur: Token,
    peek: Token,
    cur_span: (usize, usize),
    peek_span: (usize, usize),
}

impl Parser {
    pub fn new(mut lexer: Lexer) -> Self {
        let cur = lexer.next_token();
        let cur_span = lexer.token_span();
        let peek = lexer.next_token();
        let peek_span = lexer.token_span();
        Parser {
            lexer,
            cur,
            peek,
            cur_span,
            peek_span,
        }
    }

    fn next_token(&mut self) {
        self.cur = self.peek.clone();
        self.cur_span = self.peek_span;
        self.peek = self.lexer.next_token();
        self.peek_span = self.lexer.token_span();
    }

    fn spanned(&self, err: String) -> String {
        // "expected …" errors point at the offending peek token; other
        // errors point at the current token.
        let (line, col) = if err.starts_with("expected") {
            self.peek_span
        } else {
            self.cur_span
        };
        format!("{} (line {}:{})", err, line, col)
    }

    pub fn parse_program(&mut self) -> Result<Program, String> {
        let mut stmts = Vec::new();
        while self.cur != Token::Eof {
            match self.parse_statement() {
                Ok(stmt) => stmts.push(stmt),
                Err(e) => return Err(self.spanned(e)),
            }
            self.next_token();
        }
        Ok(Program { stmts })
    }

    fn parse_statement(&mut self) -> Result<Stmt, String> {
        let span = self.cur_span;
        match self.cur {
            Token::Let => self.parse_let(span),
            Token::While => self.parse_while(span),
            Token::For => self.parse_for(span),
            Token::Break => {
                if self.peek == Token::Semicolon {
                    self.next_token();
                }
                Ok(Stmt::Break { span })
            }
            Token::Continue => {
                if self.peek == Token::Semicolon {
                    self.next_token();
                }
                Ok(Stmt::Continue { span })
            }
            Token::Import => self.parse_import(span),
            Token::Try => self.parse_try(span),
            Token::Return => {
                self.next_token();
                let value = self.parse_expression(Prec::Lowest)?;
                if self.peek == Token::Semicolon {
                    self.next_token();
                }
                Ok(Stmt::Return { value, span })
            }
            _ => {
                let expr = self.parse_expression(Prec::Lowest)?;
                if self.peek == Token::Semicolon {
                    self.next_token();
                }
                Ok(Stmt::Expr { value: expr, span })
            }
        }
    }

    fn expect_peek(&mut self, tok: &Token, what: &str) -> Result<(), String> {
        if &self.peek == tok {
            self.next_token();
            Ok(())
        } else {
            Err(format!("expected {} {:?}, got {:?}", what, tok, self.peek))
        }
    }

    fn parse_while(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        // cur is `while`
        self.expect_peek(&Token::LParen, "(")?;
        self.next_token();
        let cond = self.parse_expression(Prec::Lowest)?;
        self.expect_peek(&Token::RParen, ")")?;
        self.expect_peek(&Token::LBrace, "{")?;
        let body = self.parse_block()?;
        if self.peek == Token::Semicolon {
            self.next_token();
        }
        Ok(Stmt::While { cond, body, span })
    }

    fn parse_for(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        // cur is `for`
        self.expect_peek(&Token::LParen, "(")?;
        self.next_token();
        let name = match &self.cur {
            Token::Ident(n) => n.clone(),
            other => return Err(format!("expected identifier after for, got {:?}", other)),
        };
        self.expect_peek(&Token::In, "in")?;
        self.next_token();
        let iterable = self.parse_expression(Prec::Lowest)?;
        self.expect_peek(&Token::RParen, ")")?;
        self.expect_peek(&Token::LBrace, "{")?;
        let body = self.parse_block()?;
        if self.peek == Token::Semicolon {
            self.next_token();
        }
        Ok(Stmt::For {
            name,
            iterable,
            body,
            span,
        })
    }

    fn parse_try(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        // cur is `try`
        self.expect_peek(&Token::LBrace, "{")?;
        let body = self.parse_block()?;
        self.expect_peek(&Token::Catch, "catch")?;
        self.expect_peek(&Token::LParen, "(")?;
        self.next_token();
        let catch_name = match &self.cur {
            Token::Ident(n) => n.clone(),
            other => return Err(format!("expected catch variable name, got {:?}", other)),
        };
        self.expect_peek(&Token::RParen, ")")?;
        self.expect_peek(&Token::LBrace, "{")?;
        let catch_body = self.parse_block()?;
        if self.peek == Token::Semicolon {
            self.next_token();
        }
        Ok(Stmt::Try {
            body,
            catch_name,
            catch_body,
            span,
        })
    }

    fn parse_import(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        // cur is `import`
        self.next_token();
        let path = match &self.cur {
            Token::Str(s) => s.clone(),
            other => return Err(format!("expected string path after import, got {:?}", other)),
        };
        let mut alias = None;
        if matches!(&self.peek, Token::Ident(n) if n == "as") {
            self.next_token(); // cur = `as`
            self.next_token(); // cur = alias
            match &self.cur {
                Token::Ident(n) => alias = Some(n.clone()),
                other => {
                    return Err(format!(
                        "expected module alias after `as`, got {:?}",
                        other
                    ))
                }
            }
        }
        if self.peek == Token::Semicolon {
            self.next_token();
        }
        Ok(Stmt::Import { path, alias, span })
    }

    fn parse_string_literal(&self, s: String) -> Result<Expr, String> {
        if !s.contains("${") {
            return Ok(Expr::Str(s.replace('\u{1}', "$")));
        }
        let mut parts: Vec<Expr> = Vec::new();
        let mut rest = s.as_str();
        while let Some(start) = rest.find("${") {
            let literal = &rest[..start];
            if !literal.is_empty() {
                parts.push(Expr::Str(literal.replace('\u{1}', "$")));
            }
            let after = &rest[start + 2..];
            // Find the matching close brace, tracking nested braces.
            let mut depth = 1i32;
            let mut end = None;
            for (i, ch) in after.char_indices() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let Some(end) = end else {
                return Err("unterminated ${} interpolation in string".to_string());
            };
            let inner = &after[..end];
            let mut sub = Parser::new(Lexer::new(inner));
            let expr = sub.parse_expression(Prec::Lowest)?;
            if sub.peek != Token::Eof {
                return Err(format!(
                    "trailing tokens in interpolation: {:?}",
                    sub.cur
                ));
            }
            parts.push(expr);
            rest = &after[end + 1..];
        }
        if !rest.is_empty() {
            parts.push(Expr::Str(rest.replace('\u{1}', "$")));
        }
        Ok(Expr::Interpolated(parts))
    }

    fn parse_let(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        self.next_token();
        let name = match &self.cur {
            Token::Ident(n) => n.clone(),
            other => return Err(format!("expected identifier after let, got {:?}", other)),
        };
        if self.peek != Token::Assign {
            return Err(format!("expected = after let name, got {:?}", self.peek));
        }
        self.next_token(); // cur = '='
        self.next_token(); // cur = value start
        let value = self.parse_expression(Prec::Lowest)?;
        if self.peek == Token::Semicolon {
            self.next_token();
        }
        Ok(Stmt::Let { name, value, span })
    }

    fn parse_expression(&mut self, precedence: Prec) -> Result<Expr, String> {
        let mut left = self.parse_prefix()?;
        while self.peek != Token::Semicolon && precedence < token_prec(&self.peek) {
            left = self.parse_infix(left)?;
        }
        Ok(left)
    }

    fn parse_prefix(&mut self) -> Result<Expr, String> {
        match &self.cur {
            Token::Ident(name) => Ok(Expr::Ident(name.clone())),
            Token::Int(v) => Ok(Expr::Int(*v)),
            Token::Str(s) => self.parse_string_literal(s.clone()),
            Token::True => Ok(Expr::Bool(true)),
            Token::False => Ok(Expr::Bool(false)),
            Token::Bang | Token::Minus => {
                let op = if self.cur == Token::Bang { "!" } else { "-" }.to_string();
                self.next_token();
                let right = self.parse_expression(Prec::Prefix)?;
                Ok(Expr::Prefix(op, Box::new(right)))
            }
            Token::LParen => {
                self.next_token();
                let exp = self.parse_expression(Prec::Lowest)?;
                if self.peek != Token::RParen {
                    return Err(format!("expected ) , got {:?}", self.peek));
                }
                self.next_token();
                Ok(exp)
            }
            Token::If => self.parse_if(),
            Token::Function => self.parse_fn(),
            Token::LBracket => self.parse_array(),
            other => Err(format!("unexpected token {:?}", other)),
        }
    }

    fn parse_array(&mut self) -> Result<Expr, String> {
        // cur is '['
        let mut elements = Vec::new();
        if self.peek == Token::RBracket {
            self.next_token();
            return Ok(Expr::Array(elements));
        }
        self.next_token();
        elements.push(self.parse_expression(Prec::Lowest)?);
        while self.peek == Token::Comma {
            self.next_token();
            self.next_token();
            elements.push(self.parse_expression(Prec::Lowest)?);
        }
        if self.peek != Token::RBracket {
            return Err(format!("expected ] in array literal, got {:?}", self.peek));
        }
        self.next_token();
        Ok(Expr::Array(elements))
    }

    fn parse_infix(&mut self, left: Expr) -> Result<Expr, String> {
        if self.peek == Token::PipeGt {
            self.next_token(); // cur = '|>'
            self.next_token(); // cur = right start
            let right = self.parse_expression(Prec::Product)?;
            return Ok(match right {
                Expr::Call { function, mut args } => {
                    let mut all = vec![left];
                    all.append(&mut args);
                    Expr::Call {
                        function,
                        args: all,
                    }
                }
                other => Expr::Call {
                    function: Box::new(other),
                    args: vec![left],
                },
            });
        }
        if self.peek == Token::DotDot || self.peek == Token::DotDotEq {
            let inclusive = self.peek == Token::DotDotEq;
            self.next_token(); // cur = '..' / '..='
            self.next_token(); // cur = right start
            let end = self.parse_expression(Prec::Range)?;
            return Ok(Expr::Range {
                start: Box::new(left),
                end: Box::new(end),
                inclusive,
            });
        }
        if self.peek == Token::Dot {
            self.next_token(); // cur = '.'
            self.next_token(); // cur = member name
            let name = match &self.cur {
                Token::Ident(n) => n.clone(),
                other => return Err(format!("expected member name after ., got {:?}", other)),
            };
            return Ok(Expr::Member {
                object: Box::new(left),
                name,
            });
        }
        if self.peek == Token::Assign {
            self.next_token(); // cur = '='
            self.next_token(); // cur = value start
            let value = self.parse_expression(Prec::Lowest)?;
            return Ok(match left {
                Expr::Ident(name) => Expr::Assign {
                    name,
                    value: Box::new(value),
                },
                Expr::Index { left: target, index } => Expr::IndexAssign {
                    target,
                    index,
                    value: Box::new(value),
                },
                _ => return Err("assignment target must be an identifier or index".to_string()),
            });
        }
        if self.peek == Token::LBracket {
            self.next_token(); // cur = '['
            self.next_token(); // cur = index start
            let index = self.parse_expression(Prec::Lowest)?;
            if self.peek != Token::RBracket {
                return Err(format!("expected ] after index, got {:?}", self.peek));
            }
            self.next_token(); // cur = ']'
            return Ok(Expr::Index {
                left: Box::new(left),
                index: Box::new(index),
            });
        }
        if self.peek == Token::LParen {
            self.next_token(); // cur = '('
            let args = self.parse_call_args()?;
            return Ok(Expr::Call {
                function: Box::new(left),
                args,
            });
        }
        let op = match &self.peek {
            Token::Plus => "+",
            Token::Minus => "-",
            Token::Asterisk => "*",
            Token::Slash => "/",
            Token::Percent => "%",
            Token::AndAnd => "&&",
            Token::OrOr => "||",
            Token::EqEq => "==",
            Token::NotEq => "!=",
            Token::Lt => "<",
            Token::Gt => ">",
            Token::LtEq => "<=",
            Token::GtEq => ">=",
            other => return Err(format!("unexpected infix token {:?}", other)),
        }
        .to_string();
        let precedence = token_prec(&self.peek);
        self.next_token(); // cur = operator
        self.next_token(); // cur = right start
        let right = self.parse_expression(precedence)?;
        Ok(Expr::Infix(Box::new(left), op, Box::new(right)))
    }

    fn parse_if(&mut self) -> Result<Expr, String> {
        if self.peek != Token::LParen {
            return Err(format!("expected ( after if, got {:?}", self.peek));
        }
        self.next_token();
        self.next_token();
        let cond = self.parse_expression(Prec::Lowest)?;
        if self.peek != Token::RParen {
            return Err(format!("expected ) after if condition, got {:?}", self.peek));
        }
        self.next_token(); // cur = ')'
        if self.peek != Token::LBrace {
            return Err(format!("expected {{ after if condition, got {:?}", self.peek));
        }
        self.next_token(); // cur = '{'
        let consequence = self.parse_block()?;
        let alternative = if self.peek == Token::Else {
            self.next_token(); // cur = else
            if self.peek != Token::LBrace {
                return Err(format!("expected {{ after else, got {:?}", self.peek));
            }
            self.next_token();
            Some(self.parse_block()?)
        } else {
            None
        };
        Ok(Expr::If {
            cond: Box::new(cond),
            consequence,
            alternative,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        // cur is '{'
        self.next_token();
        let mut stmts = Vec::new();
        while self.cur != Token::RBrace && self.cur != Token::Eof {
            stmts.push(self.parse_statement()?);
            self.next_token();
        }
        Ok(stmts)
    }

    fn parse_fn(&mut self) -> Result<Expr, String> {
        if self.peek != Token::LParen {
            return Err(format!("expected ( after fn, got {:?}", self.peek));
        }
        self.next_token(); // cur = '('
        let params = self.parse_fn_params()?;
        if self.peek != Token::LBrace {
            return Err(format!("expected {{ in fn literal, got {:?}", self.peek));
        }
        self.next_token(); // cur = '{'
        let body = self.parse_block()?;
        Ok(Expr::Fn { params, body })
    }

    fn parse_fn_params(&mut self) -> Result<Vec<String>, String> {
        let mut params = Vec::new();
        if self.peek == Token::RParen {
            self.next_token();
            return Ok(params);
        }
        self.next_token();
        match &self.cur {
            Token::Ident(n) => params.push(n.clone()),
            other => return Err(format!("expected parameter name, got {:?}", other)),
        }
        while self.peek == Token::Comma {
            self.next_token();
            self.next_token();
            match &self.cur {
                Token::Ident(n) => params.push(n.clone()),
                other => return Err(format!("expected parameter name, got {:?}", other)),
            }
        }
        if self.peek != Token::RParen {
            return Err(format!("expected ) in parameter list, got {:?}", self.peek));
        }
        self.next_token();
        Ok(params)
    }

    fn parse_call_args(&mut self) -> Result<Vec<Expr>, String> {
        // cur is '('
        let mut args = Vec::new();
        if self.peek == Token::RParen {
            self.next_token();
            return Ok(args);
        }
        self.next_token();
        args.push(self.parse_expression(Prec::Lowest)?);
        while self.peek == Token::Comma {
            self.next_token();
            self.next_token();
            args.push(self.parse_expression(Prec::Lowest)?);
        }
        if self.peek != Token::RParen {
            return Err(format!("expected ) in call args, got {:?}", self.peek));
        }
        self.next_token();
        Ok(args)
    }
}

// ───────────────────────────── Interpreter ─────────────────────────────

#[derive(Clone)]
pub enum Object {
    Int(i64),
    Bool(bool),
    Str(String),
    Null,
    Return(Box<Object>),
    Function {
        params: Vec<String>,
        body: Vec<Stmt>,
        env: Env,
    },
    Array(Vec<Object>),
    Break,
    Continue,
    Namespace(String),
    Module(std::collections::BTreeMap<String, Object>),
    Builtin(String),
}

impl fmt::Display for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Object::Int(v) => write!(f, "{}", v),
            Object::Bool(v) => write!(f, "{}", v),
            Object::Str(s) => write!(f, "{}", s),
            Object::Null => write!(f, "null"),
            Object::Return(v) => write!(f, "{}", v),
            Object::Array(items) => {
                let parts: Vec<String> = items.iter().map(|i| i.to_string()).collect();
                write!(f, "[{}]", parts.join(", "))
            }
            Object::Break => write!(f, "break"),
            Object::Continue => write!(f, "continue"),
            Object::Namespace(name) => write!(f, "<namespace {}>", name),
            Object::Module(entries) => {
                let keys: Vec<&String> = entries.keys().collect();
                write!(f, "<module [{}]>", keys.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", "))
            }
            Object::Function { .. } => write!(f, "<fn>"),
            Object::Builtin(name) => write!(f, "<builtin {}>", name),
        }
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Object({})", self)
    }
}

struct EnvInner {
    store: HashMap<String, Object>,
    outer: Option<Env>,
}

#[derive(Clone)]
pub struct Env {
    inner: Rc<RefCell<EnvInner>>,
}

impl Env {
    pub fn new() -> Self {
        Env {
            inner: Rc::new(RefCell::new(EnvInner {
                store: HashMap::new(),
                outer: None,
            })),
        }
    }

    fn enclosed(outer: Env) -> Self {
        Env {
            inner: Rc::new(RefCell::new(EnvInner {
                store: HashMap::new(),
                outer: Some(outer),
            })),
        }
    }

    fn get(&self, name: &str) -> Option<Object> {
        let (value, outer) = {
            let inner = self.inner.borrow();
            (inner.store.get(name).cloned(), inner.outer.clone())
        };
        value.or_else(|| outer.and_then(|o| o.get(name)))
    }

    fn set(&self, name: &str, value: Object) {
        self.inner.borrow_mut().store.insert(name.to_string(), value);
    }

    /// Assign to an existing binding in this or an enclosing scope.
    /// Returns false when the name was never declared with `let`.
    fn assign(&self, name: &str, value: Object) -> bool {
        let (found, outer) = {
            let mut inner = self.inner.borrow_mut();
            let found = inner.store.contains_key(name);
            if found {
                inner.store.insert(name.to_string(), value.clone());
            }
            (found, inner.outer.clone())
        };
        if found {
            return true;
        }
        match outer {
            Some(outer) => outer.assign(name, value),
            None => false,
        }
    }

    /// This scope's OWN bindings only (for module exports).
    pub fn own_bindings(&self) -> std::collections::BTreeMap<String, Object> {
        self.inner.borrow().store.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Sorted (name, rendered value) pairs visible from this scope,
    /// innermost bindings winning. Powers the `locals()` builtin.
    pub fn snapshot(&self) -> Vec<(String, String)> {
        fn walk(env: &Env, map: &mut BTreeMap<String, Object>) {
            let (outer, own) = {
                let inner = env.inner.borrow();
                (inner.outer.clone(), inner.store.clone())
            };
            if let Some(outer) = &outer {
                walk(outer, map);
            }
            for (key, value) in own {
                map.insert(key, value);
            }
        }
        let mut map = BTreeMap::new();
        walk(self, &mut map);
        map.into_iter()
            .map(|(value_name, value)| (value_name, value.to_string()))
            .collect()
    }
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Interpreter {
    /// Everything `print(...)` emitted, in order. Hosts (Photon daemon,
    /// tests, REPL) decide where it goes.
    pub output: Vec<String>,
    /// Remaining step budget. Every statement/expression node spends 1;
    /// exhaustion is a clean error, never a hang.
    fuel: u64,
    depth: usize,
    max_depth: usize,
    import_stack: Vec<std::path::PathBuf>,
    steps: u64,
    timeout: Option<std::time::Duration>,
    deadline: Option<std::time::Instant>,
    host: Option<HostFn>,
}

/// Host capability callback: handles `photon.*` calls the core language
/// does not implement itself. The Photon daemon injects its services
/// here (sessions, providers); the bare interpreter has none.
pub type HostFn = Box<dyn FnMut(&str, Vec<Object>) -> Result<Object, String> + Send>;

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    pub fn new() -> Self {
        Self::with_limits(1_000_000, 256)
    }

    pub fn with_limits(fuel: u64, max_depth: usize) -> Self {
        Interpreter {
            output: Vec::new(),
            fuel,
            depth: 0,
            max_depth,
            import_stack: Vec::new(),
            steps: 0,
            timeout: None,
            deadline: None,
            host: None,
        }
    }

    pub fn with_host(mut self, host: HostFn) -> Self {
        self.host = Some(host);
        self
    }

    fn with_host_opt(mut self, host: Option<HostFn>) -> Self {
        self.host = host;
        self
    }

    /// Wall-clock budget per `eval_program` run (reset on every run).
    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout = Some(std::time::Duration::from_secs(secs));
        self
    }

    fn spend(&mut self) -> Result<(), String> {
        if self.fuel == 0 {
            return Err("fuel exhausted (allocation limit exceeded)".to_string());
        }
        self.fuel -= 1;
        self.steps += 1;
        if self.steps % 1024 == 0 {
            if let Some(deadline) = self.deadline {
                if std::time::Instant::now() > deadline {
                    return Err("time limit exceeded".to_string());
                }
            }
        }
        Ok(())
    }

    fn annotate_span(&self, stmt: &Stmt, err: String) -> String {
        if err.contains(" (line ") {
            return err;
        }
        let (line, col) = stmt.span();
        format!("{} (line {}:{})", err, line, col)
    }

    pub fn eval_program(&mut self, program: &Program, env: &Env) -> Result<Object, String> {
        if let Some(limit) = self.timeout {
            self.deadline = Some(std::time::Instant::now() + limit);
        }
        let mut result = Object::Null;
        for stmt in &program.stmts {
            result = match self.eval_stmt(stmt, env) {
                Ok(value) => value,
                Err(e) => return Err(self.annotate_span(stmt, e)),
            };
            if let Object::Return(value) = result {
                return Ok(*value);
            }
            if matches!(result, Object::Break | Object::Continue) {
                return Err("break/continue outside loop".to_string());
            }
        }
        Ok(result)
    }

    fn eval_block(&mut self, stmts: &[Stmt], env: &Env) -> Result<Object, String> {
        let mut result = Object::Null;
        for stmt in stmts {
            result = match self.eval_stmt(stmt, env) {
                Ok(value) => value,
                Err(e) => return Err(self.annotate_span(stmt, e)),
            };
            if matches!(result, Object::Return(_) | Object::Break | Object::Continue) {
                return Ok(result);
            }
        }
        Ok(result)
    }

    fn eval_stmt(&mut self, stmt: &Stmt, env: &Env) -> Result<Object, String> {
        self.spend()?;
        match stmt {
            Stmt::Let { name, value, .. } => {
                let val = self.eval_expr(value, env)?;
                env.set(name, val.clone());
                Ok(val)
            }
            Stmt::Return { value: expr, .. } => {
                Ok(Object::Return(Box::new(self.eval_expr(expr, env)?)))
            }
            Stmt::Expr { value: expr, .. } => self.eval_expr(expr, env),
            Stmt::Import { path, alias, .. } => {
                let canon = std::path::Path::new(path)
                    .canonicalize()
                    .map_err(|e| format!("import {}: {}", path, e))?;
                if self.import_stack.contains(&canon) {
                    return Err(format!("import cycle detected: {}", path));
                }
                let source = std::fs::read_to_string(&canon)
                    .map_err(|e| format!("import {}: {}", path, e))?;
                let program = Parser::new(Lexer::new(&source))
                    .parse_program()
                    .map_err(|e| format!("{} (in imported file {})", e, path))?;
                self.import_stack.push(canon);
                let (result, exports) = match alias {
                    Some(_) => {
                        // Aliased import: evaluate in a child scope and
                        // bind only its own top-level names as a module.
                        let module_env = Env::enclosed(env.clone());
                        let r = self.eval_program(&program, &module_env);
                        let exported = module_env.own_bindings();
                        (r, Some(exported))
                    }
                    None => (self.eval_program(&program, env), None),
                };
                self.import_stack.pop();
                result?;
                if let (Some(alias_name), Some(exports)) = (alias, exports) {
                    env.set(alias_name, Object::Module(exports));
                }
                Ok(Object::Null)
            }
            Stmt::Break { .. } => Ok(Object::Break),
            Stmt::Continue { .. } => Ok(Object::Continue),
            Stmt::Try {
                body,
                catch_name,
                catch_body,
                ..
            } => match self.eval_block(body, env) {
                Ok(value) => Ok(value),
                Err(message) => {
                    env.set(catch_name, Object::Str(message));
                    self.eval_block(catch_body, env)
                }
            },
            Stmt::While { cond, body, .. } => {
                loop {
                    self.spend()?;
                    let condition = self.eval_expr(cond, env)?;
                    if !is_truthy(&condition) {
                        break;
                    }
                    match self.eval_block(body, env)? {
                        ret @ Object::Return(_) => return Ok(ret),
                        Object::Break => break,
                        _ => {}
                    }
                }
                Ok(Object::Null)
            }
            Stmt::For {
                name,
                iterable,
                body,
                ..
            } => {
                let items = match self.eval_expr(iterable, env)? {
                    Object::Array(items) => items,
                    Object::Str(s) => s
                        .chars()
                        .map(|c| Object::Str(c.to_string()))
                        .collect::<Vec<Object>>(),
                    other => {
                        return Err(format!(
                            "for expects ARRAY or STRING, got {}",
                            type_name(&other)
                        ))
                    }
                };
                for item in items {
                    self.spend()?;
                    env.set(name, item);
                    match self.eval_block(body, env)? {
                        ret @ Object::Return(_) => return Ok(ret),
                        Object::Break => break,
                        _ => {}
                    }
                }
                Ok(Object::Null)
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr, env: &Env) -> Result<Object, String> {
        self.spend()?;
        match expr {
            Expr::Int(v) => Ok(Object::Int(*v)),
            Expr::Str(s) => Ok(Object::Str(s.clone())),
            Expr::Bool(v) => Ok(Object::Bool(*v)),
            Expr::Ident(name) => match env.get(name) {
                Some(v) => Ok(v),
                None => match name.as_str() {
                    "print" | "len" | "type" | "assert" | "locals" | "str" | "code_at"
                    | "index_of" | "upper" | "lower" | "trim" | "split"
                    | "join" | "contains" | "replace" | "abs" | "min" | "max" => {
                        Ok(Object::Builtin(name.clone()))
                    }
                    "photon" => Ok(Object::Namespace("photon".to_string())),
                    _ => Err(format!("identifier not found: {}", name)),
                },
            },
            Expr::Prefix(op, right) => {
                let right = self.eval_expr(right, env)?;
                self.eval_prefix(op, right)
            }
            Expr::Infix(left, op, right) => {
                match op.as_str() {
                    "&&" => {
                        let left = self.eval_expr(left, env)?;
                        if !is_truthy(&left) {
                            return Ok(Object::Bool(false));
                        }
                        let right = self.eval_expr(right, env)?;
                        Ok(Object::Bool(is_truthy(&right)))
                    }
                    "||" => {
                        let left = self.eval_expr(left, env)?;
                        if is_truthy(&left) {
                            return Ok(Object::Bool(true));
                        }
                        let right = self.eval_expr(right, env)?;
                        Ok(Object::Bool(is_truthy(&right)))
                    }
                    _ => {
                        let left = self.eval_expr(left, env)?;
                        let right = self.eval_expr(right, env)?;
                        self.eval_infix(op, left, right)
                    }
                }
            }
            Expr::If {
                cond,
                consequence,
                alternative,
            } => {
                let condition = self.eval_expr(cond, env)?;
                if is_truthy(&condition) {
                    self.eval_block(consequence, env)
                } else if let Some(alt) = alternative {
                    self.eval_block(alt, env)
                } else {
                    Ok(Object::Null)
                }
            }
            Expr::Fn { params, body } => Ok(Object::Function {
                params: params.clone(),
                body: body.clone(),
                env: env.clone(),
            }),
            Expr::Array(elements) => {
                let mut values = Vec::with_capacity(elements.len());
                for el in elements {
                    values.push(self.eval_expr(el, env)?);
                }
                Ok(Object::Array(values))
            }
            Expr::Index { left, index } => {
                let left = self.eval_expr(left, env)?;
                let index = self.eval_expr(index, env)?;
                self.eval_index(left, index)
            }
            Expr::Range {
                start,
                end,
                inclusive,
            } => {
                let lo = match self.eval_expr(start, env)? {
                    Object::Int(v) => v,
                    other => return Err(format!("range start must be INTEGER, got {}", type_name(&other))),
                };
                let hi = match self.eval_expr(end, env)? {
                    Object::Int(v) => v,
                    other => return Err(format!("range end must be INTEGER, got {}", type_name(&other))),
                };
                let limit = if *inclusive { hi } else { hi.saturating_sub(1) };
                if limit >= lo && limit - lo > 100_000 {
                    return Err("range too large (max 100001 elements)".to_string());
                }
                let mut values = Vec::new();
                let mut current = lo;
                while current <= limit {
                    values.push(Object::Int(current));
                    current += 1;
                }
                Ok(Object::Array(values))
            }
            Expr::Interpolated(parts) => {
                let mut out = String::new();
                for part in parts {
                    out.push_str(&self.eval_expr(part, env)?.to_string());
                }
                Ok(Object::Str(out))
            }
            Expr::IndexAssign {
                target,
                index,
                value,
            } => {
                let name = match &**target {
                    Expr::Ident(n) => n.clone(),
                    _ => return Err("index assignment target must be a variable".to_string()),
                };
                let mut items = match env.get(&name) {
                    Some(Object::Array(items)) => items,
                    Some(_) => return Err("index assignment expects an ARRAY variable".to_string()),
                    None => return Err(format!("identifier not found: {}", name)),
                };
                let idx = match self.eval_expr(index, env)? {
                    Object::Int(i) => i,
                    other => {
                        return Err(format!(
                            "index assignment expects INTEGER index, got {}",
                            type_name(&other)
                        ))
                    }
                };
                if idx < 0 || idx as usize >= items.len() {
                    return Err(format!(
                        "index assignment out of bounds: {} (len {})",
                        idx,
                        items.len()
                    ));
                }
                let val = self.eval_expr(value, env)?;
                items[idx as usize] = val.clone();
                if env.assign(&name, Object::Array(items)) {
                    Ok(val)
                } else {
                    Err(format!("assignment to undeclared identifier: {}", name))
                }
            }
            Expr::Member { object, name } => {
                let obj = self.eval_expr(object, env)?;
                match obj {
                    Object::Namespace(ns) => Ok(Object::Builtin(format!("{}.{}", ns, name))),
                    // Nested namespaces: photon.sessions.create — the
                    // intermediate Builtin("photon.sessions") chains dots.
                    Object::Builtin(path) if path.contains('.') => {
                        Ok(Object::Builtin(format!("{}.{}", path, name)))
                    }
                    Object::Module(entries) => entries
                        .get(name)
                        .cloned()
                        .ok_or_else(|| format!("module has no member '{}'", name)),
                    other => Err(format!(
                        "member access only works on namespaces, got {}",
                        type_name(&other)
                    )),
                }
            }
            Expr::Assign { name, value } => {
                let val = self.eval_expr(value, env)?;
                if env.assign(name, val.clone()) {
                    Ok(val)
                } else {
                    Err(format!(
                        "assignment to undeclared identifier: {} (declare it with let first)",
                        name
                    ))
                }
            }
            Expr::Call { function, args } => {
                let frame_name = match &**function {
                    Expr::Ident(name) => name.clone(),
                    _ => "<fn>".to_string(),
                };
                let func = self.eval_expr(function, env)?;
                let mut evaluated = Vec::with_capacity(args.len());
                for arg in args {
                    evaluated.push(self.eval_expr(arg, env)?);
                }
                let result = self.apply_function(func, evaluated, env);
                // Innermost named frame annotates the error once:
                // "in fib(): division by zero" instead of a bare message.
                result.map_err(|e| {
                    if frame_name == "<fn>" || e.starts_with("in ") {
                        e
                    } else {
                        format!("in {}(): {}", frame_name, e)
                    }
                })
            }
        }
    }

    fn eval_index(&mut self, left: Object, index: Object) -> Result<Object, String> {
        match (&left, &index) {
            (Object::Array(items), Object::Int(i)) => {
                if *i < 0 || *i as usize >= items.len() {
                    return Err(format!(
                        "index out of bounds: {} (array len {})",
                        i,
                        items.len()
                    ));
                }
                Ok(items[*i as usize].clone())
            }
            (Object::Str(s), Object::Int(i)) => {
                let chars: Vec<char> = s.chars().collect();
                if *i < 0 || *i as usize >= chars.len() {
                    return Err(format!(
                        "index out of bounds: {} (string len {})",
                        i,
                        chars.len()
                    ));
                }
                Ok(Object::Str(chars[*i as usize].to_string()))
            }
            _ => Err(format!(
                "index operator not supported: {}[{}]",
                type_name(&left),
                type_name(&index)
            )),
        }
    }

    fn eval_prefix(&mut self, op: &str, right: Object) -> Result<Object, String> {
        match op {
            "!" => Ok(match right {
                Object::Bool(true) => Object::Bool(false),
                Object::Bool(false) => Object::Bool(true),
                Object::Null => Object::Bool(true),
                _ => Object::Bool(false),
            }),
            "-" => match right {
                Object::Int(v) => Ok(Object::Int(-v)),
                other => Err(format!("unknown operator: -{}", type_name(&other))),
            },
            _ => Err(format!("unknown operator: {}", op)),
        }
    }

    fn eval_infix(&mut self, op: &str, left: Object, right: Object) -> Result<Object, String> {
        match (left.clone(), right.clone()) {
            (Object::Int(l), Object::Int(r)) => self.eval_int_infix(op, l, r),
            (Object::Array(l), Object::Array(r)) => match op {
                "+" => {
                    let mut out = l;
                    out.extend(r);
                    Ok(Object::Array(out))
                }
                _ => Err(format!("unknown operator: ARRAY {} ARRAY", op)),
            },
            (Object::Str(l), Object::Str(r)) => match op {
                "+" => Ok(Object::Str(format!("{}{}", l, r))),
                "==" => Ok(Object::Bool(l == r)),
                "!=" => Ok(Object::Bool(l != r)),
                _ => Err(format!("unknown operator: STRING {} STRING", op)),
            },
            (Object::Bool(l), Object::Bool(r)) => match op {
                "==" => Ok(Object::Bool(l == r)),
                "!=" => Ok(Object::Bool(l != r)),
                _ => Err(format!("unknown operator: BOOLEAN {} BOOLEAN", op)),
            },
            _ => Err(format!(
                "type mismatch: {} {} {}",
                type_name(&left),
                op,
                type_name(&right)
            )),
        }
    }

    fn eval_int_infix(&mut self, op: &str, l: i64, r: i64) -> Result<Object, String> {
        Ok(match op {
            "+" => Object::Int(l + r),
            "-" => Object::Int(l - r),
            "*" => Object::Int(l * r),
            "/" => {
                if r == 0 {
                    return Err("division by zero".to_string());
                }
                Object::Int(l / r)
            }
            "%" => {
                if r == 0 {
                    return Err("division by zero".to_string());
                }
                Object::Int(l % r)
            }
            "<" => Object::Bool(l < r),
            ">" => Object::Bool(l > r),
            "<=" => Object::Bool(l <= r),
            ">=" => Object::Bool(l >= r),
            "==" => Object::Bool(l == r),
            "!=" => Object::Bool(l != r),
            _ => return Err(format!("unknown operator: INTEGER {} INTEGER", op)),
        })
    }

    fn apply_function(
        &mut self,
        func: Object,
        args: Vec<Object>,
        env: &Env,
    ) -> Result<Object, String> {
        match func {
            Object::Function { params, body, env } => {
                if args.len() != params.len() {
                    return Err(format!(
                        "wrong number of arguments: expected {}, got {}",
                        params.len(),
                        args.len()
                    ));
                }
                if self.depth >= self.max_depth {
                    return Err(format!(
                        "recursion limit exceeded (max depth {})",
                        self.max_depth
                    ));
                }
                let extended = Env::enclosed(env);
                for (param, arg) in params.iter().zip(args) {
                    extended.set(param, arg);
                }
                self.depth += 1;
                let evaluated = self.eval_block(&body, &extended);
                self.depth -= 1;
                let evaluated = evaluated?;
                Ok(match evaluated {
                    Object::Return(value) => *value,
                    Object::Break | Object::Continue => {
                        return Err("break/continue outside loop (crosses function boundary)".to_string())
                    }
                    other => other,
                })
            }
            Object::Builtin(name) if name == "locals" => {
                if !args.is_empty() {
                    return Err("locals() takes no arguments".to_string());
                }
                Ok(Object::Array(
                    env.snapshot()
                        .into_iter()
                        .map(|(k, v)| Object::Str(format!("{}={}", k, v)))
                        .collect(),
                ))
            }
            Object::Builtin(name) => self.apply_builtin(&name, args),
            other => Err(format!("not a function: {}", type_name(&other))),
        }
    }

    fn apply_builtin(&mut self, name: &str, args: Vec<Object>) -> Result<Object, String> {
        match name {
            "photon.log" => {
                let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
                self.output.push(format!("[photon] {}", parts.join(" ")));
                Ok(Object::Null)
            }
            "photon.time" => {
                if !args.is_empty() {
                    return Err("photon.time() takes no arguments".to_string());
                }
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                Ok(Object::Int(secs))
            }
            _ if name.starts_with("photon.") => match self.host.as_mut() {
                Some(host) => host(name, args),
                None => Err(format!(
                    "host function unavailable here: {} (run inside the Photon daemon)",
                    name
                )),
            },
            "print" => {
                for arg in &args {
                    self.output.push(arg.to_string());
                }
                Ok(Object::Null)
            }
            "assert" => match args.as_slice() {
                [Object::Bool(true), ..] => Ok(Object::Null),
                [Object::Bool(false), Object::Str(msg)] => {
                    Err(format!("assertion failed: {}", msg))
                }
                [Object::Bool(false), ..] => Err("assertion failed".to_string()),
                _ => Err("assert expects (BOOLEAN[, STRING])".to_string()),
            },
            "str" => match args.as_slice() {
                [value] => Ok(Object::Str(value.to_string())),
                _ => Err("str expects a single argument".to_string()),
            },
            "code_at" => match args.as_slice() {
                [Object::Str(s), Object::Int(i)] => {
                    let chars: Vec<char> = s.chars().collect();
                    if *i < 0 || *i as usize >= chars.len() {
                        Err(format!("code_at out of bounds: {} (len {})", i, chars.len()))
                    } else {
                        Ok(Object::Int(chars[*i as usize] as i64))
                    }
                }
                _ => Err("code_at expects (STRING, INTEGER)".to_string()),
            },
            "index_of" => match args.as_slice() {
                [Object::Str(s), Object::Str(sub)] => {
                    let found = if sub.is_empty() {
                        0
                    } else {
                        s.find(sub.as_str()).map(|byte| s[..byte].chars().count() as i64).unwrap_or(-1)
                    };
                    Ok(Object::Int(found))
                }
                _ => Err("index_of expects (STRING, STRING)".to_string()),
            },
            "upper" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(s.to_uppercase())),
                _ => Err("upper expects a single STRING argument".to_string()),
            },
            "lower" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(s.to_lowercase())),
                _ => Err("lower expects a single STRING argument".to_string()),
            },
            "trim" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(s.trim().to_string())),
                _ => Err("trim expects a single STRING argument".to_string()),
            },
            "contains" => match args.as_slice() {
                [Object::Str(s), Object::Str(sub)] => Ok(Object::Bool(s.contains(sub.as_str()))),
                _ => Err("contains expects (STRING, STRING)".to_string()),
            },
            "replace" => match args.as_slice() {
                [Object::Str(s), Object::Str(from), Object::Str(to)] => {
                    Ok(Object::Str(s.replace(from.as_str(), to.as_str())))
                }
                _ => Err("replace expects (STRING, STRING, STRING)".to_string()),
            },
            "split" => match args.as_slice() {
                [Object::Str(s), Object::Str(sep)] => {
                    let parts: Vec<Object> = if sep.is_empty() {
                        s.chars().map(|c| Object::Str(c.to_string())).collect()
                    } else {
                        s.split(sep.as_str())
                            .map(|p| Object::Str(p.to_string()))
                            .collect()
                    };
                    Ok(Object::Array(parts))
                }
                _ => Err("split expects (STRING, STRING)".to_string()),
            },
            "join" => match args.as_slice() {
                [Object::Array(items), Object::Str(sep)] => {
                    let parts: Vec<String> = items.iter().map(|i| i.to_string()).collect();
                    Ok(Object::Str(parts.join(sep)))
                }
                _ => Err("join expects (ARRAY, STRING)".to_string()),
            },
            "abs" => match args.as_slice() {
                [Object::Int(v)] => v
                    .checked_abs()
                    .map(Object::Int)
                    .ok_or_else(|| "abs overflow".to_string()),
                _ => Err("abs expects a single INTEGER argument".to_string()),
            },
            "min" => match args.as_slice() {
                [Object::Int(a), Object::Int(b)] => Ok(Object::Int((*a).min(*b))),
                _ => Err("min expects (INTEGER, INTEGER)".to_string()),
            },
            "max" => match args.as_slice() {
                [Object::Int(a), Object::Int(b)] => Ok(Object::Int((*a).max(*b))),
                _ => Err("max expects (INTEGER, INTEGER)".to_string()),
            },
            "len" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Int(s.chars().count() as i64)),
                [Object::Array(items)] => Ok(Object::Int(items.len() as i64)),
                _ => Err("len expects a single STRING or ARRAY argument".to_string()),
            },
            "type" => match args.as_slice() {
                [value] => Ok(Object::Str(type_name(value).to_string())),
                _ => Err("type expects a single argument".to_string()),
            },
            _ => Err(format!("unknown builtin: {}", name)),
        }
    }
}

fn is_truthy(obj: &Object) -> bool {
    !matches!(obj, Object::Null | Object::Bool(false))
}

fn type_name(obj: &Object) -> &'static str {
    match obj {
        Object::Int(_) => "INTEGER",
        Object::Bool(_) => "BOOLEAN",
        Object::Str(_) => "STRING",
        Object::Null => "NULL",
        Object::Return(_) => "RETURN_VALUE",
        Object::Function { .. } => "FUNCTION",
        Object::Break => "BREAK",
        Object::Continue => "CONTINUE",
        Object::Namespace(_) => "NAMESPACE",
        Object::Module(_) => "MODULE",
        Object::Array(_) => "ARRAY",
        Object::Builtin(_) => "BUILTIN",
    }
}

/// One-shot convenience: lex, parse and evaluate `source` in a fresh
/// environment. Returns (final value rendered as text, printed lines).
///
/// Runs on a dedicated big-stack thread: recursive-descent parsing and
/// tree-walking evaluation both recurse in Rust, and a hostile or deeply
/// recursive program must hit AlloyScript's own fuel/depth limits —
/// never the host process stack. (The stack is virtual reservation;
/// pages commit only as used.)
pub fn eval_source(source: &str) -> Result<(String, Vec<String>), String> {
    eval_source_with_host_inner(source, None)
}

/// Like `eval_source`, but `photon.*` calls (other than the core
/// `photon.log` / `photon.time`) are delegated to `host`.
pub fn eval_source_with_host<F>(source: &str, host: F) -> Result<(String, Vec<String>), String>
where
    F: FnMut(&str, Vec<Object>) -> Result<Object, String> + Send + 'static,
{
    eval_source_with_host_inner(source, Some(Box::new(host) as HostFn))
}

fn eval_source_with_host_inner(
    source: &str,
    host: Option<HostFn>,
) -> Result<(String, Vec<String>), String> {
    let owned = source.to_string();
    let handle = std::thread::Builder::new()
        .name("alloyscript-eval".to_string())
        .stack_size(512 * 1024 * 1024)
        .spawn(move || eval_source_inner(&owned, host))
        .map_err(|e| format!("spawn eval thread: {}", e))?;
    match handle.join() {
        Ok(result) => result,
        Err(_) => Err("alloyscript worker panicked".to_string()),
    }
}

fn eval_source_inner(
    source: &str,
    host: Option<HostFn>,
) -> Result<(String, Vec<String>), String> {
    let lexer = Lexer::new(source);
    let mut parser = Parser::new(lexer);
    let program = parser.parse_program()?;
    let env = Env::new();
    let mut interpreter = Interpreter::new().with_timeout(30).with_host_opt(host);
    let result = interpreter.eval_program(&program, &env)?;
    Ok((result.to_string(), interpreter.output))
}
