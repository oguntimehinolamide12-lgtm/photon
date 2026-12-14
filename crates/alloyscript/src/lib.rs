//! AlloyScript — our own programming language.
//!
//! Bootstrap strategy (the same one Rust, Go and C# used): the first
//! compiler/interpreter is written in the host language (Rust). Once the
//! language is strong enough on its own terms, it becomes self-hosting.
//! Photon itself is written in Rust; AlloyScript writes Photon *apps*,
//! plugins and workflows from day one, and grows toward writing Photon.
//!
//! Surface: ints (radix forms), floats, strings (escapes +
//! `${}` interpolation), booleans, `null`, records, arrays,
//! `let`/destructuring/assignment (incl. compound/index/member paths
//! and `++`/`--`), functions with closures, defaults, variadic rest,
//! arrow bodies and recursion, `if`/`else if`, ternary, `??`, `match`,
//! `while`/`loop`/`for` (indexed too), `break`/`continue`, `try`/`catch`,
//! `&&`/`||` (and word forms), bitwise/shift/power operators, deep
//! equality, `in`, pipe, ranges, spread, `import "path.as";`
//! (optionally `as name`), and a broad stdlib (JSON, printf formatting,
//! parsing/conversions, functional + collection/record helpers,
//! encodings, deterministic random/hash). Tree-walking interpreter,
//! zero dependencies, fuel + depth + wall-clock limited. See SPEC.md.

pub mod font;
pub mod format;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::rc::Rc;

// ───────────────────────────── Tokens ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Illegal(char),
    BadNumber(String),
    Eof,
    Ident(String),
    Int(i64),
    Float(f64),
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
    Colon,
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
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    PlusPlus,
    MinusMinus,
    Question,
    NullCoalesce,
    QuestionDot,
    Caret,
    Tilde,
    Amp,
    Pipe,
    Shl,
    Shr,
    Pow,
    Ellipsis,
    FatArrow,
    Match,
    Loop,
    Null,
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
        "null" | "undefined" => Token::Null,
        "match" => Token::Match,
        "loop" => Token::Loop,
        "and" => Token::AndAnd,
        "or" => Token::OrOr,
        "not" => Token::Bang,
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
                } else if self.peek_char() == '>' {
                    self.read_char();
                    Token::FatArrow
                } else {
                    Token::Assign
                }
            }
            '+' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::PlusEq
                } else if self.peek_char() == '+' {
                    self.read_char();
                    Token::PlusPlus
                } else {
                    Token::Plus
                }
            }
            '-' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::MinusEq
                } else if self.peek_char() == '-' {
                    self.read_char();
                    Token::MinusMinus
                } else {
                    Token::Minus
                }
            }
            '!' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::NotEq
                } else {
                    Token::Bang
                }
            }
            '*' => {
                if self.peek_char() == '*' {
                    self.read_char();
                    Token::Pow
                } else if self.peek_char() == '=' {
                    self.read_char();
                    Token::StarEq
                } else {
                    Token::Asterisk
                }
            }
            '/' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::SlashEq
                } else {
                    Token::Slash
                }
            }
            '%' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::PercentEq
                } else {
                    Token::Percent
                }
            }
            '<' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::LtEq
                } else if self.peek_char() == '<' {
                    self.read_char();
                    Token::Shl
                } else {
                    Token::Lt
                }
            }
            '>' => {
                if self.peek_char() == '=' {
                    self.read_char();
                    Token::GtEq
                } else if self.peek_char() == '>' {
                    self.read_char();
                    Token::Shr
                } else {
                    Token::Gt
                }
            }
            '^' => Token::Caret,
            '~' => Token::Tilde,
            '?' => {
                if self.peek_char() == '?' {
                    self.read_char();
                    Token::NullCoalesce
                } else if self.peek_char() == '.' {
                    self.read_char();
                    Token::QuestionDot
                } else {
                    Token::Question
                }
            }
            ',' => Token::Comma,
            ';' => Token::Semicolon,
            '.' => {
                if self.peek_char() == '?' {
                    self.read_char();
                    Token::QuestionDot
                } else if self.peek_char() == '.' {
                    self.read_char();
                    if self.peek_char() == '.' {
                        self.read_char();
                        Token::Ellipsis
                    } else if self.peek_char() == '=' {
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
            ':' => Token::Colon,
            '&' => {
                if self.peek_char() == '&' {
                    self.read_char();
                    Token::AndAnd
                } else {
                    Token::Amp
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
                    Token::Pipe
                }
            }
            '"' | '`' | '\'' => Token::Str(self.read_string_delim(self.ch)),
            '\0' => Token::Eof,
            c if is_letter(c) => return lookup_ident(&self.read_identifier()),
            c if c.is_ascii_digit() => return self.read_number_token(),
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
            if self.ch == '/' && self.peek_char() == '*' {
                self.read_char(); // '/'
                self.read_char(); // '*'
                while self.ch != '\0' && !(self.ch == '*' && self.peek_char() == '/') {
                    self.read_char();
                }
                if self.ch != '\0' {
                    self.read_char(); // '*'
                    self.read_char(); // '/'
                }
            } else if self.ch == '/' && self.peek_char() == '/' {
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

    fn read_number_token(&mut self) -> Token {
        // Radix-prefixed integers: 0xRRGGBB, 0b1010, 0o777 (underscores ok).
        if self.ch == '0' && matches!(self.peek_char(), 'x' | 'b' | 'o') {
            let radix = match self.peek_char() {
                'x' => 16,
                'b' => 2,
                _ => 8,
            };
            self.read_char(); // consume prefix letter -> ch is first digit (or next)
            self.read_char();
            let start = self.pos - 1;
            while self.ch == '_' || self.ch.to_digit(radix).is_some() {
                self.read_char();
            }
            let text: String = self.input[start..self.pos - 1]
                .iter()
                .filter(|c| **c != '_')
                .collect();
            return match i64::from_str_radix(&text, radix) {
                Ok(v) => Token::Int(v),
                Err(_) => Token::BadNumber(text),
            };
        }
        let start = self.pos - 1;
        while self.ch.is_ascii_digit() || self.ch == '_' {
            self.read_char();
        }
        // Fractional part only when '.' is followed by a digit, so
        // ranges (1..4) and member access (1.foo) still lex correctly.
        let mut is_float = false;
        if self.ch == '.' && self.peek_char().is_ascii_digit() {
            is_float = true;
            self.read_char(); // '.'
            while self.ch.is_ascii_digit() || self.ch == '_' {
                self.read_char();
            }
        }
        if self.ch == 'e' || self.ch == 'E' {
            // Exponent: only consume when digits (optionally signed) follow.
            let save_pos = self.pos;
            let save_ch = self.ch;
            self.read_char();
            if self.ch == '-' || self.ch == '+' {
                self.read_char();
            }
            if self.ch.is_ascii_digit() {
                is_float = true;
                while self.ch.is_ascii_digit() || self.ch == '_' {
                    self.read_char();
                }
            } else {
                // Not an exponent after all: rewind one token stream is
                // complex; treat the consumed chars as part of number
                // text (parse fails -> BadNumber token — rare and only
                // for malformed input like `1e`).
                let _ = (save_pos, save_ch);
            }
        }
        let text: String = self.input[start..self.pos - 1]
            .iter()
            .filter(|c| **c != '_')
            .collect();
        if is_float {
            match text.parse::<f64>() {
                Ok(v) => Token::Float(v),
                Err(_) => Token::BadNumber(text),
            }
        } else {
            match text.parse::<i64>() {
                Ok(v) => Token::Int(v),
                Err(_) => Token::BadNumber(text),
            }
        }
    }

    fn read_string_delim(&mut self, delim: char) -> String {
        // self.ch is the opening quote/backtick/apostrophe.
        self.read_char();
        let mut out = String::new();
        loop {
            match self.ch {
                c if c == delim || c == '\0' => break,
                '\\' => {
                    self.read_char();
                    match self.ch {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        '0' => out.push('\0'),
                        '\\' => out.push('\\'),
                        '"' => out.push('"'),
                        // Escaped dollar: sentinel so interpolation
                        // parsing can tell it from a real `${`.
                        '$' => out.push('\u{1}'),
                        'x' => {
                            let mut v: u32 = 0;
                            for _ in 0..2 {
                                self.read_char();
                                v = v * 16 + self.ch.to_digit(16).unwrap_or(0);
                            }
                            out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                        }
                        'u' => {
                            let mut v: u32 = 0;
                            if self.peek_char() == '{' {
                                self.read_char(); // '{'
                                loop {
                                    self.read_char();
                                    if self.ch == '}' || self.ch == '\0' {
                                        break;
                                    }
                                    v = v * 16 + self.ch.to_digit(16).unwrap_or(0);
                                }
                            } else {
                                for _ in 0..4 {
                                    self.read_char();
                                    v = v * 16 + self.ch.to_digit(16).unwrap_or(0);
                                }
                            }
                            out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                        }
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

/// Destructuring/match pattern. `Literal` holds a literal expression
/// (int/float/string/bool/null, optionally negated); matching evaluates
/// it and compares by deep equality.
#[derive(Debug, Clone)]
pub enum Pattern {
    Name(String),
    Literal(Box<Expr>),
    Array {
        items: Vec<Pattern>,
        rest: Option<String>,
    },
    Record {
        fields: Vec<(String, Pattern)>,
        rest: Option<String>,
    },
}

/// One arm of a `match` expression.
#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Int(i64),
    Float(f64),
    Str(String),
    Record(Vec<(String, Expr)>),
    Bool(bool),
    Null,
    Spread(Box<Expr>),
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
    },
    CompoundAssign {
        target: Box<Expr>,
        op: String,
        value: Box<Expr>,
    },
    MemberAssign {
        object: Box<Expr>,
        name: String,
        value: Box<Expr>,
    },
    Postfix {
        target: Box<Expr>,
        op: String,
    },
    DestructureAssign {
        pattern: Pattern,
        value: Box<Expr>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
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
        defaults: Vec<Option<Expr>>,
        variadic: Option<String>,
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
        optional: bool,
    },
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        value: Expr,
        span: (usize, usize),
    },
    LetDestructure {
        pattern: Pattern,
        value: Expr,
        span: (usize, usize),
    },
    Loop {
        body: Vec<Stmt>,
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
        index_name: Option<String>,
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
            | Stmt::LetDestructure { span, .. }
            | Stmt::Loop { span, .. }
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
#[allow(dead_code)]
enum Prec {
    Lowest,
    Assign,
    Ternary,
    Pipe,
    NullCoalesce,
    Or,
    And,
    BitOr,
    BitXor,
    BitAnd,
    Equals,
    LessGreater,
    Shift,
    Sum,
    Product,
    Range,
    Power,
    Prefix,
    Call,
}

fn token_prec(tok: &Token) -> Prec {
    match tok {
        Token::Assign
        | Token::PlusEq
        | Token::MinusEq
        | Token::StarEq
        | Token::SlashEq
        | Token::PercentEq => Prec::Assign,
        Token::Question => Prec::Ternary,
        Token::PipeGt => Prec::Pipe,
        Token::NullCoalesce => Prec::NullCoalesce,
        Token::OrOr => Prec::Or,
        Token::AndAnd => Prec::And,
        Token::Pipe => Prec::BitOr,
        Token::Caret => Prec::BitXor,
        Token::Amp => Prec::BitAnd,
        Token::EqEq | Token::NotEq => Prec::Equals,
        Token::Lt | Token::Gt | Token::LtEq | Token::GtEq | Token::In => Prec::LessGreater,
        Token::Shl | Token::Shr => Prec::Shift,
        Token::Plus | Token::Minus => Prec::Sum,
        Token::Asterisk | Token::Slash | Token::Percent => Prec::Product,
        Token::DotDot | Token::DotDotEq => Prec::Range,
        Token::Pow => Prec::Power,
        Token::LParen | Token::LBracket | Token::Dot | Token::QuestionDot
        | Token::PlusPlus | Token::MinusMinus => Prec::Call,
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
            Token::Loop => self.parse_loop(span),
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

    fn parse_loop(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        // cur is `loop`
        self.expect_peek(&Token::LBrace, "{")?;
        let body = self.parse_block()?;
        if self.peek == Token::Semicolon {
            self.next_token();
        }
        Ok(Stmt::Loop { body, span })
    }

    fn parse_for(&mut self, span: (usize, usize)) -> Result<Stmt, String> {
        // cur is `for`
        self.expect_peek(&Token::LParen, "(")?;
        self.next_token();
        let first = match &self.cur {
            Token::Ident(n) => n.clone(),
            other => return Err(format!("expected identifier after for, got {:?}", other)),
        };
        // Indexed form: `for (index, value in iterable)`.
        let (index_name, name) = if self.peek == Token::Comma {
            self.next_token(); // cur = ','
            self.next_token(); // cur = value name
            let second = match &self.cur {
                Token::Ident(n) => n.clone(),
                other => {
                    return Err(format!(
                        "expected value identifier after comma in for, got {:?}",
                        other
                    ))
                }
            };
            (Some(first), second)
        } else {
            (None, first)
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
            index_name,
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
        if matches!(self.cur, Token::LBracket | Token::LBrace) {
            let pattern = self.parse_pattern()?;
            if self.peek != Token::Assign {
                return Err(format!(
                    "expected = after destructuring pattern, got {:?}",
                    self.peek
                ));
            }
            self.next_token(); // cur = '='
            self.next_token(); // cur = value start
            let value = self.parse_expression(Prec::Lowest)?;
            if self.peek == Token::Semicolon {
                self.next_token();
            }
            return Ok(Stmt::LetDestructure {
                pattern,
                value,
                span,
            });
        }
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
            Token::Float(v) => Ok(Expr::Float(*v)),
            Token::BadNumber(text) => {
                Err(format!("invalid or out-of-range number literal: {}", text))
            }
            Token::LBrace => self.parse_record(),
            Token::Str(s) => self.parse_string_literal(s.clone()),
            Token::True => Ok(Expr::Bool(true)),
            Token::False => Ok(Expr::Bool(false)),
            Token::Null => Ok(Expr::Null),
            Token::Match => self.parse_match(),
            Token::Bang | Token::Minus | Token::Plus | Token::Tilde => {
                let op = match self.cur {
                    Token::Bang => "!",
                    Token::Minus => "-",
                    Token::Plus => "+",
                    _ => "~",
                }
                .to_string();
                self.next_token();
                // Operand binds looser than `**`/calls but tighter than
                // ranges: `-2**2` is `-(2**2)`, `-1..3` is `(-1)..3`.
                let right = self.parse_expression(Prec::Range)?;
                Ok(Expr::Prefix(op, Box::new(right)))
            }
            Token::PlusPlus | Token::MinusMinus => {
                let op = if self.cur == Token::PlusPlus { "++" } else { "--" }.to_string();
                self.next_token();
                let right = self.parse_expression(Prec::Range)?;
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

    /// An array/call element, possibly `...spread`.
    fn parse_spread_element(&mut self) -> Result<Expr, String> {
        if self.cur == Token::Ellipsis {
            self.next_token();
            let inner = self.parse_expression(Prec::Range)?;
            Ok(Expr::Spread(Box::new(inner)))
        } else {
            self.parse_expression(Prec::Lowest)
        }
    }

    fn parse_record(&mut self) -> Result<Expr, String> {
        // cur is '{'
        let mut entries: Vec<(String, Expr)> = Vec::new();
        if self.peek == Token::RBrace {
            self.next_token();
            return Ok(Expr::Record(entries));
        }
        loop {
            self.next_token();
            let (key, ident_key) = match &self.cur {
                Token::Ident(n) => (n.clone(), true),
                Token::Str(s) => {
                    if s.contains("${") {
                        return Err("interpolated record keys are not supported".to_string());
                    }
                    (s.replace('\u{1}', "$"), false)
                }
                other => {
                    return Err(format!(
                        "expected field name in record literal, got {:?}",
                        other
                    ))
                }
            };
            let value = if self.peek == Token::Colon {
                self.expect_peek(&Token::Colon, ":")?;
                self.next_token();
                self.parse_expression(Prec::Lowest)?
            } else if ident_key {
                // Shorthand `{x, y}` ≡ `{x: x, y: y}`.
                Expr::Ident(key.clone())
            } else {
                return Err(format!(
                    "expected : after record key {:?}, got {:?}",
                    key, self.peek
                ));
            };
            entries.push((key, value));
            if self.peek == Token::Comma {
                self.next_token();
                if self.peek == Token::RBrace {
                    break;
                }
                continue;
            }
            break;
        }
        if self.peek != Token::RBrace {
            return Err(format!("expected }} after record, got {:?}", self.peek));
        }
        self.next_token();
        Ok(Expr::Record(entries))
    }

    fn parse_array(&mut self) -> Result<Expr, String> {
        // cur is '['
        let mut elements = Vec::new();
        if self.peek == Token::RBracket {
            self.next_token();
            return Ok(Expr::Array(elements));
        }
        self.next_token();
        elements.push(self.parse_spread_element()?);
        while self.peek == Token::Comma {
            self.next_token();
            if self.peek == Token::RBracket {
                break;
            }
            self.next_token();
            elements.push(self.parse_spread_element()?);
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
        if self.peek == Token::Dot || self.peek == Token::QuestionDot {
            let optional = self.peek == Token::QuestionDot;
            self.next_token(); // cur = '.' / '?.'
            self.next_token(); // cur = member name
            let name = match &self.cur {
                Token::Ident(n) => n.clone(),
                other => return Err(format!("expected member name after ., got {:?}", other)),
            };
            return Ok(Expr::Member {
                object: Box::new(left),
                name,
                optional,
            });
        }
        if self.peek == Token::Question {
            self.next_token(); // cur = '?'
            self.next_token(); // cur = then-branch start
            let then = self.parse_expression(Prec::Lowest)?;
            if self.peek != Token::Colon {
                return Err(format!("expected : in ternary, got {:?}", self.peek));
            }
            self.next_token(); // cur = ':'
            self.next_token(); // cur = else-branch start
            let els = self.parse_expression(Prec::Ternary)?;
            return Ok(Expr::Ternary {
                cond: Box::new(left),
                then: Box::new(then),
                els: Box::new(els),
            });
        }
        if matches!(
            self.peek,
            Token::PlusEq | Token::MinusEq | Token::StarEq | Token::SlashEq | Token::PercentEq
        ) {
            let op = match self.peek {
                Token::PlusEq => "+",
                Token::MinusEq => "-",
                Token::StarEq => "*",
                Token::SlashEq => "/",
                _ => "%",
            }
            .to_string();
            if !matches!(left, Expr::Ident(_) | Expr::Index { .. } | Expr::Member { .. }) {
                return Err(format!(
                    "compound assignment target must be a variable, index, or field"
                ));
            }
            self.next_token(); // cur = '+='
            self.next_token(); // cur = value start
            let value = self.parse_expression(Prec::Lowest)?;
            return Ok(Expr::CompoundAssign {
                target: Box::new(left),
                op,
                value: Box::new(value),
            });
        }
        if matches!(self.peek, Token::PlusPlus | Token::MinusMinus) {
            let op = if self.peek == Token::PlusPlus { "++" } else { "--" }.to_string();
            if !matches!(left, Expr::Ident(_) | Expr::Index { .. } | Expr::Member { .. }) {
                return Err("++/-- target must be a variable, index, or field".to_string());
            }
            self.next_token(); // cur = '++' / '--'
            return Ok(Expr::Postfix {
                target: Box::new(left),
                op,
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
                Expr::Member {
                    object,
                    name,
                    optional: false,
                } => Expr::MemberAssign {
                    object,
                    name,
                    value: Box::new(value),
                },
                Expr::Member { .. } => {
                    return Err("cannot assign through ?. (optional member)".to_string())
                }
                Expr::Array(_) | Expr::Record(_) => {
                    let pattern = expr_to_pattern(&left)?;
                    Expr::DestructureAssign {
                        pattern,
                        value: Box::new(value),
                    }
                }
                _ => {
                    return Err(
                        "assignment target must be an identifier, index, field, or pattern"
                            .to_string(),
                    )
                }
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
            Token::Pow => "**",
            Token::Amp => "&",
            Token::Pipe => "|",
            Token::Caret => "^",
            Token::Shl => "<<",
            Token::Shr => ">>",
            Token::In => "in",
            Token::NullCoalesce => "??",
            other => return Err(format!("unexpected infix token {:?}", other)),
        }
        .to_string();
        let precedence = token_prec(&self.peek);
        self.next_token(); // cur = operator
        self.next_token(); // cur = right start
        // `**` is right-associative: parse its right operand at Product
        // precedence so a following `**` binds into it.
        let right = if op == "**" {
            self.parse_expression(Prec::Product)?
        } else {
            self.parse_expression(precedence)?
        };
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
            if self.peek == Token::If {
                // `else if (...) { ... }` sugar: wrap the nested if as
                // the sole statement of the alternative block.
                self.next_token(); // cur = if
                let nested = self.parse_if()?;
                Some(vec![Stmt::Expr {
                    value: nested,
                    span: self.cur_span,
                }])
            } else if self.peek == Token::LBrace {
                self.next_token();
                Some(self.parse_block()?)
            } else {
                return Err(format!(
                    "expected {{ or if after else, got {:?}",
                    self.peek
                ));
            }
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
        let (params, defaults, variadic) = self.parse_fn_params()?;
        if self.peek == Token::FatArrow {
            // Single-expression body: `fn(x) => x * 2`.
            self.next_token(); // cur = '=>'
            self.next_token(); // cur = body start
            let expr = self.parse_expression(Prec::Lowest)?;
            let body = vec![Stmt::Expr {
                value: expr,
                span: self.cur_span,
            }];
            return Ok(Expr::Fn {
                params,
                defaults,
                variadic,
                body,
            });
        }
        if self.peek != Token::LBrace {
            return Err(format!("expected {{ in fn literal, got {:?}", self.peek));
        }
        self.next_token(); // cur = '{'
        let body = self.parse_block()?;
        Ok(Expr::Fn {
            params,
            defaults,
            variadic,
            body,
        })
    }

    fn parse_fn_params(
        &mut self,
    ) -> Result<(Vec<String>, Vec<Option<Expr>>, Option<String>), String> {
        let mut params: Vec<String> = Vec::new();
        let mut defaults: Vec<Option<Expr>> = Vec::new();
        let mut variadic: Option<String> = None;
        if self.peek == Token::RParen {
            self.next_token();
            return Ok((params, defaults, variadic));
        }
        let mut seen_default = false;
        loop {
            self.next_token();
            if self.cur == Token::Ellipsis {
                self.next_token();
                match &self.cur {
                    Token::Ident(n) => variadic = Some(n.clone()),
                    other => {
                        return Err(format!(
                            "expected rest parameter name after ..., got {:?}",
                            other
                        ))
                    }
                }
                break;
            }
            let name = match &self.cur {
                Token::Ident(n) => n.clone(),
                other => return Err(format!("expected parameter name, got {:?}", other)),
            };
            params.push(name);
            if self.peek == Token::Assign {
                seen_default = true;
                self.next_token(); // cur = '='
                self.next_token(); // cur = default start
                let default = self.parse_expression(Prec::Lowest)?;
                defaults.push(Some(default));
            } else {
                if seen_default {
                    return Err(
                        "parameters with defaults must come last (before ...rest)".to_string(),
                    );
                }
                defaults.push(None);
            }
            if self.peek == Token::Comma {
                self.next_token();
                if self.peek == Token::RParen {
                    break;
                }
                continue;
            }
            break;
        }
        if self.peek != Token::RParen {
            return Err(format!("expected ) in parameter list, got {:?}", self.peek));
        }
        self.next_token();
        Ok((params, defaults, variadic))
    }

    /// Parse a destructuring/match pattern. `cur` is at the pattern's
    /// first token on entry and at its last token on return.
    fn parse_pattern(&mut self) -> Result<Pattern, String> {
        match &self.cur {
            Token::Ident(n) => Ok(Pattern::Name(n.clone())),
            Token::Int(v) => Ok(Pattern::Literal(Box::new(Expr::Int(*v)))),
            Token::Float(v) => Ok(Pattern::Literal(Box::new(Expr::Float(*v)))),
            Token::Str(s) => Ok(Pattern::Literal(Box::new(self.parse_string_literal(s.clone())?))),
            Token::True => Ok(Pattern::Literal(Box::new(Expr::Bool(true)))),
            Token::False => Ok(Pattern::Literal(Box::new(Expr::Bool(false)))),
            Token::Null => Ok(Pattern::Literal(Box::new(Expr::Null))),
            Token::Minus => {
                self.next_token();
                match &self.cur {
                    Token::Int(v) => Ok(Pattern::Literal(Box::new(Expr::Int(-*v)))),
                    Token::Float(v) => Ok(Pattern::Literal(Box::new(Expr::Float(-*v)))),
                    other => {
                        return Err(format!(
                            "expected number after - in pattern, got {:?}",
                            other
                        ))
                    }
                }
            }
            Token::LBracket => {
                let mut items = Vec::new();
                let mut rest = None;
                if self.peek == Token::RBracket {
                    self.next_token();
                    return Ok(Pattern::Array { items, rest });
                }
                loop {
                    self.next_token();
                    if self.cur == Token::Ellipsis {
                        self.next_token();
                        match &self.cur {
                            Token::Ident(n) => rest = Some(n.clone()),
                            other => {
                                return Err(format!(
                                    "expected rest name after ... in pattern, got {:?}",
                                    other
                                ))
                            }
                        }
                        if self.peek != Token::RBracket {
                            return Err(format!(
                                "expected ] after pattern rest, got {:?}",
                                self.peek
                            ));
                        }
                        self.next_token();
                        break;
                    }
                    items.push(self.parse_pattern()?);
                    if self.peek == Token::Comma {
                        self.next_token();
                        if self.peek == Token::RBracket {
                            self.next_token();
                            break;
                        }
                        continue;
                    }
                    if self.peek == Token::RBracket {
                        self.next_token();
                    }
                    break;
                }
                Ok(Pattern::Array { items, rest })
            }
            Token::LBrace => {
                let mut fields = Vec::new();
                let mut rest = None;
                if self.peek == Token::RBrace {
                    self.next_token();
                    return Ok(Pattern::Record { fields, rest });
                }
                loop {
                    self.next_token();
                    if self.cur == Token::Ellipsis {
                        self.next_token();
                        match &self.cur {
                            Token::Ident(n) => rest = Some(n.clone()),
                            other => {
                                return Err(format!(
                                    "expected rest name after ... in pattern, got {:?}",
                                    other
                                ))
                            }
                        }
                        if self.peek != Token::RBrace {
                            return Err(format!(
                                "expected }} after pattern rest, got {:?}",
                                self.peek
                            ));
                        }
                        self.next_token();
                        break;
                    }
                    let (key, ident_key) = match &self.cur {
                        Token::Ident(n) => (n.clone(), true),
                        Token::Str(s) => (s.replace('\u{1}', "$"), false),
                        other => {
                            return Err(format!(
                                "expected field name in record pattern, got {:?}",
                                other
                            ))
                        }
                    };
                    let sub = if self.peek == Token::Colon {
                        self.next_token(); // cur = ':'
                        self.next_token(); // cur = sub-pattern start
                        self.parse_pattern()?
                    } else if ident_key {
                        Pattern::Name(key.clone())
                    } else {
                        return Err(format!(
                            "expected : after record pattern key {:?}, got {:?}",
                            key, self.peek
                        ));
                    };
                    fields.push((key, sub));
                    if self.peek == Token::Comma {
                        self.next_token();
                        if self.peek == Token::RBrace {
                            self.next_token();
                            break;
                        }
                        continue;
                    }
                    if self.peek == Token::RBrace {
                        self.next_token();
                    }
                    break;
                }
                Ok(Pattern::Record { fields, rest })
            }
            other => Err(format!("expected pattern, got {:?}", other)),
        }
    }

    fn parse_match(&mut self) -> Result<Expr, String> {
        // cur is `match`
        self.expect_peek(&Token::LParen, "(")?;
        self.next_token();
        let scrutinee = self.parse_expression(Prec::Lowest)?;
        self.expect_peek(&Token::RParen, ")")?;
        self.expect_peek(&Token::LBrace, "{")?;
        let mut arms = Vec::new();
        if self.peek == Token::RBrace {
            self.next_token();
            return Ok(Expr::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            });
        }
        loop {
            self.next_token(); // pattern start
            let pattern = self.parse_pattern()?;
            let guard = if matches!(&self.peek, Token::Ident(n) if n == "when") {
                self.next_token(); // cur = `when`
                self.next_token(); // cur = guard start
                Some(self.parse_expression(Prec::Lowest)?)
            } else {
                None
            };
            self.expect_peek(&Token::FatArrow, "=>")?;
            self.next_token(); // body start
            let body = self.parse_expression(Prec::Lowest)?;
            arms.push(MatchArm {
                pattern,
                guard,
                body,
            });
            if self.peek == Token::Comma {
                self.next_token();
                if self.peek == Token::RBrace {
                    self.next_token();
                    break;
                }
                continue;
            }
            if self.peek == Token::RBrace {
                self.next_token();
                break;
            }
            return Err(format!(
                "expected , or }} in match, got {:?}",
                self.peek
            ));
        }
        Ok(Expr::Match {
            scrutinee: Box::new(scrutinee),
            arms,
        })
    }

    fn parse_call_args(&mut self) -> Result<Vec<Expr>, String> {
        // cur is '('
        let mut args = Vec::new();
        if self.peek == Token::RParen {
            self.next_token();
            return Ok(args);
        }
        self.next_token();
        args.push(self.parse_spread_element()?);
        while self.peek == Token::Comma {
            self.next_token();
            if self.peek == Token::RParen {
                break;
            }
            self.next_token();
            args.push(self.parse_spread_element()?);
        }
        if self.peek != Token::RParen {
            return Err(format!("expected ) in call args, got {:?}", self.peek));
        }
        self.next_token();
        Ok(args)
    }
}

// ───────────────────────────── Interpreter ─────────────────────────────

/// One step of an assignment-target path (`a.b[0].c`).
#[derive(Debug, Clone)]
enum TargetStep {
    Index(Box<Expr>),
    Field(String),
}

/// Flatten an assignment target to (root variable, steps). The root
/// must be a plain identifier; intermediate values are read from the
/// cloned root value and written back wholesale (values are cloned
/// on read throughout the interpreter, so this preserves aliasing
/// semantics exactly like index assignment always did).
fn flatten_target(expr: &Expr) -> Result<(String, Vec<TargetStep>), String> {
    match expr {
        Expr::Ident(n) => Ok((n.clone(), Vec::new())),
        Expr::Index { left, index } => {
            let (root, mut steps) = flatten_target(left)?;
            steps.push(TargetStep::Index(index.clone()));
            Ok((root, steps))
        }
        Expr::Member {
            object,
            name,
            optional: false,
        } => {
            let (root, mut steps) = flatten_target(object)?;
            steps.push(TargetStep::Field(name.clone()));
            Ok((root, steps))
        }
        _ => Err("assignment target must be a variable, index, or field".to_string()),
    }
}

fn get_in_path(root: &Object, steps: &[Object]) -> Result<Object, String> {
    let mut current = root.clone();
    for step in steps {
        current = match (&current, step) {
            (Object::Array(items), Object::Int(i)) => {
                if *i < 0 || *i as usize >= items.len() {
                    return Err(format!(
                        "index out of bounds: {} (array len {})",
                        i,
                        items.len()
                    ));
                }
                items[*i as usize].clone()
            }
            (Object::Record(entries), Object::Str(key)) => entries
                .get(key)
                .cloned()
                .ok_or_else(|| format!("record has no field '{}'", key))?,
            (Object::Str(s), Object::Int(i)) => {
                let chars: Vec<char> = s.chars().collect();
                if *i < 0 || *i as usize >= chars.len() {
                    return Err(format!(
                        "index out of bounds: {} (string len {})",
                        i,
                        chars.len()
                    ));
                }
                Object::Str(chars[*i as usize].to_string())
            }
            _ => {
                return Err(format!(
                    "cannot index {} with {}",
                    type_name(&current),
                    type_name(step)
                ))
            }
        };
    }
    Ok(current)
}

fn set_in_path(current: &mut Object, steps: &[Object], value: Object) -> Result<(), String> {
    if steps.is_empty() {
        *current = value;
        return Ok(());
    }
    match (&steps[0], current) {
        (Object::Str(key), Object::Record(entries)) => {
            if steps.len() == 1 {
                entries.insert(key.clone(), value);
                Ok(())
            } else {
                let slot = entries.entry(key.clone()).or_insert(Object::Null);
                set_in_path(slot, &steps[1..], value)
            }
        }
        (Object::Int(i), Object::Array(items)) => {
            if *i < 0 || *i as usize >= items.len() {
                return Err(format!(
                    "index assignment out of bounds: {} (len {})",
                    i,
                    items.len()
                ));
            }
            if steps.len() == 1 {
                items[*i as usize] = value;
                Ok(())
            } else {
                set_in_path(&mut items[*i as usize], &steps[1..], value)
            }
        }
        (step, other) => Err(format!(
            "cannot assign {} into {}",
            type_name(step),
            type_name(other)
        )),
    }
}

/// Append spread elements (array items or string chars) to a list.
fn append_spread(out: &mut Vec<Object>, value: Object) -> Result<(), String> {
    match value {
        Object::Array(items) => {
            out.extend(items);
            Ok(())
        }
        Object::Str(s) => {
            out.extend(s.chars().map(|c| Object::Str(c.to_string())));
            Ok(())
        }
        other => Err(format!(
            "spread expects ARRAY or STRING, got {}",
            type_name(&other)
        )),
    }
}

/// Structural equality across all value types (int/float cross-compare).
fn values_equal(a: &Object, b: &Object) -> bool {
    match (a, b) {
        (Object::Int(x), Object::Int(y)) => x == y,
        (Object::Int(x), Object::Float(y)) => (*x as f64) == *y,
        (Object::Float(x), Object::Int(y)) => *x == (*y as f64),
        (Object::Float(x), Object::Float(y)) => x == y,
        (Object::Bool(x), Object::Bool(y)) => x == y,
        (Object::Str(x), Object::Str(y)) => x == y,
        (Object::Null, Object::Null) => true,
        (Object::Array(x), Object::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| values_equal(p, q))
        }
        (Object::Record(x), Object::Record(y)) => {
            x.len() == y.len()
                && x.iter().all(|(k, v)| match y.get(k) {
                    Some(other) => values_equal(v, other),
                    None => false,
                })
        }
        _ => false,
    }
}

/// Total ordering for comparable values (used by sort/min/max).
/// Numbers cross-compare; strings/bools lex; arrays element-wise;
/// records by sorted keys then values. Anything else is an error —
/// callers (sort) fall back to display-form comparison.
fn compare_values(a: &Object, b: &Object) -> Result<std::cmp::Ordering, String> {
    use std::cmp::Ordering;
    match (a, b) {
        (Object::Int(_), Object::Int(_))
        | (Object::Int(_), Object::Float(_))
        | (Object::Float(_), Object::Int(_))
        | (Object::Float(_), Object::Float(_)) => {
            let (x, y) = (to_f64(a)?, to_f64(b)?);
            Ok(x.partial_cmp(&y).unwrap_or(Ordering::Equal))
        }
        (Object::Str(x), Object::Str(y)) => Ok(x.cmp(y)),
        (Object::Bool(x), Object::Bool(y)) => Ok(x.cmp(y)),
        (Object::Null, Object::Null) => Ok(Ordering::Equal),
        (Object::Array(x), Object::Array(y)) => {
            for (p, q) in x.iter().zip(y.iter()) {
                let ord = compare_values(p, q)?;
                if ord != Ordering::Equal {
                    return Ok(ord);
                }
            }
            Ok(x.len().cmp(&y.len()))
        }
        (Object::Record(x), Object::Record(y)) => {
            let kx: Vec<&String> = x.keys().collect();
            let ky: Vec<&String> = y.keys().collect();
            let ord = kx.cmp(&ky);
            if ord != Ordering::Equal {
                return Ok(ord);
            }
            for k in kx {
                let inner = compare_values(&x[k], &y[k])?;
                if inner != Ordering::Equal {
                    return Ok(inner);
                }
            }
            Ok(Ordering::Equal)
        }
        _ => Err(format!(
            "cannot compare {} with {}",
            type_name(a),
            type_name(b)
        )),
    }
}

/// Convert an assignment-target expression tree into a Pattern
/// (used by `[a, b] = arr;` / `{x} = rec;` destructuring assignment).
fn expr_to_pattern(expr: &Expr) -> Result<Pattern, String> {
    match expr {
        Expr::Ident(n) => Ok(Pattern::Name(n.clone())),
        Expr::Int(_)
        | Expr::Float(_)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Null => Ok(Pattern::Literal(Box::new(expr.clone()))),
        Expr::Prefix(op, inner) if op == "-" => match &**inner {
            Expr::Int(_) | Expr::Float(_) => Ok(Pattern::Literal(Box::new(expr.clone()))),
            _ => Err("invalid destructuring target".to_string()),
        },
        Expr::Array(elements) => {
            let mut items = Vec::new();
            let mut rest = None;
            for (i, el) in elements.iter().enumerate() {
                match el {
                    Expr::Spread(inner) => {
                        if i != elements.len() - 1 {
                            return Err("pattern rest ... must come last".to_string());
                        }
                        match &**inner {
                            Expr::Ident(n) => rest = Some(n.clone()),
                            _ => return Err("pattern rest must be a name".to_string()),
                        }
                    }
                    other => items.push(expr_to_pattern(other)?),
                }
            }
            Ok(Pattern::Array { items, rest })
        }
        Expr::Record(entries) => {
            let mut fields = Vec::new();
            for (key, value) in entries {
                fields.push((key.clone(), expr_to_pattern(value)?));
            }
            Ok(Pattern::Record { fields, rest: None })
        }
        _ => Err("invalid destructuring target".to_string()),
    }
}

#[derive(Clone)]
pub struct CanvasData {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

#[derive(Clone)]
pub struct MeshMaterial {
    pub name: String,
    pub color: [u8; 3],
}

#[derive(Clone)]
pub struct MeshData {
    pub vertices: Vec<[f64; 3]>,
    pub faces: Vec<[u32; 3]>,
    /// Per-vertex UVs; empty means no UVs (OBJ export omits vt lines).
    pub uvs: Vec<[f64; 2]>,
    /// Shared like Canvas pixels: `mesh_material` pushes here and the
    /// returned index is immediately valid on every clone of the mesh.
    pub materials: Rc<RefCell<Vec<MeshMaterial>>>,
    /// Parallel to faces: material index per face, -1 = none.
    pub face_materials: Vec<i64>,
}

#[derive(Clone)]
pub enum Object {
    Int(i64),
    Float(f64),
    Record(std::collections::BTreeMap<String, Object>),
    Canvas(std::rc::Rc<std::cell::RefCell<CanvasData>>),
    Mesh(MeshData),
    Bool(bool),
    Str(String),
    Null,
    Return(Box<Object>),
    Function {
        params: Vec<String>,
        defaults: Vec<Option<Expr>>,
        variadic: Option<String>,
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
            Object::Float(v) => write!(f, "{}", v),
            Object::Record(entries) => {
                let parts: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v))
                    .collect();
                write!(f, "{{{}}}", parts.join(", "))
            }
            Object::Canvas(canvas) => {
                let data = canvas.borrow();
                write!(f, "<canvas {}x{}>", data.width, data.height)
            }
            Object::Mesh(mesh) => write!(
                f,
                "<mesh {} verts {} faces>",
                mesh.vertices.len(),
                mesh.faces.len()
            ),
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

// ───────────────────────── Graphics &amp; mesh helpers ─────────────────────────

fn to_f64(obj: &Object) -> Result<f64, String> {
    match obj {
        Object::Int(v) => Ok(*v as f64),
        Object::Float(v) => Ok(*v),
        other => Err(format!("expected number, got {}", type_name(other))),
    }
}

fn to_i64_round(obj: &Object) -> Result<i64, String> {
    Ok(to_f64(obj)?.round() as i64)
}

fn color_from(obj: &Object) -> Result<[u8; 4], String> {
    let clamp = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    match obj {
        Object::Int(v) => Ok([
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
            255,
        ]),
        Object::Array(items) if items.len() == 3 || items.len() == 4 => {
            let r = clamp(to_f64(&items[0])?);
            let g = clamp(to_f64(&items[1])?);
            let b = clamp(to_f64(&items[2])?);
            let a = if items.len() == 4 {
                clamp(to_f64(&items[3])?)
            } else {
                255
            };
            Ok([r, g, b, a])
        }
        Object::Record(entries) => {
            let get = |key: &str| -> Result<f64, String> {
                entries
                    .get(key)
                    .map(to_f64)
                    .transpose()?
                    .ok_or_else(|| format!("color record missing '{}'", key))
            };
            let a = match entries.get("a") {
                Some(v) => to_f64(v)?,
                None => 255.0,
            };
            Ok([clamp(get("r")?), clamp(get("g")?), clamp(get("b")?), clamp(a)])
        }
        other => Err(format!(
            "expected color ([r,g,b], [r,g,b,a], 0xRRGGBB int, or {{r,g,b}} record), got {}",
            type_name(other)
        )),
    }
}

fn canvas_from(obj: &Object) -> Result<std::rc::Rc<std::cell::RefCell<CanvasData>>, String> {
    match obj {
        Object::Canvas(c) => Ok(c.clone()),
        other => Err(format!("expected CANVAS, got {}", type_name(other))),
    }
}

fn lerp_color(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| (a[i] as f64 + (b[i] as f64 - a[i] as f64) * t).round() as u8)
}

fn set_px(data: &mut CanvasData, x: i64, y: i64, color: [u8; 4]) {
    if x < 0 || y < 0 || x as usize >= data.width || y as usize >= data.height {
        return;
    }
    let idx = y as usize * data.width + x as usize;
    if color[3] == 255 {
        data.pixels[idx] = color;
        return;
    }
    if color[3] == 0 {
        return;
    }
    // Straight-alpha "over" compositing.
    let dst = data.pixels[idx];
    let sa = color[3] as f32 / 255.0;
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    let blend = |s: u8, d: u8| (s as f32 * sa + d as f32 * (1.0 - sa)).round() as u8;
    data.pixels[idx] = [
        blend(color[0], dst[0]),
        blend(color[1], dst[1]),
        blend(color[2], dst[2]),
        (out_a * 255.0).round() as u8,
    ];
}

fn draw_line(data: &mut CanvasData, mut x0: i64, mut y0: i64, x1: i64, y1: i64, color: [u8; 4]) {
    // Bresenham
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        set_px(data, x0, y0, color);
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

fn points_from(obj: &Object) -> Result<Vec<(i64, i64)>, String> {
    let items = match obj {
        Object::Array(items) => items,
        other => return Err(format!("expected ARRAY of points, got {}", type_name(other))),
    };
    let mut out = Vec::new();
    for item in items {
        let point = match item {
            Object::Array(pair) if pair.len() == 2 => {
                (to_i64_round(&pair[0])?, to_i64_round(&pair[1])?)
            }
            Object::Record(entries) => {
                let gx = entries
                    .get("x")
                    .ok_or("point record missing 'x'")?;
                let gy = entries
                    .get("y")
                    .ok_or("point record missing 'y'")?;
                (to_i64_round(gx)?, to_i64_round(gy)?)
            }
            other => return Err(format!("expected point [x,y] or {{x,y}}, got {}", type_name(other))),
        };
        out.push(point);
    }
    Ok(out)
}

fn ensure_parent(path: &str) -> Result<(), String> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {}", parent.display(), e))?;
        }
    }
    Ok(())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for i in 0..256u32 {
        let mut c = i;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 };
        }
        table[i as usize] = c;
    }
    let mut crc = 0xffffffffu32;
    for &b in bytes {
        crc = table[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xffffffff
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in bytes.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

fn encode_png(data: &CanvasData) -> Vec<u8> {
    let mut raw: Vec<u8> = Vec::with_capacity(data.height * (1 + data.width * 3));
    for y in 0..data.height {
        raw.push(0); // filter: none
        for x in 0..data.width {
            let p = data.pixels[y * data.width + x];
            raw.extend_from_slice(&p[..3]);
        }
    }
    // zlib stream with stored (uncompressed) DEFLATE blocks
    let mut zlib: Vec<u8> = vec![0x78, 0x01];
    if raw.is_empty() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    let mut pos = 0;
    while pos < raw.len() {
        let end = usize::min(pos + 65535, raw.len());
        let block = &raw[pos..end];
        zlib.push(if end == raw.len() { 1 } else { 0 });
        zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
        pos = end;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        let mut crc_data: Vec<u8> = Vec::with_capacity(4 + body.len());
        crc_data.extend_from_slice(kind);
        crc_data.extend_from_slice(body);
        out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
    };

    let mut png: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr: Vec<u8> = Vec::new();
    ihdr.extend_from_slice(&(data.width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(data.height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit truecolor, no interlace
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn mesh_from(obj: &Object) -> Result<MeshData, String> {
    match obj {
        Object::Mesh(m) => Ok(m.clone()),
        other => Err(format!("expected MESH, got {}", type_name(other))),
    }
}

fn mesh_cube(size: f64) -> MeshData {
    let s = size / 2.0;
    // 24 verts (4 per face) so each face carries proper 0..1 UVs.
    let corners: [[f64; 3]; 8] = [
        [-s, -s, -s], [s, -s, -s], [s, s, -s], [-s, s, -s],
        [-s, -s, s], [s, -s, s], [s, s, s], [-s, s, s],
    ];
    let quads: [[usize; 4]; 6] = [
        [4, 5, 6, 7], // +z
        [0, 3, 2, 1], // -z
        [1, 2, 6, 5], // +x
        [0, 4, 7, 3], // -x
        [3, 7, 6, 2], // +y
        [0, 1, 5, 4], // -y
    ];
    let quad_uvs: [[f64; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut uvs: Vec<[f64; 2]> = Vec::new();
    let mut faces: Vec<[u32; 3]> = Vec::new();
    for quad in quads {
        let base = vertices.len() as u32;
        for (i, &corner) in quad.iter().enumerate() {
            vertices.push(corners[corner]);
            uvs.push(quad_uvs[i]);
        }
        faces.push([base, base + 1, base + 2]);
        faces.push([base, base + 2, base + 3]);
    }
    MeshData {
        vertices,
        faces,
        uvs,
        materials: Rc::new(RefCell::new(Vec::new())),
        face_materials: Vec::new(),
    }
}

fn mesh_sphere(radius: f64, seg: usize) -> MeshData {
    let seg = seg.max(3);
    let mut vertices: Vec<[f64; 3]> = vec![[0.0, radius, 0.0]];
    let mut uvs: Vec<[f64; 2]> = vec![[0.5, 1.0]];
    for i in 1..seg {
        let phi = std::f64::consts::PI * i as f64 / seg as f64;
        let ring_r = radius * phi.sin();
        let y = radius * phi.cos();
        for j in 0..seg {
            let theta = 2.0 * std::f64::consts::PI * j as f64 / seg as f64;
            vertices.push([ring_r * theta.sin(), y, ring_r * theta.cos()]);
            uvs.push([j as f64 / seg as f64, 1.0 - i as f64 / seg as f64]);
        }
    }
    let bottom = vertices.len();
    vertices.push([0.0, -radius, 0.0]);
    uvs.push([0.5, 0.0]);
    let ring_index = |ring: usize, j: usize| 1 + (ring - 1) * seg + (j % seg);
    let mut faces = Vec::new();
    for j in 0..seg {
        faces.push([0, ring_index(1, j + 1) as u32, ring_index(1, j) as u32]);
    }
    for i in 1..seg - 1 {
        for j in 0..seg {
            let a = ring_index(i, j) as u32;
            let b = ring_index(i, j + 1) as u32;
            let c = ring_index(i + 1, j + 1) as u32;
            let d = ring_index(i + 1, j) as u32;
            faces.push([a, b, c]);
            faces.push([a, c, d]);
        }
    }
    for j in 0..seg {
        faces.push([
            bottom as u32,
            ring_index(seg - 1, j) as u32,
            ring_index(seg - 1, j + 1) as u32,
        ]);
    }
    MeshData {
        vertices,
        faces,
        uvs,
        materials: Rc::new(RefCell::new(Vec::new())),
        face_materials: Vec::new(),
    }
}

fn mesh_cylinder(radius: f64, height: f64, seg: usize) -> MeshData {
    let seg = seg.max(3);
    let hh = height / 2.0;
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut uvs: Vec<[f64; 2]> = Vec::new();
    for j in 0..seg {
        let t = 2.0 * std::f64::consts::PI * j as f64 / seg as f64;
        vertices.push([radius * t.sin(), -hh, radius * t.cos()]);
        uvs.push([j as f64 / seg as f64, 0.0]);
    }
    for j in 0..seg {
        let t = 2.0 * std::f64::consts::PI * j as f64 / seg as f64;
        vertices.push([radius * t.sin(), hh, radius * t.cos()]);
        uvs.push([j as f64 / seg as f64, 1.0]);
    }
    let bottom_center = vertices.len();
    vertices.push([0.0, -hh, 0.0]);
    uvs.push([0.5, 0.0]);
    let top_center = vertices.len();
    vertices.push([0.0, hh, 0.0]);
    uvs.push([0.5, 1.0]);
    let mut faces = Vec::new();
    for j in 0..seg {
        let jn = (j + 1) % seg;
        faces.push([j as u32, jn as u32, (seg + jn) as u32]);
        faces.push([j as u32, (seg + jn) as u32, (seg + j) as u32]);
        faces.push([bottom_center as u32, jn as u32, j as u32]);
        faces.push([top_center as u32, (seg + j) as u32, (seg + jn) as u32]);
    }
    MeshData {
        vertices,
        faces,
        uvs,
        materials: Rc::new(RefCell::new(Vec::new())),
        face_materials: Vec::new(),
    }
}

fn mesh_cone(radius: f64, height: f64, seg: usize) -> MeshData {
    let seg = seg.max(3);
    let hh = height / 2.0;
    let mut vertices: Vec<[f64; 3]> = vec![[0.0, hh, 0.0]];
    let mut uvs: Vec<[f64; 2]> = vec![[0.5, 1.0]];
    for j in 0..seg {
        let t = 2.0 * std::f64::consts::PI * j as f64 / seg as f64;
        vertices.push([radius * t.sin(), -hh, radius * t.cos()]);
        uvs.push([j as f64 / seg as f64, 0.0]);
    }
    let base_center = vertices.len();
    vertices.push([0.0, -hh, 0.0]);
    uvs.push([0.5, 0.0]);
    let mut faces = Vec::new();
    for j in 0..seg {
        let a = 1 + j;
        let b = 1 + (j + 1) % seg;
        faces.push([0, b as u32, a as u32]);
        faces.push([base_center as u32, b as u32, a as u32]);
    }
    MeshData {
        vertices,
        faces,
        uvs,
        materials: Rc::new(RefCell::new(Vec::new())),
        face_materials: Vec::new(),
    }
}

fn rotate_point(p: [f64; 3], axis: &str, degrees: f64) -> [f64; 3] {
    let rad = degrees * std::f64::consts::PI / 180.0;
    let (c, s) = (rad.cos(), rad.sin());
    let [x, y, z] = p;
    match axis {
        "x" => [x, y * c - z * s, y * s + z * c],
        "y" => [x * c + z * s, y, -x * s + z * c],
        _ => [x * c - y * s, x * s + y * c, z],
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
    /// Deterministic xorshift64* state for `random*` builtins: same
    /// seed + same calls = same sequence, every run (reproducible art,
    /// tests, games). Reseed with `seed_random(n)`.
    rng_state: u64,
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
        Self::with_limits(1_000_000, 1000)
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
            rng_state: 0x243F6A8885A308D3,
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

    /// xorshift64*; state must never be 0 (seed_random guards that).
    fn next_random_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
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
            Stmt::LetDestructure {
                pattern, value, ..
            } => {
                let val = self.eval_expr(value, env)?;
                if !self.match_pattern(pattern, &val, env)? {
                    return Err("destructuring pattern does not match value".to_string());
                }
                Ok(val)
            }
            Stmt::Loop { body, .. } => {
                loop {
                    self.spend()?;
                    match self.eval_block(body, env)? {
                        Object::Return(value) => return Ok(Object::Return(value)),
                        Object::Break => break,
                        _ => {}
                    }
                }
                Ok(Object::Null)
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
                index_name,
                name,
                iterable,
                body,
                ..
            } => {
                let items: Vec<Object> = match self.eval_expr(iterable, env)? {
                    Object::Array(items) => items,
                    Object::Str(s) => s
                        .chars()
                        .map(|c| Object::Str(c.to_string()))
                        .collect::<Vec<Object>>(),
                    Object::Record(entries) => entries
                        .keys()
                        .map(|k| Object::Str(k.clone()))
                        .collect(),
                    Object::Int(n) => {
                        if n < 0 || n > 100_001 {
                            return Err("for over INTEGER expects 0 <= n <= 100001".to_string());
                        }
                        (0..n).map(Object::Int).collect()
                    }
                    other => {
                        return Err(format!(
                            "for expects ARRAY, STRING, RECORD, or INTEGER, got {}",
                            type_name(&other)
                        ))
                    }
                };
                for (position, item) in items.into_iter().enumerate() {
                    self.spend()?;
                    if let Some(index_name) = index_name {
                        env.set(index_name, Object::Int(position as i64));
                    }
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
            Expr::Float(v) => Ok(Object::Float(*v)),
            Expr::Record(entries) => {
                let mut map = std::collections::BTreeMap::new();
                for (key, value_expr) in entries {
                    let value = self.eval_expr(value_expr, env)?;
                    map.insert(key.clone(), value);
                }
                Ok(Object::Record(map))
            }
            Expr::Str(s) => Ok(Object::Str(s.clone())),
            Expr::Bool(v) => Ok(Object::Bool(*v)),
            Expr::Null => Ok(Object::Null),
            Expr::Spread(_) => Err("spread ... is only valid in array literals and call arguments".to_string()),
            Expr::Ident(name) => match env.get(name) {
                Some(v) => Ok(v),
                None => match name.as_str() {
                    "print" | "len" | "type" | "assert" | "locals" | "str" | "code_at"
                    | "index_of" | "upper" | "lower" | "trim" | "split"
                    | "join" | "contains" | "replace" | "abs" | "min" | "max" | "sin"
                    | "cos" | "tan" | "sqrt" | "floor" | "ceil" | "round" | "pow"
                    | "canvas" | "px" | "px_get" | "fill" | "line" | "rect"
                    | "rect_fill" | "circle" | "circle_fill" | "ellipse"
                    | "ellipse_fill" | "polygon" | "polygon_fill" | "save_png"
                    | "save_text" | "mesh_cube" | "mesh_sphere" | "mesh_cylinder"
                    | "mesh_cone" | "mesh_translate" | "mesh_rotate" | "mesh_scale"
                    | "mesh_merge" | "save_obj" | "save_stl" | "json_parse"
                    | "json_stringify" | "map" | "filter" | "reduce" | "keys"
                    | "values" | "has" | "slice" | "repeat" | "reverse"
                    | "starts_with" | "ends_with" | "pi" | "tau" | "range"
                    | "throw" | "error" | "fail" | "format" | "fmt" | "parse_int"
                    | "parse_float" | "int" | "float" | "bool" | "log" | "exp"
                    | "atan2" | "hypot" | "clamp" | "sign" | "is_nan" | "is_finite"
                    | "is_null" | "is_bool" | "is_int" | "is_float" | "is_number"
                    | "is_string" | "is_array" | "is_record" | "is_function" | "char"
                    | "pad_start" | "pad_end" | "trim_start" | "trim_end"
                    | "capitalize" | "title_case" | "lines" | "split_lines" | "words"
                    | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
                    | "url_encode" | "url_decode" | "now_ms" | "hash" | "seed_random"
                    | "random" | "random_int" | "random_choice" | "push" | "append"
                    | "insert" | "remove_at" | "remove" | "first" | "last" | "take"
                    | "drop" | "chunk" | "flatten" | "unique" | "zip" | "enumerate"
                    | "sum" | "product" | "sort" | "sorted" | "merge" | "get" | "pick"
                    | "omit" | "entries" | "from_entries" | "invert" | "sort_by"
                    | "group_by" | "any" | "all" | "find" | "find_index" | "count"
                    | "draw_text"
                    | "gradient_rect" | "gradient_circle_fill" | "mesh_material"
                    | "mesh_assign" | "mesh_skin" => {
                        Ok(Object::Builtin(name.clone()))
                    }
                    "photon" => Ok(Object::Namespace("photon".to_string())),
                    _ => Err(format!("identifier not found: {}", name)),
                },
            },
            Expr::Prefix(op, right) => {
                if op == "++" || op == "--" {
                    let (root, steps) = flatten_target(right)?;
                    let (current, step_values) = self.resolve_target(&root, &steps, env)?;
                    let existing = get_in_path(&current, &step_values)?;
                    let infix_op = if op == "++" { "+" } else { "-" };
                    let updated =
                        self.eval_infix(infix_op, existing, Object::Int(1))?;
                    self.commit_target(&root, current, &step_values, updated.clone(), env)?;
                    return Ok(updated);
                }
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
                    "??" => {
                        let left = self.eval_expr(left, env)?;
                        if matches!(left, Object::Null) {
                            self.eval_expr(right, env)
                        } else {
                            Ok(left)
                        }
                    }
                    "in" => {
                        let left = self.eval_expr(left, env)?;
                        let right = self.eval_expr(right, env)?;
                        let found = match (&left, &right) {
                            (_, Object::Array(items)) => {
                                items.iter().any(|item| values_equal(&left, item))
                            }
                            (Object::Str(needle), Object::Str(haystack)) => {
                                haystack.contains(needle.as_str())
                            }
                            (Object::Str(key), Object::Record(entries)) => {
                                entries.contains_key(key)
                            }
                            _ => {
                                return Err(format!(
                                    "in expects ARRAY, STRING, or RECORD on the right, got {}",
                                    type_name(&right)
                                ))
                            }
                        };
                        Ok(Object::Bool(found))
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
            Expr::Fn {
                params,
                defaults,
                variadic,
                body,
            } => Ok(Object::Function {
                params: params.clone(),
                defaults: defaults.clone(),
                variadic: variadic.clone(),
                body: body.clone(),
                env: env.clone(),
            }),
            Expr::Ternary { cond, then, els } => {
                let condition = self.eval_expr(cond, env)?;
                if is_truthy(&condition) {
                    self.eval_expr(then, env)
                } else {
                    self.eval_expr(els, env)
                }
            }
            Expr::Array(elements) => {
                let mut values = Vec::with_capacity(elements.len());
                for el in elements {
                    if let Expr::Spread(inner) = el {
                        append_spread(&mut values, self.eval_expr(inner, env)?)?;
                    } else {
                        values.push(self.eval_expr(el, env)?);
                    }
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
                let ascending = hi >= lo;
                let limit = if *inclusive {
                    hi
                } else if ascending {
                    hi.saturating_sub(1)
                } else {
                    hi.saturating_add(1)
                };
                let count = if ascending {
                    if limit >= lo { limit - lo + 1 } else { 0 }
                } else if limit <= lo {
                    lo - limit + 1
                } else {
                    0
                };
                if count > 100_001 {
                    return Err("range too large (max 100001 elements)".to_string());
                }
                let mut values = Vec::new();
                let mut current = lo;
                if ascending {
                    while current <= limit {
                        values.push(Object::Int(current));
                        current += 1;
                    }
                } else {
                    while current >= limit {
                        values.push(Object::Int(current));
                        current -= 1;
                    }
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
                let (root, mut steps) = flatten_target(target)?;
                steps.push(TargetStep::Index(index.clone()));
                let (current, step_values) = self.resolve_target(&root, &steps, env)?;
                let _ = current;
                let val = self.eval_expr(value, env)?;
                self.commit_target(&root, current, &step_values, val.clone(), env)?;
                Ok(val)
            }
            Expr::MemberAssign {
                object,
                name,
                value,
            } => {
                let (root, mut steps) = flatten_target(object)?;
                steps.push(TargetStep::Field(name.clone()));
                let (current, step_values) = self.resolve_target(&root, &steps, env)?;
                let val = self.eval_expr(value, env)?;
                self.commit_target(&root, current, &step_values, val.clone(), env)?;
                Ok(val)
            }
            Expr::CompoundAssign { target, op, value } => {
                let (root, steps) = flatten_target(target)?;
                let (current, step_values) = self.resolve_target(&root, &steps, env)?;
                let existing = get_in_path(&current, &step_values)?;
                let rhs = self.eval_expr(value, env)?;
                let updated = self.eval_infix(op, existing, rhs)?;
                self.commit_target(&root, current, &step_values, updated.clone(), env)?;
                Ok(updated)
            }
            Expr::Postfix { target, op } => {
                let (root, steps) = flatten_target(target)?;
                let (current, step_values) = self.resolve_target(&root, &steps, env)?;
                let existing = get_in_path(&current, &step_values)?;
                let infix_op = if op == "++" { "+" } else { "-" };
                let updated = self.eval_infix(infix_op, existing.clone(), Object::Int(1))?;
                self.commit_target(&root, current, &step_values, updated, env)?;
                Ok(existing)
            }
            Expr::DestructureAssign { pattern, value } => {
                let val = self.eval_expr(value, env)?;
                if !self.match_pattern(pattern, &val, env)? {
                    return Err("destructuring pattern does not match value".to_string());
                }
                Ok(val)
            }
            Expr::Match { scrutinee, arms } => {
                let value = self.eval_expr(scrutinee, env)?;
                for arm in arms {
                    let arm_env = Env::enclosed(env.clone());
                    if self.match_pattern(&arm.pattern, &value, &arm_env)? {
                        let guard_ok = match &arm.guard {
                            Some(guard) => {
                                is_truthy(&self.eval_expr(guard, &arm_env)?)
                            }
                            None => true,
                        };
                        if guard_ok {
                            return self.eval_expr(&arm.body, &arm_env);
                        }
                    }
                }
                Err("non-exhaustive match: no arm matched (add a `_` arm)".to_string())
            }
            Expr::Member {
                object,
                name,
                optional,
            } => {
                let obj = self.eval_expr(object, env)?;
                if *optional && matches!(obj, Object::Null) {
                    return Ok(Object::Null);
                }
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
                    Object::Record(entries) => entries
                        .get(name)
                        .cloned()
                        .ok_or_else(|| format!("record has no field '{}'", name)),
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
                    if let Expr::Spread(inner) = arg {
                        append_spread(&mut evaluated, self.eval_expr(inner, env)?)?;
                    } else {
                        evaluated.push(self.eval_expr(arg, env)?);
                    }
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

    /// Evaluate a flattened assignment path: fetch the root value and
    /// evaluate any index expressions (once, in order).
    fn resolve_target(
        &mut self,
        root: &str,
        steps: &[TargetStep],
        env: &Env,
    ) -> Result<(Object, Vec<Object>), String> {
        let current = env
            .get(root)
            .ok_or_else(|| format!("identifier not found: {}", root))?;
        let mut values = Vec::with_capacity(steps.len());
        for step in steps {
            values.push(match step {
                TargetStep::Index(expr) => self.eval_expr(expr, env)?,
                TargetStep::Field(name) => Object::Str(name.clone()),
            });
        }
        Ok((current, values))
    }

    /// Write `value` into a clone of the root value along `steps` and
    /// assign the result back to the root binding.
    fn commit_target(
        &self,
        root: &str,
        current: Object,
        steps: &[Object],
        value: Object,
        env: &Env,
    ) -> Result<(), String> {
        let mut updated = current;
        set_in_path(&mut updated, steps, value)?;
        if env.assign(root, updated) {
            Ok(())
        } else {
            Err(format!(
                "assignment to undeclared identifier: {} (declare it with let first)",
                root
            ))
        }
    }

    /// Try to match `value` against `pattern`, binding names in `env`.
    /// Returns false on mismatch (bindings made so far are kept; match
    /// arms use a child env so partial bindings never leak).
    fn match_pattern(
        &mut self,
        pattern: &Pattern,
        value: &Object,
        env: &Env,
    ) -> Result<bool, String> {
        match pattern {
            Pattern::Name(name) if name == "_" => Ok(true),
            Pattern::Name(name) => {
                env.set(name, value.clone());
                Ok(true)
            }
            Pattern::Literal(expr) => {
                let literal = self.eval_expr(expr, env)?;
                Ok(values_equal(&literal, value))
            }
            Pattern::Array { items, rest } => {
                let arr: Vec<Object> = match value {
                    Object::Array(items) => items.clone(),
                    Object::Str(s) => {
                        s.chars().map(|c| Object::Str(c.to_string())).collect()
                    }
                    _ => return Ok(false),
                };
                match rest {
                    None => {
                        if arr.len() != items.len() {
                            return Ok(false);
                        }
                    }
                    Some(_) => {
                        if arr.len() < items.len() {
                            return Ok(false);
                        }
                    }
                }
                for (i, item_pattern) in items.iter().enumerate() {
                    if !self.match_pattern(item_pattern, &arr[i], env)? {
                        return Ok(false);
                    }
                }
                if let Some(rest_name) = rest {
                    env.set(
                        rest_name,
                        Object::Array(arr[items.len()..].to_vec()),
                    );
                }
                Ok(true)
            }
            Pattern::Record { fields, rest } => {
                let entries = match value {
                    Object::Record(entries) => entries,
                    _ => return Ok(false),
                };
                for (key, sub_pattern) in fields {
                    let field_value = entries.get(key).cloned().unwrap_or(Object::Null);
                    if !self.match_pattern(sub_pattern, &field_value, env)? {
                        return Ok(false);
                    }
                }
                if let Some(rest_name) = rest {
                    let taken: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
                    let remaining: std::collections::BTreeMap<String, Object> = entries
                        .iter()
                        .filter(|(k, _)| !taken.contains(&k.as_str()))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    env.set(rest_name, Object::Record(remaining));
                }
                Ok(true)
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
            (Object::Record(entries), Object::Str(key)) => entries
                .get(key)
                .cloned()
                .ok_or_else(|| format!("record has no field '{}'", key)),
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
                Object::Int(v) => v
                    .checked_neg()
                    .map(Object::Int)
                    .ok_or_else(|| "integer overflow".to_string()),
                Object::Float(v) => Ok(Object::Float(-v)),
                other => Err(format!("unknown operator: -{}", type_name(&other))),
            },
            "+" => match right {
                Object::Int(_) | Object::Float(_) => Ok(right),
                other => Err(format!("unknown operator: +{}", type_name(&other))),
            },
            "~" => match right {
                Object::Int(v) => Ok(Object::Int(!v)),
                other => Err(format!("unknown operator: ~{}", type_name(&other))),
            },
            _ => Err(format!("unknown operator: {}", op)),
        }
    }

    fn eval_infix(&mut self, op: &str, left: Object, right: Object) -> Result<Object, String> {
        // Deep equality for every value type (arrays/records included).
        if op == "==" {
            return Ok(Object::Bool(values_equal(&left, &right)));
        }
        if op == "!=" {
            return Ok(Object::Bool(!values_equal(&left, &right)));
        }
        match (left.clone(), right.clone()) {
            (Object::Int(l), Object::Int(r)) => self.eval_int_infix(op, l, r),
            (Object::Float(l), Object::Float(r)) => self.eval_float_infix(op, l, r),
            (Object::Int(l), Object::Float(r)) => self.eval_float_infix(op, l as f64, r),
            (Object::Float(l), Object::Int(r)) => self.eval_float_infix(op, l, r as f64),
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
                "<" => Ok(Object::Bool(l < r)),
                ">" => Ok(Object::Bool(l > r)),
                "<=" => Ok(Object::Bool(l <= r)),
                ">=" => Ok(Object::Bool(l >= r)),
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

    fn eval_float_infix(&mut self, op: &str, l: f64, r: f64) -> Result<Object, String> {
        Ok(match op {
            "+" => Object::Float(l + r),
            "-" => Object::Float(l - r),
            "*" => Object::Float(l * r),
            "**" => Object::Float(l.powf(r)),
            "/" => {
                if r == 0.0 {
                    return Err("division by zero".to_string());
                }
                Object::Float(l / r)
            }
            "%" => {
                if r == 0.0 {
                    return Err("division by zero".to_string());
                }
                Object::Float(l % r)
            }
            "<" => Object::Bool(l < r),
            ">" => Object::Bool(l > r),
            "<=" => Object::Bool(l <= r),
            ">=" => Object::Bool(l >= r),
            "==" => Object::Bool(l == r),
            "!=" => Object::Bool(l != r),
            _ => return Err(format!("unknown operator: FLOAT {} FLOAT", op)),
        })
    }

    fn eval_int_infix(&mut self, op: &str, l: i64, r: i64) -> Result<Object, String> {
        // Overflow is a runtime error (never a silent wrap, never a
        // panic): debug and release must agree, and MIN / -1 must not
        // unwind through the host. Consistent with div-by-zero, shift
        // range, and abs overflow errors elsewhere in the interpreter.
        let overflow = match op {
            "+" => l.checked_add(r).is_none(),
            "-" => l.checked_sub(r).is_none(),
            "*" => l.checked_mul(r).is_none(),
            "/" | "%" => r != 0 && l == i64::MIN && r == -1,
            _ => false,
        };
        if overflow {
            return Err("integer overflow".to_string());
        }
        Ok(match op {
            "+" => Object::Int(l + r),
            "-" => Object::Int(l - r),
            "*" => Object::Int(l * r),
            "**" => match r {
                0..=0xFFFF_FFFF => match l.checked_pow(r as u32) {
                    Some(v) => Object::Int(v),
                    None => Object::Float((l as f64).powf(r as f64)),
                },
                _ => Object::Float((l as f64).powf(r as f64)),
            },
            "&" => Object::Int(l & r),
            "|" => Object::Int(l | r),
            "^" => Object::Int(l ^ r),
            "<<" => {
                if !(0..64).contains(&r) {
                    return Err("shift amount out of range (0..64)".to_string());
                }
                Object::Int(l.wrapping_shl(r as u32))
            }
            ">>" => {
                if !(0..64).contains(&r) {
                    return Err("shift amount out of range (0..64)".to_string());
                }
                Object::Int(l.wrapping_shr(r as u32))
            }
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
            Object::Function {
                params,
                defaults,
                variadic,
                body,
                env,
            } => {
                let required = defaults.iter().filter(|d| d.is_none()).count();
                let has_defaults = defaults.iter().any(|d| d.is_some());
                let arity_ok = if variadic.is_some() {
                    args.len() >= required
                } else if has_defaults {
                    args.len() >= required && args.len() <= params.len()
                } else {
                    args.len() == params.len()
                };
                if !arity_ok {
                    let expected = if variadic.is_some() {
                        if required == params.len() {
                            format!("at least {}", params.len())
                        } else {
                            format!("at least {}", required)
                        }
                    } else if has_defaults {
                        format!("{}..={}", required, params.len())
                    } else {
                        format!("{}", params.len())
                    };
                    return Err(format!(
                        "wrong number of arguments: expected {}, got {}",
                        expected,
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
                let mut rest_args: Vec<Object> = Vec::new();
                for (i, param) in params.iter().enumerate() {
                    if i < args.len() {
                        extended.set(param, args[i].clone());
                    } else if let Some(Some(default)) = defaults.get(i) {
                        // Defaults evaluate in the call frame, so they
                        // may reference earlier parameters.
                        let value = self.eval_expr(default, &extended)?;
                        extended.set(param, value);
                    }
                }
                if variadic.is_some() && args.len() > params.len() {
                    rest_args = args[params.len()..].to_vec();
                }
                if let Some(rest_name) = &variadic {
                    extended.set(rest_name, Object::Array(rest_args));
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
            Object::Builtin(name)
                if matches!(
                    name.as_str(),
                    "map" | "filter" | "reduce" | "sort_by" | "group_by" | "any" | "all"
                        | "find" | "find_index" | "count"
                ) =>
            {
                // Arity first (never index args blindly).
                let arity_ok = match name.as_str() {
                    "reduce" => args.len() == 3,
                    "any" | "all" => args.len() == 1 || args.len() == 2,
                    _ => args.len() == 2,
                };
                if !arity_ok {
                    return Err(match name.as_str() {
                        "reduce" => "reduce expects (array, init, fn)".to_string(),
                        "any" => "any expects (array[, fn])".to_string(),
                        "all" => "all expects (array[, fn])".to_string(),
                        other => format!("{} expects (array, fn)", other),
                    });
                }
                let items = match &args[0] {
                    Object::Array(items) => items.clone(),
                    other => {
                        return Err(format!(
                            "{} expects an ARRAY as first argument, got {}",
                            name,
                            type_name(other)
                        ))
                    }
                };
                match name.as_str() {
                    "reduce" => {
                        let mut acc = args[1].clone();
                        for item in items {
                            acc = self.apply_function(args[2].clone(), vec![acc, item], env)?;
                        }
                        Ok(acc)
                    }
                    "map" | "filter" => {
                        let mut out = Vec::new();
                        for item in items {
                            let kept = item.clone();
                            let mapped =
                                self.apply_function(args[1].clone(), vec![item], env)?;
                            if name == "map" {
                                out.push(mapped);
                            } else if is_truthy(&mapped) {
                                out.push(kept);
                            }
                        }
                        Ok(Object::Array(out))
                    }
                    "any" | "all" => {
                        let want_any = name == "any";
                        for item in items {
                            let hit = if args.len() == 2 {
                                is_truthy(
                                    &self.apply_function(
                                        args[1].clone(),
                                        vec![item],
                                        env,
                                    )?,
                                )
                            } else {
                                is_truthy(&item)
                            };
                            if want_any && hit {
                                return Ok(Object::Bool(true));
                            }
                            if !want_any && !hit {
                                return Ok(Object::Bool(false));
                            }
                        }
                        Ok(Object::Bool(!want_any))
                    }
                    "find" | "find_index" => {
                        for (i, item) in items.iter().enumerate() {
                            let hit = self.apply_function(
                                args[1].clone(),
                                vec![item.clone()],
                                env,
                            )?;
                            if is_truthy(&hit) {
                                return Ok(if name == "find" {
                                    item.clone()
                                } else {
                                    Object::Int(i as i64)
                                });
                            }
                        }
                        Ok(if name == "find" {
                            Object::Null
                        } else {
                            Object::Int(-1)
                        })
                    }
                    "count" => {
                        let mut total = 0i64;
                        for item in items {
                            let hit = match &args[1] {
                                Object::Function { .. } | Object::Builtin(_) => {
                                    let r = self.apply_function(
                                        args[1].clone(),
                                        vec![item.clone()],
                                        env,
                                    )?;
                                    is_truthy(&r)
                                }
                                needle => values_equal(needle, &item),
                            };
                            if hit {
                                total += 1;
                            }
                        }
                        Ok(Object::Int(total))
                    }
                    "sort_by" => {
                        let mut keyed: Vec<(Object, Object)> = Vec::with_capacity(items.len());
                        for item in items {
                            let key = self.apply_function(
                                args[1].clone(),
                                vec![item.clone()],
                                env,
                            )?;
                            keyed.push((key, item));
                        }
                        keyed.sort_by(|a, b| {
                            compare_values(&a.0, &b.0)
                                .unwrap_or_else(|_| a.0.to_string().cmp(&b.0.to_string()))
                        });
                        Ok(Object::Array(keyed.into_iter().map(|(_, v)| v).collect()))
                    }
                    _ => {
                        // group_by
                        let mut groups: std::collections::BTreeMap<String, Object> =
                            std::collections::BTreeMap::new();
                        for item in items {
                            let key = self.apply_function(
                                args[1].clone(),
                                vec![item.clone()],
                                env,
                            )?;
                            let key_text = key.to_string();
                            match groups.entry(key_text).or_insert_with(|| {
                                Object::Array(Vec::new())
                            }) {
                                Object::Array(bucket) => bucket.push(item),
                                _ => unreachable!(),
                            }
                        }
                        Ok(Object::Record(groups))
                    }
                }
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
                [value, ..] if is_truthy(value) => Ok(Object::Null),
                [_, Object::Str(msg)] => Err(format!("assertion failed: {}", msg)),
                [_] => Err("assertion failed".to_string()),
                _ => Err("assert expects (value[, STRING])".to_string()),
            },
            "json_parse" => match args.as_slice() {
                [Object::Str(s)] => parse_json(s),
                _ => Err("json_parse expects a single STRING argument".to_string()),
            },
            "json_stringify" => match args.as_slice() {
                [value] => Ok(Object::Str(stringify_json(value)?)),
                _ => Err("json_stringify expects a single argument".to_string()),
            },
            "keys" => match args.as_slice() {
                [Object::Record(entries)] => Ok(Object::Array(
                    entries.keys().map(|k| Object::Str(k.clone())).collect(),
                )),
                _ => Err("keys expects a RECORD argument".to_string()),
            },
            "values" => match args.as_slice() {
                [Object::Record(entries)] => {
                    Ok(Object::Array(entries.values().cloned().collect()))
                }
                _ => Err("values expects a RECORD argument".to_string()),
            },
            "has" => match args.as_slice() {
                [Object::Record(entries), Object::Str(key)] => {
                    Ok(Object::Bool(entries.contains_key(key)))
                }
                _ => Err("has expects (RECORD, STRING)".to_string()),
            },
            "slice" => match args.as_slice() {
                [Object::Str(s), Object::Int(start), Object::Int(len)] => {
                    if *start < 0 || *len < 0 {
                        return Err("slice start/length must be >= 0".to_string());
                    }
                    let chars: Vec<char> = s.chars().collect();
                    let start = (*start as usize).min(chars.len());
                    let end = (start + *len as usize).min(chars.len());
                    Ok(Object::Str(chars[start..end].iter().collect()))
                }
                [Object::Array(items), Object::Int(start), Object::Int(len)] => {
                    if *start < 0 || *len < 0 {
                        return Err("slice start/length must be >= 0".to_string());
                    }
                    let start = (*start as usize).min(items.len());
                    let end = (start + *len as usize).min(items.len());
                    Ok(Object::Array(items[start..end].to_vec()))
                }
                _ => Err("slice expects (STRING|ARRAY, INTEGER, INTEGER)".to_string()),
            },
            "repeat" => match args.as_slice() {
                [Object::Str(s), Object::Int(n)] => {
                    if *n < 0 || s.len() * (*n as usize) > 1_000_000 {
                        return Err("repeat result too large".to_string());
                    }
                    Ok(Object::Str(s.repeat(*n as usize)))
                }
                _ => Err("repeat expects (STRING, INTEGER)".to_string()),
            },
            "reverse" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(s.chars().rev().collect())),
                [Object::Array(items)] => {
                    Ok(Object::Array(items.iter().rev().cloned().collect()))
                }
                _ => Err("reverse expects a STRING or ARRAY argument".to_string()),
            },
            "starts_with" => match args.as_slice() {
                [Object::Str(s), Object::Str(prefix)] => Ok(Object::Bool(s.starts_with(prefix.as_str()))),
                _ => Err("starts_with expects (STRING, STRING)".to_string()),
            },
            "ends_with" => match args.as_slice() {
                [Object::Str(s), Object::Str(suffix)] => Ok(Object::Bool(s.ends_with(suffix.as_str()))),
                _ => Err("ends_with expects (STRING, STRING)".to_string()),
            },
            "pi" => {
                if args.is_empty() {
                    Ok(Object::Float(std::f64::consts::PI))
                } else {
                    Err("pi() takes no arguments".to_string())
                }
            }
            "tau" => {
                if args.is_empty() {
                    Ok(Object::Float(std::f64::consts::TAU))
                } else {
                    Err("tau() takes no arguments".to_string())
                }
            }
            "range" => match args.as_slice() {
                [Object::Int(n)] => {
                    if *n < 0 || *n > 100_001 {
                        return Err("range(n) expects 0 <= n <= 100001".to_string());
                    }
                    Ok(Object::Array((0..*n).map(Object::Int).collect()))
                }
                _ => Err("range expects a single INTEGER argument".to_string()),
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
            "sin" | "cos" | "tan" | "sqrt" => {
                if args.len() != 1 {
                    return Err(format!("{} expects a single NUMBER argument", name));
                }
                let v = to_f64(&args[0])?;
                let r = match name {
                    "sin" => v.sin(),
                    "cos" => v.cos(),
                    "tan" => v.tan(),
                    _ => {
                        if v < 0.0 {
                            return Err("sqrt of negative".to_string());
                        }
                        v.sqrt()
                    }
                };
                Ok(Object::Float(r))
            }
            "floor" | "ceil" | "round" => {
                if args.len() != 1 {
                    return Err(format!("{} expects a single NUMBER argument", name));
                }
                let v = to_f64(&args[0])?;
                let r = match name {
                    "floor" => v.floor(),
                    "ceil" => v.ceil(),
                    _ => v.round(),
                };
                Ok(Object::Int(r as i64))
            }
            "pow" => {
                if args.len() != 2 {
                    return Err("pow expects (NUMBER, NUMBER)".to_string());
                }
                Ok(Object::Float(to_f64(&args[0])?.powf(to_f64(&args[1])?)))
            }
            "canvas" => {
                if args.len() != 2 {
                    return Err("canvas expects (width, height)".to_string());
                }
                let w = to_i64_round(&args[0])?;
                let h = to_i64_round(&args[1])?;
                if w < 1 || h < 1 || w > 8192 || h > 8192 || w * h > 16_777_216 {
                    return Err(format!("canvas size out of range: {}x{}", w, h));
                }
                Ok(Object::Canvas(Rc::new(RefCell::new(CanvasData {
                    width: w as usize,
                    height: h as usize,
                    pixels: vec![[13, 17, 23, 255]; (w * h) as usize],
                }))))
            }
            "fill" => {
                if args.len() != 2 {
                    return Err("fill expects (canvas, color)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let color = color_from(&args[1])?;
                {
                    let mut data = canvas.borrow_mut();
                    for p in data.pixels.iter_mut() {
                        *p = color;
                    }
                }
                Ok(Object::Canvas(canvas))
            }
            "px" => {
                if args.len() != 4 {
                    return Err("px expects (canvas, x, y, color)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let x = to_i64_round(&args[1])?;
                let y = to_i64_round(&args[2])?;
                let color = color_from(&args[3])?;
                set_px(&mut canvas.borrow_mut(), x, y, color);
                Ok(Object::Canvas(canvas))
            }
            "px_get" => {
                if args.len() != 3 {
                    return Err("px_get expects (canvas, x, y)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let x = to_i64_round(&args[1])?;
                let y = to_i64_round(&args[2])?;
                let data = canvas.borrow();
                let pixel = if x < 0 || y < 0 || x as usize >= data.width || y as usize >= data.height {
                    [0, 0, 0, 0]
                } else {
                    data.pixels[y as usize * data.width + x as usize]
                };
                Ok(Object::Array(
                    pixel.iter().map(|v| Object::Int(*v as i64)).collect(),
                ))
            }
            "line" => {
                if args.len() != 6 {
                    return Err("line expects (canvas, x0, y0, x1, y1, color)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let color = color_from(&args[5])?;
                draw_line(
                    &mut canvas.borrow_mut(),
                    to_i64_round(&args[1])?,
                    to_i64_round(&args[2])?,
                    to_i64_round(&args[3])?,
                    to_i64_round(&args[4])?,
                    color,
                );
                Ok(Object::Canvas(canvas))
            }
            "rect" | "rect_fill" => {
                if args.len() != 6 {
                    return Err(format!("{} expects (canvas, x, y, w, h, color)", name));
                }
                let canvas = canvas_from(&args[0])?;
                let color = color_from(&args[5])?;
                let x = to_i64_round(&args[1])?;
                let y = to_i64_round(&args[2])?;
                let w = to_i64_round(&args[3])?;
                let h = to_i64_round(&args[4])?;
                let x0 = x.min(x + w - 1);
                let x1 = x.max(x + w - 1);
                let y0 = y.min(y + h - 1);
                let y1 = y.max(y + h - 1);
                let mut data = canvas.borrow_mut();
                if name == "rect_fill" {
                    let mut yy = y0;
                    while yy <= y1 {
                        let mut xx = x0;
                        while xx <= x1 {
                            set_px(&mut data, xx, yy, color);
                            xx += 1;
                        }
                        yy += 1;
                    }
                } else {
                    draw_line(&mut data, x0, y0, x1, y0, color);
                    draw_line(&mut data, x1, y0, x1, y1, color);
                    draw_line(&mut data, x1, y1, x0, y1, color);
                    draw_line(&mut data, x0, y1, x0, y0, color);
                }
                drop(data);
                Ok(Object::Canvas(canvas))
            }
            "circle" | "circle_fill" => {
                if args.len() != 5 {
                    return Err(format!("{} expects (canvas, cx, cy, r, color)", name));
                }
                let canvas = canvas_from(&args[0])?;
                let color = color_from(&args[4])?;
                let cx = to_i64_round(&args[1])?;
                let cy = to_i64_round(&args[2])?;
                let r = to_i64_round(&args[3])?;
                let mut data = canvas.borrow_mut();
                if r < 0 {
                    return Err("circle radius must be >= 0".to_string());
                }
                if name == "circle_fill" {
                    let mut dy = -r;
                    while dy <= r {
                        let dx = ((r * r - dy * dy) as f64).sqrt() as i64;
                        let mut x = cx - dx;
                        while x <= cx + dx {
                            set_px(&mut data, x, cy + dy, color);
                            x += 1;
                        }
                        dy += 1;
                    }
                } else {
                    // Midpoint circle algorithm.
                    let (mut x, mut y) = (r, 0i64);
                    let mut err = 1 - r;
                    while x >= y {
                        for (ox, oy) in [(x, y), (y, x), (-y, x), (-x, y), (-x, -y), (-y, -x), (y, -x), (x, -y)] {
                            set_px(&mut data, cx + ox, cy + oy, color);
                        }
                        y += 1;
                        if err < 0 {
                            err += 2 * y + 1;
                        } else {
                            x -= 1;
                            err += 2 * (y - x) + 1;
                        }
                    }
                }
                drop(data);
                Ok(Object::Canvas(canvas))
            }
            "ellipse" | "ellipse_fill" => {
                if args.len() != 6 {
                    return Err(format!("{} expects (canvas, cx, cy, rx, ry, color)", name));
                }
                let canvas = canvas_from(&args[0])?;
                let color = color_from(&args[5])?;
                let cx = to_f64(&args[1])?;
                let cy = to_f64(&args[2])?;
                let rx = to_f64(&args[3])?;
                let ry = to_f64(&args[4])?;
                if rx < 0.0 || ry < 0.0 {
                    return Err("ellipse radii must be >= 0".to_string());
                }
                let mut data = canvas.borrow_mut();
                if name == "ellipse_fill" {
                    if ry == 0.0 {
                        draw_line(&mut data, cx.round() as i64 - rx.round() as i64, cy.round() as i64, cx.round() as i64 + rx.round() as i64, cy.round() as i64, color);
                    } else {
                        let mut dy = -(ry.round() as i64);
                        while dy <= ry.round() as i64 {
                            let t = dy as f64 / ry;
                            let dx = (rx * (1.0 - t * t).max(0.0).sqrt()).round() as i64;
                            let mut x = cx.round() as i64 - dx;
                            while x <= cx.round() as i64 + dx {
                                set_px(&mut data, x, cy.round() as i64 + dy, color);
                                x += 1;
                            }
                            dy += 1;
                        }
                    }
                } else {
                    let steps = ((rx + ry) * 8.0).max(16.0) as i64;
                    let mut i = 0;
                    while i < steps {
                        let t = 2.0 * std::f64::consts::PI * i as f64 / steps as f64;
                        set_px(
                            &mut data,
                            (cx + rx * t.cos()).round() as i64,
                            (cy + ry * t.sin()).round() as i64,
                            color,
                        );
                        i += 1;
                    }
                }
                drop(data);
                Ok(Object::Canvas(canvas))
            }
            "polygon" | "polygon_fill" => {
                if args.len() != 3 {
                    return Err(format!("{} expects (canvas, points, color)", name));
                }
                let canvas = canvas_from(&args[0])?;
                let color = color_from(&args[2])?;
                let points = points_from(&args[1])?;
                if points.len() < 2 {
                    return Err("polygon needs at least 2 points".to_string());
                }
                let mut data = canvas.borrow_mut();
                if name == "polygon" {
                    for i in 0..points.len() {
                        let (x0, y0) = points[i];
                        let (x1, y1) = points[(i + 1) % points.len()];
                        draw_line(&mut data, x0, y0, x1, y1, color);
                    }
                } else {
                    if points.len() < 3 {
                        return Err("polygon_fill needs at least 3 points".to_string());
                    }
                    let ymin = points.iter().map(|p| p.1).min().unwrap_or(0);
                    let ymax = points.iter().map(|p| p.1).max().unwrap_or(0);
                    let mut y = ymin;
                    while y <= ymax {
                        let mut xs: Vec<f64> = Vec::new();
                        for i in 0..points.len() {
                            let (x1, y1) = points[i];
                            let (x2, y2) = points[(i + 1) % points.len()];
                            if (y1 > y) != (y2 > y) {
                                let xf = x1 as f64 + (y - y1) as f64 * (x2 - x1) as f64 / (y2 - y1) as f64;
                                xs.push(xf);
                            }
                        }
                        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                        let mut i = 0;
                        while i + 1 < xs.len() {
                            let mut x = xs[i].ceil() as i64;
                            let end = xs[i + 1].floor() as i64;
                            while x <= end {
                                set_px(&mut data, x, y, color);
                                x += 1;
                            }
                            i += 2;
                        }
                        y += 1;
                    }
                }
                drop(data);
                Ok(Object::Canvas(canvas))
            }
            "save_png" => {
                if args.len() != 2 {
                    return Err("save_png expects (canvas, path)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let path = match &args[1] {
                    Object::Str(s) => s.clone(),
                    other => return Err(format!("save_png path must be STRING, got {}", type_name(other))),
                };
                let bytes = {
                    let data = canvas.borrow();
                    encode_png(&data)
                };
                ensure_parent(&path)?;
                std::fs::write(&path, bytes).map_err(|e| format!("save_png {}: {}", path, e))?;
                Ok(Object::Bool(true))
            }
            "save_text" => {
                if args.len() != 2 {
                    return Err("save_text expects (path, content)".to_string());
                }
                let (path, content) = match (&args[0], &args[1]) {
                    (Object::Str(p), Object::Str(c)) => (p.clone(), c.clone()),
                    _ => return Err("save_text expects (STRING, STRING)".to_string()),
                };
                ensure_parent(&path)?;
                std::fs::write(&path, content).map_err(|e| format!("save_text {}: {}", path, e))?;
                Ok(Object::Bool(true))
            }
            "mesh_cube" => {
                if args.len() != 1 {
                    return Err("mesh_cube expects (size)".to_string());
                }
                let size = to_f64(&args[0])?;
                if !(size > 0.0) {
                    return Err("mesh_cube size must be > 0".to_string());
                }
                Ok(Object::Mesh(mesh_cube(size)))
            }
            "mesh_sphere" => {
                if args.len() != 2 {
                    return Err("mesh_sphere expects (radius, segments)".to_string());
                }
                let r = to_f64(&args[0])?;
                let seg = to_i64_round(&args[1])?;
                if !(r > 0.0) || seg < 3 || seg > 512 {
                    return Err("mesh_sphere expects radius > 0 and 3 <= segments <= 512".to_string());
                }
                Ok(Object::Mesh(mesh_sphere(r, seg as usize)))
            }
            "mesh_cylinder" | "mesh_cone" => {
                if args.len() != 3 {
                    return Err(format!("{} expects (radius, height, segments)", name));
                }
                let r = to_f64(&args[0])?;
                let h = to_f64(&args[1])?;
                let seg = to_i64_round(&args[2])?;
                if !(r > 0.0) || !(h > 0.0) || seg < 3 || seg > 512 {
                    return Err("mesh radius/height must be > 0 and 3 <= segments <= 512".to_string());
                }
                let mesh = if name == "mesh_cylinder" {
                    mesh_cylinder(r, h, seg as usize)
                } else {
                    mesh_cone(r, h, seg as usize)
                };
                Ok(Object::Mesh(mesh))
            }
            "mesh_translate" => {
                if args.len() != 4 {
                    return Err("mesh_translate expects (mesh, x, y, z)".to_string());
                }
                let mut mesh = mesh_from(&args[0])?;
                let (dx, dy, dz) = (to_f64(&args[1])?, to_f64(&args[2])?, to_f64(&args[3])?);
                for v in mesh.vertices.iter_mut() {
                    v[0] += dx;
                    v[1] += dy;
                    v[2] += dz;
                }
                Ok(Object::Mesh(mesh))
            }
            "mesh_rotate" => {
                if args.len() != 3 {
                    return Err("mesh_rotate expects (mesh, axis, degrees)".to_string());
                }
                let mut mesh = mesh_from(&args[0])?;
                let axis = match &args[1] {
                    Object::Str(s) if s == "x" || s == "y" || s == "z" => s.clone(),
                    other => return Err(format!("mesh_rotate axis must be \"x\"|\"y\"|\"z\", got {}", other)),
                };
                let deg = to_f64(&args[2])?;
                for v in mesh.vertices.iter_mut() {
                    *v = rotate_point(*v, &axis, deg);
                }
                Ok(Object::Mesh(mesh))
            }
            "mesh_scale" => {
                let mut mesh = mesh_from(&args[0])?;
                let (sx, sy, sz) = match args.as_slice() {
                    [_, s] => {
                        let s = to_f64(s)?;
                        (s, s, s)
                    }
                    [_, x, y, z] => (to_f64(x)?, to_f64(y)?, to_f64(z)?),
                    _ => return Err("mesh_scale expects (mesh, s) or (mesh, x, y, z)".to_string()),
                };
                for v in mesh.vertices.iter_mut() {
                    v[0] *= sx;
                    v[1] *= sy;
                    v[2] *= sz;
                }
                Ok(Object::Mesh(mesh))
            }
            "mesh_merge" => {
                if args.len() != 2 {
                    return Err("mesh_merge expects (meshA, meshB)".to_string());
                }
                let mut a = mesh_from(&args[0])?;
                let mut b = mesh_from(&args[1])?;
                let offset = a.vertices.len() as u32;
                let mat_offset = a.materials.borrow().len() as i64;
                if !a.uvs.is_empty() || !b.uvs.is_empty() {
                    if a.uvs.is_empty() {
                        a.uvs = vec![[0.0, 0.0]; a.vertices.len()];
                    }
                    if b.uvs.is_empty() {
                        b.uvs = vec![[0.0, 0.0]; b.vertices.len()];
                    }
                }
                if !a.face_materials.is_empty() || !b.face_materials.is_empty() {
                    let mut merged: Vec<i64> = if a.face_materials.len() == a.faces.len() {
                        a.face_materials.clone()
                    } else {
                        vec![-1; a.faces.len()]
                    };
                    let b_fm: Vec<i64> = if b.face_materials.len() == b.faces.len() {
                        b.face_materials.clone()
                    } else {
                        vec![-1; b.faces.len()]
                    };
                    merged.extend(b_fm.iter().map(|m| if *m >= 0 { *m + mat_offset } else { -1 }));
                    a.face_materials = merged;
                }
                {
                    let mut combined = a.materials.borrow().clone();
                    combined.extend(b.materials.borrow().iter().cloned());
                    a.materials = Rc::new(RefCell::new(combined));
                }
                a.vertices.extend(b.vertices.iter().copied());
                a.uvs.extend(b.uvs.iter().copied());
                a.faces.extend(b.faces.iter().map(|f| [f[0] + offset, f[1] + offset, f[2] + offset]));
                Ok(Object::Mesh(a))
            }
            "save_obj" => {
                if args.len() != 2 {
                    return Err("save_obj expects (mesh, path)".to_string());
                }
                let mesh = mesh_from(&args[0])?;
                let path = match &args[1] {
                    Object::Str(s) => s.clone(),
                    other => return Err(format!("save_obj path must be STRING, got {}", type_name(other))),
                };
                ensure_parent(&path)?;
                let has_uvs = !mesh.uvs.is_empty() && mesh.uvs.len() == mesh.vertices.len();
                let has_mats = !mesh.materials.borrow().is_empty();
                if has_mats {
                    let mtl_path = std::path::Path::new(&path).with_extension("mtl");
                    let mtl_name = mtl_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "photon.mtl".to_string());
                    let mut mtl = String::new();
                    for mat in mesh.materials.borrow().iter() {
                        mtl.push_str(&format!(
                            "newmtl {}\nKd {:.4} {:.4} {:.4}\n\n",
                            mat.name,
                            mat.color[0] as f64 / 255.0,
                            mat.color[1] as f64 / 255.0,
                            mat.color[2] as f64 / 255.0
                        ));
                    }
                    std::fs::write(&mtl_path, mtl)
                        .map_err(|e| format!("save_obj mtl {}: {}", mtl_path.display(), e))?;
                    let _ = mtl_name;
                }
                let mut text = String::new();
                if has_mats {
                    let mtl_name = std::path::Path::new(&path)
                        .with_extension("mtl")
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "photon.mtl".to_string());
                    text.push_str(&format!("mtllib {}\n", mtl_name));
                }
                for v in &mesh.vertices {
                    text.push_str(&format!("v {} {} {}\n", v[0], v[1], v[2]));
                }
                if has_uvs {
                    for uv in &mesh.uvs {
                        text.push_str(&format!("vt {} {}\n", uv[0], uv[1]));
                    }
                }
                let face_mats: Vec<i64> = if mesh.face_materials.len() == mesh.faces.len() {
                    mesh.face_materials.clone()
                } else {
                    vec![-1; mesh.faces.len()]
                };
                let mut current_mat: Option<i64> = None;
                for (i, f) in mesh.faces.iter().enumerate() {
                    let mat = face_mats[i];
                    if has_mats && mat >= 0 && Some(mat) != current_mat {
                        if let Some(material) = mesh.materials.borrow().get(mat as usize) {
                            text.push_str(&format!("usemtl {}\n", material.name));
                            current_mat = Some(mat);
                        }
                    }
                    if has_uvs {
                        text.push_str(&format!(
                            "f {}/{} {}/{} {}/{}\n",
                            f[0] + 1, f[0] + 1,
                            f[1] + 1, f[1] + 1,
                            f[2] + 1, f[2] + 1
                        ));
                    } else {
                        text.push_str(&format!("f {} {} {}\n", f[0] + 1, f[1] + 1, f[2] + 1));
                    }
                }
                std::fs::write(&path, text).map_err(|e| format!("save_obj {}: {}", path, e))?;
                Ok(Object::Bool(true))
            }
            "save_stl" => {
                if args.len() != 2 {
                    return Err("save_stl expects (mesh, path)".to_string());
                }
                let mesh = mesh_from(&args[0])?;
                let path = match &args[1] {
                    Object::Str(s) => s.clone(),
                    other => return Err(format!("save_stl path must be STRING, got {}", type_name(other))),
                };
                let mut bytes: Vec<u8> = vec![0u8; 80];
                bytes.extend_from_slice(&(mesh.faces.len() as u32).to_le_bytes());
                for f in &mesh.faces {
                    let a = mesh.vertices[f[0] as usize];
                    let b = mesh.vertices[f[1] as usize];
                    let c = mesh.vertices[f[2] as usize];
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let n = [
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ];
                    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    let normal = if len > 0.0 { [n[0] / len, n[1] / len, n[2] / len] } else { [0.0, 0.0, 0.0] };
                    for component in normal.iter().chain(a.iter()).chain(b.iter()).chain(c.iter()) {
                        bytes.extend_from_slice(&(*component as f32).to_le_bytes());
                    }
                    bytes.extend_from_slice(&0u16.to_le_bytes());
                }
                ensure_parent(&path)?;
                std::fs::write(&path, bytes).map_err(|e| format!("save_stl {}: {}", path, e))?;
                Ok(Object::Bool(true))
            }
            "draw_text" => {
                if args.len() != 6 {
                    return Err("draw_text expects (canvas, x, y, text, color, scale)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let x = to_i64_round(&args[1])?;
                let y = to_i64_round(&args[2])?;
                let text = match &args[3] {
                    Object::Str(s) => s.clone(),
                    other => return Err(format!("draw_text text must be STRING, got {}", type_name(other))),
                };
                let color = color_from(&args[4])?;
                let scale = to_i64_round(&args[5])?;
                if scale < 1 {
                    return Err("draw_text scale must be >= 1".to_string());
                }
                {
                    let mut data = canvas.borrow_mut();
                    let mut cx = x;
                    for ch in text.chars() {
                        let glyph = crate::font::glyph(ch)
                            .or_else(|| crate::font::glyph('?'))
                            .unwrap();
                        for row in 0..7usize {
                            for col in 0..5i64 {
                                if (glyph[row] as i64 >> (4 - col)) & 1 == 1 {
                                    for sy in 0..scale {
                                        for sx in 0..scale {
                                            set_px(
                                                &mut data,
                                                cx + col * scale + sx,
                                                y + row as i64 * scale + sy,
                                                color,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        cx += 6 * scale;
                    }
                }
                Ok(Object::Canvas(canvas))
            }
            "gradient_rect" => {
                if args.len() != 7 {
                    return Err("gradient_rect expects (canvas, x, y, w, h, top_color, bottom_color)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let top = color_from(&args[5])?;
                let bottom = color_from(&args[6])?;
                let x = to_i64_round(&args[1])?;
                let y = to_i64_round(&args[2])?;
                let w = to_i64_round(&args[3])?;
                let h = to_i64_round(&args[4])?;
                let x0 = x.min(x + w - 1);
                let x1 = x.max(x + w - 1);
                let y0 = y.min(y + h - 1);
                let y1 = y.max(y + h - 1);
                {
                    let mut data = canvas.borrow_mut();
                    let rows = (y1 - y0 + 1).max(1);
                    let mut yy = y0;
                    while yy <= y1 {
                        let t = if rows <= 1 { 0.0 } else { (yy - y0) as f64 / (rows - 1) as f64 };
                        let color = lerp_color(top, bottom, t);
                        let mut xx = x0;
                        while xx <= x1 {
                            set_px(&mut data, xx, yy, color);
                            xx += 1;
                        }
                        yy += 1;
                    }
                }
                Ok(Object::Canvas(canvas))
            }
            "gradient_circle_fill" => {
                if args.len() != 6 {
                    return Err("gradient_circle_fill expects (canvas, cx, cy, r, center_color, edge_color)".to_string());
                }
                let canvas = canvas_from(&args[0])?;
                let center = color_from(&args[4])?;
                let edge = color_from(&args[5])?;
                let cx = to_i64_round(&args[1])?;
                let cy = to_i64_round(&args[2])?;
                let r = to_i64_round(&args[3])?;
                if r < 0 {
                    return Err("gradient_circle_fill radius must be >= 0".to_string());
                }
                {
                    let mut data = canvas.borrow_mut();
                    let mut dy = -r;
                    while dy <= r {
                        let mut dx = -r;
                        while dx <= r {
                            let dist = ((dx * dx + dy * dy) as f64).sqrt();
                            if dist <= r as f64 {
                                let t = if r == 0 { 0.0 } else { dist / r as f64 };
                                set_px(&mut data, cx + dx, cy + dy, lerp_color(center, edge, t));
                            }
                            dx += 1;
                        }
                        dy += 1;
                    }
                }
                Ok(Object::Canvas(canvas))
            }
            "mesh_material" => {
                if args.len() != 3 {
                    return Err("mesh_material expects (mesh, name, color)".to_string());
                }
                let mesh = mesh_from(&args[0])?;
                let name = match &args[1] {
                    Object::Str(s) => s.clone(),
                    other => return Err(format!("mesh_material name must be STRING, got {}", type_name(other))),
                };
                let color = color_from(&args[2])?;
                let index = mesh.materials.borrow().len() as i64;
                mesh.materials.borrow_mut().push(MeshMaterial {
                    name,
                    color: [color[0], color[1], color[2]],
                });
                Ok(Object::Int(index))
            }
            "mesh_assign" => {
                if args.len() != 2 {
                    return Err("mesh_assign expects (mesh, material_index)".to_string());
                }
                let mut mesh = mesh_from(&args[0])?;
                let idx = to_i64_round(&args[1])?;
                if idx < 0 || idx as usize >= mesh.materials.borrow().len() {
                    return Err(format!("mesh_assign material index out of range: {}", idx));
                }
                mesh.face_materials = vec![idx; mesh.faces.len()];
                Ok(Object::Mesh(mesh))
            }
            "mesh_skin" => {
                if args.len() != 3 {
                    return Err("mesh_skin expects (mesh, weights, transforms)".to_string());
                }
                let mut mesh = mesh_from(&args[0])?;
                let weights = match &args[1] {
                    Object::Array(items) => items.clone(),
                    other => return Err(format!("mesh_skin weights must be ARRAY, got {}", type_name(other))),
                };
                let transform_items = match &args[2] {
                    Object::Array(items) => items.clone(),
                    other => return Err(format!("mesh_skin transforms must be ARRAY, got {}", type_name(other))),
                };
                if weights.len() != mesh.vertices.len() {
                    return Err(format!(
                        "mesh_skin weights len {} != vertices {}",
                        weights.len(),
                        mesh.vertices.len()
                    ));
                }
                let mut transforms: Vec<[f64; 12]> = Vec::new();
                for item in &transform_items {
                    match item {
                        Object::Array(nums) if nums.len() == 12 => {
                            let mut t = [0.0f64; 12];
                            for (slot, value) in t.iter_mut().zip(nums.iter()) {
                                *slot = to_f64(value)?;
                            }
                            transforms.push(t);
                        }
                        other => {
                            return Err(format!(
                                "mesh_skin transform must be a flat 12-number array, got {}",
                                type_name(other)
                            ))
                        }
                    }
                }
                let apply = |t: &[f64; 12], p: [f64; 3]| {
                    [
                        t[0] * p[0] + t[1] * p[1] + t[2] * p[2] + t[3],
                        t[4] * p[0] + t[5] * p[1] + t[6] * p[2] + t[7],
                        t[8] * p[0] + t[9] * p[1] + t[10] * p[2] + t[11],
                    ]
                };
                for (vi, weight) in weights.iter().enumerate() {
                    let parts = match weight {
                        Object::Array(parts) if parts.len() == 4 => parts,
                        other => {
                            return Err(format!(
                                "mesh_skin weight must be [bone, w, bone, w], got {}",
                                type_name(other)
                            ))
                        }
                    };
                    let mut accum = [0.0f64; 3];
                    let mut total_w = 0.0f64;
                    for pair in 0..2 {
                        let bone = to_i64_round(&parts[pair * 2])?;
                        let w = to_f64(&parts[pair * 2 + 1])?;
                        if bone == -1 || w == 0.0 {
                            continue;
                        }
                        if bone < 0 || bone as usize >= transforms.len() {
                            return Err(format!("mesh_skin bone index out of range: {}", bone));
                        }
                        let transformed = apply(&transforms[bone as usize], mesh.vertices[vi]);
                        for axis in 0..3 {
                            accum[axis] += transformed[axis] * w;
                        }
                        total_w += w;
                    }
                    if total_w > 0.0 {
                        mesh.vertices[vi] = [
                            accum[0] / total_w,
                            accum[1] / total_w,
                            accum[2] / total_w,
                        ];
                    }
                }
                Ok(Object::Mesh(mesh))
            }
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
                [Object::Float(v)] => Ok(Object::Float(v.abs())),
                _ => Err("abs expects a single NUMBER argument".to_string()),
            },
            "min" => match args.as_slice() {
                [Object::Int(a), Object::Int(b)] => Ok(Object::Int((*a).min(*b))),
                [Object::Array(items)] => {
                    if items.is_empty() {
                        return Err("min of empty array".to_string());
                    }
                    let mut best = items[0].clone();
                    for item in items.iter().skip(1) {
                        if compare_values(item, &best)? == std::cmp::Ordering::Less {
                            best = item.clone();
                        }
                    }
                    Ok(best)
                }
                _ => {
                    if args.len() == 2 {
                        Ok(Object::Float(to_f64(&args[0])?.min(to_f64(&args[1])?)))
                    } else {
                        Err("min expects (NUMBER, NUMBER) or (ARRAY)".to_string())
                    }
                }
            },
            "max" => match args.as_slice() {
                [Object::Int(a), Object::Int(b)] => Ok(Object::Int((*a).max(*b))),
                [Object::Array(items)] => {
                    if items.is_empty() {
                        return Err("max of empty array".to_string());
                    }
                    let mut best = items[0].clone();
                    for item in items.iter().skip(1) {
                        if compare_values(item, &best)? == std::cmp::Ordering::Greater {
                            best = item.clone();
                        }
                    }
                    Ok(best)
                }
                _ => {
                    if args.len() == 2 {
                        Ok(Object::Float(to_f64(&args[0])?.max(to_f64(&args[1])?)))
                    } else {
                        Err("max expects (NUMBER, NUMBER) or (ARRAY)".to_string())
                    }
                }
            },
            "throw" | "error" | "fail" => match args.as_slice() {
                [value] => Err(value.to_string()),
                [] => Err("error".to_string()),
                _ => Err(format!("{} expects a single argument", name)),
            },
            "format" | "fmt" => {
                if args.is_empty() {
                    return Err("format expects (format_string, ...)".to_string());
                }
                let fmt_text = match &args[0] {
                    Object::Str(s) => s.clone(),
                    other => return Err(format!("format template must be STRING, got {}", type_name(other))),
                };
                format_printf(&fmt_text, &args[1..]).map(Object::Str)
            }
            "parse_int" => match args.as_slice() {
                [Object::Str(s)] => parse_int_text(s, 10),
                [Object::Str(s), Object::Int(radix)] => {
                    if !(2..=36).contains(radix) {
                        return Err(format!("parse_int radix out of range: {}", radix));
                    }
                    parse_int_text(s, *radix as u32)
                }
                [Object::Int(v)] => Ok(Object::Int(*v)),
                [Object::Float(v)] => Ok(Object::Int(*v as i64)),
                _ => Err("parse_int expects (STRING[, radix])".to_string()),
            },
            "parse_float" => match args.as_slice() {
                [Object::Str(s)] => s
                    .trim()
                    .parse::<f64>()
                    .map(Object::Float)
                    .map_err(|_| format!("parse_float: cannot parse {:?}", s)),
                [Object::Int(v)] => Ok(Object::Float(*v as f64)),
                [Object::Float(v)] => Ok(Object::Float(*v)),
                _ => Err("parse_float expects a STRING argument".to_string()),
            },
            "int" => match args.as_slice() {
                [Object::Int(v)] => Ok(Object::Int(*v)),
                [Object::Float(v)] => Ok(Object::Int(*v as i64)),
                [Object::Bool(v)] => Ok(Object::Int(if *v { 1 } else { 0 })),
                [Object::Str(s)] => parse_int_text(s, 10),
                _ => Err("int expects a single NUMBER, BOOLEAN, or STRING argument".to_string()),
            },
            "float" => match args.as_slice() {
                [Object::Int(v)] => Ok(Object::Float(*v as f64)),
                [Object::Float(v)] => Ok(Object::Float(*v)),
                [Object::Bool(v)] => Ok(Object::Float(if *v { 1.0 } else { 0.0 })),
                [Object::Str(s)] => s
                    .trim()
                    .parse::<f64>()
                    .map(Object::Float)
                    .map_err(|_| format!("float: cannot parse {:?}", s)),
                _ => Err("float expects a single NUMBER, BOOLEAN, or STRING argument".to_string()),
            },
            "bool" => match args.as_slice() {
                [value] => Ok(Object::Bool(is_truthy(value))),
                _ => Err("bool expects a single argument".to_string()),
            },
            "log" => match args.as_slice() {
                [v] => {
                    let x = to_f64(v)?;
                    if x <= 0.0 {
                        return Err("log of non-positive number".to_string());
                    }
                    Ok(Object::Float(x.ln()))
                }
                [v, base] => {
                    let (x, b) = (to_f64(v)?, to_f64(base)?);
                    if x <= 0.0 || b <= 0.0 || b == 1.0 {
                        return Err("log: value must be > 0 and base > 0, != 1".to_string());
                    }
                    Ok(Object::Float(x.log(b)))
                }
                _ => Err("log expects (NUMBER[, NUMBER])".to_string()),
            },
            "exp" => match args.as_slice() {
                [v] => {
                    let r = to_f64(v)?.exp();
                    if !r.is_finite() {
                        return Err("exp overflow".to_string());
                    }
                    Ok(Object::Float(r))
                }
                _ => Err("exp expects a single NUMBER argument".to_string()),
            },
            "atan2" => match args.as_slice() {
                [y, x] => Ok(Object::Float(to_f64(y)?.atan2(to_f64(x)?))),
                _ => Err("atan2 expects (NUMBER, NUMBER)".to_string()),
            },
            "hypot" => match args.as_slice() {
                [a, b] => Ok(Object::Float(to_f64(a)?.hypot(to_f64(b)?))),
                _ => Err("hypot expects (NUMBER, NUMBER)".to_string()),
            },
            "clamp" => match args.as_slice() {
                [Object::Int(v), Object::Int(lo), Object::Int(hi)] => {
                    Ok(Object::Int((*v).clamp(*lo, *hi)))
                }
                [v, lo, hi] => {
                    let (x, a, b) = (to_f64(v)?, to_f64(lo)?, to_f64(hi)?);
                    Ok(Object::Float(x.clamp(a, b)))
                }
                _ => Err("clamp expects (NUMBER, NUMBER, NUMBER)".to_string()),
            },
            "sign" => match args.as_slice() {
                [Object::Int(v)] => Ok(Object::Int(v.signum())),
                [Object::Float(v)] => Ok(Object::Float(v.signum())),
                _ => Err("sign expects a single NUMBER argument".to_string()),
            },
            "is_nan" => match args.as_slice() {
                [Object::Float(v)] => Ok(Object::Bool(v.is_nan())),
                [Object::Int(_)] => Ok(Object::Bool(false)),
                _ => Err("is_nan expects a NUMBER argument".to_string()),
            },
            "is_finite" => match args.as_slice() {
                [Object::Float(v)] => Ok(Object::Bool(v.is_finite())),
                [Object::Int(_)] => Ok(Object::Bool(true)),
                _ => Err("is_finite expects a NUMBER argument".to_string()),
            },
            "is_null" | "is_bool" | "is_int" | "is_float" | "is_number" | "is_string"
            | "is_array" | "is_record" | "is_function" => match args.as_slice() {
                [value] => Ok(Object::Bool(match name {
                    "is_null" => matches!(value, Object::Null),
                    "is_bool" => matches!(value, Object::Bool(_)),
                    "is_int" => matches!(value, Object::Int(_)),
                    "is_float" => matches!(value, Object::Float(_)),
                    "is_number" => matches!(value, Object::Int(_) | Object::Float(_)),
                    "is_string" => matches!(value, Object::Str(_)),
                    "is_array" => matches!(value, Object::Array(_)),
                    "is_record" => matches!(value, Object::Record(_)),
                    _ => matches!(value, Object::Function { .. } | Object::Builtin(_)),
                })),
                _ => Err(format!("{} expects a single argument", name)),
            },
            "char" => match args.as_slice() {
                [Object::Int(code)] => char::from_u32(*code as u32)
                    .map(|c| Object::Str(c.to_string()))
                    .ok_or_else(|| format!("char: invalid code point {}", code)),
                _ => Err("char expects an INTEGER code point".to_string()),
            },
            "pad_start" | "pad_end" => match args.as_slice() {
                [Object::Str(s), Object::Int(len)] => {
                    Ok(Object::Str(pad_text(s, *len, " ", name == "pad_start")?))
                }
                [Object::Str(s), Object::Int(len), Object::Str(pad)] => {
                    Ok(Object::Str(pad_text(s, *len, pad, name == "pad_start")?))
                }
                _ => Err(format!("{} expects (STRING, INTEGER[, STRING])", name)),
            },
            "trim_start" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(s.trim_start().to_string())),
                _ => Err("trim_start expects a single STRING argument".to_string()),
            },
            "trim_end" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(s.trim_end().to_string())),
                _ => Err("trim_end expects a single STRING argument".to_string()),
            },
            "capitalize" => match args.as_slice() {
                [Object::Str(s)] => {
                    let mut chars = s.chars();
                    let out = match chars.next() {
                        Some(first) => {
                            first.to_uppercase().collect::<String>()
                                + &chars.as_str().to_string()
                        }
                        None => String::new(),
                    };
                    Ok(Object::Str(out))
                }
                _ => Err("capitalize expects a single STRING argument".to_string()),
            },
            "title_case" => match args.as_slice() {
                [Object::Str(s)] => {
                    let words: Vec<String> = s
                        .split_whitespace()
                        .map(|word| {
                            let lower = word.to_lowercase();
                            let mut cs = lower.chars();
                            match cs.next() {
                                Some(first) => {
                                    first.to_uppercase().collect::<String>()
                                        + cs.as_str()
                                }
                                None => String::new(),
                            }
                        })
                        .collect();
                    Ok(Object::Str(words.join(" ")))
                }
                _ => Err("title_case expects a single STRING argument".to_string()),
            },
            "lines" | "split_lines" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Array(
                    s.lines().map(|l| Object::Str(l.to_string())).collect(),
                )),
                _ => Err(format!("{} expects a single STRING argument", name)),
            },
            "words" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Array(
                    s.split_whitespace()
                        .map(|w| Object::Str(w.to_string()))
                        .collect(),
                )),
                _ => Err("words expects a single STRING argument".to_string()),
            },
            "hex_encode" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(
                    s.bytes().map(|b| format!("{:02x}", b)).collect(),
                )),
                _ => Err("hex_encode expects a single STRING argument".to_string()),
            },
            "hex_decode" => match args.as_slice() {
                [Object::Str(s)] => {
                    let bytes = hex_decode_text(s)?;
                    String::from_utf8(bytes)
                        .map(Object::Str)
                        .map_err(|e| format!("hex_decode: invalid UTF-8: {}", e))
                }
                _ => Err("hex_decode expects a single STRING argument".to_string()),
            },
            "base64_encode" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(base64_encode(s.as_bytes()))),
                _ => Err("base64_encode expects a single STRING argument".to_string()),
            },
            "base64_decode" => match args.as_slice() {
                [Object::Str(s)] => {
                    let bytes = base64_decode(s)?;
                    String::from_utf8(bytes)
                        .map(Object::Str)
                        .map_err(|e| format!("base64_decode: invalid UTF-8: {}", e))
                }
                _ => Err("base64_decode expects a single STRING argument".to_string()),
            },
            "url_encode" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Str(url_encode(s))),
                _ => Err("url_encode expects a single STRING argument".to_string()),
            },
            "url_decode" => match args.as_slice() {
                [Object::Str(s)] => url_decode(s).map(Object::Str),
                _ => Err("url_decode expects a single STRING argument".to_string()),
            },
            "now_ms" => match args.as_slice() {
                [] => {
                    let ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    Ok(Object::Int(ms))
                }
                _ => Err("now_ms() takes no arguments".to_string()),
            },
            "hash" => match args.as_slice() {
                [value] => Ok(Object::Int(hash_value(value) as i64)),
                _ => Err("hash expects a single argument".to_string()),
            },
            "seed_random" => match args.as_slice() {
                [Object::Int(seed)] => {
                    let mut state = (*seed as u64).wrapping_add(0x9E3779B97F4A7C15);
                    if state == 0 {
                        state = 0x243F6A8885A308D3;
                    }
                    self.rng_state = state;
                    Ok(Object::Null)
                }
                _ => Err("seed_random expects an INTEGER seed".to_string()),
            },
            "random" => match args.as_slice() {
                [] => {
                    let v = (self.next_random_u64() >> 11) as f64 / (1u64 << 53) as f64;
                    Ok(Object::Float(v))
                }
                _ => Err("random() takes no arguments (use random_int/random_choice)".to_string()),
            },
            "random_int" => match args.as_slice() {
                [Object::Int(n)] => {
                    if *n <= 0 {
                        return Err("random_int(n) expects n > 0".to_string());
                    }
                    Ok(Object::Int(
                        (self.next_random_u64() % (*n as u64)) as i64,
                    ))
                }
                [Object::Int(lo), Object::Int(hi)] => {
                    if hi < lo {
                        return Err("random_int(lo, hi) expects lo <= hi".to_string());
                    }
                    let span = (*hi as i128 - *lo as i128 + 1) as u64;
                    Ok(Object::Int(
                        *lo + (self.next_random_u64() % span) as i64,
                    ))
                }
                _ => Err("random_int expects (INTEGER) or (INTEGER, INTEGER)".to_string()),
            },
            "random_choice" => match args.as_slice() {
                [Object::Array(items)] => {
                    if items.is_empty() {
                        return Err("random_choice of empty array".to_string());
                    }
                    let idx = (self.next_random_u64() % items.len() as u64) as usize;
                    Ok(items[idx].clone())
                }
                [Object::Str(s)] => {
                    let chars: Vec<char> = s.chars().collect();
                    if chars.is_empty() {
                        return Err("random_choice of empty string".to_string());
                    }
                    let idx = (self.next_random_u64() % chars.len() as u64) as usize;
                    Ok(Object::Str(chars[idx].to_string()))
                }
                _ => Err("random_choice expects an ARRAY or STRING argument".to_string()),
            },
            "push" | "append" => match args.as_slice() {
                [Object::Array(items), value] => {
                    let mut out = items.clone();
                    out.push(value.clone());
                    Ok(Object::Array(out))
                }
                _ => Err(format!("{} expects (ARRAY, value)", name)),
            },
            "insert" => match args.as_slice() {
                [Object::Array(items), Object::Int(i), value] => {
                    if *i < 0 || *i as usize > items.len() {
                        return Err(format!(
                            "insert index out of range: {} (len {})",
                            i,
                            items.len()
                        ));
                    }
                    let mut out = items.clone();
                    out.insert(*i as usize, value.clone());
                    Ok(Object::Array(out))
                }
                _ => Err("insert expects (ARRAY, INTEGER, value)".to_string()),
            },
            "remove_at" => match args.as_slice() {
                [Object::Array(items), Object::Int(i)] => {
                    if *i < 0 || *i as usize >= items.len() {
                        return Err(format!(
                            "remove_at index out of bounds: {} (len {})",
                            i,
                            items.len()
                        ));
                    }
                    let mut out = items.clone();
                    out.remove(*i as usize);
                    Ok(Object::Array(out))
                }
                _ => Err("remove_at expects (ARRAY, INTEGER)".to_string()),
            },
            "remove" => match args.as_slice() {
                [Object::Array(items), needle] => {
                    let mut out = items.clone();
                    match out.iter().position(|item| values_equal(item, needle)) {
                        Some(idx) => {
                            out.remove(idx);
                            Ok(Object::Array(out))
                        }
                        None => Err("remove: value not found in array".to_string()),
                    }
                }
                _ => Err("remove expects (ARRAY, value)".to_string()),
            },
            "first" | "last" => match args.as_slice() {
                [Object::Array(items)] => {
                    let picked = if name == "first" {
                        items.first()
                    } else {
                        items.last()
                    };
                    Ok(picked.cloned().unwrap_or(Object::Null))
                }
                [Object::Str(s)] => {
                    let picked = if name == "first" {
                        s.chars().next()
                    } else {
                        s.chars().last()
                    };
                    Ok(picked
                        .map(|c| Object::Str(c.to_string()))
                        .unwrap_or(Object::Null))
                }
                _ => Err(format!("{} expects an ARRAY or STRING argument", name)),
            },
            "take" | "drop" => match args.as_slice() {
                [value, Object::Int(n)] => {
                    let items = array_or_chars(value)?;
                    let n = (*n).max(0) as usize;
                    let slice: Vec<Object> = if name == "take" {
                        items.iter().take(n).cloned().collect()
                    } else {
                        items.iter().skip(n).cloned().collect()
                    };
                    match value {
                        Object::Str(_) => Ok(Object::Str(
                            slice.iter().map(|v| v.to_string()).collect(),
                        )),
                        _ => Ok(Object::Array(slice)),
                    }
                }
                _ => Err(format!("{} expects (ARRAY|STRING, INTEGER)", name)),
            },
            "chunk" => match args.as_slice() {
                [Object::Array(items), Object::Int(size)] => {
                    if *size <= 0 {
                        return Err("chunk size must be > 0".to_string());
                    }
                    Ok(Object::Array(
                        items
                            .chunks(*size as usize)
                            .map(|c| Object::Array(c.to_vec()))
                            .collect(),
                    ))
                }
                _ => Err("chunk expects (ARRAY, INTEGER)".to_string()),
            },
            "flatten" => match args.as_slice() {
                [Object::Array(items)] => {
                    fn flatten_into(items: &[Object], out: &mut Vec<Object>) {
                        for item in items {
                            match item {
                                Object::Array(inner) => flatten_into(inner, out),
                                other => out.push(other.clone()),
                            }
                        }
                    }
                    let mut out = Vec::new();
                    flatten_into(items, &mut out);
                    Ok(Object::Array(out))
                }
                _ => Err("flatten expects an ARRAY argument".to_string()),
            },
            "unique" => match args.as_slice() {
                [Object::Array(items)] => {
                    let mut out: Vec<Object> = Vec::new();
                    for item in items {
                        if !out.iter().any(|kept| values_equal(kept, item)) {
                            out.push(item.clone());
                        }
                    }
                    Ok(Object::Array(out))
                }
                _ => Err("unique expects an ARRAY argument".to_string()),
            },
            "zip" => match args.as_slice() {
                [Object::Array(a), Object::Array(b)] => Ok(Object::Array(
                    a.iter()
                        .zip(b.iter())
                        .map(|(x, y)| Object::Array(vec![x.clone(), y.clone()]))
                        .collect(),
                )),
                _ => Err("zip expects (ARRAY, ARRAY)".to_string()),
            },
            "enumerate" => match args.as_slice() {
                [value] => {
                    let items = array_or_chars(value)?;
                    Ok(Object::Array(
                        items
                            .into_iter()
                            .enumerate()
                            .map(|(i, v)| {
                                Object::Array(vec![Object::Int(i as i64), v])
                            })
                            .collect(),
                    ))
                }
                _ => Err("enumerate expects an ARRAY or STRING argument".to_string()),
            },
            "sum" | "product" => match args.as_slice() {
                [Object::Array(items)] => {
                    let identity_int: i64 = if name == "sum" { 0 } else { 1 };
                    let mut int_acc = identity_int;
                    let mut float_acc = identity_int as f64;
                    let mut all_int = true;
                    let mut overflow = false;
                    for item in items {
                        match item {
                            Object::Int(v) => {
                                float_acc = if name == "sum" {
                                    float_acc + *v as f64
                                } else {
                                    float_acc * *v as f64
                                };
                                match if name == "sum" {
                                    int_acc.checked_add(*v)
                                } else {
                                    int_acc.checked_mul(*v)
                                } {
                                    Some(next) => int_acc = next,
                                    None => overflow = true,
                                }
                            }
                            Object::Float(v) => {
                                all_int = false;
                                float_acc = if name == "sum" {
                                    float_acc + *v
                                } else {
                                    float_acc * *v
                                };
                            }
                            other => {
                                return Err(format!(
                                    "{} expects NUMBER elements, got {}",
                                    name,
                                    type_name(other)
                                ))
                            }
                        }
                    }
                    if all_int && !overflow {
                        Ok(Object::Int(int_acc))
                    } else {
                        Ok(Object::Float(float_acc))
                    }
                }
                _ => Err(format!("{} expects an ARRAY argument", name)),
            },
            "sort" | "sorted" => match args.as_slice() {
                [Object::Array(items)] => {
                    let mut out = items.clone();
                    out.sort_by(|a, b| {
                        compare_values(a, b)
                            .unwrap_or_else(|_| a.to_string().cmp(&b.to_string()))
                    });
                    Ok(Object::Array(out))
                }
                _ => Err(format!("{} expects an ARRAY argument", name)),
            },
            "merge" => {
                let mut merged: std::collections::BTreeMap<String, Object> =
                    std::collections::BTreeMap::new();
                for arg in &args {
                    match arg {
                        Object::Record(entries) => {
                            for (k, v) in entries {
                                merged.insert(k.clone(), v.clone());
                            }
                        }
                        other => {
                            return Err(format!(
                                "merge expects RECORD arguments, got {}",
                                type_name(other)
                            ))
                        }
                    }
                }
                Ok(Object::Record(merged))
            }
            "get" => match args.as_slice() {
                [Object::Record(entries), Object::Str(key)] => {
                    Ok(entries.get(key).cloned().unwrap_or(Object::Null))
                }
                [Object::Record(entries), Object::Str(key), default] => {
                    Ok(entries.get(key).cloned().unwrap_or_else(|| default.clone()))
                }
                [Object::Array(items), Object::Int(i)] => {
                    Ok(if *i < 0 || *i as usize >= items.len() {
                        Object::Null
                    } else {
                        items[*i as usize].clone()
                    })
                }
                [Object::Array(items), Object::Int(i), default] => {
                    Ok(if *i < 0 || *i as usize >= items.len() {
                        default.clone()
                    } else {
                        items[*i as usize].clone()
                    })
                }
                _ => Err("get expects (RECORD|ARRAY, STRING|INTEGER[, default])".to_string()),
            },
            "pick" => match args.as_slice() {
                [Object::Record(entries), Object::Array(keys)] => {
                    let mut picked = std::collections::BTreeMap::new();
                    for key in keys {
                        match key {
                            Object::Str(k) => {
                                if let Some(v) = entries.get(k) {
                                    picked.insert(k.clone(), v.clone());
                                }
                            }
                            other => {
                                return Err(format!(
                                    "pick keys must be STRING, got {}",
                                    type_name(other)
                                ))
                            }
                        }
                    }
                    Ok(Object::Record(picked))
                }
                _ => Err("pick expects (RECORD, ARRAY of STRING keys)".to_string()),
            },
            "omit" => match args.as_slice() {
                [Object::Record(entries), Object::Array(keys)] => {
                    let drop_keys: Vec<String> = keys
                        .iter()
                        .map(|k| match k {
                            Object::Str(s) => Ok(s.clone()),
                            other => Err(format!(
                                "omit keys must be STRING, got {}",
                                type_name(other)
                            )),
                        })
                        .collect::<Result<Vec<String>, String>>()?;
                    Ok(Object::Record(
                        entries
                            .iter()
                            .filter(|(k, _)| !drop_keys.contains(k))
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect(),
                    ))
                }
                _ => Err("omit expects (RECORD, ARRAY of STRING keys)".to_string()),
            },
            "entries" => match args.as_slice() {
                [Object::Record(entries)] => Ok(Object::Array(
                    entries
                        .iter()
                        .map(|(k, v)| {
                            Object::Array(vec![Object::Str(k.clone()), v.clone()])
                        })
                        .collect(),
                )),
                _ => Err("entries expects a RECORD argument".to_string()),
            },
            "from_entries" => match args.as_slice() {
                [Object::Array(pairs)] => {
                    let mut record = std::collections::BTreeMap::new();
                    for pair in pairs {
                        match pair {
                            Object::Array(parts) if parts.len() == 2 => {
                                match &parts[0] {
                                    Object::Str(k) => {
                                        record.insert(k.clone(), parts[1].clone());
                                    }
                                    other => {
                                        return Err(format!(
                                            "from_entries keys must be STRING, got {}",
                                            type_name(other)
                                        ))
                                    }
                                }
                            }
                            other => {
                                return Err(format!(
                                    "from_entries expects [key, value] pairs, got {}",
                                    type_name(other)
                                ))
                            }
                        }
                    }
                    Ok(Object::Record(record))
                }
                _ => Err("from_entries expects an ARRAY argument".to_string()),
            },
            "invert" => match args.as_slice() {
                [Object::Record(entries)] => {
                    let mut inverted = std::collections::BTreeMap::new();
                    for (key, value) in entries {
                        inverted.insert(value.to_string(), Object::Str(key.clone()));
                    }
                    Ok(Object::Record(inverted))
                }
                _ => Err("invert expects a RECORD argument".to_string()),
            },
            "len" => match args.as_slice() {
                [Object::Str(s)] => Ok(Object::Int(s.chars().count() as i64)),
                [Object::Array(items)] => Ok(Object::Int(items.len() as i64)),
                [Object::Record(entries)] => Ok(Object::Int(entries.len() as i64)),
                _ => Err("len expects a single STRING, ARRAY, or RECORD argument".to_string()),
            },
            "type" => match args.as_slice() {
                [value] => Ok(Object::Str(type_name(value).to_string())),
                _ => Err("type expects a single argument".to_string()),
            },
            _ => Err(format!("unknown builtin: {}", name)),
        }
    }
}

fn parse_int_text(text: &str, radix: u32) -> Result<Object, String> {
    if !(2..=36).contains(&radix) {
        return Err(format!("parse_int radix out of range: {}", radix));
    }
    let trimmed = text.trim();
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let magnitude = u64::from_str_radix(digits, radix)
        .map_err(|_| format!("parse_int: cannot parse {:?} (radix {})", text, radix))?;
    let value = if negative {
        if magnitude == (i64::MAX as u64) + 1 {
            return Ok(Object::Int(i64::MIN));
        }
        if magnitude > i64::MAX as u64 {
            return Err(format!("parse_int: cannot parse {:?} (radix {})", text, radix));
        }
        Object::Int(-(magnitude as i64))
    } else {
        if magnitude > i64::MAX as u64 {
            return Err(format!("parse_int: cannot parse {:?} (radix {})", text, radix));
        }
        Object::Int(magnitude as i64)
    };
    Ok(value)
}

fn pad_text(s: &str, target_len: i64, pad: &str, at_start: bool) -> Result<String, String> {
    if target_len < 0 {
        return Err("pad length must be >= 0".to_string());
    }
    let count = s.chars().count();
    let target = target_len as usize;
    if count >= target {
        return Ok(s.to_string());
    }
    if pad.is_empty() {
        return Err("pad string must not be empty".to_string());
    }
    let needed = target - count;
    let pad_chars: Vec<char> = pad.chars().collect();
    let padding: String = (0..needed)
        .map(|i| pad_chars[i % pad_chars.len()])
        .collect();
    Ok(if at_start {
        format!("{}{}", padding, s)
    } else {
        format!("{}{}", s, padding)
    })
}

fn array_or_chars(value: &Object) -> Result<Vec<Object>, String> {
    match value {
        Object::Array(items) => Ok(items.clone()),
        Object::Str(s) => Ok(s.chars().map(|c| Object::Str(c.to_string())).collect()),
        other => Err(format!(
            "expected ARRAY or STRING, got {}",
            type_name(other)
        )),
    }
}

fn hex_decode_text(text: &str) -> Result<Vec<u8>, String> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if digits.len() % 2 != 0 {
        return Err("hex_decode: odd number of hex digits".to_string());
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    for pair in digits.chunks(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| format!("hex_decode: invalid digit {:?}", pair[0] as char))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| format!("hex_decode: invalid digit {:?}", pair[1] as char))?;
        out.push((hi * 16 + lo) as u8);
    }
    Ok(out)
}

const B64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64_ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(B64_ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut values: Vec<u8> = Vec::new();
    let mut padding = 0usize;
    for &b in &clean {
        if b == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return Err("base64_decode: data after padding".to_string());
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("base64_decode: invalid character {:?}", b as char)),
        };
        values.push(v);
    }
    if padding > 2 || (values.len() + padding) % 4 != 0 {
        return Err("base64_decode: invalid length/padding".to_string());
    }
    let mut out = Vec::new();
    for chunk in values.chunks(4) {
        let mut n: u32 = 0;
        for (i, &v) in chunk.iter().enumerate() {
            n |= (v as u32) << (18 - 6 * i);
        }
        if chunk.len() == 4 {
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
            out.push(n as u8);
        } else if chunk.len() == 3 {
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
        } else if chunk.len() == 2 {
            out.push((n >> 16) as u8);
        } else {
            return Err("base64_decode: invalid length".to_string());
        }
    }
    Ok(out)
}

fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for &b in text.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn url_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err("url_decode: truncated % escape".to_string());
                }
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                match (hi, lo) {
                    (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
                    _ => return Err("url_decode: invalid % escape".to_string()),
                }
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|e| format!("url_decode: invalid UTF-8: {}", e))
}

/// FNV-1a 64 over a canonical byte form (raw bytes for strings,
/// JSON for data values, display form otherwise). Stable across runs.
fn hash_value(value: &Object) -> u64 {
    let canonical: Vec<u8> = match value {
        Object::Str(s) => s.as_bytes().to_vec(),
        Object::Int(_) | Object::Float(_) | Object::Bool(_)
        | Object::Array(_) | Object::Record(_) | Object::Null => {
            stringify_json(value)
                .unwrap_or_else(|_| value.to_string())
                .into_bytes()
        }
        other => other.to_string().into_bytes(),
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Minimal printf: `%s %d %i %f %x %X %%` with optional `-`/`0` flags,
/// width, and `.precision` (decimals for %f, min digits for %d, max
/// chars for %s). Extra/missing arguments are errors.
fn format_printf(template: &str, args: &[Object]) -> Result<String, String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut arg_index = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i < chars.len() && chars[i] == '%' {
            out.push('%');
            i += 1;
            continue;
        }
        let mut left_align = false;
        let mut zero_pad = false;
        while i < chars.len() && (chars[i] == '-' || chars[i] == '0') {
            if chars[i] == '-' {
                left_align = true;
            } else {
                zero_pad = true;
            }
            i += 1;
        }
        let mut width = 0usize;
        while i < chars.len() && chars[i].is_ascii_digit() {
            width = width * 10 + chars[i].to_digit(10).unwrap() as usize;
            i += 1;
        }
        let mut precision: Option<usize> = None;
        if i < chars.len() && chars[i] == '.' {
            i += 1;
            let mut p = 0usize;
            while i < chars.len() && chars[i].is_ascii_digit() {
                p = p * 10 + chars[i].to_digit(10).unwrap() as usize;
                i += 1;
            }
            precision = Some(p);
        }
        if i >= chars.len() {
            return Err("format: dangling % at end of template".to_string());
        }
        let spec = chars[i];
        i += 1;
        if !matches!(spec, 's' | 'd' | 'i' | 'f' | 'x' | 'X') {
            return Err(format!("format: unsupported conversion %{}", spec));
        }
        if arg_index >= args.len() {
            return Err(format!(
                "format: not enough arguments for %{}",
                spec
            ));
        }
        let arg = &args[arg_index];
        arg_index += 1;
        let numeric = spec != 's';
        let mut core = match spec {
            's' => {
                let text = arg.to_string();
                match precision {
                    Some(p) => text.chars().take(p).collect::<String>(),
                    None => text,
                }
            }
            'd' | 'i' => {
                let v = to_i64_round(arg)
                    .map_err(|e| format!("format %{}: {}", spec, e))?;
                let sign = if v < 0 { "-" } else { "" };
                let mut digits = v.unsigned_abs().to_string();
                if let Some(p) = precision {
                    if digits.len() < p {
                        digits = format!("{}{}", "0".repeat(p - digits.len()), digits);
                    }
                }
                format!("{}{}", sign, digits)
            }
            'x' | 'X' => {
                let v = to_i64_round(arg)
                    .map_err(|e| format!("format %{}: {}", spec, e))?;
                if v < 0 {
                    return Err(format!("format %{}: negative value", spec));
                }
                let mut digits = format!("{:x}", v);
                if spec == 'X' {
                    digits = digits.to_uppercase();
                }
                if let Some(p) = precision {
                    if digits.len() < p {
                        digits = format!("{}{}", "0".repeat(p - digits.len()), digits);
                    }
                }
                digits
            }
            _ => {
                let v = to_f64(arg).map_err(|e| format!("format %f: {}", e))?;
                format!("{:.*}", precision.unwrap_or(6), v)
            }
        };
        if core.chars().count() < width {
            let missing = width - core.chars().count();
            if left_align {
                core.push_str(&" ".repeat(missing));
            } else if zero_pad && numeric {
                // Zeros go after a leading sign.
                if let Some(rest) = core.strip_prefix('-') {
                    core = format!("-{}{}", "0".repeat(missing), rest);
                } else {
                    core = format!("{}{}", "0".repeat(missing), core);
                }
            } else {
                core = format!("{}{}", " ".repeat(missing), core);
            }
        }
        out.push_str(&core);
    }
    if arg_index != args.len() {
        return Err(format!(
            "format: {} unused argument(s)",
            args.len() - arg_index
        ));
    }
    Ok(out)
}

fn is_truthy(obj: &Object) -> bool {
    !matches!(obj, Object::Null | Object::Bool(false))
}

fn type_name(obj: &Object) -> &'static str {
    match obj {
        Object::Int(_) => "INTEGER",
        Object::Float(_) => "FLOAT",
        Object::Record(_) => "RECORD",
        Object::Canvas(_) => "CANVAS",
        Object::Mesh(_) => "MESH",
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

// ───────────────────────── JSON (zero-dependency) ─────────────────────────

struct JsonParser {
    chars: Vec<char>,
    pos: usize,
}

impl JsonParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek();
        if ch.is_some() {
            self.pos += 1;
        }
        ch
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn expect_lit(&mut self, lit: &str) -> Result<(), String> {
        for expected in lit.chars() {
            if self.bump() != Some(expected) {
                return Err(format!("invalid JSON literal, expected {}", lit));
            }
        }
        Ok(())
    }

    fn parse_value(&mut self, depth: usize) -> Result<Object, String> {
        if depth > 256 {
            return Err("JSON nesting too deep (max 256)".to_string());
        }
        self.skip_ws();
        match self.peek() {
            Some('{') => {
                self.bump();
                let mut entries = std::collections::BTreeMap::new();
                self.skip_ws();
                if self.peek() == Some('}') {
                    self.bump();
                    return Ok(Object::Record(entries));
                }
                loop {
                    self.skip_ws();
                    let key = self.parse_string()?;
                    self.skip_ws();
                    if self.bump() != Some(':') {
                        return Err("expected ':' in JSON object".to_string());
                    }
                    let value = self.parse_value(depth + 1)?;
                    entries.insert(key, value);
                    self.skip_ws();
                    match self.bump() {
                        Some(',') => continue,
                        Some('}') => break,
                        other => return Err(format!("expected ',' or '}}' in JSON object, got {:?}", other)),
                    }
                }
                Ok(Object::Record(entries))
            }
            Some('[') => {
                self.bump();
                let mut items = Vec::new();
                self.skip_ws();
                if self.peek() == Some(']') {
                    self.bump();
                    return Ok(Object::Array(items));
                }
                loop {
                    items.push(self.parse_value(depth + 1)?);
                    self.skip_ws();
                    match self.bump() {
                        Some(',') => continue,
                        Some(']') => break,
                        other => return Err(format!("expected ',' or ']' in JSON array, got {:?}", other)),
                    }
                }
                Ok(Object::Array(items))
            }
            Some('"') => Ok(Object::Str(self.parse_string()?)),
            Some('t') => {
                self.expect_lit("true")?;
                Ok(Object::Bool(true))
            }
            Some('f') => {
                self.expect_lit("false")?;
                Ok(Object::Bool(false))
            }
            Some('n') => {
                self.expect_lit("null")?;
                Ok(Object::Null)
            }
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            other => Err(format!("unexpected character in JSON: {:?}", other)),
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        let mut value: u32 = 0;
        for _ in 0..4 {
            let ch = self.bump().ok_or("unterminated \\u escape in JSON string")?;
            let digit = ch.to_digit(16).ok_or("invalid hex in \\u escape")?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bump() != Some('"') {
            return Err("expected JSON string".to_string());
        }
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err("unterminated JSON string".to_string()),
                Some('"') => break,
                Some('\\') => match self.bump() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let first = self.parse_hex4()?;
                        if (0xd800..0xdc00).contains(&first)
                            && self.peek() == Some('\\')
                            && self.chars.get(self.pos + 1) == Some(&'u')
                        {
                            self.bump();
                            self.bump();
                            let second = self.parse_hex4()?;
                            if (0xdc00..0xe000).contains(&second) {
                                let combined =
                                    0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                                out.push(char::from_u32(combined).unwrap_or('\u{fffd}'));
                            } else {
                                out.push('\u{fffd}');
                            }
                        } else {
                            out.push(char::from_u32(first).unwrap_or('\u{fffd}'));
                        }
                    }
                    other => return Err(format!("invalid JSON escape: {:?}", other)),
                },
                Some(c) => {
                    if c == '\n' {
                        return Err("unterminated JSON string (newline)".to_string());
                    }
                    out.push(c);
                }
            }
        }
        Ok(out)
    }

    fn parse_number(&mut self) -> Result<Object, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.bump();
        }
        let mut is_float = false;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.bump();
        }
        if self.peek() == Some('.') {
            is_float = true;
            self.bump();
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.bump();
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.bump();
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        if !is_float {
            if let Ok(v) = text.parse::<i64>() {
                return Ok(Object::Int(v));
            }
        }
        text.parse::<f64>()
            .map(Object::Float)
            .map_err(|_| format!("invalid JSON number: {}", text))
    }
}

fn parse_json(text: &str) -> Result<Object, String> {
    let mut parser = JsonParser {
        chars: text.chars().collect(),
        pos: 0,
    };
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.chars.len() {
        return Err(format!(
            "trailing characters in JSON at position {}",
            parser.pos
        ));
    }
    Ok(value)
}

fn escape_json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn stringify_json(value: &Object) -> Result<String, String> {
    Ok(match value {
        Object::Null => "null".to_string(),
        Object::Bool(v) => v.to_string(),
        Object::Int(v) => v.to_string(),
        Object::Float(v) => {
            if !v.is_finite() {
                return Err("cannot serialize non-finite number to JSON".to_string());
            }
            format!("{}", v)
        }
        Object::Str(s) => escape_json_string(s),
        Object::Array(items) => {
            let parts: Result<Vec<String>, String> = items.iter().map(stringify_json).collect();
            format!("[{}]", parts?.join(","))
        }
        Object::Record(entries) => {
            let mut parts: Vec<String> = Vec::new();
            for (key, val) in entries {
                parts.push(format!("{}:{}", escape_json_string(key), stringify_json(val)?));
            }
            format!("{{{}}}", parts.join(","))
        }
        other => return Err(format!("cannot serialize {} to JSON", type_name(other))),
    })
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
