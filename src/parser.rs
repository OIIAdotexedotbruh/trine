//! Hand-written recursive-descent parser producing the AST.

use crate::ast::*;
use crate::lexer::{Tok, Token};
use crate::report::{Diag, Span};

pub struct Parser {
    toks: Vec<Token>,
    i: usize,
    src: String,
    next_id: usize,
    diags: Vec<Diag>,
    /// True when the most recently consumed token was the Dedent that closed a
    /// block. A statement whose value ends that way is already terminated.
    just_dedented: bool,
}

pub fn parse(toks: Vec<Token>, src: &str, diags: &mut Vec<Diag>) -> Program {
    let mut p = Parser {
        toks,
        i: 0,
        src: src.to_string(),
        next_id: 0,
        diags: Vec::new(),
        just_dedented: false,
    };
    let prog = p.parse_program();
    diags.extend(p.diags);
    prog
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        let j = (self.i + n).min(self.toks.len() - 1);
        &self.toks[j].tok
    }
    fn span(&self) -> Span {
        self.toks[self.i].span
    }
    fn prev_span(&self) -> Span {
        if self.i == 0 {
            (0, 0)
        } else {
            self.toks[self.i - 1].span
        }
    }
    fn advance(&mut self) -> Token {
        self.just_dedented = false;
        let t = self.toks[self.i].clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.advance();
            true
        } else {
            false
        }
    }
    fn err(&mut self, msg: impl Into<String>, span: Span) {
        self.diags.push(Diag::new(msg, span));
    }
    fn expect(&mut self, t: Tok, what: &str) -> Span {
        if self.peek() == &t {
            self.advance().span
        } else {
            let span = self.span();
            self.err(format!("expected {} but found '{}'", what, tok_desc(self.peek())), span);
            span
        }
    }
    fn expect_ident(&mut self, what: &str) -> (String, Span) {
        if let Tok::Ident(s) = self.peek().clone() {
            let sp = self.advance().span;
            (s, sp)
        } else {
            let sp = self.span();
            self.err(format!("expected {} but found '{}'", what, tok_desc(self.peek())), sp);
            ("<error>".to_string(), sp)
        }
    }
    fn fresh_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // ---------------------------------------------------------------- program

    fn parse_program(&mut self) -> Program {
        let mut types = Vec::new();
        let mut funcs = Vec::new();
        let mut top = Vec::new();
        while self.peek() != &Tok::Eof {
            match self.peek().clone() {
                Tok::Newline => {
                    self.advance();
                }
                Tok::Type => {
                    let start = self.span().0;
                    if let Some(td) = self.parse_type_decl() {
                        types.push(td);
                    }
                    let _ = start;
                    self.skip_newline();
                }
                Tok::Func => {
                    if let Some(fd) = self.parse_func_decl() {
                        funcs.push(fd);
                    }
                    self.skip_newline();
                }
                _ => {
                    let before = self.i;
                    let (st, need) = self.parse_stmt();
                    if self.i == before {
                        // no progress: avoid an infinite loop
                        self.err("unexpected token", self.span());
                        self.advance();
                    } else {
                        top.push(st);
                        if need {
                            self.end_statement();
                        }
                    }
                }
            }
        }
        let span = (0, self.src.len());
        Program {
            types,
            funcs,
            top: Block { span, stmts: top },
            src: self.src.clone(),
        }
    }

    fn skip_newline(&mut self) {
        if self.peek() == &Tok::Newline {
            self.advance();
        }
    }

    /// After a statement: consume the line break, or accept a block
    /// terminator (compound statements end with a dedent).
    fn end_statement(&mut self) {
        match self.peek() {
            Tok::Newline => {
                self.advance();
            }
            Tok::Eof | Tok::Dedent | Tok::Elif | Tok::Else => {}
            _ => {
                self.err(
                    format!("expected a new line but found '{}'", tok_desc(self.peek())),
                    self.span(),
                );
                self.advance();
            }
        }
    }

    // ------------------------------------------------------------ declarations

    fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let start = self.advance().span.0; // 'type'
        let (name, _) = self.expect_ident("a type name");
        self.expect(Tok::Assign, "'='");
        self.expect(Tok::LBrace, "'{'");
        let mut fields = Vec::new();
        while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
            let (fname, fspan) = self.expect_ident("a field name");
            self.expect(Tok::Colon, "':' after a field name");
            let fty = self.parse_type_ann();
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
                span: fspan,
            });
            if !self.eat(&Tok::Comma) {
                // fields may also be separated by newlines only
                if self.peek() == &Tok::Newline {
                    self.advance();
                } else {
                    break;
                }
            }
        }
        let end = self.expect(Tok::RBrace, "'}'").1;
        Some(TypeDecl {
            name,
            fields,
            span: (start, end),
        })
    }

    fn parse_func_decl(&mut self) -> Option<FuncDecl> {
        let start = self.advance().span.0; // 'func'
        let (name, _) = self.expect_ident("a function name");
        self.expect(Tok::LParen, "'(' after the function name");
        let mut params = Vec::new();
        while self.peek() != &Tok::RParen && self.peek() != &Tok::Eof {
            let (pname, pspan) = self.expect_ident("a parameter name");
            let pty = if self.eat(&Tok::Colon) {
                Some(self.parse_type_ann())
            } else {
                None
            };
            params.push(Param {
                name: pname,
                id: self.fresh_id(),
                ty: pty,
                span: pspan,
            });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "')'");
        let ret = if self.eat(&Tok::Arrow) {
            Some(self.parse_type_ann())
        } else {
            None
        };
        let mut needs = Vec::new();
        if self.eat(&Tok::Needs) {
            loop {
                let (cap, _) = self.expect_ident("a capability name (fs, io, net, env, rand, time)");
                needs.push(cap);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        let body = self.parse_block();
        let end = self.prev_span().1;
        Some(FuncDecl {
            name,
            params,
            ret,
            needs,
            body,
            span: (start, end),
            id: self.fresh_id(),
        })
    }

    /// A block is `:` followed by an indented run of statements, or by a single
    /// statement on the same line.
    fn parse_block(&mut self) -> Block {
        let start = self.span().0;
        self.expect(Tok::Colon, "':'");
        let mut stmts = Vec::new();
        if self.peek() == &Tok::Newline {
            self.advance();
            self.expect(Tok::Indent, "an indented block");
            while !matches!(self.peek(), Tok::Dedent | Tok::Eof) {
                let before = self.i;
                let (st, need) = self.parse_stmt();
                stmts.push(st);
                if self.i == before {
                    self.err("unexpected token in block", self.span());
                    self.advance();
                }
                if need {
                    self.end_statement();
                }
            }
            let end = self.expect(Tok::Dedent, "end of block").1;
            self.just_dedented = true;
            return Block {
                span: (start, end),
                stmts,
            };
        }
        // single-line block
        if !matches!(self.peek(), Tok::Newline | Tok::Dedent | Tok::Eof) {
            let (st, _need) = self.parse_stmt();
            stmts.push(st);
        }
        let end = self.prev_span().1;
        Block {
            span: (start, end),
            stmts,
        }
    }

    fn parse_type_ann(&mut self) -> TypeAnn {
        if self.eat(&Tok::LParen) {
            if self.eat(&Tok::RParen) {
                return TypeAnn::Unit;
            }
            // Tuple-ish or parenthesized single type: parse one and complain.
            let inner = self.parse_type_ann();
            self.expect(Tok::RParen, "')'");
            return inner;
        }
        let (name, _) = self.expect_ident("a type name");
        if name == "func" {
            self.err("function types are not supported; Trine has no first-class functions", self.prev_span());
        }
        let mut args = Vec::new();
        if self.eat(&Tok::LBracket) {
            loop {
                args.push(self.parse_type_ann());
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::RBracket, "']'");
        }
        TypeAnn::Named(name, args)
    }

    // -------------------------------------------------------------- statements

    fn parse_stmt(&mut self) -> (Stmt, bool) {
        self.just_dedented = false;
        let start = self.span().0;
        let kind = match self.peek().clone() {
            Tok::Let => {
                self.advance();
                let (name, _) = self.expect_ident("a variable name");
                let ty = if self.eat(&Tok::Colon) {
                    Some(self.parse_type_ann())
                } else {
                    None
                };
                self.expect(Tok::Assign, "'=' after the variable name");
                let value = self.parse_expr();
                StmtKind::Let {
                    name,
                    id: self.fresh_id(),
                    ty,
                    value,
                }
            }
            Tok::Return => {
                self.advance();
                let v = if matches!(self.peek(), Tok::Newline | Tok::Dedent | Tok::Eof) {
                    None
                } else {
                    Some(self.parse_expr())
                };
                StmtKind::Return(v)
            }
            Tok::Break => {
                self.advance();
                StmtKind::Break
            }
            Tok::Continue => {
                self.advance();
                StmtKind::Continue
            }
            Tok::While => {
                self.advance();
                let cond = self.parse_expr();
                let body = self.parse_block();
                StmtKind::While { cond, body }
            }
            Tok::For => {
                self.advance();
                let (var, _) = self.expect_ident("a loop variable");
                self.expect(Tok::In, "'in' after the loop variable");
                let iter = self.parse_expr();
                let body = self.parse_block();
                StmtKind::For {
                    var,
                    id: self.fresh_id(),
                    iter,
                    body,
                }
            }
            _ => {
                let target = self.parse_expr();
                let op = match self.peek() {
                    Tok::Assign => Some(AssignOp::Eq),
                    Tok::PlusEq => Some(AssignOp::Add),
                    Tok::MinusEq => Some(AssignOp::Sub),
                    Tok::StarEq => Some(AssignOp::Mul),
                    Tok::SlashEq => Some(AssignOp::Div),
                    Tok::SlashSlashEq => Some(AssignOp::Floordiv),
                    Tok::PercentEq => Some(AssignOp::Mod),
                    _ => None,
                };
                if let Some(op) = op {
                    self.advance();
                    let value = self.parse_expr();
                    match target.kind {
                        ExprKind::Var(_) | ExprKind::Field(_, _) | ExprKind::Index(_, _) => {
                            StmtKind::Assign { target, op, value }
                        }
                        _ => {
                            self.err("cannot assign to this expression; use a variable, a field or an index", target.span);
                            StmtKind::Expr(target)
                        }
                    }
                } else {
                    StmtKind::Expr(target)
                }
            }
        };
        let end = self.prev_span().1;
        // Compound statements end with a block (whose dedent terminates them);
        // everything else needs a line break.
        let needs = match &kind {
            StmtKind::While { .. } | StmtKind::For { .. } => false,
            StmtKind::Expr(ref e) => !matches!(e.kind, ExprKind::If(..)),
            _ => true,
        } && !self.just_dedented;
        (
            Stmt {
                span: (start, end),
                kind,
            },
            needs,
        )
    }

    // ------------------------------------------------------------- expressions

    pub fn parse_expr(&mut self) -> Expr {
        self.parse_or()
    }

    /// `a ?? b` binds tighter than comparisons but looser than `+`, so
    /// `m[k] ?? 0 == 1` reads as `(m[k] ?? 0) == 1`.
    fn parse_qmark(&mut self) -> Expr {
        let lhs = self.parse_add();
        if self.eat(&Tok::Default) {
            let rhs = self.parse_qmark();
            let span = (lhs.span.0, rhs.span.1);
            return self.mk(span, ExprKind::Default(Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn parse_or(&mut self) -> Expr {
        let mut lhs = self.parse_and();
        while self.eat(&Tok::Or) {
            let rhs = self.parse_and();
            let span = (lhs.span.0, rhs.span.1);
            lhs = self.mk(span, ExprKind::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn parse_and(&mut self) -> Expr {
        let mut lhs = self.parse_not();
        while self.eat(&Tok::And) {
            let rhs = self.parse_not();
            let span = (lhs.span.0, rhs.span.1);
            lhs = self.mk(span, ExprKind::Binary(BinOp::And, Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn parse_not(&mut self) -> Expr {
        if self.eat(&Tok::Not) {
            let e = self.parse_not();
            let span = (self.prev_span().0, e.span.1);
            return self.mk(span, ExprKind::Unary(UnOp::Not, Box::new(e)));
        }
        self.parse_cmp()
    }

    fn parse_cmp(&mut self) -> Expr {
        let mut lhs = self.parse_qmark();
        loop {
            let op = match self.peek() {
                Tok::Eq => BinOp::Eq,
                Tok::Ne => BinOp::Ne,
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_qmark();
            let span = (lhs.span.0, rhs.span.1);
            lhs = self.mk(span, ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn parse_add(&mut self) -> Expr {
        let mut lhs = self.parse_mul();
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_mul();
            let span = (lhs.span.0, rhs.span.1);
            lhs = self.mk(span, ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn parse_mul(&mut self) -> Expr {
        let mut lhs = self.parse_unary();
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::SlashSlash => BinOp::Floordiv,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_unary();
            let span = (lhs.span.0, rhs.span.1);
            lhs = self.mk(span, ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn parse_unary(&mut self) -> Expr {
        if self.eat(&Tok::Minus) {
            let e = self.parse_unary();
            let span = (self.prev_span().0, e.span.1);
            return self.mk(span, ExprKind::Unary(UnOp::Neg, Box::new(e)));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut e = self.parse_primary();
        loop {
            match self.peek() {
                Tok::LParen => {
                    self.advance();
                    let mut args = Vec::new();
                    while self.peek() != &Tok::RParen && self.peek() != &Tok::Eof {
                        args.push(self.parse_expr());
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(Tok::RParen, "')'").1;
                    let span = (e.span.0, end);
                    e = self.mk(span, ExprKind::Call(Box::new(e), args));
                }
                Tok::LBracket => {
                    self.advance();
                    let idx = self.parse_expr();
                    let end = self.expect(Tok::RBracket, "']'").1;
                    let span = (e.span.0, end);
                    e = self.mk(span, ExprKind::Index(Box::new(e), Box::new(idx)));
                }
                Tok::Dot => {
                    self.advance();
                    let (name, _) = self.expect_ident("a field or method name");
                    if self.peek() == &Tok::LParen {
                        self.advance();
                        let mut args = Vec::new();
                        while self.peek() != &Tok::RParen && self.peek() != &Tok::Eof {
                            args.push(self.parse_expr());
                            if !self.eat(&Tok::Comma) {
                                break;
                            }
                        }
                        let end = self.expect(Tok::RParen, "')'").1;
                        let span = (e.span.0, end);
                        e = self.mk(span, ExprKind::MethodCall(Box::new(e), name, args));
                    } else {
                        let span = (e.span.0, self.prev_span().1);
                        e = self.mk(span, ExprKind::Field(Box::new(e), name));
                    }
                }
                Tok::Question => {
                    self.advance();
                    let span = (e.span.0, self.prev_span().1);
                    e = self.mk(span, ExprKind::Try(Box::new(e)));
                }
                _ => break,
            }
        }
        e
    }

    fn parse_primary(&mut self) -> Expr {
        let span = self.span();
        let kind = match self.peek().clone() {
            Tok::Int(v) => {
                self.advance();
                ExprKind::Int(v)
            }
            Tok::Float(v) => {
                self.advance();
                ExprKind::Float(v)
            }
            Tok::True => {
                self.advance();
                ExprKind::Bool(true)
            }
            Tok::False => {
                self.advance();
                ExprKind::Bool(false)
            }
            Tok::Str(raw) => {
                self.advance();
                let parts = self.split_interp(&raw, span);
                ExprKind::Interp(parts)
            }
            Tok::Ident(name) => {
                self.advance();
                if self.peek() == &Tok::LBrace {
                    // record literal: Name { field: value, ... }
                    self.advance();
                    let mut fields = Vec::new();
                    while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                        let (fname, _) = self.expect_ident("a field name");
                        self.expect(Tok::Colon, "':' after a field name");
                        let val = self.parse_expr();
                        fields.push((fname, val));
                        if !self.eat(&Tok::Comma) {
                            if self.peek() == &Tok::Newline {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    let end = self.expect(Tok::RBrace, "'}'").1;
                    let sp = (span.0, end);
                    return self.mk(sp, ExprKind::Struct(name, fields));
                }
                ExprKind::Var(name)
            }
            Tok::LParen => {
                self.advance();
                if self.eat(&Tok::RParen) {
                    ExprKind::Unit
                } else {
                    let e = self.parse_expr();
                    self.expect(Tok::RParen, "')'");
                    return e;
                }
            }
            Tok::LBracket => {
                self.advance();
                let mut items = Vec::new();
                while self.peek() != &Tok::RBracket && self.peek() != &Tok::Eof {
                    items.push(self.parse_expr());
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RBracket, "']'");
                ExprKind::List(items)
            }
            Tok::LBrace => {
                self.advance();
                let mut pairs = Vec::new();
                while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
                    let k = self.parse_expr();
                    self.expect(Tok::Colon, "':' in a map literal");
                    let v = self.parse_expr();
                    pairs.push((k, v));
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RBrace, "'}'");
                ExprKind::Map(pairs)
            }
            Tok::If => {
                self.advance();
                let cond = self.parse_expr();
                let then = self.parse_block();
                let mut elifs = Vec::new();
                while self.peek() == &Tok::Elif {
                    self.advance();
                    let c = self.parse_expr();
                    let b = self.parse_block();
                    elifs.push((c, b));
                }
                let els = if self.eat(&Tok::Else) {
                    Some(self.parse_block())
                } else {
                    None
                };
                ExprKind::If(Box::new(cond), then, elifs, els)
            }
            other => {
                self.err(format!("expected an expression but found '{}'", tok_desc(&other)), span);
                self.advance();
                ExprKind::Unit
            }
        };
        self.mk(span, kind)
    }

    fn mk(&mut self, span: Span, kind: ExprKind) -> Expr {
        let id = self.fresh_id();
        Expr { id, span, kind }
    }

    // ------------------------------------------------------------ interpolation

    fn split_interp(&mut self, raw: &str, span: Span) -> Vec<StrPart> {
        let chars: Vec<char> = raw.chars().collect();
        let mut parts: Vec<StrPart> = Vec::new();
        let mut lit = String::new();
        let mut i = 0usize;
        while i < chars.len() {
            let c = chars[i];
            if c == '\u{1}' {
                lit.push('{');
                i += 1;
            } else if c == '\u{2}' {
                lit.push('}');
                i += 1;
            } else if c == '{' {
                if !lit.is_empty() {
                    parts.push(StrPart::Lit(std::mem::take(&mut lit)));
                }
                let mut depth = 1usize;
                let mut j = i + 1;
                let mut inner = String::new();
                while j < chars.len() {
                    let d = chars[j];
                    if d == '"' || d == '\'' {
                        let q = d;
                        inner.push(d);
                        j += 1;
                        while j < chars.len() {
                            let e = chars[j];
                            inner.push(e);
                            j += 1;
                            if e == '\\' && j < chars.len() {
                                inner.push(chars[j]);
                                j += 1;
                            } else if e == q {
                                break;
                            }
                        }
                        continue;
                    }
                    if d == '{' {
                        depth += 1;
                    } else if d == '}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    inner.push(d);
                    j += 1;
                }
                if depth != 0 {
                    self.err("unterminated '{' in string interpolation", span);
                    break;
                }
                let sub = self.parse_sub_expr(&inner, span);
                parts.push(StrPart::Interp(Box::new(sub)));
                i = j + 1;
            } else {
                lit.push(c);
                i += 1;
            }
        }
        if !lit.is_empty() {
            parts.push(StrPart::Lit(lit));
        }
        if parts.is_empty() {
            parts.push(StrPart::Lit(String::new()));
        }
        parts
    }

    fn parse_sub_expr(&mut self, text: &str, span: Span) -> Expr {
        let (toks, ldiags) = crate::lexer::lex(text);
        if let Some(d) = ldiags.into_iter().next() {
            self.err(d.message, span);
        }
        let next_id = self.next_id;
        let mut sub = Parser {
            toks,
            i: 0,
            src: text.to_string(),
            next_id,
            diags: Vec::new(),
            just_dedented: false,
        };
        let e = sub.parse_expr();
        self.next_id = sub.next_id;
        if let Some(d) = sub.diags.into_iter().next() {
            self.err(format!("in string interpolation: {}", d.message), span);
        }
        e
    }
}

pub fn tok_desc(t: &Tok) -> String {
    match t {
        Tok::Int(v) => format!("{}", v),
        Tok::Float(v) => format!("{}", v),
        Tok::Str(s) => format!("\"{}\"", s),
        Tok::Ident(s) => s.clone(),
        Tok::Newline => "end of line".to_string(),
        Tok::Indent => "indent".to_string(),
        Tok::Dedent => "dedent".to_string(),
        Tok::Eof => "end of file".to_string(),
        other => format!("{:?}", other),
    }
}
