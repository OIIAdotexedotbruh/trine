//! The checker: name resolution, unification-based type inference and the
//! capability (`needs`) system.
//!
//! Trine has value semantics: sharing a value copies it, and the compiler
//! elides the copy when the value is not shared (see `collect_uses`). User
//! functions are monomorphic: locals are inferred, and a function signature
//! must be pinned down by its body or written explicitly — like Rust.

use crate::ast::*;
use crate::report::{Diag, Span};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Int,
    Float,
    Bool,
    String,
    Unit,
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Func(Vec<Ty>, Box<Ty>),
    Record(String),
    Var(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Callee {
    User,
    Builtin,
    MethodBuiltin,
}

#[derive(Clone, Copy, Debug)]
pub struct Use {
    pub consume: bool,
    pub pos: usize,
    pub loop_depth: usize,
}

/// The value of a block: its type, and whether it ends in a tail expression
/// (an expression statement whose value is the block's value).
#[derive(Clone, Debug)]
pub struct BlockVal {
    pub ty: Ty,
    pub tail: bool,
    /// The block never falls through (it ends in `return`, `break`, ...).
    pub diverges: bool,
}

pub struct Checked {
    prog: Program,
    pub diags: Vec<Diag>,
    pub types: HashMap<usize, Ty>,
    pub subst: Vec<Option<Ty>>,
    pub var_refs: HashMap<usize, usize>,
    /// For every expression that consumes a binding, its position in the
    /// use-walk order (used by `needs_clone`).
    pub consume_pos: HashMap<usize, usize>,
    pub func_types: HashMap<String, Ty>,
    pub records: HashMap<String, Vec<(String, Ty)>>,
    pub calls: HashMap<usize, Callee>,
    /// The builtin each call resolved to (methods included), so codegen does
    /// not have to re-derive it.
    pub call_names: HashMap<usize, String>,
    pub fn_ret: HashMap<usize, Ty>,
    pub var_uses: HashMap<usize, Vec<Use>>,
    pub fn_needs: HashMap<String, Vec<String>>,
}

impl Checked {
    pub fn program(&self) -> &Program {
        &self.prog
    }
    /// Follow inference-variable bindings to a concrete type.
    pub fn resolve(&self, ty: &Ty) -> Ty {
        let mut t = ty.clone();
        for _ in 0..64 {
            match &t {
                Ty::Var(n) => match &self.subst[*n] {
                    Some(u) => t = u.clone(),
                    None => break,
                },
                _ => break,
            }
        }
        t
    }
    pub fn is_copy(&self, ty: &Ty) -> bool {
        matches!(self.resolve(ty), Ty::Int | Ty::Float | Ty::Bool)
    }
    pub fn show(&self, ty: &Ty) -> String {
        let t = self.resolve(ty);
        match t {
            Ty::Int => "int".to_string(),
            Ty::Float => "float".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::String => "string".to_string(),
            Ty::Unit => "()".to_string(),
            Ty::List(e) => format!("list[{}]", self.show(&e)),
            Ty::Map(k, v) => format!("map[{}, {}]", self.show(&k), self.show(&v)),
            Ty::Result(t, e) => format!("Result[{}, {}]", self.show(&t), self.show(&e)),
            Ty::Func(args, r) => {
                let a: Vec<String> = args.iter().map(|x| self.show(x)).collect();
                format!("func({}) -> {}", a.join(", "), self.show(&r))
            }
            Ty::Record(n) => n,
            Ty::Var(n) => format!("?t{}", n),
        }
    }
    pub fn pos_of(&self, id: usize) -> usize {
        self.consume_pos.get(&id).copied().unwrap_or(0)
    }
    /// Should this consume of `var` be a `.clone()` (true) or a move (false)?
    pub fn needs_clone(&self, var: usize, pos: usize) -> bool {
        match self.var_uses.get(&var) {
            None => true,
            Some(uses) => {
                if uses.iter().any(|u| u.pos > pos) {
                    return true;
                }
                if uses.iter().any(|u| u.consume && u.loop_depth > 0) {
                    return true;
                }
                false
            }
        }
    }
}

pub const CAPS: &[&str] = &["fs", "io", "net", "env", "rand", "time"];

/// Names that would clash with the generated Rust.
pub fn rust_reserved(name: &str) -> bool {
    matches!(
        name,
        "fn" | "let" | "mut" | "loop" | "match" | "if" | "else" | "while" | "for" | "in"
            | "return" | "struct" | "enum" | "impl" | "trait" | "pub" | "use" | "mod"
            | "crate" | "self" | "super" | "as" | "const" | "static" | "ref" | "move"
            | "where" | "break" | "continue" | "type" | "true" | "false" | "unsafe"
            | "dyn" | "box" | "yield" | "async" | "await"
    )
}

fn builtin_caps(name: &str) -> &'static [&'static str] {
    match name {
        "print" | "println" | "write" | "input" => &["io"],
        "read_file" | "write_file" | "file_exists" => &["fs"],
        "getenv" => &["env"],
        "now" => &["time"],
        "rand_int" | "rand_float" => &["rand"],
        _ => &[],
    }
}

pub fn is_builtin(name: &str) -> bool {
    method_to_builtin(name).is_some()
        || matches!(
            name,
            "print"
                | "println"
                | "write"
                | "input"
                | "range"
                | "read_file"
                | "write_file"
                | "file_exists"
                | "getenv"
                | "now"
                | "rand_int"
                | "rand_float"
                | "abs"
                | "min"
                | "max"
                | "sqrt"
                | "pow"
                | "floor"
                | "ceil"
                | "round"
                | "int"
                | "float"
                | "string"
                | "ok"
                | "err"
                | "assert"
                | "get"
        )
}

/// Methods desugar to builtins with the receiver as the first argument.
pub fn method_to_builtin(name: &str) -> Option<&'static str> {
    Some(match name {
        "len" => "len",
        "push" => "push",
        "pop" => "pop",
        "sort" => "sort",
        "reverse" => "reverse",
        "sum" => "sum",
        "contains" => "contains",
        "keys" => "keys",
        "values" => "values",
        "has" => "has",
        "get" => "get",
        "trim" => "trim",
        "to_upper" => "to_upper",
        "to_lower" => "to_lower",
        "starts_with" => "starts_with",
        "ends_with" => "ends_with",
        "split" => "split",
        "replace" => "replace",
        "parse_int" => "parse_int",
        "parse_float" => "parse_float",
        "is_ok" => "is_ok",
        "is_err" => "is_err",
        "unwrap" => "unwrap",
        "unwrap_or" => "unwrap_or",
        "expect" => "expect",
        "to_string" => "string",
        "join" => "join",
        _ => return None,
    })
}

/// Which argument positions of a builtin consume (move) rather than borrow.
pub fn builtin_consumes(name: &str, idx: usize) -> bool {
    match name {
        "push" => idx == 1,
        "ok" | "err" => idx == 0,
        "unwrap_or" => idx == 1,
        _ => false,
    }
}

/// Which method receivers/arguments consume rather than borrow (idx 0 = receiver).
pub fn method_consumes(name: &str, idx: usize) -> bool {
    match name {
        "unwrap" | "expect" => idx == 0,
        "push" => idx == 1,
        "unwrap_or" => idx == 1,
        _ => false,
    }
}

// ------------------------------------------------------------------ driver

struct Checker {
    diags: Vec<Diag>,
    types: HashMap<usize, Ty>,
    subst: Vec<Option<Ty>>,
    var_refs: HashMap<usize, usize>,
    scopes: Vec<HashMap<String, (usize, Ty)>>,
    func_types: HashMap<String, Ty>,
    funcs: HashMap<String, FuncDecl>,
    fn_ret: HashMap<usize, Ty>,
    fn_needs: HashMap<String, Vec<String>>,
    records: HashMap<String, Vec<(String, Ty)>>,
    calls: HashMap<usize, Callee>,
    call_names: HashMap<usize, String>,
    src: String,
    direct_caps: HashMap<String, Vec<(String, String)>>, // fn -> [(cap, via)]
    call_edges: HashMap<String, HashSet<String>>,
    cur_fn: Option<String>,
    cur_ret: Ty,
    loop_depth: usize,
    main_seen: bool,
    diverging: HashSet<usize>,
    /// Inference variables that stand for an unconstrained Result type
    /// parameter; they default to `string`.
    string_defaults: HashSet<usize>,
    ret_annotated: HashSet<String>,
}

pub fn check(prog: &Program) -> Checked {
    let prog = prog.clone();
    let mut c = Checker {
        diags: Vec::new(),
        types: HashMap::new(),
        subst: Vec::new(),
        var_refs: HashMap::new(),
        scopes: vec![HashMap::new()],
        func_types: HashMap::new(),
        funcs: HashMap::new(),
        fn_ret: HashMap::new(),
        fn_needs: HashMap::new(),
        records: HashMap::new(),
        calls: HashMap::new(),
        call_names: HashMap::new(),
        src: prog.src.clone(),
        direct_caps: HashMap::new(),
        call_edges: HashMap::new(),
        cur_fn: None,
        cur_ret: Ty::Unit,
        loop_depth: 0,
        main_seen: false,
        diverging: HashSet::new(),
        string_defaults: HashSet::new(),
        ret_annotated: HashSet::new(),
    };
    c.run(&prog);
    let (var_uses, consume_pos) = collect_uses(&prog, &c.var_refs, &c.calls, &c.call_names);
    Checked {
        prog,
        diags: c.diags,
        types: c.types,
        subst: c.subst,
        var_refs: c.var_refs,
        consume_pos,
        func_types: c.func_types,
        records: c.records,
        calls: c.calls,
        call_names: c.call_names,
        fn_ret: c.fn_ret,
        var_uses,
        fn_needs: c.fn_needs,
    }
}

impl Checker {
    fn err(&mut self, msg: impl Into<String>, span: Span) {
        self.diags.push(Diag::new(msg, span));
    }

    fn fresh(&mut self) -> Ty {
        let n = self.subst.len();
        self.subst.push(None);
        Ty::Var(n)
    }

    fn resolve(&self, ty: &Ty) -> Ty {
        let mut t = ty.clone();
        for _ in 0..64 {
            match &t {
                Ty::Var(n) => match &self.subst[*n] {
                    Some(u) => t = u.clone(),
                    None => break,
                },
                _ => break,
            }
        }
        t
    }

    fn occur_check(&self, v: usize, t: &Ty) -> bool {
        match self.resolve(t) {
            Ty::Var(n) => n == v,
            Ty::List(e) => self.occur_check(v, &e),
            Ty::Map(a, b) => self.occur_check(v, &a) || self.occur_check(v, &b),
            Ty::Result(a, b) => self.occur_check(v, &a) || self.occur_check(v, &b),
            Ty::Func(args, r) => {
                args.iter().any(|a| self.occur_check(v, a)) || self.occur_check(v, &r)
            }
            _ => false,
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty, span: Span) -> Result<(), ()> {
        let ra = self.resolve(a);
        let rb = self.resolve(b);
        match (&ra, &rb) {
            (Ty::Var(n), Ty::Var(m)) if n == m => Ok(()),
            (Ty::Var(n), _) => {
                if self.occur_check(*n, &rb) {
                    self.err("cannot construct an infinite (recursive) type", span);
                    return Err(());
                }
                self.subst[*n] = Some(rb);
                Ok(())
            }
            (_, Ty::Var(n)) => {
                if self.occur_check(*n, &ra) {
                    self.err("cannot construct an infinite (recursive) type", span);
                    return Err(());
                }
                self.subst[*n] = Some(ra);
                Ok(())
            }
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Bool, Ty::Bool)
            | (Ty::String, Ty::String)
            | (Ty::Unit, Ty::Unit) => Ok(()),
            (Ty::List(x), Ty::List(y)) => self.unify(x, y, span),
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                self.unify(k1, k2, span)?;
                self.unify(v1, v2, span)
            }
            (Ty::Result(t1, e1), Ty::Result(t2, e2)) => {
                self.unify(t1, t2, span)?;
                self.unify(e1, e2, span)
            }
            (Ty::Func(a1, r1), Ty::Func(a2, r2)) => {
                if a1.len() != a2.len() {
                    self.err(
                        format!(
                            "a function of {} parameters cannot be used where {} are expected",
                            a1.len(),
                            a2.len()
                        ),
                        span,
                    );
                    return Err(());
                }
                for (x, y) in a1.iter().zip(a2.iter()) {
                    self.unify(x, y, span)?;
                }
                self.unify(r1, r2, span)
            }
            (Ty::Record(x), Ty::Record(y)) if x == y => Ok(()),
            _ => {
                self.err(
                    format!(
                        "type mismatch: found `{}` where `{}` was expected",
                        self.show(&rb),
                        self.show(&ra)
                    ),
                    span,
                );
                Err(())
            }
        }
    }

    fn show(&self, ty: &Ty) -> String {
        let t = self.resolve(ty);
        match t {
            Ty::Int => "int".to_string(),
            Ty::Float => "float".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::String => "string".to_string(),
            Ty::Unit => "()".to_string(),
            Ty::List(e) => format!("list[{}]", self.show(&e)),
            Ty::Map(k, v) => format!("map[{}, {}]", self.show(&k), self.show(&v)),
            Ty::Result(t, e) => format!("Result[{}, {}]", self.show(&t), self.show(&e)),
            Ty::Func(args, r) => {
                let a: Vec<String> = args.iter().map(|x| self.show(x)).collect();
                format!("func({}) -> {}", a.join(", "), self.show(&r))
            }
            Ty::Record(n) => n,
            Ty::Var(n) => format!("?t{}", n),
        }
    }

    // ---------------------------------------------------------------- driver

    fn run(&mut self, prog: &Program) {
        for td in &prog.types {
            let mut fields = Vec::new();
            let mut seen = HashSet::new();
            for f in &td.fields {
                if !seen.insert(f.name.clone()) {
                    self.err(format!("duplicate field '{}' in type {}", f.name, td.name), f.span);
                }
                match self.ann_to_ty(&f.ty) {
                    Ok(t) => fields.push((f.name.clone(), t)),
                    Err(m) => self.err(m, f.span),
                }
            }
            if self.records.contains_key(&td.name) {
                self.err(format!("duplicate type '{}'", td.name), td.span);
            }
            self.records.insert(td.name.clone(), fields);
        }

        // Signatures first, so functions can call each other.
        for fd in &prog.funcs {
            if self.func_types.contains_key(&fd.name) {
                self.err(format!("duplicate function '{}'", fd.name), fd.span);
            }
            if fd.name == "main" {
                self.main_seen = true;
                if !fd.params.is_empty() {
                    self.err("main cannot take parameters", fd.span);
                }
            }
            let mut ptypes = Vec::new();
            let mut seen = HashSet::new();
            for p in &fd.params {
                if !seen.insert(p.name.clone()) {
                    self.err(format!("duplicate parameter '{}' in {}", p.name, fd.name), p.span);
                }
                let t = match &p.ty {
                    Some(a) => match self.ann_to_ty(a) {
                        Ok(t) => t,
                        Err(m) => {
                            self.err(m, p.span);
                            self.fresh()
                        }
                    },
                    None => self.fresh(),
                };
                ptypes.push(t);
            }
            if fd.ret.is_some() {
                self.ret_annotated.insert(fd.name.clone());
            }
            let ret = match &fd.ret {
                Some(a) => match self.ann_to_ty(a) {
                    Ok(t) => t,
                    Err(m) => {
                        self.err(m, fd.span);
                        self.fresh()
                    }
                },
                None => self.fresh(),
            };
            for cap in &fd.needs {
                if !CAPS.contains(&cap.as_str()) {
                    self.err(
                        format!(
                            "unknown capability '{}'. Known capabilities: {}",
                            cap,
                            CAPS.join(", ")
                        ),
                        fd.span,
                    );
                }
            }
            self.fn_needs.insert(fd.name.clone(), fd.needs.clone());
            self.types
                .insert(fd.id, Ty::Func(ptypes.clone(), Box::new(ret.clone())));
            self.func_types
                .insert(fd.name.clone(), Ty::Func(ptypes, Box::new(ret.clone())));
            self.fn_ret.insert(fd.id, ret);
            self.funcs.insert(fd.name.clone(), fd.clone());
            self.direct_caps.insert(fd.name.clone(), Vec::new());
            self.call_edges.insert(fd.name.clone(), HashSet::new());
        }

        // Names must survive the trip to Rust.
        for fd in &prog.funcs {
            if fd.name.starts_with("tri_") {
                self.err(
                    "function names starting with `tri_` are reserved for the runtime",
                    fd.span,
                );
            }
            if rust_reserved(&fd.name) {
                self.err(
                    format!("`{}` is a keyword in the Rust backend; pick another name", fd.name),
                    fd.span,
                );
            }
            if fd.name.starts_with("test_") && !fd.params.is_empty() {
                self.err("test functions cannot take parameters", fd.span);
            }
            for p in &fd.params {
                if rust_reserved(&p.name) {
                    self.err(
                        format!("`{}` is a keyword in the Rust backend; pick another name", p.name),
                        p.span,
                    );
                }
            }
        }
        for td in &prog.types {
            if td.name.starts_with("tri_") || td.name == "TriResult" || td.name == "TriShow" {
                self.err(
                    format!("type name `{}` is reserved for the runtime", td.name),
                    td.span,
                );
            }
            if rust_reserved(&td.name) {
                self.err(
                    format!("`{}` is a keyword in the Rust backend; pick another name", td.name),
                    td.span,
                );
            }
            for f in &td.fields {
                if rust_reserved(&f.name) {
                    self.err(
                        format!("`{}` is a keyword in the Rust backend; pick another name", f.name),
                        f.span,
                    );
                }
            }
        }

        for fd in &prog.funcs {
            self.check_func(fd);
        }

        if !prog.top.stmts.is_empty() {
            if self.main_seen {
                self.err(
                    "this file has both top-level statements and a `func main`; pick one",
                    prog.top.span,
                );
            } else {
                let saved_fn = self.cur_fn.take();
                let saved_ret = std::mem::replace(&mut self.cur_ret, Ty::Unit);
                self.cur_fn = Some("__main__".to_string());
                self.scopes.push(HashMap::new());
                let bv = self.infer_block(&prog.top);
                self.scopes.pop();
                if bv.tail && self.resolve(&bv.ty) != Ty::Unit {
                    self.err("top-level statements cannot produce a value", prog.top.span);
                }
                self.cur_fn = saved_fn;
                self.cur_ret = saved_ret;
            }
        }

        // Signature variables that nothing pinned down need an annotation.
        for fd in &prog.funcs {
            let ft = self.func_types.get(&fd.name).cloned().unwrap();
            if let Ty::Func(ps, r) = self.resolve(&ft) {
                for (i, p) in ps.iter().enumerate() {
                    if let Ty::Var(n) = p {
                        let pname = fd
                            .params
                            .get(i)
                            .map(|p| p.name.clone())
                            .unwrap_or_default();
                        let span = fd.params.get(i).map(|p| p.span).unwrap_or(fd.span);
                        self.diags.push(Diag::new(
                            format!(
                                "the type of parameter `{}` in `{}` cannot be inferred (it is still ?t{}); add a type annotation, e.g. `{}: int`",
                                pname, fd.name, n, pname
                            ),
                            span,
                        ));
                    }
                }
                if let Ty::Var(n) = *r {
                    if self.ret_annotated.contains(&fd.name) {
                        self.diags.push(Diag::new(
                            format!(
                                "the return type of `{}` cannot be inferred (it is still ?t{}); add a type annotation, e.g. `-> int`",
                                fd.name, n
                            ),
                            fd.span,
                        ));
                    } else {
                        // No annotation and no `return`: the function returns ().
                        self.subst[n] = Some(Ty::Unit);
                    }
                }
            }
        }

        // Unconstrained Result parameters default to `string`.
        let defaults: Vec<usize> = self.string_defaults.iter().cloned().collect();
        for n in defaults {
            if self.subst[n].is_none() {
                self.subst[n] = Some(Ty::String);
            }
        }

        self.check_capabilities();
    }

    fn check_func(&mut self, fd: &FuncDecl) {
        let ft = self.func_types.get(&fd.name).cloned().unwrap();
        let (ptypes, ret) = match self.resolve(&ft) {
            Ty::Func(ps, r) => (ps, (*r).clone()),
            _ => return,
        };
        self.cur_fn = Some(fd.name.clone());
        self.cur_ret = ret.clone();
        self.scopes.push(HashMap::new());
        for (p, t) in fd.params.iter().zip(ptypes.iter()) {
            self.scopes
                .last_mut()
                .unwrap()
                .insert(p.name.clone(), (p.id, t.clone()));
        }
        let bv = self.infer_block(&fd.body);
        self.scopes.pop();
        if bv.tail {
            self.unify(&bv.ty, &ret, fd.body.span).err();
        } else if !bv.diverges && self.resolve(&ret) != Ty::Unit {
            self.err(
                format!(
                    "`{}` is declared to return {} but its body never returns a value; end it with `return`",
                    fd.name,
                    self.show(&ret)
                ),
                fd.span,
            );
        }
    }

    fn ann_to_ty(&self, a: &TypeAnn) -> Result<Ty, String> {
        match a {
            TypeAnn::Unit => Ok(Ty::Unit),
            TypeAnn::Named(name, args) => match name.as_str() {
                "int" if args.is_empty() => Ok(Ty::Int),
                "float" if args.is_empty() => Ok(Ty::Float),
                "bool" if args.is_empty() => Ok(Ty::Bool),
                "string" if args.is_empty() => Ok(Ty::String),
                "list" if args.len() == 1 => Ok(Ty::List(Box::new(self.ann_to_ty(&args[0])?))),
                "map" if args.len() == 2 => Ok(Ty::Map(
                    Box::new(self.ann_to_ty(&args[0])?),
                    Box::new(self.ann_to_ty(&args[1])?),
                )),
                "Result" if args.len() == 2 => Ok(Ty::Result(
                    Box::new(self.ann_to_ty(&args[0])?),
                    Box::new(self.ann_to_ty(&args[1])?),
                )),
                _ => {
                    if self.records.contains_key(name) {
                        if !args.is_empty() {
                            return Err(format!("type `{}` takes no type arguments", name));
                        }
                        Ok(Ty::Record(name.clone()))
                    } else {
                        Err(format!("unknown type `{}`", name))
                    }
                }
            },
        }
    }

    // ------------------------------------------------------------ inference

    fn infer_block(&mut self, b: &Block) -> BlockVal {
        self.scopes.push(HashMap::new());
        let mut val = BlockVal {
            ty: Ty::Unit,
            tail: false,
            diverges: false,
        };
        for st in &b.stmts {
            val = self.infer_stmt(st);
        }
        self.scopes.pop();
        val
    }

    fn infer_stmt(&mut self, st: &Stmt) -> BlockVal {
        match &st.kind {
            StmtKind::Let { name, id, ty, value } => {
                let vt = self.infer(value);
                if let Some(a) = ty {
                    match self.ann_to_ty(a) {
                        Ok(t) => {
                            self.unify(&vt, &t, value.span).err();
                        }
                        Err(m) => self.err(m, st.span),
                    }
                }
                self.scopes
                    .last_mut()
                    .unwrap()
                    .insert(name.clone(), (*id, vt.clone()));
                self.types.insert(*id, vt);
                BlockVal {
                    ty: Ty::Unit,
                    tail: false,
                    diverges: false,
                }
            }
            StmtKind::Assign { target, op, value } => {
                let tt = self.infer_place(target);
                let vt = self.infer(value);
                match op {
                    AssignOp::Eq => {
                        self.unify(&tt, &vt, value.span).err();
                    }
                    _ => {
                        if let ExprKind::Index(ref base, _) = target.kind {
                            if matches!(self.resolve(&tt), Ty::Map(_, _)) {
                                self.err("compound assignment to a map entry is not supported; write `m[k] = m[k] + v`", st.span);
                            }
                        }
                        let bop = match op {
                            AssignOp::Add => BinOp::Add,
                            AssignOp::Sub => BinOp::Sub,
                            AssignOp::Mul => BinOp::Mul,
                            AssignOp::Div => BinOp::Div,
                            AssignOp::Floordiv => BinOp::Floordiv,
                            AssignOp::Mod => BinOp::Mod,
                            AssignOp::Eq => unreachable!(),
                        };
                        let rt = self.binop_type(bop, &tt, &vt, value.span);
                        self.unify(&tt, &rt, value.span).err();
                    }
                }
                BlockVal {
                    ty: Ty::Unit,
                    tail: false,
                    diverges: false,
                }
            }
            StmtKind::Expr(e) => {
                let t = self.infer(e);
                let diverges = self.diverging.contains(&e.id);
                BlockVal {
                    ty: t,
                    tail: true,
                    diverges,
                }
            }
            StmtKind::Return(v) => {
                let rt = match v {
                    Some(e) => self.infer(e),
                    None => Ty::Unit,
                };
                self.unify(&rt, &self.cur_ret.clone(), st.span).err();
                BlockVal {
                    ty: Ty::Unit,
                    tail: false,
                    diverges: true,
                }
            }
            StmtKind::Break | StmtKind::Continue => BlockVal {
                ty: Ty::Unit,
                tail: false,
                diverges: true,
            },
            StmtKind::While { cond, body } => {
                let ct = self.infer(cond);
                self.unify(&ct, &Ty::Bool, cond.span).err();
                self.loop_depth += 1;
                self.infer_block(body);
                self.loop_depth -= 1;
                BlockVal {
                    ty: Ty::Unit,
                    tail: false,
                    diverges: false,
                }
            }
            StmtKind::For { var, id, iter, body } => {
                let it = self.infer(iter);
                let elem = self.fresh();
                self.unify(&it, &Ty::List(Box::new(elem.clone())), iter.span).err();
                self.scopes.push(HashMap::new());
                self.scopes
                    .last_mut()
                    .unwrap()
                    .insert(var.clone(), (*id, elem.clone()));
                self.types.insert(*id, elem);
                self.loop_depth += 1;
                for st in &body.stmts {
                    self.infer_stmt(st);
                }
                self.loop_depth -= 1;
                self.scopes.pop();
                BlockVal {
                    ty: Ty::Unit,
                    tail: false,
                    diverges: false,
                }
            }
        }
    }

    fn infer_place(&mut self, e: &Expr) -> Ty {
        match &e.kind {
            ExprKind::Var(name) => self.lookup_var(name, e),
            ExprKind::Field(obj, fname) => self.infer_field(obj, fname, e.span),
            ExprKind::Index(base, idx) => self.infer_index_place(base, idx, e.span),
            _ => {
                self.err("not a valid assignment target", e.span);
                self.fresh()
            }
        }
    }

    /// An assignment target `m[k] = v` takes a value of type V, unlike a read.
    fn infer_index_place(&mut self, base: &Expr, idx: &Expr, span: Span) -> Ty {
        let bt = self.infer(base);
        let it = self.infer(idx);
        match self.resolve(&bt) {
            Ty::List(e) => {
                self.unify(&it, &Ty::Int, idx.span).err();
                (*e).clone()
            }
            Ty::Map(k, v) => {
                self.unify(&k, &it, idx.span).err();
                (*v).clone()
            }
            other => {
                self.err(
                    format!(
                        "cannot index a value of type {} (expected a list or a map)",
                        self.show(&other)
                    ),
                    span,
                );
                self.fresh()
            }
        }
    }

    fn lookup_var(&mut self, name: &str, e: &Expr) -> Ty {
        for scope in self.scopes.iter().rev() {
            if let Some((id, t)) = scope.get(name) {
                self.var_refs.insert(e.id, *id);
                let t = t.clone();
                self.types.insert(e.id, t.clone());
                return t;
            }
        }
        if self.func_types.contains_key(name) {
            self.err(
                format!("`{}` is a function, not a value; call it with `{}()`", name, name),
                e.span,
            );
        } else if is_builtin(name) {
            self.err(
                format!("`{}` is a builtin and cannot be used as a value", name),
                e.span,
            );
        } else {
            self.err(format!("unknown name '{}'", name), e.span);
        }
        let t = self.fresh();
        self.types.insert(e.id, t.clone());
        t
    }

    fn infer_field(&mut self, obj: &Expr, fname: &str, span: Span) -> Ty {
        let ot = self.infer(obj);
        match self.record_of(&ot) {
            Some(rname) => match self.records.get(&rname).cloned() {
                Some(fields) => {
                    for (n, t) in fields {
                        if n == fname {
                            return t;
                        }
                    }
                    self.err(
                        format!("type `{}` has no field `{}`", rname, fname),
                        span,
                    );
                }
                None => {}
            },
            None => {
                self.err(
                    format!(
                        "cannot read field `{}` of a value of type {}",
                        fname,
                        self.show(&ot)
                    ),
                    span,
                );
            }
        }
        self.fresh()
    }

    fn infer_index(&mut self, base: &Expr, idx: &Expr, span: Span) -> Ty {
        let bt = self.infer(base);
        let it = self.infer(idx);
        match self.resolve(&bt) {
            Ty::List(e) => {
                self.unify(&it, &Ty::Int, idx.span).err();
                (*e).clone()
            }
            Ty::Map(k, v) => {
                self.unify(&k, &it, idx.span).err();
                // Reading `m[k]` yields a Result: a missing key is an error,
                // not a crash.
                Ty::Result(v, Box::new(Ty::String))
            }
            other => {
                self.err(
                    format!(
                        "cannot index a value of type {} (expected a list or a map)",
                        self.show(&other)
                    ),
                    span,
                );
                self.fresh()
            }
        }
    }

    fn record_of(&self, t: &Ty) -> Option<String> {
        match self.resolve(t) {
            Ty::Record(n) => Some(n),
            _ => None,
        }
    }

    fn infer(&mut self, e: &Expr) -> Ty {
        let t = match &e.kind {
            ExprKind::Int(_) => Ty::Int,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Unit => Ty::Unit,
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let StrPart::Interp(inner) = p {
                        self.infer(inner);
                    }
                }
                Ty::String
            }
            ExprKind::Var(name) => return self.lookup_var(name, e),
            ExprKind::List(items) => {
                let elem = self.fresh();
                for it in items {
                    let t = self.infer(it);
                    self.unify(&elem, &t, it.span).err();
                }
                Ty::List(Box::new(elem))
            }
            ExprKind::Map(pairs) => {
                let k = self.fresh();
                let v = self.fresh();
                for (ke, ve) in pairs {
                    let kt = self.infer(ke);
                    self.unify(&k, &kt, ke.span).err();
                    let vt = self.infer(ve);
                    self.unify(&v, &vt, ve.span).err();
                }
                Ty::Map(Box::new(k), Box::new(v))
            }
            ExprKind::Struct(name, fields) => {
                let rname = match self.records.get(name).cloned() {
                    Some(f) => f,
                    None => {
                        self.err(format!("unknown type '{}'", name), e.span);
                        for (_, fexpr) in fields {
                            self.infer(fexpr);
                        }
                        let t = self.fresh();
                        self.types.insert(e.id, t.clone());
                        return t;
                    }
                };
                let mut given = HashSet::new();
                for (fname, fexpr) in fields {
                    if !given.insert(fname.clone()) {
                        self.err(format!("field '{}' given twice", fname), fexpr.span);
                    }
                    match rname.iter().find(|(n, _)| n == fname) {
                        Some((_, ft)) => {
                            let t = self.infer(fexpr);
                            self.unify(&t, ft, fexpr.span).err();
                        }
                        None => {
                            self.err(
                                format!("type `{}` has no field `{}`", name, fname),
                                fexpr.span,
                            );
                            self.infer(fexpr);
                        }
                    }
                }
                for (n, _) in &rname {
                    if !given.contains(n) {
                        self.err(
                            format!("missing field `{}` in a value of type {}", n, name),
                            e.span,
                        );
                    }
                }
                Ty::Record(name.clone())
            }
            ExprKind::Unary(op, inner) => {
                let t = self.infer(inner);
                match op {
                    UnOp::Neg => self.numeric(&t, inner.span),
                    UnOp::Not => {
                        self.unify(&t, &Ty::Bool, inner.span).err();
                        Ty::Bool
                    }
                }
            }
            ExprKind::Binary(op, a, b) => {
                let at = self.infer(a);
                let bt = self.infer(b);
                self.binop_type(*op, &at, &bt, e.span)
            }
            ExprKind::Call(callee, args) => match &callee.kind {
                ExprKind::Var(name) => self.infer_call(name, callee, args, e),
                _ => {
                    self.err("only functions can be called", callee.span);
                    for a in args {
                        self.infer(a);
                    }
                    self.fresh()
                }
            },
            ExprKind::MethodCall(recv, name, args) => {
                let rt = self.infer(recv);
                if self.record_of(&rt).is_some() {
                    self.err(
                        format!(
                            "values of type {} have no methods (only lists, maps and strings do)",
                            self.show(&rt)
                        ),
                        e.span,
                    );
                }
                if matches!(name.as_str(), "push" | "pop")
                    && !matches!(
                        recv.kind,
                        ExprKind::Var(_) | ExprKind::Field(_, _) | ExprKind::Index(_, _)
                    )
                {
                    self.err(
                        format!("`{}` changes its receiver, so it needs a variable, a field or an index — not a temporary value", name),
                        recv.span,
                    );
                }
                let mut bname = match method_to_builtin(name) {
                    Some(b) => b,
                    None => {
                        self.err(
                            format!(
                                "no method `{}` on a value of type {}",
                                name,
                                self.show(&rt)
                            ),
                            e.span,
                        );
                        for a in args {
                            self.infer(a);
                        }
                        let t = self.fresh();
                        self.types.insert(e.id, t.clone());
                        return t;
                    }
                };
                // `"abc".contains("b")` searches text; on a list it searches
                // elements.
                if name == "contains" && matches!(self.resolve(&rt), Ty::String) {
                    bname = "contains_s";
                }
                self.calls.insert(e.id, Callee::MethodBuiltin);
                self.call_names.insert(e.id, bname.to_string());
                let mut ats = vec![rt];
                for a in args {
                    ats.push(self.infer(a));
                }
                match self.check_builtin(bname, &ats, e.span) {
                    Ok(t) => t,
                    Err(m) => {
                        self.err(m, e.span);
                        self.fresh()
                    }
                }
            }
            ExprKind::Field(obj, fname) => self.infer_field(obj, fname, e.span),
            ExprKind::Index(base, idx) => self.infer_index(base, idx, e.span),
            ExprKind::If(cond, then, elifs, els) => {
                let ct = self.infer(cond);
                self.unify(&ct, &Ty::Bool, cond.span).err();
                let then_bv = self.infer_block(then);
                let mut ty = then_bv.ty.clone();
                let mut have_ty = !then_bv.diverges;
                let mut diverges = then_bv.diverges;
                let mut merge = |this: &mut Self, bv: BlockVal, span: Span, ty: &mut Ty, have_ty: &mut bool, diverges: &mut bool| {
                    *diverges = *diverges && bv.diverges;
                    if !bv.diverges {
                        if *have_ty {
                            this.unify(ty, &bv.ty, span).err();
                        } else {
                            *ty = bv.ty.clone();
                            *have_ty = true;
                        }
                    }
                };
                for (c, b) in elifs {
                    let ct = self.infer(c);
                    self.unify(&ct, &Ty::Bool, c.span).err();
                    let bv = self.infer_block(b);
                    merge(self, bv, b.span, &mut ty, &mut have_ty, &mut diverges);
                }
                match els {
                    Some(b) => {
                        let bv = self.infer_block(b);
                        merge(self, bv, b.span, &mut ty, &mut have_ty, &mut diverges);
                    }
                    None => {
                        diverges = false;
                        if have_ty && self.resolve(&ty) != Ty::Unit {
                            self.err(
                                "this `if` has no `else`, so it cannot produce a value; add an `else` branch",
                                e.span,
                            );
                        }
                        ty = Ty::Unit;
                    }
                }
                if diverges {
                    // A diverging `if` can stand for any type; the expected
                    // type pins it down.
                    self.diverging.insert(e.id);
                    ty = self.fresh();
                }
                ty
            }
            ExprKind::Try(inner) => {
                let t = self.infer(inner);
                match self.resolve(&t) {
                    Ty::Result(ok, err) => match self.resolve(&self.cur_ret.clone()) {
                        Ty::Result(cok, cerr) => {
                            let ok = (*ok).clone();
                            let err = (*err).clone();
                            self.unify(&cok, &ok, e.span).err();
                            self.unify(&cerr, &err, e.span).err();
                            ok
                        }
                        _ => {
                            self.err(
                                "`?` can only be used inside a function that returns a Result",
                                e.span,
                            );
                            (*ok).clone()
                        }
                    },
                    other => {
                        self.err(
                            format!("`?` needs a Result, but this is a {}", self.show(&other)),
                            inner.span,
                        );
                        self.fresh()
                    }
                }
            }
            ExprKind::Default(lhs, rhs) => {
                let lt = self.infer(lhs);
                match self.resolve(&lt) {
                    Ty::Result(ok, _) => {
                        let ok = (*ok).clone();
                        let rt = self.infer(rhs);
                        self.unify(&ok, &rt, rhs.span).err();
                        ok
                    }
                    other => {
                        self.err(
                            format!(
                                "`??` needs a Result on its left side, but this is a {}",
                                self.show(&other)
                            ),
                            lhs.span,
                        );
                        self.fresh()
                    }
                }
            }
            ExprKind::Block(b) => self.infer_block(b).ty,
        };
        self.types.insert(e.id, t.clone());
        t
    }

    fn infer_call(&mut self, name: &str, callee: &Expr, args: &[Expr], e: &Expr) -> Ty {
        if self.scopes.iter().any(|s| s.contains_key(name)) {
            self.err(
                format!(
                    "`{}` is a variable, not a function; only functions can be called",
                    name
                ),
                callee.span,
            );
            for a in args {
                self.infer(a);
            }
            return self.fresh();
        }
        if is_builtin(name) {
            self.calls.insert(e.id, Callee::Builtin);
            self.call_names.insert(e.id, name.to_string());
            let mut ats = Vec::new();
            for a in args {
                ats.push(self.infer(a));
            }
            return match self.check_builtin(name, &ats, e.span) {
                Ok(t) => t,
                Err(m) => {
                    self.err(m, e.span);
                    self.fresh()
                }
            };
        }
        if let Some(ft) = self.func_types.get(name).cloned() {
            self.calls.insert(e.id, Callee::User);
            let (ps, r) = match self.resolve(&ft) {
                Ty::Func(ps, r) => (ps, (*r).clone()),
                _ => (Vec::new(), Ty::Unit),
            };
            if args.len() != ps.len() {
                self.err(
                    format!(
                        "`{}` takes {} argument(s) but {} were given",
                        name,
                        ps.len(),
                        args.len()
                    ),
                    e.span,
                );
            }
            let mut ats = Vec::new();
            for a in args {
                ats.push(self.infer(a));
            }
            for (i, at) in ats.iter().enumerate() {
                if let Some(pt) = ps.get(i) {
                    self.unify(at, pt, args[i].span).err();
                }
            }
            if let Some(cf) = self.cur_fn.clone() {
                self.call_edges.entry(cf).or_default().insert(name.to_string());
            }
            return r;
        }
        self.err(format!("unknown function '{}'", name), callee.span);
        for a in args {
            self.infer(a);
        }
        self.fresh()
    }

    fn numeric(&mut self, t: &Ty, span: Span) -> Ty {
        match self.resolve(t) {
            Ty::Int => Ty::Int,
            Ty::Float => Ty::Float,
            Ty::Var(_) => {
                self.unify(t, &Ty::Int, span).err();
                Ty::Int
            }
            other => {
                self.err(
                    format!("expected a number, but this is a {}", self.show(&other)),
                    span,
                );
                self.fresh()
            }
        }
    }

    fn binop_type(&mut self, op: BinOp, a: &Ty, b: &Ty, span: Span) -> Ty {
        let ra = self.resolve(a);
        let rb = self.resolve(b);
        match op {
            BinOp::And | BinOp::Or => {
                self.unify(a, &Ty::Bool, span).err();
                self.unify(b, &Ty::Bool, span).err();
                Ty::Bool
            }
            BinOp::Eq | BinOp::Ne => {
                self.unify(a, b, span).err();
                Ty::Bool
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                match (&ra, &rb) {
                    (Ty::Int, Ty::Int) | (Ty::Float, Ty::Float) | (Ty::String, Ty::String) => {}
                    (Ty::Var(_), _) | (_, Ty::Var(_)) => {
                        self.unify(a, b, span).err();
                        self.unify(a, &Ty::Int, span).err();
                    }
                    _ => {
                        self.err(
                            format!(
                                "cannot compare `{}` with `{}`",
                                self.show(&ra),
                                self.show(&rb)
                            ),
                            span,
                        );
                    }
                }
                Ty::Bool
            }
            BinOp::Add => match (&ra, &rb) {
                (Ty::Int, Ty::Int) => Ty::Int,
                (Ty::Float, Ty::Float) => Ty::Float,
                (Ty::String, Ty::String) => Ty::String,
                (Ty::Var(_), _) => {
                    self.unify(a, b, span).err();
                    self.unify(a, &Ty::Int, span).err();
                    Ty::Int
                }
                (_, Ty::Var(_)) => {
                    self.unify(a, b, span).err();
                    self.unify(b, &Ty::Int, span).err();
                    Ty::Int
                }
                _ => {
                    self.err(
                        format!("cannot add `{}` and `{}`", self.show(&ra), self.show(&rb)),
                        span,
                    );
                    self.fresh()
                }
            },
            BinOp::Sub | BinOp::Mul => match (&ra, &rb) {
                (Ty::Int, Ty::Int) => Ty::Int,
                (Ty::Float, Ty::Float) => Ty::Float,
                (Ty::String, Ty::Int) if op == BinOp::Mul => Ty::String,
                (Ty::Var(_), _) => {
                    self.unify(a, b, span).err();
                    self.unify(a, &Ty::Int, span).err();
                    Ty::Int
                }
                (_, Ty::Var(_)) => {
                    self.unify(a, b, span).err();
                    self.unify(b, &Ty::Int, span).err();
                    Ty::Int
                }
                _ => {
                    self.err(
                        format!(
                            "cannot apply this operator to `{}` and `{}`",
                            self.show(&ra),
                            self.show(&rb)
                        ),
                        span,
                    );
                    self.fresh()
                }
            },
            BinOp::Div => match (&ra, &rb) {
                (Ty::Int, Ty::Int) | (Ty::Float, Ty::Float) => Ty::Float,
                (Ty::Var(_), _) => {
                    self.unify(a, b, span).err();
                    self.unify(a, &Ty::Float, span).err();
                    Ty::Float
                }
                (_, Ty::Var(_)) => {
                    self.unify(a, b, span).err();
                    self.unify(b, &Ty::Float, span).err();
                    Ty::Float
                }
                _ => {
                    self.err(
                        format!(
                            "cannot divide `{}` by `{}`",
                            self.show(&ra),
                            self.show(&rb)
                        ),
                        span,
                    );
                    self.fresh()
                }
            },
            BinOp::Floordiv | BinOp::Mod => match (&ra, &rb) {
                (Ty::Int, Ty::Int) => Ty::Int,
                (Ty::Float, Ty::Float) => Ty::Float,
                (Ty::Var(_), _) => {
                    self.unify(a, b, span).err();
                    self.unify(a, &Ty::Int, span).err();
                    Ty::Int
                }
                (_, Ty::Var(_)) => {
                    self.unify(a, b, span).err();
                    self.unify(b, &Ty::Int, span).err();
                    Ty::Int
                }
                _ => {
                    self.err(
                        format!(
                            "cannot apply this operator to `{}` and `{}`",
                            self.show(&ra),
                            self.show(&rb)
                        ),
                        span,
                    );
                    self.fresh()
                }
            },
        }
    }

    // ------------------------------------------------------------- builtins

    fn check_builtin(&mut self, name: &str, args: &[Ty], span: Span) -> Result<Ty, String> {
        let t = match name {
            "print" | "println" | "write" => {
                if args.is_empty() {
                    return Err(format!("`{}` needs at least one argument", name));
                }
                Ty::Unit
            }
            "input" => Ty::String,
            "len" => {
                if args.len() != 1 {
                    return Err(format!("`len` takes 1 argument but {} were given", args.len()));
                }
                match self.resolve(&args[0]) {
                    Ty::List(_) | Ty::String | Ty::Map(_, _) => Ty::Int,
                    Ty::Var(_) => {
                        return Err("cannot infer the type of `len`'s argument".to_string())
                    }
                    other => {
                        return Err(format!(
                            "`len` needs a list, a string or a map, but this is a {}",
                            self.show(&other)
                        ))
                    }
                }
            }
            "push" => {
                if args.len() != 2 {
                    return Err(format!("`push` takes 2 arguments but {} were given", args.len()));
                }
                match self.resolve(&args[0]) {
                    Ty::List(e) => {
                        self.unify(&e, &args[1], span).err();
                        Ty::Unit
                    }
                    other => {
                        return Err(format!(
                            "`push` needs a list as its first argument, but this is a {}",
                            self.show(&other)
                        ))
                    }
                }
            }
            "pop" => {
                if args.len() != 1 {
                    return Err(format!("`pop` takes 1 argument but {} were given", args.len()));
                }
                match self.resolve(&args[0]) {
                    Ty::List(e) => Ty::Result(e, Box::new(Ty::String)),
                    other => {
                        return Err(format!(
                            "`pop` needs a list, but this is a {}",
                            self.show(&other)
                        ))
                    }
                }
            }
            "range" => {
                if args.is_empty() || args.len() > 3 {
                    return Err("`range` takes 1 to 3 integer arguments".to_string());
                }
                for a in args {
                    self.unify(a, &Ty::Int, span).err();
                }
                Ty::List(Box::new(Ty::Int))
            }
            "read_file" => {
                if args.len() != 1 {
                    return Err("`read_file` takes 1 argument".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                Ty::Result(Box::new(Ty::String), Box::new(Ty::String))
            }
            "write_file" => {
                if args.len() != 2 {
                    return Err("`write_file` takes 2 arguments".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                self.unify(&args[1], &Ty::String, span).err();
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::String))
            }
            "file_exists" => {
                if args.len() != 1 {
                    return Err("`file_exists` takes 1 argument".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                Ty::Bool
            }
            "getenv" => {
                if args.len() != 1 {
                    return Err("`getenv` takes 1 argument".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                Ty::Result(Box::new(Ty::String), Box::new(Ty::String))
            }
            "now" => {
                if !args.is_empty() {
                    return Err("`now` takes no arguments".to_string());
                }
                Ty::Float
            }
            "rand_int" => {
                if args.len() != 2 {
                    return Err("`rand_int` takes 2 arguments".to_string());
                }
                self.unify(&args[0], &Ty::Int, span).err();
                self.unify(&args[1], &Ty::Int, span).err();
                Ty::Int
            }
            "rand_float" => {
                if !args.is_empty() {
                    return Err("`rand_float` takes no arguments".to_string());
                }
                Ty::Float
            }
            "get" => {
                if args.len() != 2 {
                    return Err("`get` takes 2 arguments".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::Map(k, v) => {
                        self.unify(&k, &args[1], span).err();
                        Ty::Result(v, Box::new(Ty::String))
                    }
                    other => {
                        return Err(format!("`get` needs a map, but this is a {}", self.show(&other)))
                    }
                }
            }
            "keys" => match args.first().map(|t| self.resolve(t)) {
                Some(Ty::Map(k, _)) => Ty::List(k),
                _ => return Err("`keys` needs a map".to_string()),
            },
            "values" => match args.first().map(|t| self.resolve(t)) {
                Some(Ty::Map(_, v)) => Ty::List(v),
                _ => return Err("`values` needs a map".to_string()),
            },
            "has" => {
                if args.len() != 2 {
                    return Err("`has` takes 2 arguments".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::Map(k, _) => {
                        self.unify(&k, &args[1], span).err();
                        Ty::Bool
                    }
                    _ => return Err("`has` needs a map".to_string()),
                }
            }
            "trim" | "to_upper" | "to_lower" => {
                if args.len() != 1 {
                    return Err(format!("`{}` takes 1 argument", name));
                }
                self.unify(&args[0], &Ty::String, span).err();
                Ty::String
            }
            "contains_s" => {
                if args.len() != 2 {
                    return Err("`contains_s` takes 2 arguments".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                self.unify(&args[1], &Ty::String, span).err();
                Ty::Bool
            }
            "starts_with" | "ends_with" => {
                if args.len() != 2 {
                    return Err(format!("`{}` takes 2 arguments", name));
                }
                self.unify(&args[0], &Ty::String, span).err();
                self.unify(&args[1], &Ty::String, span).err();
                Ty::Bool
            }
            "split" => {
                if args.len() != 2 {
                    return Err("`split` takes 2 arguments".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                self.unify(&args[1], &Ty::String, span).err();
                Ty::List(Box::new(Ty::String))
            }
            "replace" => {
                if args.len() != 3 {
                    return Err("`replace` takes 3 arguments".to_string());
                }
                for a in args {
                    self.unify(a, &Ty::String, span).err();
                }
                Ty::String
            }
            "join" => {
                if args.len() != 2 {
                    return Err("`join` takes 2 arguments".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::List(e) => {
                        self.unify(&e, &Ty::String, span).err();
                        self.unify(&args[1], &Ty::String, span).err();
                        Ty::String
                    }
                    _ => return Err("`join` needs a list of strings".to_string()),
                }
            }
            "sort" => {
                if args.len() != 1 {
                    return Err("`sort` takes 1 argument".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::List(e) => match self.resolve(&e) {
                        Ty::Int | Ty::Float | Ty::String | Ty::Bool => Ty::List(e),
                        Ty::Var(_) => {
                            return Err("cannot infer the element type of the list to sort".to_string())
                        }
                        other => {
                            return Err(format!("cannot sort a list of {}", self.show(&other)))
                        }
                    },
                    _ => return Err("`sort` needs a list".to_string()),
                }
            }
            "reverse" => match args.first().map(|t| self.resolve(t)) {
                Some(Ty::List(e)) => Ty::List(e),
                _ => return Err("`reverse` needs a list".to_string()),
            },
            "sum" => {
                if args.len() != 1 {
                    return Err("`sum` takes 1 argument".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::List(e) => match self.resolve(&e) {
                        Ty::Int => Ty::Int,
                        Ty::Float => Ty::Float,
                        Ty::Var(_) => {
                            return Err("cannot infer the element type of the list to sum".to_string())
                        }
                        other => return Err(format!("cannot sum a list of {}", self.show(&other))),
                    },
                    _ => return Err("`sum` needs a list".to_string()),
                }
            }
            "contains" => {
                if args.len() != 2 {
                    return Err("`contains` takes 2 arguments".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::List(e) => {
                        self.unify(&e, &args[1], span).err();
                        match self.resolve(&e) {
                            Ty::Int | Ty::Float | Ty::String | Ty::Bool => Ty::Bool,
                            Ty::Var(_) => {
                                return Err("cannot infer the element type of the list".to_string())
                            }
                            other => {
                                return Err(format!("cannot search a list of {}", self.show(&other)))
                            }
                        }
                    }
                    _ => return Err("`contains` needs a list".to_string()),
                }
            }
            "abs" => {
                if args.len() != 1 {
                    return Err("`abs` takes 1 argument".to_string());
                }
                match self.num_of(&args[0]) {
                    Some(t) => t,
                    None => return Err("`abs` needs a number".to_string()),
                }
            }
            "min" | "max" => {
                if args.len() != 2 {
                    return Err(format!("`{}` takes 2 arguments", name));
                }
                match (self.num_of(&args[0]), self.num_of(&args[1])) {
                    (Some(x), Some(y)) => {
                        self.unify(&x, &y, span).err();
                        x
                    }
                    _ => return Err(format!("`{}` needs two numbers of the same type", name)),
                }
            }
            "sqrt" | "floor" | "ceil" | "round" => {
                if args.len() != 1 {
                    return Err(format!("`{}` takes 1 argument", name));
                }
                match self.num_of(&args[0]) {
                    Some(_) => Ty::Float,
                    None => return Err(format!("`{}` needs a number", name)),
                }
            }
            "pow" => {
                if args.len() != 2 {
                    return Err("`pow` takes 2 arguments".to_string());
                }
                match (self.num_of(&args[0]), self.num_of(&args[1])) {
                    (Some(a), Some(b)) => {
                        self.unify(&a, &b, span).err();
                        Ty::Float
                    }
                    _ => return Err("`pow` needs two numbers of the same type".to_string()),
                }
            }
            "int" => {
                if args.len() != 1 {
                    return Err("`int` takes 1 argument".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::Int => Ty::Int,
                    Ty::Float => Ty::Int,
                    Ty::Var(_) => {
                        self.unify(&args[0], &Ty::Float, span).err();
                        Ty::Int
                    }
                    other => return Err(format!("cannot convert a {} to int", self.show(&other))),
                }
            }
            "float" => {
                if args.len() != 1 {
                    return Err("`float` takes 1 argument".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::Int | Ty::Float => Ty::Float,
                    Ty::Var(_) => {
                        self.unify(&args[0], &Ty::Float, span).err();
                        Ty::Float
                    }
                    other => {
                        return Err(format!("cannot convert a {} to float", self.show(&other)))
                    }
                }
            }
            "string" => {
                if args.len() != 1 {
                    return Err("`string` takes 1 argument".to_string());
                }
                Ty::String
            }
            "parse_int" => {
                if args.len() != 1 {
                    return Err("`parse_int` takes 1 argument".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                Ty::Result(Box::new(Ty::Int), Box::new(Ty::String))
            }
            "parse_float" => {
                if args.len() != 1 {
                    return Err("`parse_float` takes 1 argument".to_string());
                }
                self.unify(&args[0], &Ty::String, span).err();
                Ty::Result(Box::new(Ty::Float), Box::new(Ty::String))
            }
            "ok" => {
                if args.len() != 1 {
                    return Err("`ok` takes 1 argument".to_string());
                }
                let e = self.fresh();
                if let Ty::Var(n) = e {
                    self.string_defaults.insert(n);
                }
                Ty::Result(Box::new(args[0].clone()), Box::new(e))
            }
            "err" => {
                if args.len() != 1 {
                    return Err("`err` takes 1 argument".to_string());
                }
                let t = self.fresh();
                if let Ty::Var(n) = t {
                    self.string_defaults.insert(n);
                }
                Ty::Result(Box::new(t), Box::new(args[0].clone()))
            }
            "is_ok" | "is_err" => {
                if args.len() != 1 {
                    return Err(format!("`{}` takes 1 argument", name));
                }
                match self.resolve(&args[0]) {
                    Ty::Result(_, _) => Ty::Bool,
                    _ => return Err(format!("`{}` needs a Result", name)),
                }
            }
            "unwrap" => {
                if args.len() != 1 {
                    return Err("`unwrap` takes 1 argument".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::Result(t, _) => (*t).clone(),
                    _ => return Err("`unwrap` needs a Result".to_string()),
                }
            }
            "unwrap_or" => {
                if args.len() != 2 {
                    return Err("`unwrap_or` takes 2 arguments".to_string());
                }
                match self.resolve(&args[0]) {
                    Ty::Result(t, _) => {
                        self.unify(&t, &args[1], span).err();
                        (*t).clone()
                    }
                    _ => return Err("`unwrap_or` needs a Result as its first argument".to_string()),
                }
            }
            "expect" => {
                if args.len() != 2 {
                    return Err("`expect` takes 2 arguments".to_string());
                }
                self.unify(&args[1], &Ty::String, span).err();
                match self.resolve(&args[0]) {
                    Ty::Result(t, _) => (*t).clone(),
                    _ => return Err("`expect` needs a Result as its first argument".to_string()),
                }
            }
            "assert" => {
                if args.is_empty() || args.len() > 2 {
                    return Err("`assert` takes 1 or 2 arguments".to_string());
                }
                self.unify(&args[0], &Ty::Bool, span).err();
                if args.len() == 2 {
                    self.unify(&args[1], &Ty::String, span).err();
                }
                Ty::Unit
            }
            _ => return Err(format!("unknown builtin `{}`", name)),
        };
        Ok(t)
    }

    fn num_of(&self, t: &Ty) -> Option<Ty> {
        match self.resolve(t) {
            Ty::Int => Some(Ty::Int),
            Ty::Float => Some(Ty::Float),
            _ => None,
        }
    }

    // -------------------------------------------------------- capabilities

    /// Capability fixpoint: every function must declare, on its first line,
    /// every capability it uses — whether it uses it directly or through a
    /// user function it calls.
    fn check_capabilities(&mut self) {
        let names: Vec<String> = self.funcs.keys().cloned().collect();
        // direct[name] = [(capability, where it came from)] used in that body.
        let mut direct: HashMap<String, Vec<(String, String)>> = HashMap::new();
        // edge[name] = user functions called from that body.
        let mut edge: HashMap<String, HashSet<String>> = HashMap::new();
        let mut sitenotes: HashMap<String, Vec<String>> = HashMap::new();
        for name in &names {
            let mut caps: Vec<(String, String)> = Vec::new();
            let mut called: HashSet<String> = HashSet::new();
            let mut notes: Vec<String> = Vec::new();
            if let Some(fd) = self.funcs.get(name).cloned() {
                self.scan_caps(&fd, &mut caps, &mut called, &mut notes);
            }
            direct.insert(name.clone(), caps);
            sitenotes.insert(name.clone(), notes);
            edge.insert(name.clone(), called);
        }
        // used[name] = the full set of capabilities reachable from that body.
        let mut used: HashMap<String, HashSet<String>> = HashMap::new();
        for name in &names {
            used.insert(
                name.clone(),
                direct.get(name)
                    .map(|v| v.iter().map(|(c, _)| c.clone()).collect())
                    .unwrap_or_default(),
            );
        }
        for _ in 0..(names.len() + 2) {
            let mut changed = false;
            for name in &names {
                let mut set = used.get(name).cloned().unwrap_or_default();
                if let Some(edges) = edge.get(name) {
                    for callee in edges {
                        if let Some(cs) = used.get(callee) {
                            for c in cs {
                                if set.insert(c.clone()) {
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                used.insert(name.clone(), set);
            }
            if !changed {
                break;
            }
        }
        // Report, innermost first, so the programmer starts where the fix is.
        let mut order = names.clone();
        order.sort_by_key(|n| {
            let d = direct
                .get(n)
                .map(|v| v.len())
                .unwrap_or(0);
            (d, n.clone())
        });
        for name in &order {
            let declared: HashSet<String> = self
                .fn_needs
                .get(name)
                .map(|v| v.iter().cloned().collect())
                .unwrap_or_default();
            let u = match used.get(name) {
                Some(u) => u.clone(),
                None => continue,
            };
            let mut missing: Vec<String> = u.difference(&declared).cloned().collect();
            if missing.is_empty() {
                continue;
            }
            missing.sort();
            let span = self.funcs.get(name).map(|f| f.span).unwrap_or((0, 0));
            let mut d = Diag::new(
                format!(
                    "`{}` uses {} but its first line does not declare it",
                    name,
                    missing.join(", ")
                ),
                span,
            );
            // Point at the callee that introduced each missing capability.
            let mut notes: Vec<String> = Vec::new();
            if let Some(edges) = edge.get(name) {
                for callee in edges {
                    let introduced: Vec<String> = used
                        .get(callee)
                        .map(|cs| {
                            cs.iter()
                                .filter(|c| missing.contains(c))
                                .cloned()
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if introduced.is_empty() {
                        continue;
                    }
                    let mut v = introduced;
                    v.sort();
                    let mut hint = format!("{} (via `{}`)", v.join(", "), callee);
                    if let Some(ns) = sitenotes.get(callee) {
                        let srcs: Vec<String> = ns
                            .iter()
                            .filter(|n| v.iter().any(|c| n.starts_with(&format!("{} ->", c))))
                            .cloned()
                            .collect();
                        if !srcs.is_empty() {
                            hint.push_str(&format!(": {}", srcs.join(", ")));
                        }
                    }
                    notes.push(hint);
                }
            }
            notes.sort();
            if !notes.is_empty() {
                d = d.note(format!("found through: {}", notes.join("; ")));
            }
            d = d.note(format!(
                "add it to the first line: `func {}(...) needs {}`",
                name,
                missing.join(", ")
            ));
            self.diags.push(d);
        }
    }

    /// Collect the capabilities a function touches directly, and the user
    /// functions it calls.
    fn scan_caps(
        &self,
        fd: &FuncDecl,
        caps: &mut Vec<(String, String)>,
        called: &mut HashSet<String>,
        notes: &mut Vec<String>,
    ) {
        walk_exprs(&fd.body, &mut |e| {
            match e.kind {
                ExprKind::Call(ref callee, ref args) => {
                    if let ExprKind::Var(n) = &callee.kind {
                        match self.calls_ref().get(&e.id) {
                            Some(Callee::Builtin) => {
                                let via = format!("{} on line {}", n, line_of(&self.src, e.span.0));
                                for c in builtin_caps(n) {
                                    caps.push((c.to_string(), via.clone()));
                                    notes.push(format!("{} -> `{}` ({})", c, n, via));
                                }
                            }
                            Some(Callee::User) => {
                                called.insert(n.clone());
                            }
                            _ => {}
                        }
                    }
                }
                ExprKind::MethodCall(_, ref n, ref args) => {
                    if let Some(Callee::MethodBuiltin) = self.calls_ref().get(&e.id) {
                        let b = self
                            .call_names
                            .get(&e.id)
                            .cloned()
                            .unwrap_or_else(|| n.clone());
                        let via = format!("{}.{} on line {}", recv_name(e), n, line_of(&self.src, e.span.0));
                        for c in builtin_caps(&b) {
                            caps.push((c.to_string(), via.clone()));
                            notes.push(format!("{} -> `{}.{}` ({})", c, recv_name(e), n, via));
                        }
                    }
                }
                _ => {}
            }
        });
    }
}

// The capability scan needs read-only access to the call table; keeping it
// behind a small helper avoids borrow trouble with the closure above.
impl Checker {
    fn calls_ref(&self) -> &HashMap<usize, Callee> {
        &self.calls
    }
}

/// Walk every expression in a body, pre-order.


/// 1-based line number of a byte offset in the source.
fn line_of(src: &str, off: usize) -> usize {
    src[..off.min(src.len())].bytes().filter(|b| *b == b'\n').count() + 1
}

/// The name of the receiver of a method call, for diagnostics.
fn recv_name(e: &Expr) -> String {
    match &e.kind {
        ExprKind::MethodCall(ref recv, _, _) => match &recv.kind {
            ExprKind::Var(n) => n.clone(),
            _ => "<expr>".to_string(),
        },
        _ => "<expr>".to_string(),
    }
}

fn walk_exprs(b: &Block, f: &mut dyn FnMut(&Expr)) {
    for st in &b.stmts {
        walk_stmt(st, f);
    }
}

fn walk_stmt(st: &Stmt, f: &mut dyn FnMut(&Expr)) {
    match &st.kind {
        StmtKind::Let { value, .. } => walk_expr(value, f),
        StmtKind::Assign { target, value, .. } => {
            walk_expr(target, f);
            walk_expr(value, f);
        }
        StmtKind::Expr(e) => walk_expr(e, f),
        StmtKind::Return(Some(e)) => walk_expr(e, f),
        StmtKind::Return(None) => {}
        StmtKind::Break | StmtKind::Continue => {}
        StmtKind::While { cond, body } => {
            walk_expr(cond, f);
            walk_exprs(body, f);
        }
        StmtKind::For { iter, body, .. } => {
            walk_expr(iter, f);
            walk_exprs(body, f);
        }
    }
}

fn walk_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Interp(parts) => {
            for p in parts {
                if let StrPart::Interp(inner) = p {
                    walk_expr(inner, f);
                }
            }
        }
        ExprKind::Unary(_, a) => walk_expr(a, f),
        ExprKind::Binary(_, a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::Call(c, args) => {
            walk_expr(c, f);
            for a in args {
                walk_expr(a, f);
            }
        }
        ExprKind::MethodCall(r, _, args) => {
            walk_expr(r, f);
            for a in args {
                walk_expr(a, f);
            }
        }
        ExprKind::Field(a, _) => walk_expr(a, f),
        ExprKind::Index(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::List(items) => {
            for i in items {
                walk_expr(i, f);
            }
        }
        ExprKind::Map(pairs) => {
            for (k, v) in pairs {
                walk_expr(k, f);
                walk_expr(v, f);
            }
        }
        ExprKind::Struct(_, fields) => {
            for (_, v) in fields {
                walk_expr(v, f);
            }
        }
        ExprKind::If(c, t, elifs, els) => {
            walk_expr(c, f);
            walk_exprs(t, f);
            for (c, b) in elifs {
                walk_expr(c, f);
                walk_exprs(b, f);
            }
            if let Some(b) = els {
                walk_exprs(b, f);
            }
        }
        ExprKind::Try(a) => walk_expr(a, f),
        ExprKind::Default(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::Block(b) => walk_exprs(b, f),
        _ => {}
    }
}

/// The copy-elision analysis: for every binding, record every use with its
/// position in source order, whether it consumes the value, and how deeply it
/// is nested inside loops.
fn collect_uses(
    prog: &Program,
    var_refs: &HashMap<usize, usize>,
    calls: &HashMap<usize, Callee>,
    call_names: &HashMap<usize, String>,
) -> (HashMap<usize, Vec<Use>>, HashMap<usize, usize>) {
    let mut w = UseWalker {
        pos: 0,
        loop_depth: 0,
        uses: HashMap::new(),
        consume_pos: HashMap::new(),
        var_refs: var_refs.clone(),
        calls: calls.clone(),
        call_names: call_names.clone(),
    };
    for fd in &prog.funcs {
        for p in &fd.params {
            w.uses.entry(p.id).or_default();
        }
        w.walk_block(&fd.body);
    }
    for st in &prog.top.stmts {
        w.walk_stmt(st);
    }
    (w.uses, w.consume_pos)
}

struct UseWalker {
    pos: usize,
    loop_depth: usize,
    uses: HashMap<usize, Vec<Use>>,
    consume_pos: HashMap<usize, usize>,
    var_refs: HashMap<usize, usize>,
    calls: HashMap<usize, Callee>,
    call_names: HashMap<usize, String>,
}

impl UseWalker {
    fn record(&mut self, e: &Expr, consume: bool) {
        self.pos += 1;
        if consume {
            self.consume_pos.insert(e.id, self.pos);
        }
        if let Some(id) = self.var_refs.get(&e.id) {
            self.uses.entry(*id).or_default().push(Use {
                consume,
                pos: self.pos,
                loop_depth: self.loop_depth,
            });
        }
    }

    fn walk_block(&mut self, b: &Block) {
        for st in &b.stmts {
            self.walk_stmt(st);
        }
    }

    fn walk_stmt(&mut self, st: &Stmt) {
        match &st.kind {
            StmtKind::Let { value, .. } => self.walk_expr(value, false),
            StmtKind::Assign { target, op, value } => {
                self.walk_place(target);
                let consume = *op == AssignOp::Eq;
                self.walk_expr(value, consume);
            }
            StmtKind::Expr(e) => self.walk_expr(e, false),
            StmtKind::Return(Some(e)) => self.walk_expr(e, true),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                self.walk_expr(cond, false);
                self.loop_depth += 1;
                self.walk_block(body);
                self.loop_depth -= 1;
            }
            StmtKind::For { iter, body, .. } => {
                self.walk_expr(iter, false);
                self.loop_depth += 1;
                self.walk_block(body);
                self.loop_depth -= 1;
            }
        }
    }

    fn walk_place(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Var(_) => {}
            ExprKind::Field(a, _) => self.walk_expr(a, false),
            ExprKind::Index(a, b) => {
                self.walk_expr(a, false);
                self.walk_expr(b, false);
            }
            _ => self.walk_expr(e, false),
        }
    }

    fn walk_expr(&mut self, e: &Expr, consume: bool) {
        match &e.kind {
            ExprKind::Var(_) => self.record(e, consume),
            ExprKind::Interp(parts) => {
                self.pos += 1;
                for p in parts {
                    if let StrPart::Interp(inner) = p {
                        self.walk_expr(inner, false);
                    }
                }
            }
            ExprKind::Unary(_, a) => {
                self.pos += 1;
                self.walk_expr(a, false);
            }
            ExprKind::Binary(_, a, b) => {
                self.pos += 1;
                self.walk_expr(a, false);
                self.walk_expr(b, false);
            }
            ExprKind::Call(callee, args) => {
                self.pos += 1;
                self.walk_expr(callee, false);
                match self.calls.get(&e.id) {
                    Some(Callee::User) => {
                        for a in args {
                            self.walk_expr(a, true);
                        }
                    }
                    Some(Callee::Builtin) => {
                        let name = self
                            .call_names
                            .get(&e.id)
                            .cloned()
                            .unwrap_or_default();
                        for (i, a) in args.iter().enumerate() {
                            let c = builtin_consumes(&name, i);
                            self.walk_expr(a, c);
                        }
                    }
                    _ => {
                        for a in args {
                            self.walk_expr(a, false);
                        }
                    }
                }
            }
            ExprKind::MethodCall(recv, name, args) => {
                self.pos += 1;
                let recv_consumes = method_consumes(name, 0);
                self.walk_expr(recv, recv_consumes);
                for (i, a) in args.iter().enumerate() {
                    let c = method_consumes(name, i + 1);
                    self.walk_expr(a, c);
                }
            }
            ExprKind::Field(a, _) => {
                self.pos += 1;
                self.walk_expr(a, false);
            }
            ExprKind::Index(a, b) => {
                self.pos += 1;
                self.walk_expr(a, false);
                self.walk_expr(b, false);
            }
            ExprKind::List(items) => {
                self.pos += 1;
                for i in items {
                    self.walk_expr(i, true);
                }
            }
            ExprKind::Map(pairs) => {
                self.pos += 1;
                for (k, v) in pairs {
                    self.walk_expr(k, true);
                    self.walk_expr(v, true);
                }
            }
            ExprKind::Struct(_, fields) => {
                self.pos += 1;
                for (_, v) in fields {
                    self.walk_expr(v, true);
                }
            }
            ExprKind::If(c, t, elifs, els) => {
                self.pos += 1;
                self.walk_expr(c, false);
                self.walk_block(t);
                for (c, b) in elifs {
                    self.walk_expr(c, false);
                    self.walk_block(b);
                }
                if let Some(b) = els {
                    self.walk_block(b);
                }
            }
            ExprKind::Try(a) => {
                self.pos += 1;
                self.walk_expr(a, true);
            }
            ExprKind::Default(a, b) => {
                self.pos += 1;
                self.walk_expr(a, true);
                self.walk_expr(b, false);
            }
            ExprKind::Block(b) => {
                self.pos += 1;
                self.walk_block(b);
            }
            _ => {
                self.pos += 1;
            }
        }
    }
}
