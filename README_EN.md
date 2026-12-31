<div align="center">

# Xiuyu (锈语)

**A statically typed systems programming language with Simplified Chinese syntax**

[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-brightgreen)](Cargo.toml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-red.svg)](LICENSE)
[![CI](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml/badge.svg)](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml)

[简体中文](README.md) | English · [Grammar Manual (zh-CN)](docs/语法手册.md) · [Architecture (zh-CN)](docs/架构设计.md) · [Examples](examples/)

</div>

---

## Overview

**Xiuyu (锈语)** is a Rust-inspired, statically typed systems programming language designed around Simplified Chinese syntax (`.xy` / `.锈`).

Built as a **12-crate workspace with zero external crates.io dependencies (pure Rust `std`)**, Xiuyu implements a complete, self-contained compiler pipeline and developer toolchain:

- Dedicated UTF-8 lexer with Simplified Chinese keywords, full-width punctuation normalization, nested block comments, raw strings, and lifetimes
- Recursive-descent and Pratt expression parser with error recovery
- Multi-pass name resolution, static type checker, generic inference, and `match` exhaustiveness checking
- Ownership and Non-Lexical Lifetimes (NLL) borrow checker
- Mid-level intermediate representation (MIR) and built-in interpreter
- **Dual native codegen backends**: a standalone C99 backend (compiled via GCC without `rustc`) and a Rust transpilation backend (compiled via `rustc`), plus bidirectional `.rs ↔ .xy` transpilation
- Integrated tooling: `xiuyu` CLI, `huocang` package manager, idempotent formatter, interactive REPL, zero-dependency JSON-RPC 2.0 LSP server, and VS Code extension

---

## Three-stage bootstrap

The [`xiuyuc` compiler](bootstrap/主.xy) is written in Xiuyu and compiles its own Xiuyu sources. Route A verifies a **fixed point in the generated C source**. Run this from the repository root with stable Rust, Python 3.9 or newer, and a C99-capable GCC.

```bash
python scripts/verify_bootstrap.py
```

| Stage | Compiler for `bootstrap/主.xy` and its modules | Output |
|---|---|---|
| 0 → 1 | The Rust implementation of `xiuyu` uses its C backend and GCC | `stage1` |
| 1 → 2 | `stage1` parses, checks and emits C, then invokes GCC | `stage2.c` and `stage2` |
| 2 → 3 | `stage2` compiles the same sources again | `stage3.c` |

The [verification script](scripts/verify_bootstrap.py) keeps the artifacts in `target/bootstrap/` (executables have an `.exe` suffix on Windows). It compares both C files byte for byte and prints their SHA-256 digests. It also checks all eight examples against the Stage 0 interpreter's stdout, verifies Chinese diagnostics, recompiles a changed module and exercises file I/O and process arguments.

Stages 1 and 2 implement a self-hosting subset with `检查` (check) and `编译` (compile). Run them from the repository root so they can read the shared [C runtime](crates/xiuyu-codegen/src/c_runtime.c). Type, borrow and trait checking are limited. Stage 0 retains the full toolchain, including the formatter, language server, package manager and Rust transpiler.

---

## Benchmarks

Beyond Simplified Chinese syntax and compile-time ownership checks, Xiuyu is architected for **low-latency developer feedback loops**, **compact native artifacts**, and **minimal toolchain footprint**:

<p align="center">
  <img src="docs/assets/benchmark-en.svg" alt="Xiuyu vs Rust Benchmark Comparison" width="900" />
</p>

| Metric | Xiuyu (`v0.1`) | `rustc 1.97.1` | `cargo 1.97.1` | Improvement |
|---|---:|---:|---:|---|
| Static type & borrow check (`冒泡排序.xy`) | **35.9 ms** | 171.2 ms | 565.2 ms | **4.8× vs `rustc` · 15.7× vs `cargo`** |
| Cold edit-to-run feedback loop (MIR engine) | **27.5 ms** | 427.2 ms | 1,489.8 ms | **15.5× vs `rustc` · 54.2× vs `cargo`** |
| Standalone native binary size (C99 `-O2 -s`) | **67.5 KB** | 129.0 KB | 129.0 KB | **47.7% smaller** |
| Compiler distribution footprint (0-dep binary) | **2.9 MB** | 238.7 MB *(with LLVM)* | — | **82.3× smaller** |
| Native compute parity (`fib(38)`, `--backend rust`) | **92.0 ms** | 101.4 ms | — | **Native parity with `rustc -O`** |

**Architectural Drivers**:
1. **Zero-LLVM Frontend & NLL Pre-Pass**: Static checking executes lexing, parsing, type inference, and non-lexical borrow checking without initializing heavyweight backend IR.
2. **MIR Instant Execution Fast Path**: `xiuyu run` and `huocang test` bypass object emission and linking to deliver sub-30 ms iteration loops.
3. **Section-Level Dead-Code Stripping**: The C99 backend compiles with `-ffunction-sections -fdata-sections -Wl,--gc-sections -s` by default to minimize standalone binary size.
4. **Dual-Backend Flexibility**: Use MIR for instant iteration, C99/GCC for compact standalone binaries, or `--backend rust` for full LLVM `-O` native throughput.

> Environment: Windows 11 (AMD64), `rustc 1.97.1`, `GCC 16.2.0`; median of 5–9 runs. Run `python benches/bench.py` to reproduce all measurements locally.

---

## Key Features

- **Static Type System**: Primitive integers (`整8`–`整64`/`整长`, `无8`–`无64`/`无长`), floats (`浮32`/`浮64`), `布尔`, `字符`, `字串`, `串片`, `向量<T>`, `箱<T>`, `选项<T>`, `结果<T, E>`, tuples, arrays, slices, references, function pointers, structs, enums, traits, `impl` blocks, generics, and `where` clauses.
- **Ownership & Borrow Checking**: Compile-time detection of use-after-move (`锈0382`), mutation of immutable bindings (`锈0384`), multiple mutable borrows (`锈0499`), mutable/immutable borrow conflicts (`锈0502`), move or assignment while borrowed (`锈0505` / `锈0506`), mutable borrow of immutable bindings (`锈0596`), and dangling references (`锈0597`).
- **CJK-Aware Chinese Diagnostics**: Rustc-style multi-line diagnostics with structured error codes (`锈0001`–`锈0599`), secondary labels, notes, and actionable suggestions. Terminal underlines compute East Asian display widths so carets align accurately under CJK identifiers.
- **Full-Width Punctuation Tolerance**: Common full-width punctuation (`；，：（）【】「」｛｝！？。`) and full-width string quotes (`“...”`) are normalized automatically during lexing.
- **Three Execution Backends**:
  - **MIR Interpreter** (default for `xiuyu run`): fast execution with no external toolchain required;
  - **C99 Native Backend** (default for `xiuyu build`): emits self-contained C99 with ASCII-safe identifier mangling and an inline runtime, compiled to native binaries via GCC;
  - **Rust Backend** (`--backend rust`): emits idiomatic Rust source compiled via `rustc`, complemented by a lexer-safe `.rs → .xy` reverse transpiler.
- **Tooling Ecosystem**: `huocang` project scaffolding and test runner, idempotent formatter (`xiuyu fmt`), interactive REPL (`xiuyu repl`), stdio LSP server (`xiuyu-lsp`), and VS Code TextMate grammar (`editors/vscode/`).

---

## Diagnostics

Examples of compile-time diagnostics produced by `xiuyu check` (ANSI colors enabled by default; disable with `--no-color`):

```bash
$ xiuyu check examples/errors/移动后使用.xy --no-color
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

```bash
$ xiuyu check examples/errors/类型不匹配.xy --no-color
```

```text
错误[锈0308]: 类型不匹配：期望 `整64`，实际找到 `字串`
  --> examples/errors/类型不匹配.xy:10:10
    |
 10 |     年龄 = 字串::从("二十五");
    |     ---- 赋值目标类型为 `整64`
    |            ^^^^^^^^^^^^^^^^^^ 赋值给 `整64` 类型的左侧，但右侧实际为 `字串`
    |
    = 提示: 赋值表达式的右侧类型必须与左侧目标的类型一致
    = 建议: 请修改右侧表达式，或调整目标变量的声明类型
错误：由于上述 1 个错误，编译中止
```

Four sample error cases are included in [`examples/errors/`](examples/errors/):

| File | Code | Checked Condition |
|---|---|---|
| [`examples/errors/移动后使用.xy`](examples/errors/移动后使用.xy) | `锈0382` | Use of a moved non-`Copy` value |
| [`examples/errors/借用冲突.xy`](examples/errors/借用冲突.xy) | `锈0502` | Mutable borrow while an immutable borrow is active |
| [`examples/errors/修改不可变变量.xy`](examples/errors/修改不可变变量.xy) | `锈0384` | Reassignment to an immutable binding |
| [`examples/errors/类型不匹配.xy`](examples/errors/类型不匹配.xy) | `锈0308` | Incompatible assignment types |

---

## Compiler Architecture

```text
                   .xy / .锈 source (UTF-8, BOM & full-width punctuation supported)
                                          │
                                          ▼
┌────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-lexer       UTF-8 scanning · full-width normalization · keywords & literals  │
└────────────────────────────────────────────────────────────────────────────────────┘
                                          │  Vec<Token> (UTF-8 byte spans)
                                          ▼
┌────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-parser      recursive descent (items/stmts/patterns) + Pratt + recovery      │
└────────────────────────────────────────────────────────────────────────────────────┘
                                          │  Program (xiuyu-ast)
                                          ▼
┌────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-hir         multi-pass name resolution · symbol tables · builtin prelude     │
└────────────────────────────────────────────────────────────────────────────────────┘
                                          │  HirProgram
                                          ▼
┌────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-typeck      bidirectional type checking · generics · traits · exhaustiveness │
└────────────────────────────────────────────────────────────────────────────────────┘
                                          │  TypeckOutput
                                          ▼
┌────────────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-borrowck    moves · mutability · borrow conflicts · NLL · dangling refs      │
└────────────────────────────────────────────────────────────────────────────────────┘
                                          │
             ┌────────────────────────────┼────────────────────────────┐
             ▼                            ▼                            ▼
┌────────────────────────┐   ┌────────────────────────┐   ┌──────────────────────────┐
│ xiuyu-mir              │   │ codegen / c_backend    │   │ codegen / rust_backend   │
│ MIR dump & interpreter │   │ C99 → GCC → native exe │   │ Rust → rustc → native exe│
│ (default for `run`)    │   │ (default for `build`)  │   │ (`--backend rust`)       │
└────────────────────────┘   └────────────────────────┘   └────────────┬─────────────┘
                                                                       │
                                                          ┌────────────▼─────────────┐
                                                          │ rs_to_xy (.rs ↔ .xy)     │
                                                          └──────────────────────────┘

Shared & Tooling: xiuyu-span · xiuyu-fmt · xiuyu-cli (xiuyu / huocang) · xiuyu-lsp · editors/vscode
```

### Workspace Layout (12 Crates, 0 External Dependencies)

| Crate | Responsibility |
|---|---|
| [`xiuyu-span`](crates/xiuyu-span) | UTF-8 byte `Span`, `SourceMap`, `Diagnostic`, and CJK-aligned ANSI renderer |
| [`xiuyu-lexer`](crates/xiuyu-lexer) | Lexer for Chinese keywords, full-width punctuation, literals, nested comments, lifetimes |
| [`xiuyu-ast`](crates/xiuyu-ast) | Core Abstract Syntax Tree definitions |
| [`xiuyu-parser`](crates/xiuyu-parser) | Recursive-descent and Pratt parser with error recovery |
| [`xiuyu-hir`](crates/xiuyu-hir) | Type representation, multi-pass name resolution, and builtin prelude |
| [`xiuyu-typeck`](crates/xiuyu-typeck) | Type checking, generic inference, method resolution, and match exhaustiveness |
| [`xiuyu-borrowck`](crates/xiuyu-borrowck) | Ownership moves, mutability checks, borrow conflicts, and NLL lifetimes |
| [`xiuyu-mir`](crates/xiuyu-mir) | MIR text dump and built-in interpreter |
| [`xiuyu-codegen`](crates/xiuyu-codegen) | C99 native backend, Rust backend, and `.rs → .xy` transpiler |
| [`xiuyu-fmt`](crates/xiuyu-fmt) | Idempotent source formatter |
| [`xiuyu-cli`](crates/xiuyu-cli) | `xiuyu` compiler CLI and `huocang` package manager binaries |
| [`xiuyu-lsp`](crates/xiuyu-lsp) | Zero-dependency JSON-RPC 2.0 language server (with [`editors/vscode`](editors/vscode)) |

---

## Language Examples

### Structs, Methods, and Range Loops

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

### Enums and Pattern Matching

```rust
枚举 形状 {
    圆(浮64),
    矩形(浮64, 浮64),
    正方形(浮64),
}

函数 面积(图形: 形状) -> 浮64 {
    匹配 图形 {
        形状::圆(半径) => 3.14159 * 半径 * 半径,
        形状::矩形(宽, 高) => 宽 * 高,
        形状::正方形(边长) => 边长 * 边长,
    }
}
```

### Included Examples

| File | Demonstrates |
|---|---|
| [`examples/你好世界.xy`](examples/你好世界.xy) | Structs, associated functions, methods, and inclusive ranges |
| [`examples/斐波那契.xy`](examples/斐波那契.xy) | Recursive and iterative Fibonacci with `断言相等!` |
| [`examples/所有权与借用.xy`](examples/所有权与借用.xy) | Moves, `.克隆()`, immutable/mutable borrows, and NLL |
| [`examples/枚举与模式匹配.xy`](examples/枚举与模式匹配.xy) | Algebraic data types and built-in `选项<T>` matching |
| [`examples/特质与多态.xy`](examples/特质与多态.xy) | Trait definitions, implementations, and generic bounds |
| [`examples/冒泡排序.xy`](examples/冒泡排序.xy) | In-place bubble sort on `向量<T>` via `&可变` |
| [`examples/全角标点容错.xy`](examples/全角标点容错.xy) | Full-width punctuation and string quote normalization |
| [`examples/九九乘法表.xy`](examples/九九乘法表.xy) | Nested loops and formatted output |

---

## Quick Start

### Prerequisites

- **Required**: Stable Rust toolchain (Edition 2021, 1.75+ recommended) to build the compiler workspace.
- **Optional**: GCC (for the C99 native backend) and `rustc` (for the Rust backend). Running programs with the default MIR interpreter and frontend checks requires no additional tools.

### Build

```bash
git clone https://github.com/shuiyue-cmyk/xiuyu.git
cd xiuyu
cargo build --release
```

Binaries (`xiuyu`, `huocang`, `xiuyu-lsp`, with `.exe` on Windows) are placed in `target/release/`.

### Common Commands

All subcommands accept both English and Simplified Chinese spellings (e.g., `run`/`运行`, `build`/`编译`, `check`/`检查`).

```bash
# Execute with the default MIR interpreter
./target/release/xiuyu run examples/你好世界.xy

# Compile to a standalone native binary via C99 + GCC (default)
./target/release/xiuyu build examples/冒泡排序.xy -o bubble_sort
./bubble_sort

# Compile via the Rust backend + rustc
./target/release/xiuyu build examples/你好世界.xy --backend rust -o hello
./hello

# Run frontend parsing, type checking, and borrow checking
./target/release/xiuyu check examples/所有权与借用.xy
./target/release/xiuyu check examples/冒泡排序.xy --mir

# Format and bidirectionally transpile
./target/release/xiuyu fmt examples/全角标点容错.xy
./target/release/xiuyu transpile examples/你好世界.xy --to rust
./target/release/xiuyu transpile main.rs --to xiuyu

# Launch interactive REPL
./target/release/xiuyu repl
```

### Package Manager (`huocang`)

```bash
./target/release/huocang new demo-project
cd demo-project
../target/release/huocang check
../target/release/huocang run
../target/release/huocang test
../target/release/huocang build
```

`huocang new` creates `货仓.toml`, `源码/主.xy`, and `.gitignore`. `huocang test` discovers and runs all parameterless `测试_*` / `test_*` functions via the MIR interpreter.

---

## Keyword Reference

| Xiuyu | Rust | Xiuyu | Rust | Xiuyu | Rust |
|---|---|---|---|---|---|
| `函数` | `fn` | `让` | `let` | `可变` | `mut` |
| `常量` | `const` | `静态` | `static` | `结构` | `struct` |
| `枚举` | `enum` | `特质` | `trait` | `实现` | `impl` |
| `为` | `for` (impl) | `类型` | `type` | `模块` | `mod` |
| `使用` | `use` | `作为` | `as` | `公开` | `pub` |
| `如果` | `if` | `否则` | `else` | `匹配` | `match` |
| `循环` | `loop` | `当` | `while` | `对于` | `for` (loop) |
| `在` | `in` | `返回` | `return` | `跳出` | `break` |
| `继续` | `continue` | `真` | `true` | `假` | `false` |
| `自身` | `self` | `本型` | `Self` | `不安全` | `unsafe` |
| `异步` | `async` | `等待` | `await` | `其中` | `where` |
| `移动` | `move` | `引用` | `ref` | `空` | `()` |

- **Built-in Types**: `整8/16/32/64/长` (`整数` aliases `整64`), `无8/16/32/64/长`, `浮32/64` (`浮点` aliases `浮64`), `布尔`, `字符`, `空`, `字串`, `串片`, `向量<T>`, `箱<T>`, `选项<T>`, `结果<T, E>`.
- **Built-in Macros**: `打印!`, `打印行!`, `格式化!`, `向量![...]`, `断言!`, `断言相等!`, `恐慌!`.

For the full grammar, operator precedence, standard methods, and diagnostic index, see [`docs/语法手册.md`](docs/语法手册.md) (in Simplified Chinese).

---

## Current Status & Known Limitations

Xiuyu is currently at `v0.1.0` (early experimental release):

- **Async Runtime**: `异步` and `等待` are parsed and type-checked, and evaluated synchronously in the interpreter; a dedicated async executor is not yet implemented.
- **Dynamic Dispatch**: Polymorphism currently relies on generics and static dispatch; `dyn` trait objects are not yet supported.
- **Multi-file modules** load a sibling `名称.xy` for each top-level `模块 名称;` into a shared scope. Package dependency resolution remains planned.
- **Borrow Checker Scope**: Uses a last-use NLL pre-pass model; full cross-function explicit lifetime constraint solving is not yet implemented.
- **Backend Coverage**: The MIR interpreter serves as the reference execution engine; C99 and Rust codegen backends target the core language subset defined in `SPEC.md`.

---

## Development & Testing

```bash
# Run the full workspace unit test suite (12 crates)
cargo test --workspace

# Run Clippy with warnings denied
cargo clippy --workspace -- -D warnings

# Build CLI tools and language server
cargo build -p xiuyu-cli --bin xiuyu --bin huocang
cargo build -p xiuyu-lsp --bin xiuyu-lsp
```

Continuous integration ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) runs all tests, Clippy checks, and builds on both `ubuntu-latest` and `windows-latest`.

---

## License

This project is licensed under the **[GNU Affero General Public License v3.0 (AGPL-3.0-or-later)](LICENSE)**.

Any modification, redistribution, or network-service deployment based on this software must remain open source under the terms of AGPL-3.0. See [LICENSE](LICENSE) for the full text.
