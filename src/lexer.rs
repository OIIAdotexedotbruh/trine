//! Lexer for Trine.
//!
//! Significant indentation (like Python): the lexer tracks an indent stack and
//! emits Indent / Dedent tokens. Newlines inside brackets are ignored, so
//! expressions and parameter lists may span lines.

use crate::report::{Diag, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    // Literals
    Int(i64),
    Float(f64),
    Str(String),
    Ident(String),
    // Keywords
    Func,
    Let,
    Return,
    If,
    Elif,
    Else,
    While,
    For,
    In,
    Break,
    Continue,
    Type,
    Needs,
    True,
    False,
    And,
    Or,
    Not,
    // Layout
    Newline,
    Indent,
    Dedent,
    // Punctuation / operators
    Arrow,
    Question,
    Default, // ??
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Assign,
    Plus,
    Minus,
    Star,
    Slash,
    SlashSlash,
    Percent,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    SlashSlashEq,
    PercentEq,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub fn keyword(s: &str) -> Option<Tok> {
    Some(match s {
        "func" => Tok::Func,
        "let" => Tok::Let,
        "return" => Tok::Return,
        "if" => Tok::If,
        "elif" => Tok::Elif,
        "else" => Tok::Else,
        "while" => Tok::While,
        "for" => Tok::For,
        "in" => Tok::In,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "type" => Tok::Type,
        "needs" => Tok::Needs,
        "true" => Tok::True,
        "false" => Tok::False,
        "and" => Tok::And,
        "or" => Tok::Or,
        "not" => Tok::Not,
        _ => return None,
    })
}

pub struct Lexer {
    chars: Vec<char>,
    offs: Vec<usize>, // byte offset of each char
    i: usize,
    indent: Vec<usize>,
    brackets: usize,
    toks: Vec<Token>,
    diags: Vec<Diag>,
    at_line_start: bool,
    start: usize,
}

pub fn lex(src: &str) -> (Vec<Token>, Vec<Diag>) {
    let chars: Vec<char> = src.chars().collect();
    let mut offs = Vec::with_capacity(chars.len() + 1);
    let mut off = 0usize;
    for c in &chars {
        offs.push(off);
        off += c.len_utf8();
    }
    offs.push(off);
    let mut lx = Lexer {
        chars,
        offs,
        i: 0,
        indent: vec![0],
        brackets: 0,
        toks: Vec::new(),
        diags: Vec::new(),
        at_line_start: true,
        start: 0,
    };
    lx.run();
    (lx.toks, lx.diags)
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }
    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.i + n).copied()
    }
    fn advance(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.i += 1;
        }
        c
    }
    fn byte_pos(&self) -> usize {
        self.offs[self.i.min(self.offs.len() - 1)]
    }
    fn push(&mut self, tok: Tok) {
        let hi = self.byte_pos();
        self.toks.push(Token { tok, span: (self.start, hi) });
    }
    fn err(&mut self, msg: impl Into<String>, span: Span) {
        self.diags.push(Diag::new(msg, span));
    }

    fn run(&mut self) {
        while self.i < self.chars.len() {
            if self.at_line_start && self.brackets == 0 {
                self.handle_line_start();
                if self.at_line_start {
                    // blank / comment-only line: consumed, still at line start
                    continue;
                }
            }
            let c = match self.peek() {
                Some(c) => c,
                None => break,
            };
            self.start = self.byte_pos();
            match c {
                ' ' | '\t' | '\r' => {
                    if c == '\t' && self.at_line_start {
                        // handled in handle_line_start
                    }
                    self.advance();
                }
                '\n' => {
                    self.advance();
                    if self.brackets == 0 {
                        // Blank and comment-only lines are swallowed by
                        // handle_line_start, so every newline that reaches
                        // here ends a real logical line.
                        self.start = self.byte_pos();
                        self.push(Tok::Newline);
                        self.at_line_start = true;
                    }
                }
                '#' => {
                    while let Some(ch) = self.peek() {
                        if ch == '\n' {
                            break;
                        }
                        self.advance();
                    }
                }
                _ => self.lex_token(),
            }
        }
        // End of file: close the layout.
        if !self.toks.is_empty() {
            let last_is_layout = matches!(
                self.toks.last().map(|t| &t.tok),
                Some(Tok::Newline) | Some(Tok::Indent) | Some(Tok::Dedent)
            );
            if !last_is_layout {
                self.start = self.byte_pos();
                self.push(Tok::Newline);
            }
        }
        while self.indent.len() > 1 {
            self.indent.pop();
            self.start = self.byte_pos();
            self.push(Tok::Dedent);
        }
        let end = self.byte_pos();
        self.toks.push(Token { tok: Tok::Eof, span: (end, end) });
    }

    /// At the beginning of a line: skip whitespace, skip blank and comment-only
    /// lines entirely, and otherwise reconcile the indentation stack.
    fn handle_line_start(&mut self) {
        let mut width = 0usize;
        loop {
            match self.peek() {
                Some(' ') => {
                    width += 1;
                    self.advance();
                }
                Some('\t') => {
                    self.err(
                        "tab character in indentation; use spaces",
                        (self.byte_pos(), self.byte_pos() + 1),
                    );
                    width += 8;
                    self.advance();
                }
                _ => break,
            }
        }
        match self.peek() {
            None => {
                self.at_line_start = false;
            }
            Some('\n') => {
                self.advance();
                // stay at line start
            }
            Some('#') => {
                while let Some(ch) = self.peek() {
                    if ch == '\n' {
                        break;
                    }
                    self.advance();
                }
                // stay at line start; the '\n' is consumed by the main loop
            }
            _ => {
                self.at_line_start = false;
                let cur = *self.indent.last().unwrap_or(&0);
                if width > cur {
                    self.indent.push(width);
                    self.start = self.byte_pos();
                    self.push(Tok::Indent);
                } else if width < cur {
                    while *self.indent.last().unwrap_or(&0) > width {
                        self.indent.pop();
                        self.start = self.byte_pos();
                        self.push(Tok::Dedent);
                    }
                    if *self.indent.last().unwrap_or(&0) != width {
                        self.err(
                            "inconsistent indentation: this line does not line up with any enclosing block",
                            (self.start, self.start + 1),
                        );
                    }
                }
            }
        }
    }

    fn lex_token(&mut self) {
        let c = self.peek().unwrap();
        if c.is_alphabetic() || c == '_' {
            self.lex_ident();
            return;
        }
        if c.is_ascii_digit() {
            self.lex_number();
            return;
        }
        match c {
            '"' => self.lex_string('"'),
            '\'' => self.lex_string('\''),
            _ => self.lex_op(),
        }
    }

    fn lex_ident(&mut self) {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c.is_alphanumeric() || c == '_' {
                s.push(c);
                self.advance();
            } else {
                break;
            }
        }
        let tok = keyword(&s).unwrap_or(Tok::Ident(s));
        self.push(tok);
    }

    fn lex_number(&mut self) {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                s.push(c);
                self.advance();
            } else {
                break;
            }
        }
        let mut is_float = false;
        if self.peek() == Some('.') && self.peek_at(1) != Some('.') {
            if let Some(d) = self.peek_at(1) {
                if d.is_ascii_digit() {
                    is_float = true;
                    s.push('.');
                    self.advance();
                    while let Some(c) = self.peek() {
                        if c.is_ascii_digit() {
                            s.push(c);
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            let mut j = 1;
            if matches!(self.peek_at(1), Some('+') | Some('-')) {
                j = 2;
            }
            if let Some(d) = self.peek_at(j) {
                if d.is_ascii_digit() {
                    is_float = true;
                    s.push('e');
                    self.advance();
                    if matches!(self.peek(), Some('+') | Some('-')) {
                        s.push(self.peek().unwrap());
                        self.advance();
                    }
                    while let Some(c) = self.peek() {
                        if c.is_ascii_digit() {
                            s.push(c);
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
            }
        }
        if is_float {
            match s.parse::<f64>() {
                Ok(v) => self.push(Tok::Float(v)),
                Err(_) => {
                    self.err(format!("invalid float literal '{}'", s), (self.start, self.byte_pos()));
                    self.push(Tok::Float(0.0));
                }
            }
        } else {
            match s.parse::<i64>() {
                Ok(v) => self.push(Tok::Int(v)),
                Err(_) => {
                    self.err(
                        format!("integer literal '{}' is too large (i64 overflow)", s),
                        (self.start, self.byte_pos()),
                    );
                    self.push(Tok::Int(0));
                }
            }
        }
    }

    /// Strings keep their interpolation markers: `{` starts an interpolation,
    /// `{{` and `}}` are escaped braces (recorded as \u{1} / \u{2} so the
    /// parser can tell them apart). Inside an interpolation, the delimiter
    /// starts a nested string and is copied verbatim for the sub-parser; the
    /// other quote character is an ordinary character.
    fn lex_string(&mut self, q: char) {
        self.advance(); // opening quote
        let mut out = String::new();
        let mut depth = 0usize;
        let mut failed = false;
        loop {
            let c = match self.peek() {
                None => {
                    self.err("unterminated string literal", (self.start, self.byte_pos()));
                    failed = true;
                    break;
                }
                Some(c) => c,
            };
            if c == q && depth == 0 {
                self.advance();
                break;
            }
            match c {
                '"' | '\'' => {
                    if c == q {
                        // nested string inside an interpolation
                        out.push(q);
                        self.advance();
                        loop {
                            match self.peek() {
                                None => {
                                    self.err(
                                        "unterminated string literal",
                                        (self.start, self.byte_pos()),
                                    );
                                    failed = true;
                                    break;
                                }
                                Some('\\') => {
                                    out.push('\\');
                                    self.advance();
                                    if let Some(e) = self.peek() {
                                        out.push(e);
                                        self.advance();
                                    }
                                }
                                Some(e) if e == q => {
                                    out.push(q);
                                    self.advance();
                                    break;
                                }
                                Some('\n') => {
                                    self.err(
                                        "unterminated string literal (newline in string)",
                                        (self.start, self.byte_pos()),
                                    );
                                    failed = true;
                                    break;
                                }
                                Some(e) => {
                                    out.push(e);
                                    self.advance();
                                }
                            }
                        }
                        if failed {
                            break;
                        }
                    } else {
                        out.push(c);
                        self.advance();
                    }
                }
                '\n' => {
                    self.err(
                        "unterminated string literal (newline in string)",
                        (self.start, self.byte_pos()),
                    );
                    failed = true;
                    break;
                }
                '\\' => {
                    self.advance();
                    match self.peek() {
                        None => {
                            self.err("unterminated string literal", (self.start, self.byte_pos()));
                            failed = true;
                            break;
                        }
                        Some(e) => {
                            self.advance();
                            match e {
                                'n' => out.push('\n'),
                                't' => out.push('\t'),
                                'r' => out.push('\r'),
                                '\\' => out.push('\\'),
                                '"' => out.push('"'),
                                '\'' => out.push('\''),
                                '0' => out.push('\0'),
                                // `\{` and `\}` escape a literal brace, using
                                // the same markers that `{{`/`}}` produce.
                                '{' => out.push('\u{1}'),
                                '}' => out.push('\u{2}'),
                                other => {
                                    self.err(
                                        format!("unknown escape '\\{}'", other),
                                        (self.start, self.byte_pos()),
                                    );
                                    out.push(other);
                                }
                            }
                        }
                    }
                }
                '{' => {
                    if depth == 0 && self.peek_at(1) == Some('{') {
                        // `{{` is one literal brace. The marker itself is the
                        // escaped-brace token understood by the parser.
                        out.push('\u{1}');
                        self.advance();
                        self.advance();
                    } else {
                        depth += 1;
                        out.push('{');
                        self.advance();
                    }
                }
                '}' => {
                    if depth == 0 && self.peek_at(1) == Some('}') {
                        out.push('\u{2}');
                        self.advance();
                        self.advance();
                    } else {
                        if depth > 0 {
                            depth -= 1;
                        }
                        out.push('}');
                        self.advance();
                    }
                }
                _ => {
                    out.push(c);
                    self.advance();
                }
            }
        }
        let _ = failed;
        self.push(Tok::Str(out));
    }

    fn lex_op(&mut self) {
        let c = self.peek().unwrap();
        let two = |lx: &mut Self| -> Option<Tok> {
            let d = lx.peek_at(1)?;
            Some(match (c, d) {
                ('-', '>') => Tok::Arrow,
                ('?', '?') => Tok::Default,
                ('=', '=') => Tok::Eq,
                ('!', '=') => Tok::Ne,
                ('<', '=') => Tok::Le,
                ('>', '=') => Tok::Ge,
                ('+', '=') => Tok::PlusEq,
                ('-', '=') => Tok::MinusEq,
                ('*', '=') => Tok::StarEq,
                ('/', '=') => Tok::SlashEq,
                ('/', '/') => {
                    // could be '//='
                    if lx.peek_at(2) == Some('=') {
                        // handled below by three-char check
                    }
                    Tok::SlashSlash
                }
                ('%', '=') => Tok::PercentEq,
                ('&', '&') => Tok::And,
                ('|', '|') => Tok::Or,
                _ => return None,
            })
        };
        // three-character operators
        if c == '/' && self.peek_at(1) == Some('/') && self.peek_at(2) == Some('=') {
            self.advance();
            self.advance();
            self.advance();
            self.push(Tok::SlashSlashEq);
            return;
        }
        if let Some(t) = two(self) {
            // For '//' make sure it was not '//='
            self.advance();
            self.advance();
            self.push(t);
            return;
        }
        let one = match c {
            '(' => {
                self.brackets += 1;
                Tok::LParen
            }
            ')' => {
                self.brackets = self.brackets.saturating_sub(1);
                Tok::RParen
            }
            '[' => {
                self.brackets += 1;
                Tok::LBracket
            }
            ']' => {
                self.brackets = self.brackets.saturating_sub(1);
                Tok::RBracket
            }
            '{' => {
                self.brackets += 1;
                Tok::LBrace
            }
            '}' => {
                self.brackets = self.brackets.saturating_sub(1);
                Tok::RBrace
            }
            ',' => Tok::Comma,
            ':' => Tok::Colon,
            '.' => Tok::Dot,
            '=' => Tok::Assign,
            '+' => Tok::Plus,
            '-' => Tok::Minus,
            '*' => Tok::Star,
            '/' => Tok::Slash,
            '%' => Tok::Percent,
            '<' => Tok::Lt,
            '>' => Tok::Gt,
            '?' => Tok::Question,
            '!' => Tok::Not,
            ';' => {
                self.advance();
                // stray semicolons are tolerated as no-ops
                return;
            }
            _ => {
                self.err(format!("unexpected character '{}'", c), (self.start, self.start + c.len_utf8()));
                self.advance();
                return;
            }
        };
        self.advance();
        self.push(one);
    }
}
