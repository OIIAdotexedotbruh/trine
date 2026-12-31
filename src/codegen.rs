//! Lowering: Trine AST -> Rust source, which is then compiled by rustc.
//!
//! Trine has value semantics, so a value that is shared must be copied. The
//! checker's `needs_clone` analysis decides, for every consume, whether the
//! value is used again later (or inside a loop); if it is, we emit `.clone()`,
//! and if it is not, we move. That is the whole trick: no aliases, no
//! use-after-free, no data races — and no lifetime labels.

use crate::ast::*;
use crate::checker::{builtin_consumes, method_consumes, method_to_builtin, Callee, Checked, Ty};
use crate::report::Diag;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Run,
    Test,
}

const PRELUDE: &str = r#"
#![allow(non_snake_case, dead_code, unused_variables, unused_mut, unused_imports, unused_parens)]
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq)]
pub enum TriResult<T, E> { Ok(T), Err(E) }

impl<T, E> TriResult<T, E> {
    pub fn is_ok(&self) -> bool { matches!(self, TriResult::Ok(_)) }
    pub fn is_err(&self) -> bool { matches!(self, TriResult::Err(_)) }
}

pub trait TriShow { fn tri_show(&self) -> String; }
impl TriShow for i64 { fn tri_show(&self) -> String { format!("{}", self) } }
impl TriShow for f64 {
    fn tri_show(&self) -> String {
        if self.is_finite() && self.fract() == 0.0 { format!("{:.1}", self) } else { format!("{}", self) }
    }
}
impl TriShow for bool { fn tri_show(&self) -> String { format!("{}", self) } }
impl TriShow for String { fn tri_show(&self) -> String { self.clone() } }
impl TriShow for () { fn tri_show(&self) -> String { "()".to_string() } }
impl<T: TriShow> TriShow for Vec<T> {
    fn tri_show(&self) -> String {
        format!("[{}]", self.iter().map(|x| x.tri_show()).collect::<Vec<_>>().join(", "))
    }
}
impl<K: TriShow + Ord, V: TriShow> TriShow for BTreeMap<K, V> {
    fn tri_show(&self) -> String {
        format!("{{{}}}", self.iter().map(|(k, v)| format!("{}: {}", k.tri_show(), v.tri_show())).collect::<Vec<_>>().join(", "))
    }
}
impl<T: TriShow, E: TriShow> TriShow for TriResult<T, E> {
    fn tri_show(&self) -> String {
        match self { TriResult::Ok(v) => format!("ok({})", v.tri_show()), TriResult::Err(e) => format!("err({})", e.tri_show()) }
    }
}

pub fn tri_show_value<T: TriShow>(v: &T) -> String { v.tri_show() }

pub fn tri_print<T: TriShow>(v: &T) { println!("{}", v.tri_show()); }
pub fn tri_write<T: TriShow>(v: &T) { print!("{}", v.tri_show()); }

pub fn tri_len<T>(v: &Vec<T>) -> i64 { v.len() as i64 }
pub fn tri_len_str(v: &String) -> i64 { v.chars().count() as i64 }
pub fn tri_len_map<K: Ord, V>(v: &BTreeMap<K, V>) -> i64 { v.len() as i64 }

pub fn tri_push<T: Clone>(v: &mut Vec<T>, x: T) { v.push(x) }
pub fn tri_pop<T>(v: &mut Vec<T>) -> TriResult<T, String> {
    if v.is_empty() { TriResult::Err("pop from an empty list".to_string()) } else { TriResult::Ok(v.pop().unwrap()) }
}

pub fn tri_range1(n: i64) -> Vec<i64> { if n < 0 { Vec::new() } else { (0..n).collect() } }
pub fn tri_range2(a: i64, b: i64) -> Vec<i64> { if b < a { Vec::new() } else { (a..b).collect() } }
pub fn tri_range3(a: i64, b: i64, s: i64) -> Vec<i64> {
    let mut out = Vec::new();
    if s == 0 { return out; }
    let mut i = a;
    if s > 0 { while i < b { out.push(i); i += s; } } else { while i > b { out.push(i); i += s; } }
    out
}

pub fn tri_read_file(p: &String) -> TriResult<String, String> {
    match std::fs::read_to_string(p) { Ok(s) => TriResult::Ok(s), Err(e) => TriResult::Err(format!("{}", e)) }
}
pub fn tri_write_file(p: &String, s: &String) -> TriResult<(), String> {
    match std::fs::write(p, s) { Ok(()) => TriResult::Ok(()), Err(e) => TriResult::Err(format!("{}", e)) }
}
pub fn tri_file_exists(p: &String) -> bool { std::path::Path::new(p).exists() }
pub fn tri_getenv(k: &String) -> TriResult<String, String> {
    match std::env::var(k) { Ok(v) => TriResult::Ok(v), Err(e) => TriResult::Err(format!("{}", e)) }
}
pub fn tri_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}
pub fn tri_rand_int(a: i64, b: i64) -> i64 {
    if b <= a { return a; }
    let span = (b - a) as u64;
    a + (tri_rand_float() * (span as f64)) as i64
}
pub fn tri_rand_float() -> f64 {
    use std::cell::Cell;
    thread_local! { static SEED: Cell<u64> = Cell::new(0x2545F4914F6CDD1D); }
    SEED.with(|s| {
        let mut x = s.get();
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        s.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    })
}

pub fn tri_map_keys<K: Ord + Clone, V>(m: &BTreeMap<K, V>) -> Vec<K> { m.keys().cloned().collect() }
pub fn tri_map_values<K: Ord, V: Clone>(m: &BTreeMap<K, V>) -> Vec<V> { m.values().cloned().collect() }
pub fn tri_map_has<K: Ord, V>(m: &BTreeMap<K, V>, k: &K) -> bool { m.contains_key(k) }
pub fn tri_map_insert<K: Ord, V>(m: &mut BTreeMap<K, V>, k: K, v: V) { m.insert(k, v); }
pub fn tri_map_get<K: Ord + TriShow, V: Clone>(m: &BTreeMap<K, V>, k: &K) -> TriResult<V, String> {
    match m.get(k) {
        Some(v) => TriResult::Ok(v.clone()),
        None => TriResult::Err(format!("no such key: {}", tri_show_value(k))),
    }
}

pub fn tri_trim(s: &String) -> String { s.trim().to_string() }
pub fn tri_to_upper(s: &String) -> String { s.to_uppercase() }
pub fn tri_to_lower(s: &String) -> String { s.to_lowercase() }
pub fn tri_contains_s(s: &String, sub: &String) -> bool { s.contains(sub.as_str()) }
pub fn tri_starts_with(s: &String, p: &String) -> bool { s.starts_with(p.as_str()) }
pub fn tri_ends_with(s: &String, p: &String) -> bool { s.ends_with(p.as_str()) }
pub fn tri_split(s: &String, sep: &String) -> Vec<String> { s.split(sep.as_str()).map(|x| x.to_string()).collect() }
pub fn tri_replace(s: &String, a: &String, b: &String) -> String { s.replace(a.as_str(), b.as_str()) }
pub fn tri_join(l: &Vec<String>, sep: &String) -> String { l.join(sep.as_str()) }
pub fn tri_concat(a: &String, b: &String) -> String { format!("{}{}", a, b) }
pub fn tri_str_repeat(s: &String, n: i64) -> String { if n <= 0 { String::new() } else { s.repeat(n as usize) } }

pub fn tri_sort_i64(v: &Vec<i64>) -> Vec<i64> { let mut x = v.clone(); x.sort(); x }
pub fn tri_sort_f64(v: &Vec<f64>) -> Vec<f64> { let mut x = v.clone(); x.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); x }
pub fn tri_sort_string(v: &Vec<String>) -> Vec<String> { let mut x = v.clone(); x.sort(); x }
pub fn tri_sort_bool(v: &Vec<bool>) -> Vec<bool> { let mut x = v.clone(); x.sort(); x }
pub fn tri_reverse<T: Clone>(v: &Vec<T>) -> Vec<T> { let mut x = v.clone(); x.reverse(); x }
pub fn tri_sum_i64(v: &Vec<i64>) -> i64 { v.iter().sum() }
pub fn tri_sum_f64(v: &Vec<f64>) -> f64 { v.iter().sum() }

pub fn tri_contains_i64(v: &Vec<i64>, x: &i64) -> bool { v.contains(x) }
pub fn tri_contains_f64(v: &Vec<f64>, x: &f64) -> bool { v.contains(x) }
pub fn tri_contains_string(v: &Vec<String>, x: &String) -> bool { v.contains(x) }
pub fn tri_contains_bool(v: &Vec<bool>, x: &bool) -> bool { v.contains(x) }

pub fn tri_abs_i64(x: i64) -> i64 { x.abs() }
pub fn tri_abs_f64(x: f64) -> f64 { x.abs() }
pub fn tri_min_i64(a: i64, b: i64) -> i64 { if a < b { a } else { b } }
pub fn tri_min_f64(a: f64, b: f64) -> f64 { if a < b { a } else { b } }
pub fn tri_max_i64(a: i64, b: i64) -> i64 { if a > b { a } else { b } }
pub fn tri_max_f64(a: f64, b: f64) -> f64 { if a > b { a } else { b } }
pub fn tri_sqrt(x: f64) -> f64 { x.sqrt() }
pub fn tri_floor(x: f64) -> f64 { x.floor() }
pub fn tri_ceil(x: f64) -> f64 { x.ceil() }
pub fn tri_round(x: f64) -> f64 { x.round() }
pub fn tri_pow_f64(a: f64, b: f64) -> f64 { a.powf(b) }
pub fn tri_mod_i64(a: i64, b: i64) -> i64 { if b == 0 { 0 } else { ((a % b) + b) % b } }
pub fn tri_mod_f64(a: f64, b: f64) -> f64 { if b == 0.0 { 0.0 } else { a - (a / b).floor() * b } }

pub fn tri_int_of_f64(x: f64) -> i64 { x as i64 }
pub fn tri_float_of_int(x: i64) -> f64 { x as f64 }
pub fn tri_parse_int(s: &String) -> TriResult<i64, String> {
    match s.trim().parse::<i64>() { Ok(v) => TriResult::Ok(v), Err(e) => TriResult::Err(format!("{}", e)) }
}
pub fn tri_parse_float(s: &String) -> TriResult<f64, String> {
    match s.trim().parse::<f64>() { Ok(v) => TriResult::Ok(v), Err(e) => TriResult::Err(format!("{}", e)) }
}
pub fn tri_input() -> String {
    let mut s = String::new();
    if std::io::stdin().read_line(&mut s).is_ok() { while s.ends_with('\n') || s.ends_with('\r') { s.pop(); } }
    s
}
pub fn tri_assert(cond: bool, msg: &str) { if !cond { panic!("{}", msg) } }
"#;

pub fn generate(prog: &Program, checked: &Checked, mode: Mode, diags: &mut Vec<Diag>) -> String {
    let mut g = Gen {
        checked,
        out: String::new(),
        diags,
        mode,
    };
    g.run(prog);
    g.out
}

struct Gen<'a> {
    checked: &'a Checked,
    out: String,
    diags: &'a mut Vec<Diag>,
    mode: Mode,
}

fn ind(n: usize) -> String {
    "    ".repeat(n)
}

impl<'a> Gen<'a> {
    fn run(&mut self, prog: &Program) {
        self.out.push_str(PRELUDE);
        self.out.push('\n');

        // Record types.
        for td in &prog.types {
            self.out.push_str(&format!(
                "#[derive(Clone)]\npub struct {} {{\n",
                td.name
            ));
            let fields = self.checked.records.get(&td.name).cloned().unwrap_or_default();
            for (n, t) in fields {
                self.out.push_str(&format!("    pub {}: {},\n", n, self.ty(&t)));
            }
            self.out.push_str("}\n");
            // TriShow impl.
            let fields = self.checked.records.get(&td.name).cloned().unwrap_or_default();
            let names: Vec<String> = fields
                .iter()
                .map(|(n, _)| format!("{}: {{}}", n))
                .collect();
            let vals: Vec<String> = fields
                .iter()
                .map(|(n, _)| format!("tri_show_value(&self.{})", n))
                .collect();
            self.out.push_str("impl TriShow for ");
            self.out.push_str(&td.name);
            self.out.push_str(" {\n");
            self.out.push_str("    fn tri_show(&self) -> String {\n");
            self.out.push_str("        format!(\"");
            self.out.push_str(&td.name);
            self.out.push_str(" {{ ");
            self.out.push_str(&names.join(", "));
            self.out.push_str(" }}\", ");
            self.out.push_str(&vals.join(", "));
            self.out.push_str(")\n");
            self.out.push_str("    }\n}\n");
        }
        self.out.push('\n');

        // Functions.
        for fd in &prog.funcs {
            if fd.name == "main" {
                continue;
            }
            self.out.push_str(&self.func(fd));
            self.out.push('\n');
        }

        // Entry point.
        match self.mode {
            Mode::Run => {
                let has_main = prog.funcs.iter().any(|f| f.name == "main");
                if has_main {
                    let fd = prog.funcs.iter().find(|f| f.name == "main").unwrap();
                    let ret = self.checked.fn_ret.get(&fd.id).cloned().unwrap_or(Ty::Unit);
                    let ret = self.checked.resolve(&ret);
                    let body = self.func_body(fd, "tri_main");
                    if ret == Ty::Unit {
                        self.out.push_str(&format!("fn tri_main() {}\n", body));
                        self.out.push_str("fn main() { tri_main(); }\n");
                    } else {
                        let rt = self.ty(&ret);
                        self.out.push_str(&format!("fn tri_main() -> {} {}\n", rt, body));
                        self.out.push_str("fn main() { std::process::exit(tri_main() as i32); }\n");
                    }
                } else if !prog.top.stmts.is_empty() {
                    let body = self.block(&prog.top, 0);
                    self.out.push_str(&format!("fn main() {}\n", body));
                } else {
                    self.out.push_str("fn main() {}\n");
                }
            }
            Mode::Test => {
                let tests: Vec<String> = prog
                    .funcs
                    .iter()
                    .filter(|f| f.name.starts_with("test_"))
                    .map(|f| f.name.clone())
                    .collect();
                if tests.is_empty() {
                    self.out.push_str("fn main() { println!(\"no tests found\"); }\n");
                } else {
                    self.out.push_str("fn main() {\n");
                    self.out.push_str("    let mut passed: i64 = 0;\n");
                    self.out.push_str("    let mut failed: i64 = 0;\n");
                    for t in &tests {
                        self.out.push_str(&format!(
                            "    match std::panic::catch_unwind(std::panic::AssertUnwindSafe({})) {{\n",
                            t
                        ));
                        self.out.push_str(&format!(
                            "        Ok(()) => {{ passed += 1; println!(\"ok   {}\"); }}\n",
                            t
                        ));
                        self.out.push_str(&format!(
                            "        Err(_) => {{ failed += 1; println!(\"FAIL {}\"); }}\n",
                            t
                        ));
                        self.out.push_str("    }\n");
                    }
                    self.out.push_str("    println!(\"{} passed, {} failed\", passed, failed);\n");
                    self.out.push_str("    if failed > 0 { std::process::exit(1); }\n");
                    self.out.push_str("}\n");
                }
            }
        }
    }

    fn func(&self, fd: &FuncDecl) -> String {
        let ft = self.checked.func_types.get(&fd.name).cloned().unwrap();
        let (ps, ret) = match self.checked.resolve(&ft) {
            Ty::Func(ps, r) => (ps, (*r).clone()),
            _ => (Vec::new(), Ty::Unit),
        };
        let mut params = Vec::new();
        for (p, t) in fd.params.iter().zip(ps.iter()) {
            params.push(format!("mut {}: {}", p.name, self.ty(t)));
        }
        let ret = self.checked.resolve(&ret);
        let rt = self.ty(&ret);
        let body = self.func_body(fd, &fd.name);
        if ret == Ty::Unit {
            format!("fn {}({}) {}\n", fd.name, params.join(", "), body)
        } else {
            format!("fn {}({}) -> {} {}\n", fd.name, params.join(", "), rt, body)
        }
    }

    fn func_body(&self, fd: &FuncDecl, _name: &str) -> String {
        self.block(&fd.body, 0)
    }

    fn ty(&self, ty: &Ty) -> String {
        let t = self.checked.resolve(ty);
        match t {
            Ty::Int => "i64".to_string(),
            Ty::Float => "f64".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::String => "String".to_string(),
            Ty::Unit => "()".to_string(),
            Ty::List(e) => format!("Vec<{}>", self.ty(&e)),
            Ty::Map(k, v) => format!("BTreeMap<{}, {}>", self.ty(&k), self.ty(&v)),
            Ty::Result(t, e) => format!("TriResult<{}, {}>", self.ty(&t), self.ty(&e)),
            Ty::Record(n) => n,
            Ty::Func(_, _) => "/* fn */ ()".to_string(),
            Ty::Var(n) => format!("/* ?t{} */ ()", n),
        }
    }

    fn ety(&self, e: &Expr) -> Ty {
        self.checked
            .types
            .get(&e.id)
            .cloned()
            .unwrap_or(Ty::Unit)
    }

    fn block(&self, b: &Block, indent: usize) -> String {
        let mut s = String::from("{\n");
        for (i, st) in b.stmts.iter().enumerate() {
            let is_last = i + 1 == b.stmts.len();
            let tail = is_last && matches!(st.kind, StmtKind::Expr(_));
            s.push_str(&self.stmt(st, indent + 1, tail));
        }
        s.push_str(&format!("{}}}", ind(indent)));
        s
    }

    fn stmt(&self, st: &Stmt, indent: usize, tail: bool) -> String {
        let pad = ind(indent);
        match &st.kind {
            StmtKind::Let { name, id, value, .. } => {
                let t = self.checked.types.get(id).cloned().unwrap_or(Ty::Unit);
                let rhs = self.expr(value, true, indent);
                format!("{}let mut {}: {} = {};\n", pad, name, self.ty(&t), rhs)
            }
            StmtKind::Assign { target, op, value } => {
                let t = self.ety(target);
                match op {
                    AssignOp::Eq => {
                        let rhs = self.expr(value, true, indent);
                        if let ExprKind::Index(ref base, ref idx) = target.kind {
                            let bt = self.ety(base);
                            if matches!(self.checked.resolve(&bt), Ty::Map(_, _)) {
                                let b = self.expr(base, false, indent);
                                let k = self.expr(idx, true, indent);
                                return format!(
                                    "{}tri_map_insert(&mut ({}), {}, {});\n",
                                    pad, b, k, rhs
                                );
                            }
                        }
                        let lhs = self.place(target, indent);
                        format!("{}{} = {};\n", pad, lhs, rhs)
                    }
                    _ => {
                        let bop = match op {
                            AssignOp::Add => BinOp::Add,
                            AssignOp::Sub => BinOp::Sub,
                            AssignOp::Mul => BinOp::Mul,
                            AssignOp::Div => BinOp::Div,
                            AssignOp::Floordiv => BinOp::Floordiv,
                            AssignOp::Mod => BinOp::Mod,
                            AssignOp::Eq => unreachable!(),
                        };
                        let lhs = self.place(target, indent);
                        let rhs = self.expr(value, true, indent);
                        let combined = self.binop(bop, &lhs, &rhs, &t, &self.ety(value), indent);
                        format!("{}{} = {};\n", pad, lhs, combined)
                    }
                }
            }
            StmtKind::Expr(e) => {
                let s = self.expr(e, false, indent);
                if tail {
                    format!("{}{}\n", pad, s)
                } else {
                    format!("{}{};\n", pad, s)
                }
            }
            StmtKind::Return(Some(e)) => {
                let s = self.expr(e, true, indent);
                format!("{}return {};\n", pad, s)
            }
            StmtKind::Return(None) => format!("{}return;\n", pad),
            StmtKind::Break => format!("{}break;\n", pad),
            StmtKind::Continue => format!("{}continue;\n", pad),
            StmtKind::While { cond, body } => {
                let c = self.expr(cond, false, indent + 1);
                let b = self.block(body, indent + 1);
                format!("{}while {} {}\n", pad, c, b)
            }
            StmtKind::For { var, iter, body, .. } => {
                let it = self.expr(iter, true, indent + 1);
                let b = self.block(body, indent + 1);
                format!("{}for {} in {} {}\n", pad, var, it, b)
            }
        }
    }

    /// An assignment target as a Rust place expression.
    fn place(&self, e: &Expr, indent: usize) -> String {
        match &e.kind {
            ExprKind::Var(n) => n.clone(),
            ExprKind::Field(obj, f) => format!("({}).{}", self.expr(obj, false, indent), f),
            ExprKind::Index(base, idx) => {
                let b = self.expr(base, false, indent);
                let i = self.expr(idx, false, indent);
                format!("({})[({}) as usize]", b, i)
            }
            _ => self.expr(e, false, indent),
        }
    }

    fn binop(&self, op: BinOp, a: &str, b: &str, ta: &Ty, tb: &Ty, indent: usize) -> String {
        let _ = indent;
        match op {
            BinOp::And => format!("({}) && ({})", a, b),
            BinOp::Or => format!("({}) || ({})", a, b),
            BinOp::Eq => format!("({}) == ({})", a, b),
            BinOp::Ne => format!("({}) != ({})", a, b),
            BinOp::Lt => format!("({}) < ({})", a, b),
            BinOp::Le => format!("({}) <= ({})", a, b),
            BinOp::Gt => format!("({}) > ({})", a, b),
            BinOp::Ge => format!("({}) >= ({})", a, b),
            BinOp::Add => match (self.checked.resolve(ta), self.checked.resolve(tb)) {
                (Ty::String, Ty::String) => format!("tri_concat(&({}), &({}))", a, b),
                _ => format!("({}) + ({})", a, b),
            },
            BinOp::Sub => format!("({}) - ({})", a, b),
            BinOp::Mul => match (self.checked.resolve(ta), self.checked.resolve(tb)) {
                (Ty::String, Ty::Int) => format!("tri_str_repeat(&({}), {})", a, b),
                _ => format!("({}) * ({})", a, b),
            },
            BinOp::Div => match (self.checked.resolve(ta), self.checked.resolve(tb)) {
                (Ty::Int, Ty::Int) => format!("(({}) as f64) / (({}) as f64)", a, b),
                _ => format!("({}) / ({})", a, b),
            },
            BinOp::Floordiv => match (self.checked.resolve(ta), self.checked.resolve(tb)) {
                (Ty::Int, Ty::Int) => format!("({}) / ({})", a, b),
                _ => format!("(({}) / ({})).floor()", a, b),
            },
            BinOp::Mod => match (self.checked.resolve(ta), self.checked.resolve(tb)) {
                (Ty::Int, Ty::Int) => format!("tri_mod_i64({}, {})", a, b),
                _ => format!("tri_mod_f64({}, {})", a, b),
            },
        }
    }

    fn expr(&self, e: &Expr, consume: bool, indent: usize) -> String {
        match &e.kind {
            ExprKind::Int(v) => format!("{}i64", v),
            ExprKind::Float(v) => {
                let s = format!("{:?}", v);
                if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
                    format!("{}f64", s)
                } else {
                    format!("{}.0f64", s)
                }
            }
            ExprKind::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            ExprKind::Unit => "()".to_string(),
            ExprKind::Interp(parts) => {
                let mut fmt = String::from("\"");
                let mut args = Vec::new();
                for p in parts {
                    match p {
                        StrPart::Lit(s) => fmt.push_str(&escape_lit(s)),
                        StrPart::Interp(inner) => {
                            fmt.push_str("{}");
                            let v = self.expr(inner, false, indent);
                            args.push(format!("tri_show_value(&({}))", v));
                        }
                    }
                }
                fmt.push('"');
                if args.is_empty() {
                    // With no interpolation holes this is an ordinary Rust
                    // string literal, so braces must not be doubled.
                    let mut lit = String::from("\"");
                    for p in parts {
                        if let StrPart::Lit(s) = p {
                            lit.push_str(&escape_plain_lit(s));
                        }
                    }
                    lit.push('"');
                    format!("({}).to_string()", lit)
                } else {
                    format!("format!({}, {})", fmt, args.join(", "))
                }
            }
            ExprKind::Var(name) => {
                if consume {
                    let t = self.ety(e);
                    if self.checked.is_copy(&t) {
                        name.clone()
                    } else if let Some(var) = self.checked.var_refs.get(&e.id) {
                        let pos = self.checked.pos_of(e.id);
                        if self.checked.needs_clone(*var, pos) {
                            format!("{}.clone()", name)
                        } else {
                            name.clone()
                        }
                    } else {
                        name.clone()
                    }
                } else {
                    name.clone()
                }
            }
            ExprKind::List(items) => {
                let mut parts = Vec::new();
                for i in items {
                    parts.push(self.expr(i, true, indent));
                }
                if parts.is_empty() {
                    "Vec::new()".to_string()
                } else {
                    format!("vec![{}]", parts.join(", "))
                }
            }
            ExprKind::Map(pairs) => {
                if pairs.is_empty() {
                    return "BTreeMap::new()".to_string();
                }
                let mut parts = Vec::new();
                for (k, v) in pairs {
                    let kk = self.expr(k, true, indent);
                    let vv = self.expr(v, true, indent);
                    parts.push(format!("({}, {})", kk, vv));
                }
                format!("BTreeMap::from([{}])", parts.join(", "))
            }
            ExprKind::Struct(name, fields) => {
                let mut parts = Vec::new();
                for (n, v) in fields {
                    let vv = self.expr(v, true, indent);
                    parts.push(format!("{}: {}", n, vv));
                }
                format!("{} {{ {} }}", name, parts.join(", "))
            }
            ExprKind::Unary(op, inner) => {
                let s = self.expr(inner, false, indent);
                match op {
                    UnOp::Neg => format!("-({})", s),
                    UnOp::Not => format!("!({})", s),
                }
            }
            ExprKind::Binary(op, a, b) => {
                let ta = self.ety(a);
                let tb = self.ety(b);
                let sa = self.expr(a, false, indent);
                let sb = self.expr(b, false, indent);
                self.binop(*op, &sa, &sb, &ta, &tb, indent)
            }
            ExprKind::Call(callee, args) => {
                let name = match &callee.kind {
                    ExprKind::Var(n) => n.clone(),
                    _ => String::new(),
                };
                match self.checked.calls.get(&e.id) {
                    Some(Callee::User) => {
                        let mut parts = Vec::new();
                        for a in args {
                            parts.push(self.expr(a, true, indent));
                        }
                        format!("{}({})", name, parts.join(", "))
                    }
                    Some(Callee::Builtin) => {
                        let bname = self
                            .checked
                            .call_names
                            .get(&e.id)
                            .cloned()
                            .unwrap_or(name.clone());
                        let mut parts = Vec::new();
                        for (i, a) in args.iter().enumerate() {
                            let c = builtin_consumes(&bname, i);
                            parts.push(self.expr(a, c, indent));
                        }
                        let tys: Vec<Ty> = args.iter().map(|a| self.ety(a)).collect();
                        self.builtin(&bname, &parts, &tys, &self.ety(e), indent)
                    }
                    _ => format!("{}({})", name, args.len()),
                }
            }
            ExprKind::MethodCall(recv, name, args) => {
                let bname = self
                    .checked
                    .call_names
                    .get(&e.id)
                    .cloned()
                    .unwrap_or_else(|| method_to_builtin(name).unwrap_or("").to_string());
                let recv_consumes = method_consumes(name, 0);
                let mut parts = vec![self.expr(recv, recv_consumes, indent)];
                let mut tys = vec![self.ety(recv)];
                for (i, a) in args.iter().enumerate() {
                    let c = method_consumes(name, i + 1);
                    parts.push(self.expr(a, c, indent));
                    tys.push(self.ety(a));
                }
                self.builtin(&bname, &parts, &tys, &self.ety(e), indent)
            }
            ExprKind::Field(obj, f) => {
                let o = self.expr(obj, false, indent);
                let s = format!("({}).{}", o, f);
                let t = self.ety(e);
                if consume && !self.checked.is_copy(&t) {
                    format!("{}.clone()", s)
                } else {
                    s
                }
            }
            ExprKind::Index(base, idx) => {
                let bt = self.ety(base);
                let b = self.expr(base, false, indent);
                let i = self.expr(idx, false, indent);
                let is_map = matches!(self.checked.resolve(&bt), Ty::Map(_, _));
                let s = if is_map {
                    format!("tri_map_get(&({}), &({}))", b, i)
                } else {
                    format!("({})[({}) as usize]", b, i)
                };
                let t = self.ety(e);
                if consume && !is_map && !self.checked.is_copy(&t) {
                    format!("{}.clone()", s)
                } else {
                    s
                }
            }
            ExprKind::If(cond, then, elifs, els) => {
                let c = self.expr(cond, false, indent + 1);
                let mut s = format!("if {} {}", c, self.block(then, indent + 1));
                for (ec, eb) in elifs {
                    let cc = self.expr(ec, false, indent + 1);
                    s.push_str(&format!(" else if {} {}", cc, self.block(eb, indent + 1)));
                }
                if let Some(eb) = els {
                    s.push_str(&format!(" else {}", self.block(eb, indent + 1)));
                }
                s
            }
            ExprKind::Try(inner) => {
                let s = self.expr(inner, true, indent);
                format!(
                    "match ({}) {{ TriResult::Ok(v) => v, TriResult::Err(e) => return TriResult::Err(e) }}",
                    s
                )
            }
            ExprKind::Default(lhs, rhs) => {
                let l = self.expr(lhs, true, indent);
                let r = self.expr(rhs, false, indent);
                format!(
                    "match ({}) {{ TriResult::Ok(v) => v, TriResult::Err(_) => {} }}",
                    l, r
                )
            }
            ExprKind::Block(b) => self.block(b, indent),
        }
    }

    fn builtin(&self, name: &str, args: &[String], tys: &[Ty], res_ty: &Ty, _indent: usize) -> String {
        let a = |i: usize| args.get(i).cloned().unwrap_or_default();
        let t = |i: usize| tys.get(i).cloned().unwrap_or(Ty::Unit);
        match name {
            "print" | "println" | "write" => {
                let joined = if args.is_empty() {
                    "\"\"".to_string()
                } else {
                    let parts: Vec<String> = args.iter().map(|x| format!("tri_show_value(&({}))", x)).collect();
                    format!("[{}].join(\" \")", parts.join(", "))
                };
                if name == "write" {
                    format!("print!(\"{{}}\", {})", joined)
                } else {
                    format!("println!(\"{{}}\", {})", joined)
                }
            }
            "input" => "tri_input()".to_string(),
            "len" => match self.checked.resolve(&t(0)) {
                Ty::String => format!("tri_len_str(&({}))", a(0)),
                Ty::Map(_, _) => format!("tri_len_map(&({}))", a(0)),
                _ => format!("tri_len(&({}))", a(0)),
            },
            "push" => format!("tri_push(&mut ({}), {})", a(0), a(1)),
            "pop" => format!("tri_pop(&mut ({}))", a(0)),
            "range" => match args.len() {
                1 => format!("tri_range1({})", a(0)),
                2 => format!("tri_range2({}, {})", a(0), a(1)),
                _ => format!("tri_range3({}, {}, {})", a(0), a(1), a(2)),
            },
            "read_file" => format!("tri_read_file(&({}))", a(0)),
            "write_file" => format!("tri_write_file(&({}), &({}))", a(0), a(1)),
            "file_exists" => format!("tri_file_exists(&({}))", a(0)),
            "getenv" => format!("tri_getenv(&({}))", a(0)),
            "now" => "tri_now()".to_string(),
            "rand_int" => format!("tri_rand_int({}, {})", a(0), a(1)),
            "rand_float" => "tri_rand_float()".to_string(),
            "keys" => format!("tri_map_keys(&({}))", a(0)),
            "values" => format!("tri_map_values(&({}))", a(0)),
            "has" => format!("tri_map_has(&({}), &({}))", a(0), a(1)),
            "get" => format!("tri_map_get(&({}), &({}))", a(0), a(1)),
            "trim" => format!("tri_trim(&({}))", a(0)),
            "to_upper" => format!("tri_to_upper(&({}))", a(0)),
            "to_lower" => format!("tri_to_lower(&({}))", a(0)),
            "contains_s" => format!("tri_contains_s(&({}), &({}))", a(0), a(1)),
            "starts_with" => format!("tri_starts_with(&({}), &({}))", a(0), a(1)),
            "ends_with" => format!("tri_ends_with(&({}), &({}))", a(0), a(1)),
            "split" => format!("tri_split(&({}), &({}))", a(0), a(1)),
            "replace" => format!("tri_replace(&({}), &({}), &({}))", a(0), a(1), a(2)),
            "join" => format!("tri_join(&({}), &({}))", a(0), a(1)),
            "sort" => match self.checked.resolve(&t(0)) {
                Ty::List(e) => match self.checked.resolve(&e) {
                    Ty::Int => format!("tri_sort_i64(&({}))", a(0)),
                    Ty::Float => format!("tri_sort_f64(&({}))", a(0)),
                    Ty::String => format!("tri_sort_string(&({}))", a(0)),
                    _ => format!("tri_sort_bool(&({}))", a(0)),
                },
                _ => format!("tri_sort_i64(&({}))", a(0)),
            },
            "reverse" => format!("tri_reverse(&({}))", a(0)),
            "sum" => match self.checked.resolve(&t(0)) {
                Ty::List(e) => match self.checked.resolve(&e) {
                    Ty::Float => format!("tri_sum_f64(&({}))", a(0)),
                    _ => format!("tri_sum_i64(&({}))", a(0)),
                },
                _ => format!("tri_sum_i64(&({}))", a(0)),
            },
            "contains" => match self.checked.resolve(&t(0)) {
                Ty::List(e) => match self.checked.resolve(&e) {
                    Ty::Int => format!("tri_contains_i64(&({}), &({}))", a(0), a(1)),
                    Ty::Float => format!("tri_contains_f64(&({}), &({}))", a(0), a(1)),
                    Ty::String => format!("tri_contains_string(&({}), &({}))", a(0), a(1)),
                    _ => format!("tri_contains_bool(&({}), &({}))", a(0), a(1)),
                },
                _ => format!("tri_contains_i64(&({}), &({}))", a(0), a(1)),
            },
            "abs" => match self.checked.resolve(&t(0)) {
                Ty::Int => format!("tri_abs_i64({})", a(0)),
                _ => format!("tri_abs_f64({})", a(0)),
            },
            "min" => match self.checked.resolve(&t(0)) {
                Ty::Int => format!("tri_min_i64({}, {})", a(0), a(1)),
                _ => format!("tri_min_f64({}, {})", a(0), a(1)),
            },
            "max" => match self.checked.resolve(&t(0)) {
                Ty::Int => format!("tri_max_i64({}, {})", a(0), a(1)),
                _ => format!("tri_max_f64({}, {})", a(0), a(1)),
            },
            "sqrt" => format!("tri_sqrt({})", as_f64(&a(0), &t(0))),
            "floor" => format!("tri_floor({})", as_f64(&a(0), &t(0))),
            "ceil" => format!("tri_ceil({})", as_f64(&a(0), &t(0))),
            "round" => format!("tri_round({})", as_f64(&a(0), &t(0))),
            "pow" => format!(
                "tri_pow_f64({}, {})",
                as_f64(&a(0), &t(0)),
                as_f64(&a(1), &t(1))
            ),
            "int" => match self.checked.resolve(&t(0)) {
                Ty::Float => format!("tri_int_of_f64({})", a(0)),
                _ => a(0),
            },
            "float" => match self.checked.resolve(&t(0)) {
                Ty::Int => format!("(({}) as f64)", a(0)),
                _ => a(0),
            },
            "string" => format!("tri_show_value(&({}))", a(0)),
            "parse_int" => format!("tri_parse_int(&({}))", a(0)),
            "parse_float" => format!("tri_parse_float(&({}))", a(0)),
            "ok" => match self.checked.resolve(res_ty) {
                Ty::Result(t, e2) => format!(
                    "TriResult::<{}, {}>::Ok({})",
                    self.ty(&t),
                    self.ty(&e2),
                    a(0)
                ),
                _ => format!("TriResult::Ok({})", a(0)),
            },
            "err" => match self.checked.resolve(res_ty) {
                Ty::Result(t, e2) => format!(
                    "TriResult::<{}, {}>::Err({})",
                    self.ty(&t),
                    self.ty(&e2),
                    a(0)
                ),
                _ => format!("TriResult::Err({})", a(0)),
            },
            "is_ok" => format!("({}).is_ok()", a(0)),
            "is_err" => format!("({}).is_err()", a(0)),
            "unwrap" => format!(
                "match ({}) {{ TriResult::Ok(v) => v, TriResult::Err(e) => panic!(\"unwrap() called on an err value: {{}}\", tri_show_value(&e)) }}",
                a(0)
            ),
            "unwrap_or" => format!(
                "match ({}) {{ TriResult::Ok(v) => v, TriResult::Err(_) => {} }}",
                a(0),
                a(1)
            ),
            "expect" => format!(
                "match ({}) {{ TriResult::Ok(v) => v, TriResult::Err(_) => panic!(\"{{}}\", {}) }}",
                a(0),
                a(1)
            ),
            "assert" => {
                if args.len() == 2 {
                    format!("tri_assert({}, &{})", a(0), a(1))
                } else {
                    format!("tri_assert({}, \"assertion failed\")", a(0))
                }
            }
            _ => format!("/* unknown builtin {} */ ()", name),
        }
    }
}

fn as_f64(expr: &str, ty: &Ty) -> String {
    match ty {
        Ty::Int => format!("(({}) as f64)", expr),
        _ => expr.to_string(),
    }
}

fn escape_lit(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape literal text for an ordinary Rust string, where braces are data
/// rather than format placeholders.
fn escape_plain_lit(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

// ------------------------------------------------------------------ format

/// A small canonical formatter: reprints the program from the AST with
/// four-space indentation and consistent spacing. Comments are not preserved.
/// `fmt_expr` never pads its first line (the caller does); later lines are
/// padded relative to `indent`.
pub fn format(prog: &Program) -> String {
    let mut out = String::new();
    for td in &prog.types {
        if td.fields.len() == 1 {
            // one field: keep it on one line
            out.push_str(&format!(
                "type {} = {{ {}: {} }}\n\n",
                td.name,
                td.fields[0].name,
                fmt_ty(&td.fields[0].ty)
            ));
        } else {
            out.push_str(&format!("type {} = {{ {} }}\n\n",
                td.name,
                td.fields.iter()
                    .map(|f| format!("{}: {}", f.name, fmt_ty(&f.ty)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    for fd in &prog.funcs {
        out.push_str(&fmt_func(fd));
        out.push('\n');
    }
    for st in &prog.top.stmts {
        out.push_str(&fmt_stmt(st, 0));
    }
    out
}

fn fmt_ty(t: &TypeAnn) -> String {
    match t {
        TypeAnn::Unit => "()".to_string(),
        TypeAnn::Named(n, args) => {
            if args.is_empty() {
                n.clone()
            } else {
                format!("{}[{}]", n, args.iter().map(fmt_ty).collect::<Vec<_>>().join(", "))
            }
        }
    }
}

fn fmt_func(fd: &FuncDecl) -> String {
    let params: Vec<String> = fd
        .params
        .iter()
        .map(|p| match &p.ty {
            Some(t) => format!("{}: {}", p.name, fmt_ty(t)),
            None => p.name.clone(),
        })
        .collect();
    let mut sig = format!("func {}({})", fd.name, params.join(", "));
    if let Some(r) = &fd.ret {
        sig.push_str(&format!(" -> {}", fmt_ty(r)));
    }
    if !fd.needs.is_empty() {
        sig.push_str(&format!(" needs {}", fd.needs.join(", ")));
    }
    let mut out = format!("{}:\n", sig);
    out.push_str(&fmt_block(&fd.body, 1));
    out
}

fn fmt_block(b: &Block, indent: usize) -> String {
    let mut out = String::new();
    for st in &b.stmts {
        out.push_str(&fmt_stmt(st, indent));
    }
    out
}

fn fmt_stmt(st: &Stmt, indent: usize) -> String {
    let pad = ind(indent);
    match &st.kind {
        StmtKind::Let { name, ty, value, .. } => {
            let t = match ty {
                Some(t) => format!(": {}", fmt_ty(t)),
                None => String::new(),
            };
            format!("{}let {}{} = {}\n", pad, name, t, fmt_expr(value, indent))
        }
        StmtKind::Assign { target, op, value } => {
            let o = match op {
                AssignOp::Eq => "=",
                AssignOp::Add => "+=",
                AssignOp::Sub => "-=",
                AssignOp::Mul => "*=",
                AssignOp::Div => "/=",
                AssignOp::Floordiv => "//=",
                AssignOp::Mod => "%=",
            };
            format!(
                "{}{} {} {}\n",
                pad,
                fmt_expr(target, indent),
                o,
                fmt_expr(value, indent)
            )
        }
        StmtKind::Expr(e) => format!("{}{}\n", pad, fmt_expr(e, indent)),
        StmtKind::Return(Some(e)) => format!("{}return {}\n", pad, fmt_expr(e, indent)),
        StmtKind::Return(None) => format!("{}return\n", pad),
        StmtKind::Break => format!("{}break\n", pad),
        StmtKind::Continue => format!("{}continue\n", pad),
        StmtKind::While { cond, body } => format!(
            "{}while {}:\n{}",
            pad,
            fmt_expr(cond, indent),
            fmt_block(body, indent + 1)
        ),
        StmtKind::For { var, iter, body, .. } => format!(
            "{}for {} in {}:\n{}",
            pad,
            var,
            fmt_expr(iter, indent),
            fmt_block(body, indent + 1)
        ),
    }
}

fn fmt_expr(e: &Expr, indent: usize) -> String {
    let pad = ind(indent);
    match &e.kind {
        ExprKind::Int(v) => format!("{}", v),
        ExprKind::Float(v) => format!("{:?}", v),
        ExprKind::Bool(b) => format!("{}", b),
        ExprKind::Unit => "()".to_string(),
        ExprKind::Interp(parts) => {
            let mut s = String::from("\"");
            for p in parts {
                match p {
                    StrPart::Lit(l) => {
                        for c in l.chars() {
                            match c {
                                '\\' => s.push_str("\\\\"),
                                '"' => s.push_str("\\\""),
                                '\n' => s.push_str("\\n"),
                                '\t' => s.push_str("\\t"),
                                // A literal brace prints as `{{`/`}}`; the
                                // lexer reads that pair back as one brace.
                                '{' => s.push_str("{{"),
                                '}' => s.push_str("}}"),
                                _ => s.push(c),
                            }
                        }
                    }
                    StrPart::Interp(inner) => {
                        s.push('{');
                        s.push_str(&fmt_expr(inner, indent));
                        s.push('}');
                    }
                }
            }
            s.push('"');
            s
        }
        ExprKind::Var(n) => n.clone(),
        ExprKind::List(items) => format!(
            "[{}]",
            items.iter().map(|x| fmt_expr(x, indent)).collect::<Vec<_>>().join(", ")
        ),
        ExprKind::Map(pairs) => {
            if pairs.is_empty() {
                "{}".to_string()
            } else {
                format!(
                    "{{{}}}",
                    pairs
                        .iter()
                        .map(|(k, v)| format!("{}: {}", fmt_expr(k, indent), fmt_expr(v, indent)))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        ExprKind::Struct(name, fields) => format!(
            "{} {{ {} }}",
            name,
            fields
                .iter()
                .map(|(n, v)| format!("{}: {}", n, fmt_expr(v, indent)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ExprKind::Unary(op, a) => match op {
            UnOp::Neg => format!("-{}", fmt_expr(a, indent)),
            UnOp::Not => format!("not {}", fmt_expr(a, indent)),
        },
        ExprKind::Binary(op, a, b) => {
            let o = match op {
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Floordiv => "//",
                BinOp::Mod => "%",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::And => "and",
                BinOp::Or => "or",
            };
            format!("{} {} {}", fmt_expr(a, indent), o, fmt_expr(b, indent))
        }
        ExprKind::Call(c, args) => format!(
            "{}({})",
            fmt_expr(c, indent),
            args.iter().map(|x| fmt_expr(x, indent)).collect::<Vec<_>>().join(", ")
        ),
        ExprKind::MethodCall(r, n, args) => format!(
            "{}.{}({})",
            fmt_expr(r, indent),
            n,
            args.iter().map(|x| fmt_expr(x, indent)).collect::<Vec<_>>().join(", ")
        ),
        ExprKind::Field(o, f) => format!("{}.{}", fmt_expr(o, indent), f),
        ExprKind::Index(b, i) => format!("{}[{}]", fmt_expr(b, indent), fmt_expr(i, indent)),
        ExprKind::If(c, t, elifs, els) => {
            let mut s = format!("if {}:\n{}", fmt_expr(c, indent), fmt_block(t, indent + 1));
            for (ec, eb) in elifs {
                s.push_str(&format!(
                    "{}elif {}:\n{}",
                    pad,
                    fmt_expr(ec, indent),
                    fmt_block(eb, indent + 1)
                ));
            }
            if let Some(eb) = els {
                s.push_str(&format!("{}else:\n{}", pad, fmt_block(eb, indent + 1)));
            }
            s.trim_end_matches('\n').to_string()
        }
        ExprKind::Try(a) => format!("{}?", fmt_expr(a, indent)),
        ExprKind::Default(a, b) => {
            format!("{} ?? {}", fmt_expr(a, indent), fmt_expr(b, indent))
        }
        ExprKind::Block(b) => format!("{{\n{}}}", fmt_block(b, indent + 1)),
    }
}
