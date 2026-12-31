<div align="center">

# 锈语 (Xiuyu)

**基于简体中文语法的静态类型系统级编程语言**

[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-brightgreen)](Cargo.toml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-red.svg)](LICENSE)
[![CI](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml/badge.svg)](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml)

简体中文 | [English](README_EN.md) · [语法手册](docs/语法手册.md) · [架构设计](docs/架构设计.md) · [示例集](examples/)

</div>

---

## 简介

**锈语 (Xiuyu)** 是一门受 Rust 启发的简体中文静态类型系统级编程语言，源码扩展名为 `.xy` 或 `.锈`。

项目采用 **12 个内部 crate、零外部第三方依赖（纯 Rust `std`）** 的模块化工作区架构，完整实现了从前端分析到多后端执行的独立编译工具链，包括：

- 独立词法分析器（UTF-8 标识符、全角标点容错、嵌套块注释、原始字符串与生命周期）
- 递归下降与 Pratt 表达式语法分析器（支持语法错误恢复）
- 多遍名称解析、类型检查器与模式匹配穷尽性检查
- 基于非词法生命周期（NLL）的所有权与借用检查器
- 中级中间表示（MIR）与内建解释器
- **双原生代码生成后端**：独立 C99 后端（通过 GCC 生成原生可执行文件）与 Rust 转译后端（通过 `rustc` 生成原生可执行文件），并支持 `.rs ↔ .xy` 双向源码转译
- 配套工具链：`xiuyu` 命令行编译器、`huocang`（货仓）包管理器、幂等代码格式化器、交互式 REPL、零依赖 JSON-RPC 2.0 LSP 语言服务器及 VS Code 扩展

---

## 三阶段自举

锈语写的编译器 [`xiuyuc`](bootstrap/主.xy) 可以编译自己的全部锈语源码。路线 A 验证的是 **C 源码不动点**。在仓库根目录运行以下命令，需要稳定版 Rust、Python 3.9 以上和支持 C99 的 GCC。

```bash
python scripts/verify_bootstrap.py
```

| 阶段 | 谁编译 `bootstrap/主.xy` 及其模块 | 产物 |
|---|---|---|
| 0 → 1 | Rust 实现的 `xiuyu` 通过 C 后端调用 GCC | `stage1` |
| 1 → 2 | `stage1` 自行解析、检查和生成 C，再调用 GCC | `stage2.c` 和 `stage2` |
| 2 → 3 | `stage2` 再编译同一套源码 | `stage3.c` |

[验证脚本](scripts/verify_bootstrap.py) 在 `target/bootstrap/` 保留产物（Windows 可执行文件带 `.exe`），逐字节比较两个 C 文件并打印 SHA-256 摘要。它还用第 2 阶段编译运行 8 个示例，与第 0 阶段解释器逐字节对比标准输出，并核验中文诊断、模块修改后重编译、读写文件和进程传参。

这是能自编译的核心子集。第 1、2 阶段共用仓库里的 [C 运行时](crates/xiuyu-codegen/src/c_runtime.c)，请从仓库根目录运行。它们支持 `检查` 和 `编译`，类型、借用与特质检查范围有限。完整工具链、格式化器、语言服务器、货仓和 Rust 转译后端继续由第 0 阶段提供。详见[架构与验证边界](docs/架构设计.md#8-三阶段自举)。

---

## 性能基准

锈语在保持简体中文语法可读性与编译期所有权检查的同时，围绕**开发反馈延迟**、**产物裁剪**与**工具链体量**进行了架构级优化：

<p align="center">
  <img src="docs/assets/benchmark-zh.svg" alt="锈语 (Xiuyu) 与 Rust 性能基准对比图" width="900" />
</p>

| 基准维度 | 锈语 (Xiuyu) | `rustc 1.97.1` | `cargo 1.97.1` | 对比提升 |
|---|---:|---:|---:|---|
| 静态类型与借用检查延迟（`冒泡排序.xy`） | **35.9 ms** | 171.2 ms | 565.2 ms | **4.8× 快于 `rustc` · 15.7× 快于 `cargo`** |
| 冷启动编辑→运行闭环（MIR 即时执行） | **27.5 ms** | 427.2 ms | 1,489.8 ms | **15.5× 快于 `rustc` · 54.2× 快于 `cargo`** |
| 独立原生可执行文件体积（C99 `-O2 -s`） | **67.5 KB** | 129.0 KB | 129.0 KB | **体积缩减 47.7%** |
| 编译器本体分发体积（零依赖单文件） | **2.9 MB** | 238.7 MB *(含 LLVM)* | — | **82.3× 更轻量** |
| 原生计算吞吐（`fib(38)`，`--backend rust`） | **92.0 ms** | 101.4 ms | — | **与原生 `rustc -O` 算力对等** |

**优化机制说明**：
1. **零 LLVM 前端与 NLL 预扫描**：静态检查路径不初始化重型后端 IR，在 40 ms 内完成词法、语法、类型推导与非词法生命周期借用检查。
2. **MIR 即时执行快路径**：开发与单元测试（`xiuyu 运行` / `huocang 测试`）直接由内建 MIR 引擎求值，省去目标文件生成与系统链接开销。
3. **段级死代码回收与符号裁剪**：C99 后端默认启用 `-ffunction-sections -fdata-sections -Wl,--gc-sections -s`，显著压缩独立原生可执行文件体积。
4. **双后端按需切换**：开发阶段享毫秒级反馈，发布阶段可按场景选择轻量 C99/GCC 后端或直通 Rust/LLVM `-O` 全量优化后端。

> 测试环境：Windows 11 (AMD64)，`rustc 1.97.1`，`GCC 16.2.0`，所有耗时取 5–9 次冷/热运行中位数。运行 `python benches/bench.py` 可在本机完整复现以上基准数据。

---

## 核心特性

- **完整静态类型系统**：内置 `整8/16/32/64/长`、`无8/16/32/64/长`、`浮32/64`、`布尔`、`字符`、`字串`、`串片`、`向量<T>`、`箱<T>`、`选项<T>`、`结果<T, E>`、元组、数组、切片、引用与函数指针；支持结构体、枚举、特质、`实现` 块、泛型与 `其中` 约束。
- **静态所有权与借用检查**：编译期检测值移动后使用（`锈0382`）、不可变绑定赋值（`锈0384`）、多重可变借用（`锈0499`）、不可变与可变借用冲突（`锈0502`）、借用期间移动/修改（`锈0505` / `锈0506`）、不可变值可变借用（`锈0596`）以及悬垂引用（`锈0597`）。
- **面向中文的编译器诊断**：提供 Rustc 风格多行上下文报错、错误码索引（`锈0001`–`锈0599`）与修复建议；终端渲染器依据 East Asian 字符显示宽度计算列偏移，确保全角中文字符下的标注精准对齐。
- **全角标点容错**：词法阶段自动规范化中文输入法下的常见全角标点（`；，：（）【】「」｛｝！？。`）与全角双引号字符串（`“...”`），兼顾标准半角与中文书写习惯。
- **三引擎执行与双原生后端**：
  - **MIR 解释器**（`xiuyu 运行` 默认引擎）：无需外部编译器即可快速执行程序与测试；
  - **C99 原生后端**（`xiuyu 编译` 默认引擎）：生成自包含 C99 代码与轻量运行时，对非 ASCII 标识符执行安全编码后调用 GCC 编译，不依赖 `rustc`；
  - **Rust 转译后端**（`--backend rust`）：输出标准 Rust 源码并交由 `rustc` 编译，同时提供词法级 `.rs → .xy` 逆向转译。
- **一体化开发工具链**：包含 `huocang` 项目脚手架与测试运行器、`xiuyu 格式化` 代码格式化工具、`xiuyu 交互` REPL、`xiuyu-lsp` 语言服务器及 `editors/vscode/` 编辑器支持。

---

## 编译器诊断示例

以下为编译器对所有权错误与类型错误输出的实际诊断（终端默认启用 ANSI 彩色输出，可通过 `--no-color` 关闭）：

```bash
$ xiuyu 检查 examples/errors/移动后使用.xy --no-color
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
$ xiuyu 检查 examples/errors/类型不匹配.xy --no-color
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

仓库在 [`examples/errors/`](examples/errors/) 目录中提供了四个典型错误用例，可用于验证前端检查行为：

| 文件 | 错误码 | 检测场景 |
|---|---|---|
| [`examples/errors/移动后使用.xy`](examples/errors/移动后使用.xy) | `锈0382` | 非 `Copy` 类型移动后再次使用 |
| [`examples/errors/借用冲突.xy`](examples/errors/借用冲突.xy) | `锈0502` | 不可变借用有效期内发起可变借用 |
| [`examples/errors/修改不可变变量.xy`](examples/errors/修改不可变变量.xy) | `锈0384` | 对未声明 `可变` 的变量重新赋值 |
| [`examples/errors/类型不匹配.xy`](examples/errors/类型不匹配.xy) | `锈0308` | 赋值语句左右两侧类型不兼容 |

---

## 编译器架构

```text
                      .xy / .锈 源码（UTF-8，支持 BOM 与全角标点）
                                       │
                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-lexer       UTF-8 词法扫描 · 全角标点规范化 · 关键字与字面量解析         │
└─────────────────────────────────────────────────────────────────────────────┘
                                       │  Vec<Token>（UTF-8 字节 Span）
                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-parser      递归下降（项/语句/模式） + Pratt（表达式） + 错误恢复         │
└─────────────────────────────────────────────────────────────────────────────┘
                                       │  Program (xiuyu-ast)
                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-hir         多遍名称解析 · 符号表构建 · 内建类型与方法前奏注册            │
└─────────────────────────────────────────────────────────────────────────────┘
                                       │  HirProgram
                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-typeck      双向类型推导 · 泛型代换 · 结构/枚举/特质检查 · 匹配穷尽性检查  │
└─────────────────────────────────────────────────────────────────────────────┘
                                       │  TypeckOutput
                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ xiuyu-borrowck    所有权移动追踪 · 可变性检查 · 借用冲突 · NLL · 悬垂引用检查    │
└─────────────────────────────────────────────────────────────────────────────┘
                                       │
             ┌─────────────────────────┼─────────────────────────┐
             ▼                         ▼                         ▼
┌─────────────────────┐   ┌─────────────────────┐   ┌─────────────────────────┐
│ xiuyu-mir           │   │ codegen / c_backend │   │ codegen / rust_backend  │
│ MIR 降级与解释执行    │   │ C99 → GCC → 原生程序  │   │ Rust → rustc → 原生程序  │
│ (`运行` 默认引擎)    │   │ (`编译` 默认引擎)    │   │ (`--backend rust`)      │
└─────────────────────┘   └─────────────────────┘   └────────────┬────────────┘
                                                                 │
                                                    ┌────────────▼────────────┐
                                                    │ rs_to_xy (.rs ↔ .xy)    │
                                                    └─────────────────────────┘

基础设施与工具链：xiuyu-span · xiuyu-fmt · xiuyu-cli (xiuyu / huocang) · xiuyu-lsp · editors/vscode
```

### 工作区结构（12 Crates，0 外部依赖）

| Crate | 职责说明 |
|---|---|
| [`xiuyu-span`](crates/xiuyu-span) | 源码位置 `Span`、`SourceMap`、`Diagnostic` 模型及 CJK 宽字符对齐渲染器 |
| [`xiuyu-lexer`](crates/xiuyu-lexer) | 词法分析器：全角标点规范化、中文关键字、字面量、嵌套注释与生命周期 |
| [`xiuyu-ast`](crates/xiuyu-ast) | 抽象语法树（AST）核心数据结构定义 |
| [`xiuyu-parser`](crates/xiuyu-parser) | 递归下降与 Pratt 语法分析器及错误恢复机制 |
| [`xiuyu-hir`](crates/xiuyu-hir) | 类型表示、多遍名称解析与内建前奏符号注册 |
| [`xiuyu-typeck`](crates/xiuyu-typeck) | 静态类型检查、泛型推导、方法分派验证与模式穷尽性检查 |
| [`xiuyu-borrowck`](crates/xiuyu-borrowck) | 所有权移动、可变性校验、借用冲突分析与 NLL 生命周期检查 |
| [`xiuyu-mir`](crates/xiuyu-mir) | MIR 文本表示降级与内建解释器 |
| [`xiuyu-codegen`](crates/xiuyu-codegen) | C99 原生后端、Rust 转译后端与 `.rs → .xy` 逆向转译器 |
| [`xiuyu-fmt`](crates/xiuyu-fmt) | 幂等源码格式化器 |
| [`xiuyu-cli`](crates/xiuyu-cli) | `xiuyu` 命令行编译器与 `huocang` 包管理器二进制入口 |
| [`xiuyu-lsp`](crates/xiuyu-lsp) | 零依赖 JSON-RPC 2.0 语言服务器（配套 [`editors/vscode`](editors/vscode)） |

详细架构说明请参阅 [`docs/架构设计.md`](docs/架构设计.md)。

---

## 语言示例

### 结构体、方法与范围循环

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

### 枚举与模式匹配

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

### 全角标点兼容写法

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

### 示例程序索引

| 示例文件 | 说明 |
|---|---|
| [`examples/你好世界.xy`](examples/你好世界.xy) | 结构体、关联函数、方法与 `1..=n` 闭区间循环 |
| [`examples/斐波那契.xy`](examples/斐波那契.xy) | 递归与迭代实现及 `断言相等!` 校验 |
| [`examples/所有权与借用.xy`](examples/所有权与借用.xy) | 所有权移动、`.克隆()`、不可变/可变借用与 NLL |
| [`examples/枚举与模式匹配.xy`](examples/枚举与模式匹配.xy) | 自定义代数数据类型与内建 `选项<T>` 匹配 |
| [`examples/特质与多态.xy`](examples/特质与多态.xy) | 特质定义、多类型实现与泛型特质约束 |
| [`examples/冒泡排序.xy`](examples/冒泡排序.xy) | `向量<T>` 与 `&可变` 可变引用原地排序 |
| [`examples/全角标点容错.xy`](examples/全角标点容错.xy) | 全角标点与全角引号词法规范化示例 |
| [`examples/九九乘法表.xy`](examples/九九乘法表.xy) | 嵌套循环与格式化输出 |

---

## 快速开始

### 环境要求

- **必需**：稳定版 Rust 工具链（Edition 2021，建议 1.75+），用于构建编译器本身；
- **可选**：GCC（用于 C99 原生编译后端）与 `rustc`（用于 Rust 转译编译后端）。使用默认 MIR 解释器与前端静态检查无需额外工具链。

### 构建

```bash
git clone https://github.com/shuiyue-cmyk/xiuyu.git
cd xiuyu
cargo build --release
```

构建完成后将在 `target/release/` 生成 `xiuyu`、`huocang` 与 `xiuyu-lsp`（Windows 下为 `.exe`）。

### 常用命令

所有 CLI 子命令均同时支持简体中文与英文形式（例如 `运行`/`run`、`编译`/`build`、`检查`/`check`）。

```bash
# 使用默认 MIR 解释器运行源码
./target/release/xiuyu 运行 examples/你好世界.xy

# 使用 C99 后端 + GCC 编译为原生可执行文件（默认）
./target/release/xiuyu 编译 examples/冒泡排序.xy -o 冒泡排序
./冒泡排序

# 使用 Rust 后端 + rustc 编译为原生可执行文件
./target/release/xiuyu 编译 examples/你好世界.xy --backend rust -o 你好世界
./你好世界

# 仅执行前端语法、类型与借用检查（可附加 --mir 输出 MIR 摘要）
./target/release/xiuyu 检查 examples/所有权与借用.xy
./target/release/xiuyu 检查 examples/冒泡排序.xy --mir

# 源码格式化与双向转译
./target/release/xiuyu 格式化 examples/全角标点容错.xy
./target/release/xiuyu 转译 examples/你好世界.xy --to rust
./target/release/xiuyu 转译 main.rs --to xiuyu

# 启动交互式 REPL
./target/release/xiuyu 交互
```

### 使用 `huocang`（货仓）管理项目

```bash
./target/release/huocang 新建 示例项目
cd 示例项目
../target/release/huocang 检查
../target/release/huocang 运行
../target/release/huocang 测试
../target/release/huocang 编译
```

`huocang 新建` 会初始化 `货仓.toml` 清单、`源码/主.xy` 入口文件与 `.gitignore`；`huocang 测试` 会自动发现并执行项目中所有无参的 `测试_*` / `test_*` 函数。

---

## 关键字与内建符号速查

| 关键字 | 对应 Rust | 关键字 | 对应 Rust | 关键字 | 对应 Rust |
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

- **内建类型**：`整8/16/32/64/长`（`整数` 为 `整64` 别名）、`无8/16/32/64/长`、`浮32/64`（`浮点` 为 `浮64` 别名）、`布尔`、`字符`、`空`、`字串`、`串片`、`向量<T>`、`箱<T>`、`选项<T>`、`结果<T, E>`。
- **内建宏**：`打印!`、`打印行!`、`格式化!`、`向量![...]`、`断言!`、`断言相等!`、`恐慌!`。

完整语言规范、运算符优先级、内建方法表及错误码清单请查阅 [`docs/语法手册.md`](docs/语法手册.md)。

---

## 当前状态与已知限制

当前版本为 `v0.1.0`，处于早期实验阶段，已知限制如下：

- **异步运行时**：`异步` 与 `等待` 语法已纳入解析与类型检查，解释器当前按同步语义求值，尚未内置异步调度器。
- **动态分发**：当前支持泛型与静态分发，暂不支持 `dyn 特质` 动态特质对象。
- **多文件模块系统**支持用顶层 `模块 名称;` 加载同目录的 `名称.xy` 并展开至共享作用域。包依赖解析仍在规划中。
- **借用检查模型**：当前采用基于最后使用点预扫描的 NLL 借用检查模型，尚未实现完整的跨函数显式生命周期子类型约束求解。
- **后端特性覆盖**：MIR 解释器作为语义参考实现覆盖最完整；C99 与 Rust 后端面向 `SPEC.md` 核心特性集持续完善。

---

## 开发与测试

```bash
# 运行全部工作区单元测试（12 个 crate）
cargo test --workspace

# 运行 Clippy 静态检查（零警告要求）
cargo clippy --workspace -- -D warnings

# 构建核心命令行工具与语言服务器
cargo build -p xiuyu-cli --bin xiuyu --bin huocang
cargo build -p xiuyu-lsp --bin xiuyu-lsp
```

GitHub Actions 工作流（[`.github/workflows/ci.yml`](.github/workflows/ci.yml)）在 `ubuntu-latest` 与 `windows-latest` 双平台上自动执行上述测试与检查。

---

## 许可证

本项目采用 **[GNU Affero General Public License v3.0 (AGPL-3.0-or-later)](LICENSE)** 开源许可证。

任何基于本项目的修改、再分发，以及将其部署为网络服务的行为，均须遵守 AGPL-3.0 条款并同等开源对应源代码。完整条款请参阅 [LICENSE](LICENSE)。
