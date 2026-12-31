# Xiuyu (锈语)

[![CI](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml/badge.svg)](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml)
[![AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

[简体中文](README.md) · English · [Examples](examples/) · [Bootstrap](#compiling-xiuyu-with-xiuyu) · [Language guide](docs/语法手册.md) · [Architecture](docs/架构设计.md)

Xiuyu is a statically typed language inspired by Rust. It uses Simplified Chinese keywords, accepts punctuation from Chinese input methods, and explains ownership errors in Chinese. A diagnostic can show both where a value moved and where the program tried to use it again.

> **Experimental · v0.1.0**
>
> The syntax and tools are evolving. The borrow checker catches common ownership errors but has limited support for partial moves and lifetimes across functions.

```
函数 问候（名字：&字串）「
    打印行！（“你好，{}！”，名字）；
」

公开 函数 主（）「
    让 名字 = 字串：：从（“锈语”）；
    问候（&名字）；
    打印行！（“名字有 {} 个字。”，名字。长度（））；
」
```

```text
你好，锈语！
名字有 2 个字。
```

The program prints “Hello, Xiuyu!” and reports that the name contains two characters. The function `问候` (greet) borrows a string with `&字串` (`&String`), so `主` (main) can still use the name after the call. Both `名字。长度（）` and `名字.长度()` return its length.

## Get started

Install [stable Rust](https://www.rust-lang.org/tools/install) and build from source. The Rust workspace has no third-party crate dependencies.

```sh
git clone https://github.com/shuiyue-cmyk/xiuyu.git
cd xiuyu
cargo build --release
```

Run an example with the built-in interpreter or check a program without running it. Neither command requires GCC.

```sh
./target/release/xiuyu run examples/你好世界.xy
./target/release/xiuyu check examples/所有权与借用.xy
```

To try the program above, save it as `问候.xy` in UTF-8 and run `./target/release/xiuyu run 问候.xy`. Executables have an `.exe` suffix on Windows. Xiuyu accepts both `.xy` and `.锈` source files.

## What happens if you move the string?

Remove both `&` symbols from the greeting program. The function now takes ownership of the string on line 7. Run `./target/release/xiuyu check 问候.xy` to see why the call to `长度` (length) on line 8 fails.

```text
错误[锈0382]: 使用了已被移动的值 `名字`
  --> 问候.xy:8:23
   |
 7 |     问候（名字）；
   |           ---- 值在此处被移动
 8 |     打印行！（“名字有 {} 个字。”，名字。长度（））；
   |                                   ^^^^ 值在此处被使用，但其所有权已经转移
   |
   = 建议: 如果需要保留所有权，请考虑传递引用 `&名字` 或调用 `.克隆()`
```

The compiler suggests borrowing the name or cloning it. Keep the original borrow for read-only access. If the function needs its own copy, use a `字串` parameter and call `问候(名字.克隆())`.

## Examples

| Try this | Source |
|---|---|
| Write structs and methods with Chinese punctuation | [Full-width punctuation](examples/全角标点容错.xy) |
| Sort Chinese names in place with a mutable borrow | [Bubble sort](examples/冒泡排序.xy) |
| Match shape variants to calculate their areas | [Enums and pattern matching](examples/枚举与模式匹配.xy) |
| Implement the same trait for cats and dogs | [Traits and polymorphism](examples/特质与多态.xy) |
| Trigger a conflict between shared and mutable borrows | [Conflicting borrows](examples/errors/借用冲突.xy) |

To build a standalone executable, the default backend emits C99 and invokes GCC. Use `--backend rust` to emit Rust and compile it with `rustc`. Support for complex generics and traits varies between backends.

```sh
./target/release/xiuyu build examples/冒泡排序.xy -o sort_names
./target/release/xiuyu build examples/斐波那契.xy --backend rust -o fib
```

## Compiling Xiuyu with Xiuyu

The [bootstrap compiler](bootstrap/主.xy) implements the subset of Xiuyu it needs to compile itself. The [lexer](bootstrap/词法.xy) is a good place to start reading the source. It shows how Chinese and ASCII punctuation map to the same tokens.

Run the [verification script](scripts/verify_bootstrap.py) from the repository root with Python 3.9 or newer, Rust, and a C99-capable GCC.

```sh
python scripts/verify_bootstrap.py
```

1. The main compiler, `xiuyu`, is written in Rust. It builds the bootstrap compiler as `stage1`.
2. `stage1` compiles the same Xiuyu sources to `stage2.c` and invokes GCC to build `stage2`.
3. `stage2` compiles those sources again to produce `stage3.c`.

The script compares the two C files byte for byte. [They matched on both Windows and Ubuntu](https://github.com/shuiyue-cmyk/xiuyu/actions/runs/52914805554). The script also compiles and runs eight examples with `stage2`, compares their output with the interpreter, and checks Chinese diagnostics.

The fixed point covers **generated C source**. The bootstrap compiler shares the [C runtime](crates/xiuyu-codegen/src/c_runtime.c) with the main compiler. It supports only `检查` (check) and `编译` (build), with a smaller set of type, borrow and trait checks. See the [bootstrap notes](docs/架构设计.md#8-三阶段自举) in Chinese.

## Repository and tools

| Entry | Contents |
|---|---|
| [Specification](SPEC.md) · [Language guide](docs/语法手册.md) | Keywords, types, built-in methods and error codes, in Chinese |
| [Main compiler](crates/) · [Bootstrap compiler](bootstrap/) | The Rust toolchain for Xiuyu and the self-hosting subset written in Xiuyu |
| [Huocang](crates/xiuyu-cli/src/huocang.rs) | Create a project with `huocang new` and run its tests with `huocang test` |
| [Editor extension](editors/vscode/) · [Language server](crates/xiuyu-lsp/) | Edit Xiuyu programs in Visual Studio Code |
| [Benchmarks](benches/bench.py) | Measure check latency, time to run, and binary size. Interpreted execution and a clean build measure different workflows |

Run the workspace tests and static checks locally with the following commands.

```sh
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

Xiuyu is licensed under [AGPL-3.0-or-later](LICENSE).
