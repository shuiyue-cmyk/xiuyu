<div align="center">

# Xiuyu (锈语) 🦀

**A real systems programming language written in Simplified Chinese**

[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-brightgreen)](Cargo.toml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-red.svg)](LICENSE)
[![CI](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml/badge.svg)](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml)

[简体中文](README.md) | English

</div>

> In late 2026, while Rattle and Blood set off the AI language-building craze, we used a DeepSeek Agent Swarm to build a **Simplified-Chinese Rust with a real frontend, type checker, NLL borrow checker, MIR interpreter, and C99/Rust dual backends**.

---

## Not a regex wrapper

In late 2026, anyone with an LLM can "ship a new programming language" in an afternoon: replace `fn` with `函数`, replace `println!` with `打印行!`, draw a pretty architecture diagram, and publish a press release.

Xiuyu is not that.

- **12 crates, 0 external dependencies.** The entire workspace uses only Rust `std`. Not "minimal dependencies" — literally **zero** crates from crates.io. `cargo tree` is as clean as a freshly wiped whiteboard.
- **A real lexer**: character-by-character UTF-8 scanning, full-width punctuation normalization, Chinese keywords, nested block comments, raw strings, lifetimes, radix integer literals with underscores and suffixes.
- **A real recursive-descent + Pratt parser**: nested generic `>>` splitting, struct-literal disambiguation in `if`/`match`/`for` headers, unit-variant pre-scanning, and actual error recovery.
- **A real type checker**: expected-type propagation, generic inference and substitution, struct/enum/trait/method checking, format macros, and exhaustive `match` checking.
- **A real NLL borrow checker**: ownership/move tracking, `&` / `&mut` conflict detection, branch merging, dangling-reference checks, and non-lexical lifetimes driven by a last-use pre-pass.
- **A real MIR interpreter**: millisecond-level execution with closures, pattern matching, reference slots, method dispatch, and runtime errors in Chinese.
- **Two real native backends**: a C99 backend (ASCII-safe identifier mangling, inline runtime, compiled with GCC, no `rustc` needed) and a Rust backend (transpiles to idiomatic Rust and compiles with `rustc`).
- **Even the LSP JSON-RPC layer is hand-written**: zero dependencies, `Content-Length` framing, UTF-8 → UTF-16 position mapping, plus a VS Code syntax-highlighting extension.

Bottom line: **some "AI-native languages" ship a 30-line `sed` script as their compiler. Ours draws a precise `^^^^` caret under column 27 of line 12 and tells you that the `String` was moved at line 10.**

---

## Real diagnostics, in Chinese

```bash
$ xiuyu run examples/errors/移动后使用.xy
```

```text
错误[锈0382]: 使用了已被移动的值 `原文`
  --> examples/errors/移动后使用.xy:12:27
    |
 10 |     让 副本 = 原文;
    |               ---- 值在此处被移动
 12 |     打印行!("再次使用已被移动的值：{}", 原文);
    |                                         ^^^^ 值在此处被使用，但其所有权已经转移
    |
    = 建议: 如果需要保留所有权，请考虑传递引用 `&原文` 或调用 `.克隆()`
错误：由于上述 1 个错误，编译中止
```

*Translation:* `error[锈0382]: use of moved value '原文'` — primary label at the use on line 12, secondary label at the move on line 10, with a suggestion to pass `&原文` or call `.克隆()` (`.clone()`).

Notes:

- In a terminal the output is ANSI-colored (red title, blue location, green suggestion; disable with `--no-color`). The block above is the plain `--no-color` form.
- CJK characters take two terminal columns, and the `^^^` / `----` markers still line up. The renderer in `xiuyu-span` computes real East Asian display widths instead of naively counting `chars().count()`.
- Four deliberately broken programs in [`examples/errors/`](examples/errors/) exercise the star error codes: `锈0382` (use after move), `锈0502` (immutable/mutable borrow conflict), `锈0384` (assignment to immutable binding), and `锈0308` (type mismatch).

---

## Architecture

```text
                   .xy / .锈 source (UTF-8, optional BOM, full-width punctuation welcome)
                                        │
                                        ▼
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-lexer       UTF-8 scanning · full-width punctuation · Chinese keywords · literals│
└──────────────────────────────────────────────────────────────────────────────────────┘
                                        │  Vec<Token> (Span = UTF-8 byte offsets)
                                        ▼
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-parser      recursive descent (items/stmts/patterns) + Pratt (exprs) + recovery  │
└──────────────────────────────────────────────────────────────────────────────────────┘
                                        │  Program (xiuyu-ast)
                                        ▼
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-hir         multi-pass name resolution · symbol table · builtin prelude          │
└──────────────────────────────────────────────────────────────────────────────────────┘
                                        │  HirProgram + diagnostics
                                        ▼
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-typeck      expected-type propagation · generics · structs/enums/traits · match  │
└──────────────────────────────────────────────────────────────────────────────────────┘
                                        │  TypeckOutput (expr_types / var_types / diagnostics)
                                        ▼
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-borrowck    moves · mutability · borrow conflicts · NLL lifetimes · dangling refs│
└──────────────────────────────────────────────────────────────────────────────────────┘
                                        │  checked Program + TypeckOutput
              ┌─────────────────────────┼─────────────────────────┐
              ▼                         ▼                         ▼
┌───────────────────────┐ ┌───────────────────────┐ ┌─────────────────────────────┐
│ xiuyu-mir             │ │ codegen / c_backend   │ │ codegen / rust_backend      │
│ MIR dump + interpreter│ │ C99 → gcc → native exe│ │ Rust → rustc → native exe   │
│ default for `run`     │ │ default for `build`   │ │ `--backend rust`            │
└───────────────────────┘ └───────────────────────┘ └──────────────┬──────────────┘
                                                                   │
                                                     ┌─────────────▼─────────────┐
                                                     │ rs_to_xy  .rs ↔ .xy       │
                                                     └───────────────────────────┘

Cross-cutting: xiuyu-span (diagnostics + CJK alignment) · xiuyu-fmt (formatter) · xiuyu-cli (xiuyu + huocang) · xiuyu-lsp (LSP + VS Code)
```

See [`docs/架构设计.md`](docs/架构设计.md) for the full architecture write-up (in Chinese).

---

## Highlights

- **🈶 Full-width punctuation tolerance**: type `；，：（）【】「」！？。` and `“full-width strings”` straight from a Chinese IME. The lexer normalizes them — no input-method switching required. [Demo](examples/全角标点容错.xy)
- **⚙️ Three execution engines**:
  - `MIR interpreter` (default for `xiuyu run`) — millisecond startup, no external toolchain;
  - `C99 backend` — standalone C99 with an inline runtime, compiled with GCC, **no `rustc` required**;
  - `Rust backend` — transpiles to clean Rust and compiles with `rustc`.
- **🛡️ Real NLL borrow checker**: move semantics, `.clone()`, `&`, `&mut`, all with Chinese diagnostics (`锈0382`, `锈0384`, `锈0499`, `锈0502`, `锈0505`, `锈0506`, `锈0596`, `锈0597`).
- **🧮 Type system**: `整8/16/32/64/长` (`i8..i64/isize`), `无8/16/32/64/长` (`u8..u64/usize`), `浮32/64` (`f32/f64`), `布尔` (`bool`), `字符` (`char`), `字串` (`String`), `串片` (`str`), `向量<T>` (`Vec<T>`), `箱<T>` (`Box<T>`), `选项<T>` (`Option<T>`), `结果<T, E>` (`Result<T, E>`), tuples, arrays, slices, references, function pointers; structs, enums, traits, `impl`, generics, `where`.
- **📦 `huocang` package manager**: `huocang new/run/build/check/test`, a hand-parsed `货仓.toml`, and automatic discovery of `测试_*` / `test_*` functions for the MIR test runner.
- **🔄 Bidirectional `.rs ↔ .xy` transpilation**: lexer-safe scanning that never touches string literals or comments.
- **🎨 Formatter & REPL**: idempotent 4-space formatter that normalizes full-width punctuation to half-width; interactive Chinese REPL (`锈语> `).
- **🧠 LSP + VS Code extension**: zero-dependency JSON-RPC 2.0 server with live diagnostics, completion, hover, and formatting; TextMate grammar in `editors/vscode/`.
- **🪶 Zero external dependencies**: no proc macros, no `serde`, no `clap`, no `regex` — even the JSON parser is hand-written.

---

## A taste of Xiuyu

### Hello, world (struct + method + range loop)

```rust
公开 结构 问候者 {
    名字: 字串,
    次数: 整64,
}

实现 问候者 {
    函数 新建(名字: 字串, 次数: 整64) -> 本型 {
        问候者 { 名字, 次数 }
    }

    函数 问候(&自身) {
        对于 序号 在 1..=自身.次数 {
            打印行!("第 {} 声问候：你好，世界！—— 来自 {}", 序号, 自身.名字);
        }
    }
}

公开 函数 主() {
    让 使者 = 问候者::新建(字串::从("锈语"), 3);
    使者.问候();
}
```

```text
第 1 声问候：你好，世界！—— 来自 锈语
第 2 声问候：你好，世界！—— 来自 锈语
第 3 声问候：你好，世界！—— 来自 锈语
```

### Full-width punctuation from a Chinese IME

```rust
公开 函数 主（）「
    让 数字们 = 【1， 2， 3， 4， 5】；
    让 可变 总和 = 0；
    对于 数字 在 数字们「
        总和 += 数字；
    」
    打印行！（“全角标点照常运行：1 + 2 + 3 + 4 + 5 = {}”，总和）；
    断言相等！（总和， 15）；
」
```

```text
全角标点照常运行：1 + 2 + 3 + 4 + 5 = 15
```

### All runnable examples

| File | What it shows |
|---|---|
| [`你好世界.xy`](examples/你好世界.xy) | Struct `问候者`, `impl` methods, `for 序号 in 1..=self.次数`, `打印行!` |
| [`斐波那契.xy`](examples/斐波那契.xy) | Recursive and iterative Fibonacci, `断言相等!(fib(10), 55)` |
| [`所有权与借用.xy`](examples/所有权与借用.xy) | Moves, `.clone()`, `&`, `&mut`, and non-lexical lifetimes |
| [`枚举与模式匹配.xy`](examples/枚举与模式匹配.xy) | Enum `形状` (`圆`/`矩形`/`正方形`), `match` area, built-in `选项` (`有`/`无`) |
| [`特质与多态.xy`](examples/特质与多态.xy) | Trait `可描述` implemented for `猫` and `狗`, generic `介绍<T: 可描述>` |
| [`冒泡排序.xy`](examples/冒泡排序.xy) | `向量![...]` and `&mut` in-place bubble sort of Chinese names |
| [`全角标点容错.xy`](examples/全角标点容错.xy) | Full-width `；，：（）「」“”：：【】！。` pass straight through |
| [`九九乘法表.xy`](examples/九九乘法表.xy) | Nested `for` loops printing the classic 9×9 table |
| `errors/移动后使用.xy` | Triggers `锈0382` (use after move) |
| `errors/借用冲突.xy` | Triggers `锈0502` (borrow conflict) |
| `errors/修改不可变变量.xy` | Triggers `锈0384` (assign to immutable) |
| `errors/类型不匹配.xy` | Triggers `锈0308` (type mismatch) |

---

## Quick start

### Requirements

- Stable Rust toolchain (`cargo` / `rustc`, edition 2021, 1.75+ recommended) — the **only** requirement to build the compiler itself;
- Optional: GCC for the C99 backend; `rustc` for the Rust backend (usually already installed);
- The default MIR backend and the entire frontend need nothing else.

### Build

```bash
git clone https://github.com/shuiyue-cmyk/xiuyu.git
cd xiuyu
cargo build --release
```

On Windows, add `.exe` to the binaries below (`.\target\release\xiuyu.exe`). You can also use `cargo run --release -p xiuyu-cli -- ...`.

### Run the examples

```bash
./target/release/xiuyu run examples/你好世界.xy
./target/release/xiuyu run examples/斐波那契.xy
./target/release/xiuyu run examples/所有权与借用.xy
./target/release/xiuyu run examples/全角标点容错.xy
./target/release/xiuyu run examples/特质与多态.xy
./target/release/xiuyu run examples/冒泡排序.xy
./target/release/xiuyu run examples/枚举与模式匹配.xy
./target/release/xiuyu run examples/九九乘法表.xy
```

Every subcommand has both Chinese and English spellings (`xiuyu run`, `xiuyu build`, `xiuyu check`, `xiuyu transpile`, `xiuyu fmt`, `xiuyu repl`, ...).

### Compile to a native executable

```bash
# Default: C99 backend + GCC (standalone native binary, no rustc involved)
./target/release/xiuyu build examples/冒泡排序.xy -o bubble_sort
./bubble_sort

# Rust backend + rustc
./target/release/xiuyu build examples/你好世界.xy --backend rust -o hello
./hello

# Inspect generated code / MIR summary
./target/release/xiuyu build examples/你好世界.xy --emit-c
./target/release/xiuyu check examples/冒泡排序.xy --mir
```

### See the borrow checker in action

```bash
./target/release/xiuyu run examples/errors/移动后使用.xy        # 锈0382
./target/release/xiuyu run examples/errors/借用冲突.xy          # 锈0502
./target/release/xiuyu run examples/errors/修改不可变变量.xy    # 锈0384
./target/release/xiuyu run examples/errors/类型不匹配.xy        # 锈0308
```

### Try `huocang` (货仓, the package manager)

```bash
./target/release/huocang new my-first-xiuyu-project
cd my-first-xiuyu-project
../target/release/huocang run
../target/release/huocang check
../target/release/huocang test
../target/release/huocang build
```

`huocang new` scaffolds `货仓.toml`, `源码/主.xy` (a small struct + method demo), and `.gitignore`. `huocang test` discovers every parameterless `测试_*` / `test_*` function and runs it on the MIR interpreter, printing a Rust-style test report.

### More fun

```bash
./target/release/xiuyu fmt examples/全角标点容错.xy            # watch full-width turn half-width
./target/release/xiuyu fmt examples/所有权与借用.xy --write    # format in place
./target/release/xiuyu transpile examples/你好世界.xy --to rust
./target/release/xiuyu transpile your_file.rs --to xiuyu
./target/release/xiuyu repl                                    # 锈语> 1 + 1
./target/release/xiuyu --help
```

---

## Keyword cheat sheet

36 keywords, all from `SPEC.md`:

| Xiuyu | Rust | Xiuyu | Rust | Xiuyu | Rust |
|---|---|---|---|---|---|
| `函数` | `fn` | `让` | `let` | `可变` | `mut` |
| `常量` | `const` | `静态` | `static` | `结构` | `struct` |
| `枚举` | `enum` | `特质` | `trait` | `实现` | `impl` |
| `为` | `for` (trait impl) | `类型` | `type` | `模块` | `mod` |
| `使用` | `use` | `作为` | `as` | `公开` | `pub` |
| `如果` | `if` | `否则` | `else` | `匹配` | `match` |
| `循环` | `loop` | `当` | `while` | `对于` | `for` |
| `在` | `in` | `返回` | `return` | `跳出` | `break` |
| `继续` | `continue` | `真` | `true` | `假` | `false` |
| `自身` | `self` | `本型` | `Self` | `不安全` | `unsafe` |
| `异步` | `async` | `等待` | `await` | `其中` | `where` |
| `移动` | `move` | `引用` | `ref` | `空` | `()` |

- **Built-in types**: `整8/16/32/64/长` (`i8..i64/isize`), `无8/16/32/64/长` (`u8..u64/usize`), `浮32/64` (`f32/f64`), `布尔`, `字符`, `空`, `字串`, `串片`, `向量<T>`, `箱<T>`, `选项<T>`, `结果<T, E>`.
- **Built-in macros**: `打印!` (`print!`), `打印行!` (`println!`), `格式化!` (`format!`), `向量![...]` (`vec![...]`), `断言!` (`assert!`), `断言相等!` (`assert_eq!`), `恐慌!` (`panic!`).
- The full grammar reference (in Simplified Chinese) lives in [`docs/语法手册.md`](docs/语法手册.md).

---

## 12 crates, 0 external dependencies

| Crate | Responsibility |
|---|---|
| `xiuyu-span` | `Span` (UTF-8 byte offsets), `SourceMap`, `Diagnostic`, ANSI + CJK-aware renderer |
| `xiuyu-lexer` | Lexer: full-width punctuation, Chinese keywords, literals, nested comments, lifetimes |
| `xiuyu-ast` | Locked AST contract |
| `xiuyu-parser` | Recursive descent + Pratt parser with error recovery |
| `xiuyu-hir` | Type representation, multi-pass name resolution, builtin prelude |
| `xiuyu-typeck` | Type checking, generic inference, match exhaustiveness |
| `xiuyu-borrowck` | Ownership, borrows, NLL lifetimes |
| `xiuyu-mir` | MIR dump + AST interpreter |
| `xiuyu-codegen` | C99 backend, Rust backend, `.rs → .xy` reverse transpiler |
| `xiuyu-fmt` | Idempotent formatter |
| `xiuyu-cli` | `xiuyu` CLI + `huocang` package manager |
| `xiuyu-lsp` | Zero-dependency JSON-RPC 2.0 language server (+ `editors/vscode/`) |

---

## Development & CI

```bash
cargo test --workspace                       # full workspace unit tests
cargo clippy --workspace -- -D warnings      # zero warnings
cargo build -p xiuyu-cli --bin xiuyu --bin huocang
```

CI (`.github/workflows/ci.yml`) runs the three commands above on both `ubuntu-latest` and `windows-latest`.

---

## Honest limitations, with a grin

Yes, this project was born in a year when anyone can make an LLM write a "new language". We chose to spend our tokens on **actually building the compiler** — 8 DeepSeek Agent Swarm workers in parallel waves: contract lock-in → frontend quartet → codegen / CLI / formatter / LSP / examples & docs. It is not perfect:

- **Async is syntactic sugar**: `异步 函数` and `等待` parse and run (the interpreter evaluates `await` synchronously); there is no async runtime—after all, we have zero dependencies and cannot `cargo add tokio`.
- **No `dyn Trait` objects**: polymorphism is static (generics + trait impls); traits describe interfaces and populate method tables.
- **Modules are very v0.1**: a flat single-file namespace; `使用` (`use`) parses but cross-file resolution is not wired up yet.
- **The borrow checker is a last-use NLL pre-pass**, not Rust's full MIR dataflow borrow checker; cross-function lifetime annotations are out of scope.
- **C99 / Rust backend coverage** targets the core feature set in `SPEC.md`; the MIR interpreter is the reference implementation for the full language.

But make no mistake: **frontend, type checker, borrow checker, MIR interpreter, both backends, LSP, VS Code extension, package manager, bidirectional transpiler, formatter, and REPL are all real.** Zero dependencies, zero excuses, zero crates.io packages harmed in the making of this release.

If this reminds you of a late night in 2026 — Rattle and Blood trending on Hacker News while all you wanted was to write bubble sort with Chinese variable names and have the compiler tell you *"buddy, that value was moved"* — welcome to Xiuyu.

---

## License

[GNU AGPL-3.0](LICENSE) © 2026 Crino · Built with 🦀 and a DeepSeek Agent Swarm. (Strong copyleft: modifications, redistribution, and network-service deployment must remain open source under AGPL-3.0.)

[简体中文 README](README.md) · [语法手册 (Chinese grammar reference)](docs/语法手册.md) · [架构设计 (Chinese architecture notes)](docs/架构设计.md)
