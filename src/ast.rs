//! Abstract syntax tree. Every expression carries a unique `id` (used by the
//! checker's type table and by codegen) and every node carries a span.

use crate::report::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Floordiv,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Eq,
    Add,
    Sub,
    Mul,
    Div,
    Floordiv,
    Mod,
}

#[derive(Debug, Clone)]
pub enum StrPart {
    Lit(String),
    Interp(Box<Expr>),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub id: usize,
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    /// A string literal, already split into literal and interpolation parts.
    Interp(Vec<StrPart>),
    Unit,
    Var(String),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    /// `Name { field: value, .. }` — resolved by the checker.
    Struct(String, Vec<(String, Expr)>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    MethodCall(Box<Expr>, String, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    /// `if c: b elif c2: b2 else: b3` — an expression.
    If(Box<Expr>, Block, Vec<(Expr, Block)>, Option<Block>),
    /// `expr?` — early-return propagation.
    Try(Box<Expr>),
    /// `a ?? b` — fallback on error.
    Default(Box<Expr>, Box<Expr>),
    Block(Block),
}

#[derive(Debug, Clone)]
pub struct Block {
    pub span: Span,
    pub stmts: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub span: Span,
    pub kind: StmtKind,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Let {
        name: String,
        /// unique id of this binding, used by the copy-elision analysis
        id: usize,
        ty: Option<TypeAnn>,
        value: Expr,
    },
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    Break,
    Continue,
    While {
        cond: Expr,
        body: Block,
    },
    For {
        var: String,
        /// unique id of the loop variable binding
        id: usize,
        iter: Expr,
        body: Block,
    },
}

#[derive(Debug, Clone)]
pub enum TypeAnn {
    Named(String, Vec<TypeAnn>),
    Unit,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub id: usize,
    pub ty: Option<TypeAnn>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FuncDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<TypeAnn>,
    pub needs: Vec<String>,
    pub body: Block,
    pub span: Span,
    pub id: usize,
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeAnn,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub types: Vec<TypeDecl>,
    pub funcs: Vec<FuncDecl>,
    /// Top-level statements (an implicit `main` is generated from them).
    pub top: Block,
    pub src: String,
}
