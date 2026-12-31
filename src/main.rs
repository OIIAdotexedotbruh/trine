//! tri — the Trine compiler driver.

mod ast;
mod checker;
mod codegen;
mod lexer;
mod parser;
mod report;

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        std::process::exit(2);
    }
    let cmd = args[0].as_str();
    let rest = &args[1..];
    let code = match cmd {
        "run" => cmd_run(rest),
        "build" => cmd_build(rest),
        "check" => cmd_check(rest),
        "test" => cmd_test(rest),
        "fmt" => cmd_fmt(rest),
        "rust" => cmd_rust(rest),
        "--help" | "-h" | "help" => {
            print_help();
            0
        }
        "--version" | "-V" => {
            println!("tri 0.1.0 (trine)");
            0
        }
        other => {
            eprintln!("tri: unknown command '{}'", other);
            print_help();
            2
        }
    };
    std::process::exit(code);
}

fn print_help() {
    println!(
        "tri — the Trine compiler: fast, safe, easy.

USAGE:
    tri run <file.tri> [args...]     check, compile and run
    tri build <file.tri> [-o exe]    check and compile to an executable
    tri check <file.tri>             fast check only (no code generation)
    tri test <file.tri>              run every test_* function
    tri fmt [-i|--check] <file.tri>  format a file, or check it is formatted
    tri rust <file.tri>              print the Rust code this program compiles to

OPTIONS:
    -o, --output <path>   where `build` writes the executable
                          (default: next to the source, without .tri)
    -i, --in-place        `fmt` rewrites the file instead of printing it
        --check           `fmt` fails if the file is not already formatted

Trine compiles ahead of time through rustc, checks memory before the program
runs and never asks you for a lifetime label. Functions declare the services
they touch in their first line, e.g.  func f() needs fs, io"
    );
}

// ------------------------------------------------------------------ pipeline

struct Loaded {
    src: String,
    name: String,
    prog: ast::Program,
}

/// Lex and parse. Returns Err(1) after printing diagnostics.
fn load(path: &str) -> Result<Loaded, i32> {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tri: cannot read '{}': {}", path, e);
            return Err(1);
        }
    };
    let name = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string());
    let (toks, mut diags) = lexer::lex(&src);
    let mut prog = parser::parse(toks, &src, &mut diags);
    if !diags.is_empty() {
        eprint!("{}", report::render_all(&src, &name, &diags));
        return Err(1);
    }
    prog.src = src.clone();
    Ok(Loaded { src, name, prog })
}

/// Parse and check. Returns the checked program.
fn checked(path: &str) -> Result<(Loaded, checker::Checked), i32> {
    let loaded = load(path)?;
    let checked = checker::check(&loaded.prog);
    if !checked.diags.is_empty() {
        eprint!("{}", report::render_all(&loaded.src, &loaded.name, &checked.diags));
        return Err(1);
    }
    Ok((loaded, checked))
}

fn gen(
    loaded: &Loaded,
    checked: &checker::Checked,
    mode: codegen::Mode,
) -> Result<String, i32> {
    let mut diags = Vec::new();
    let out = codegen::generate(checked.program(), checked, mode, &mut diags);
    if !diags.is_empty() {
        eprint!("{}", report::render_all(&loaded.src, &loaded.name, &diags));
        return Err(1);
    }
    Ok(out)
}

fn unique() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

fn rustc_build(rust_src: &str, out_path: &Path) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("tri-{}-{}", std::process::id(), unique()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create a temp directory: {}", e))?;
    let rs = dir.join("main.rs");
    std::fs::write(&rs, rust_src).map_err(|e| format!("cannot write {}: {}", rs.display(), e))?;
    let output = Command::new("rustc")
        .arg("-O")
        .arg("--edition")
        .arg("2021")
        .arg("-C")
        .arg("overflow-checks=on")
        .arg("-o")
        .arg(out_path)
        .arg(&rs)
        .output()
        .map_err(|e| format!("cannot run rustc: {}\n(is rustc installed and on PATH?)", e))?;
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{}\n(trine generated {}; rustc rejected it)",
            msg.trim_end(),
            rs.display()
        ));
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

fn temp_exe(path: &str) -> PathBuf {
    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "prog".to_string());
    std::env::temp_dir().join(format!("tri-bin-{}-{}-{}", std::process::id(), unique(), stem))
}

// ------------------------------------------------------------------ commands

fn cmd_check(args: &[String]) -> i32 {
    let path = match args.first() {
        Some(p) => p,
        None => {
            eprintln!("tri: check requires a file");
            return 2;
        }
    };
    let t0 = std::time::Instant::now();
    match checked(path) {
        Ok((loaded, _)) => {
            println!("ok: {} (checked in {:?})", loaded.name, t0.elapsed());
            0
        }
        Err(c) => c,
    }
}

fn cmd_run(args: &[String]) -> i32 {
    let (path, prog_args) = match args.split_first() {
        Some((p, rest)) => (p.as_str(), rest.to_vec()),
        None => {
            eprintln!("tri: run requires a file");
            return 2;
        }
    };
    let (loaded, checked) = match checked(path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let rust_src = match gen(&loaded, &checked, codegen::Mode::Run) {
        Ok(s) => s,
        Err(c) => return c,
    };
    let out = temp_exe(path);
    if let Err(msg) = rustc_build(&rust_src, &out) {
        eprintln!("tri: compilation failed\n{}", msg);
        return 1;
    }
    let status = Command::new(&out).args(&prog_args).status();
    let _ = std::fs::remove_file(&out);
    match status {
        Ok(s) if s.success() => 0,
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("tri: cannot run '{}': {}", out.display(), e);
            1
        }
    }
}

fn cmd_build(args: &[String]) -> i32 {
    let (path, out_path) = match take_file_and_output(args) {
        Some(v) => v,
        None => {
            eprintln!("tri: build requires a file");
            return 2;
        }
    };
    let (loaded, checked) = match checked(path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let rust_src = match gen(&loaded, &checked, codegen::Mode::Run) {
        Ok(s) => s,
        Err(c) => return c,
    };
    let out = match out_path {
        Some(o) => PathBuf::from(o),
        None => Path::new(path).with_extension(""),
    };
    if let Err(msg) = rustc_build(&rust_src, &out) {
        eprintln!("tri: compilation failed\n{}", msg);
        return 1;
    }
    println!("built {}", out.display());
    0
}

/// Split `build`/`run` arguments into (file, optional -o/--output value).
fn take_file_and_output(args: &[String]) -> Option<(&str, Option<String>)> {
    let mut path: Option<&str> = None;
    let mut out: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "-o" || a == "--output" {
            i += 1;
            match args.get(i) {
                Some(v) => out = Some(v.clone()),
                None => {
                    eprintln!("tri: {} needs a path", a);
                    return None;
                }
            }
        } else if a.starts_with("--output=") {
            out = Some(a["--output=".len()..].to_string());
        } else if path.is_none() {
            path = Some(a.as_str());
        } else if a.starts_with('-') {
            eprintln!("tri: unknown option '{}' for build", a);
            return None;
        }
        i += 1;
    }
    path.map(|p| (p, out))
}

fn cmd_test(args: &[String]) -> i32 {
    let path = match args.first() {
        Some(p) => p,
        None => {
            eprintln!("tri: test requires a file");
            return 2;
        }
    };
    let (loaded, checked) = match checked(path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let rust_src = match gen(&loaded, &checked, codegen::Mode::Test) {
        Ok(s) => s,
        Err(c) => return c,
    };
    let out = temp_exe(path);
    if let Err(msg) = rustc_build(&rust_src, &out) {
        eprintln!("tri: compilation failed\n{}", msg);
        return 1;
    }
    let status = Command::new(&out).status();
    let _ = std::fs::remove_file(&out);
    match status {
        Ok(s) if s.success() => 0,
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("tri: cannot run the tests: {}", e);
            1
        }
    }
}

fn cmd_fmt(args: &[String]) -> i32 {
    let path = match args.iter().find(|a| !a.starts_with('-')) {
        Some(p) => p.as_str(),
        None => {
            eprintln!("tri: fmt requires a file");
            return 2;
        }
    };
    let (src, name) = match std::fs::read_to_string(path) {
        Ok(s) => {
            let n = Path::new(path)
                .file_name()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string());
            (s, n)
        }
        Err(e) => {
            eprintln!("tri: cannot read '{}': {}", path, e);
            return 1;
        }
    };
    let (toks, mut diags) = lexer::lex(&src);
    let prog = parser::parse(toks, &src, &mut diags);
    if !diags.is_empty() {
        eprint!("{}", report::render_all(&src, &name, &diags));
        return 1;
    }
    let formatted = codegen::format(&prog);
    if args.iter().any(|a| a == "--check") {
        if formatted != src {
            eprintln!("tri: {} is not formatted (run: tri fmt {})", name, path);
            return 1;
        }
        println!("{} is formatted", name);
        return 0;
    }
    if args.iter().any(|a| a == "-i" || a == "--in-place") {
        if let Err(e) = std::fs::write(path, &formatted) {
            eprintln!("tri: cannot write '{}': {}", path, e);
            return 1;
        }
        println!("formatted {}", path);
        return 0;
    }
    print!("{}", formatted);
    0
}

fn cmd_rust(args: &[String]) -> i32 {
    let path = match args.first() {
        Some(p) => p,
        None => {
            eprintln!("tri: rust requires a file");
            return 2;
        }
    };
    let (loaded, checked) = match checked(path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    match gen(&loaded, &checked, codegen::Mode::Run) {
        Ok(s) => {
            print!("{}", s);
            0
        }
        Err(c) => c,
    }
}
