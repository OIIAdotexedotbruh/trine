# Trine

**Fast, safe, easy — all three, not two.**

Trine is a small compiled programming language, written in Rust, built to answer
one question from a recent video about the language *Blood*:

> Python is easy but slow, C++ is fast but dangerous, Rust is safe but hard.
> Can one language be fast, safe **and** easy at once?

Trine's answer is **yes**, and it gets there by refusing to make you pay for
safety with either annotations or runtime checks:

| | Python | C++ | Rust | **Trine** |
|---|---|---|---|---|
| Fast (compiled, native) | ✗ | ✓ | ✓ | ✓ |
| Safe (memory checked before it runs) | ✓ | ✗ | ✓ | ✓ |
| Easy (no lifetime labels, inferred locals) | ✓ | ✓ | ✗ | ✓ |

```tri
type Point = { x: int, y: int }

func dist2(p: Point) -> int:
    return p.x * p.x + p.y * p.y

func page_size(path: string) -> int needs fs:
    let text = read_file(path) ?? "0"
    return parse_int(trim(text)) ?? 0

func main() -> int needs io:
    let p = Point { x: 3, y: 4 }
    print("dist2 = {dist2(p)}, page = {page_size("input.txt")}")
    return 0
```

---

## Quick start

```bash
cargo build --release
./target/release/tri run examples/hello.tri
./target/release/tri run examples/demo.tri
./run_tests.sh          # 24 checks across behaviour, rejection and `tri test` suites
./bench/run.sh          # Trine vs CPython
```

Trine needs `rustc` on `PATH` (it is the backend). Nothing else.

### The four commands that matter

| Command | What it does |
|---|---|
| `tri check <file>` | parse + infer + capability check. **No rustc, no codegen.** |
| `tri run <file>` | check, generate Rust, compile, run |
| `tri build <file> [-o <path>]` | check, generate Rust, compile to an executable (next to the source by default) |
| `tri test <file>` | run every `test_*` function, reporting pass/fail |
| `tri fmt [--check|-i] <file>` | canonical formatting (a formatter that cannot change semantics) |
| `tri rust <file>` | print the Rust this program compiles to |

---

## 1. Fast

Trine is **compiled ahead of time** and its backend is `rustc` itself: Trine
lowers to Rust and lets LLVM do the optimizing. There is no interpreter, no VM,
no garbage collector, no runtime.

Measured on this machine (2 cores, best of 3):

```
== loop              (2,000,000 iterations of i*i % 100000)
   python3 : 0.3413s
   trine   : 0.0114s      -> 29.9x faster than CPython

== strings           (50,000 formatted strings, joined)
   python3 : 0.0133s
   trine   : 0.0054s      -> 2.5x faster than CPython
```

Because the backend is Rust, Trine inherits Rust's performance characteristics
rather than approximating them: `int` is `i64`, `float` is `f64`, `string` is
`String`, `list[T]` is `Vec<T>`, and hot loops compile to the same machine code
an equivalent Rust loop would.

### Copy elision: value semantics without the copies

Trine has **value semantics** — sharing a value copies it, so two names can
never alias the same object. That is what makes it safe (§2), but a naïve
implementation would copy on every assignment and be slow. So the compiler runs
a last-use analysis (`checker.rs: collect_uses`) and **elides every copy it can
prove is unnecessary**:

* a value used exactly once, not inside a loop, and not used again afterwards
  is **moved** (zero cost);
* a value that is shared, or consumed inside a loop, is **copied** — only then.

```tri
let a = [1, 2, 3]
let b = a        # a is used again -> copied
b.push(4)        # a is still [1, 2, 3]

let big = [1, 2, 3, 4, 5]
print("big = {big}")   # big is used once -> moved, no copy
```

Scalars (`int`, `float`, `bool`) are `Copy` and never cost anything.

---

## 2. Safe

**Memory is checked before the program runs, and there is not a single lifetime
label anywhere in the language.** Trine never asks `func longest<'a>(...)` —
the question the video calls Rust's hard part.

Two mechanisms give that:

1. **The safety checker is Rust's own.** Trine lowers to Rust, so every program
   that compiles is checked by the borrow checker. There is no separate,
   partially-audited checker with known holes (the video's main criticism of
   Blood: *"the checker still accepts some unsafe programs without saying
   which"*). Trine can point at the exact advisory, because there is none: the
   guarantee is inherited from a checker with fifteen years of scrutiny.
2. **Value semantics remove the whole aliasing family.** If two names can never
   refer to the same object, then use-after-free, double-free, data races and
   iterator invalidation cannot be expressed. No `Rc<RefCell<>>`, no garbage
   collector, no reference counting in the hot path.

Integer overflow checks are **on** even in release builds (`rustc -O
-C overflow-checks=on`), so arithmetic never silently wraps. Indexing a list out
of bounds panics — a safe crash, like Rust, never memory corruption.

### Capabilities: what a function may touch, in its first line

This is the idea from the video worth stealing, and Trine makes it a rule rather
than a convention:

```tri
func read_or_empty(path: string) -> string needs fs:
    return read_file(path) ?? ""

func pure_double(n: int) -> int:
    return n * 2
```

* A function may only touch a service it **declares**: `fs`, `io`, `net`,
  `env`, `rand`, `time`.
* The requirement is **inherited through calls**: if `a` calls `b` and `b` needs
  `fs`, then `a` must declare `fs` too. The compiler computes the closure and
  reports the missing name *and* where it came from:

  ```
  error: `main` uses fs but its first line does not declare it
    | func main() -> int needs io:
    | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    | found through: fs (via `read_file`)
    | add it to the first line: `func main(...) needs fs, io`
  ```

* Reviewing a patch of agent-written code becomes cheap: a function that is
  supposed to format a price and suddenly says `needs fs` is visible without
  reading the body. `tri test` functions declare their own capabilities, so a
  test can be written to touch nothing.

Top-level statements form an implicit `main`, which is the root of the
capability tree and may use anything; everything below it must declare its needs.

---

## 3. Easy

Python-grade ergonomics, Rust-grade explicitness only where it matters:

* **Indentation-based syntax**, no semicolons, no curly braces.
* **Locals are inferred.** `let p = Point { x: 1, y: 2 }` — no type needed.
  Function *parameters* and *return types* are inferred from the body when the
  body pins them down, and must be written when it does not (like Rust, and the
  error tells you exactly what to write).
* **String interpolation** with `{}`, both quote styles, and literal-brace
  escapes `{{`/`}}` or `\{`/`\}`: `print("{name} is {age} years old")`.
* **`if` is an expression**: `let biggest = if a > b: a else: b`.
* **Results, not exceptions**, with the two operators from the video:
  * `x ?? default` — fall back if `x` is an `err`;
  * `x?` — early-return the error from a function that returns a `Result`.
* **Methods** where they read better: `s.trim()`, `l.push(x)`, `m.keys()`,
  `r.unwrap()`, `parts.join(", ")`.
* Python-like arithmetic: `/` is true division, `//` floor division, `%` takes
  the sign of the divisor, `"ab" * 3` repeats.
* **No first-class functions** and no closures — functions are calls, always.
  This keeps both the type system and the capability analysis simple enough to
  fit in a small compiler.

### Near-instant checking

The video's most transferable idea is that *checking* is the inner loop for
agents and for humans. `tri check` is a pure front end — no rustc, no codegen —
so it is fast enough to run on every keystroke:

```
program: 1,500 functions, 10,504 lines
  tri check              :   55 ms
  rustc --emit=metadata  :  613 ms   (type-checking the same program)
```

Trine's front end is about **11x faster than rustc's own type checker** on the
same program in this measurement, and it reports errors with the source line
and a caret. (`bench/run.sh` reports best-of-3 timings on this machine.)

---

## The language

```
# types
int  float  bool  string  ()
list[T]  map[K, V]  Result[T, E]
Point                 # a record you declared

# declarations
type Point = { x: int, y: int }

func scale(p: Point, k: int) -> Point needs io, fs:
    return Point { x: p.x * k, y: p.y * k }

# statements
let x = 1                     # inferred
let y: int = 2                # annotated
x = x + 1
x += 1
l[0] = 9
m["k"] = 1
if c: ... elif d: ... else: ...
while c: ...
for i in range(10): ...
break / continue / return

# expressions
a + b  a - b  a * b  a / b  a // b  a % b
a == b  a != b  a < b  a <= b  a > b  a >= b
a and b  a or b  not a
- a  ! a
f(x)  a.b  a[i]  m[k]  l.push(x)  s.trim()
if c: a else: b
x ?? default        # fall back on err
x?                  # propagate err
ok(v)  err(e)  parse_int(s) ?? 0
```

### Standard library

* **io**: `print(...)`, `write(...)`, `input()`
* **fs**: `read_file(p)`, `write_file(p, s)`, `file_exists(p)`
* **env**: `getenv(k)` — **time**: `now()` — **rand**: `rand_int(a,b)`, `rand_float()`
* **lists**: `len`, `push`, `pop`, `sort`, `reverse`, `sum`, `contains`, `range`
* **maps**: `keys`, `values`, `has`, `get`
* **strings**: `trim`, `to_upper`, `to_lower`, `contains`, `starts_with`,
  `ends_with`, `split`, `replace`, `join`, `parse_int`, `parse_float`
* **math**: `abs`, `min`, `max`, `sqrt`, `pow`, `floor`, `ceil`, `round`
* **conversions**: `int(x)`, `float(x)`, `string(x)`
* **results**: `ok`, `err`, `is_ok`, `is_err`, `unwrap`, `unwrap_or`, `expect`
* **other**: `assert(cond, msg?)`

---

## How it is built

```
.tri source
   │  lexer.rs      indentation-aware lexer, string interpolation markers
   ▼
token stream
   │  parser.rs     recursive descent -> AST (spans + node ids)
   ▼
AST
   │  checker.rs    name resolution, unification inference, capability fixpoint,
   │               last-use analysis for copy elision
   ▼
typed AST
   │  codegen.rs    lowers to Rust (prelude + user code)
   ▼
rustc -O -C overflow-checks=on  ->  native executable
```

Everything is dependency-free (`Cargo.toml` has no dependencies), so
`cargo build --release` works offline.

---

## What Trine takes from Blood — and what it does differently

Borrowed, because they are good ideas:

* **Fast + safe + easy as one goal**, not a trade-off menu.
* **Capabilities in the first line of a function**, checked transitively, so a
  reviewer can see what code touches without reading it.
* **`??` as a fallback and `?` as propagation**, so error handling is an
  expression, not a pyramid.
* **Near-instant checking**, treated as the hot path.

Done differently, and why:

| Blood | Trine | Why |
|---|---|---|
| Its own checker, which the security page admits still accepts some unsafe programs | Lowers to Rust, so the borrow checker *is* the safety checker | A soundness claim you can audit and cite beats one you have to take on faith |
| No central package index | Single-file programs, no packages yet | Scope; see roadmap |
| Build 13x slower than Rust in the team's worst case | Full build ≈ rustc's own build time, because it *is* rustc's build | Same backend, same speed |
| 3.6M lines, much of it written by agents | ~5.6k lines of Rust, written to be read | A small compiler is a compiler you can check |

Trine does **not** claim to be a production language. It is a working argument
that the three properties are not mutually exclusive, in ~5,600 lines of
readable Rust.

---

## Limitations (honest list)

* One file per program; no modules, no packages, no `use`.
* No first-class functions or closures.
* User functions are monomorphic: `func id(x)` used at two types needs an
  annotation. Builtins are polymorphic.
* No `match`, no generics on user types, no traits, no async.
* `m[k]` on a map is a `Result` (a missing key is an error, not a panic), but
  `l[i]` on a list still panics on an out-of-bounds index.
* `net` is in the capability vocabulary but no standard-library function uses it
  yet.
* Comments are not preserved by `tri fmt`.
* The formatter is deliberately small; it does not reflow long lines.

## Roadmap

Modules and a package index; `match` with real patterns; polymorphic user
functions (rank-1 generalization); an LSP built on the same front end so
`tri check` becomes an editor's "on save" check; an incremental checker
that re-checks only what a one-line edit touched, the way the video describes.

## License

MIT.
