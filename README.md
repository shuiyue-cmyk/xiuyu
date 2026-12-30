<div align="center">

# 锈语 (Xiuyu) 🦀

**用简体中文写一门真正的系统级编程语言**

[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-brightgreen)](Cargo.toml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-red.svg)](LICENSE)
[![CI](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml/badge.svg)](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml)

简体中文 | [English](README_EN.md) · [语法手册](docs/语法手册.md) · [架构设计](docs/架构设计.md) · [示例集](examples/)

</div>

> 在 Rattle 和 Blood 掀起 AI 造语言浪潮的 2026 年末，我们用 DeepSeek Agent Swarm 打造了一门**真·自带前端、类型检查、NLL 借用检查器、MIR 解释器与 C99/Rust 双后端**的简体中文 Rust。

---

## 不是正则替换脚本（Not a Regex Wrapper）

2026 年末，AI 写一门「新语言」的门槛已经低到令人发指：把 `fn` 替换成 `函数`、把 `println!` 替换成 `打印行!`、再配一张漂亮的架构图，就可以发新闻稿了。

锈语不是那种东西。

- **12 个 crate，0 个 crates.io 依赖**。整个工作区只用 Rust `std`，`cargo tree` 干净得像刚擦过的黑板。不是「尽量少」，是 **0**。
- **真的写了词法分析器**：UTF-8 逐 `char` 扫描、全角标点规范化、中文关键字、嵌套块注释、原始字符串、生命周期、带进制与下划线的数字字面量。
- **真的写了递归下降 + Pratt 语法分析器**：泛型嵌套 `>>` 拆分、`如果`/`匹配`/`对于` 头部的结构体字面量消歧、单元变体预扫描，以及一整套错误恢复。
- **真的写了类型检查器**：期望类型传播、泛型推导与代换、结构体/枚举/特质/方法检查、字符串格式化宏、以及 `匹配` 穷尽性检查。
- **真的写了 NLL 借用检查器**：所有权 Move 追踪、`&` / `&可变` 冲突、分支合流、悬垂引用，配「最后一次使用」预扫描实现非词法生命周期。
- **真的写了 MIR 解释器**：毫秒级直接运行，闭包、模式匹配、引用槽位、方法分派一个不少，连运行时错误都是中文的。
- **真的写了 C99 与 Rust 双后端**：一边生成不依赖 `rustc` 的独立 C99（非 ASCII 标识符安全 mangling，交给 GCC），一边转译成地道 Rust（交给 `rustc`）。
- **连 LSP 的 JSON-RPC 都是手搓的**：零依赖、`Content-Length` 帧、UTF-8 → UTF-16 位置换算，还附赠 VS Code 语法高亮插件。

一句话：**有的「AI 新语言」的编译器是一个 30 行的 `sed` 脚本；我们的编译器会在第 12 行下面精准地画出 `^^^^`，告诉你这个 `字串` 在第 10 行被移动了。**

---

## 见证真本事：全中文彩色报错

```bash
$ xiuyu 运行 examples/errors/移动后使用.xy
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

> 终端里是 ANSI 彩色输出（红标题、蓝定位、绿建议、`--no-color` 可关），上面的块以无色形式展示。注意中文占 2 列宽，`^^^` 与 `----` 依然对得整整齐齐——因为 `xiuyu-span` 的渲染器真的在算 CJK 显示宽度，而不是拍脑袋数 `chars().count()`。

再来一个类型不匹配，体会一下「提示 + 建议」：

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

四个「故意写错」的示例等你来验货：

| 文件 | 触发错误码 | 一句话 |
|---|---|---|
| [`examples/errors/移动后使用.xy`](examples/errors/移动后使用.xy) | `锈0382` | 把 `字串` Move 走之后又用了一次 |
| [`examples/errors/借用冲突.xy`](examples/errors/借用冲突.xy) | `锈0502` | 活跃不可变借用与可变借用当场撞车 |
| [`examples/errors/修改不可变变量.xy`](examples/errors/修改不可变变量.xy) | `锈0384` | 没写 `可变` 还想重新赋值 |
| [`examples/errors/类型不匹配.xy`](examples/errors/类型不匹配.xy) | `锈0308` | 把 `字串` 塞进 `整64` 变量 |

---

## 架构流水线

```text
                    .xy / .锈 源码（UTF-8，可带 BOM，可全角标点）
                                │
                                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ xiuyu-lexer      UTF-8 逐字符扫描 · 全角标点规范化 · 中文关键字 · 字面量     │
└──────────────────────────────────────────────────────────────────────────┘
                                │  Vec<Token>（Span = UTF-8 字节偏移）
                                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ xiuyu-parser     递归下降（项/语句/模式） + Pratt（表达式） + 错误恢复       │
└──────────────────────────────────────────────────────────────────────────┘
                                │  Program（xiuyu-ast）
                                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ xiuyu-hir        多遍名称解析 · 符号表 · 内建前奏（选项/结果/内建方法）       │
└──────────────────────────────────────────────────────────────────────────┘
                                │  HirProgram + 诊断
                                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ xiuyu-typeck     期望类型传播 · 泛型推导 · 结构/枚举/特质/方法 · 穷尽性检查  │
└──────────────────────────────────────────────────────────────────────────┘
                                │  TypeckOutput（expr_types / var_types / 诊断）
                                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ xiuyu-borrowck   Move 追踪 · 可变性 · 借用冲突 · NLL 生命周期 · 悬垂引用     │
└──────────────────────────────────────────────────────────────────────────┘
                                │  通过安全检查的 Program + TypeckOutput
          ┌─────────────────────┼─────────────────────┐
          ▼                     ▼                     ▼
┌───────────────────┐ ┌───────────────────┐ ┌───────────────────────────┐
│ xiuyu-mir         │ │ codegen / c_backend│ │ codegen / rust_backend    │
│ MIR dump + 解释器  │ │ C99 → gcc → exe    │ │ Rust → rustc → exe        │
│ 「运行」默认引擎   │ │ 「编译」默认引擎   │ │ `--backend rust`          │
└───────────────────┘ └───────────────────┘ └─────────────┬─────────────┘
                                                          │
                                            ┌─────────────▼─────────────┐
                                            │ rs_to_xy  .rs ↔ .xy 双向   │
                                            └───────────────────────────┘

横切：xiuyu-span（诊断/CJK 对齐）· xiuyu-fmt（格式化）· xiuyu-cli（xiuyu + huocang）· xiuyu-lsp（LSP + VS Code）
```

更多设计细节见 [`docs/架构设计.md`](docs/架构设计.md)。

---

## 核心特性

- **🈶 全角标点容错**：用中文输入法直接敲 `；，：（）【】「」！？。` 与 `“全角字符串”`，词法分析器负责规范化。写完不用切输入法，也不会有 `sed` 在背后偷偷替换。[看示例](examples/全角标点容错.xy)
- **⚙️ 三引擎执行**：
  - `MIR 解释器`（默认）——毫秒级运行，零外部工具链，Windows / Linux 通吃；
  - `C99 后端`——生成独立 C99 源码 + 内联运行时，GCC 编译为原生可执行文件，**不依赖 `rustc`**；
  - `Rust 后端`——转译为干净 Rust 源码，交给 `rustc` 编译，可对接完整 Rust 生态。
- **🛡️ 真·NLL 借用检查器**：Move、`.克隆()`、`&`、`&可变`、NLL 全中文诊断（`锈0382` / `锈0384` / `锈0499` / `锈0502` / `锈0505` / `锈0506` / `锈0596` / `锈0597`）。
- **🧮 类型系统**：`整8/16/32/64/长`、`无8/16/32/64/长`、`浮32/64`、`布尔`、`字符`、`字串`、`串片`、`向量<T>`、`箱<T>`、`选项<T>`、`结果<T, E>`、元组、数组、切片、引用、函数指针；结构体 / 枚举 / 特质 / `实现` / 泛型 / `其中`。
- **📦 `huocang` 货仓包管理器**：`huocang 新建` 脚手架、`货仓.toml`（手写解析，零依赖）、`huocang 运行` / `编译` / `检查` / `测试`（自动发现 `测试_*` 函数并跑 MIR 测试）。
- **🔄 `.rs ↔ .xy` 双向转译**：`xiuyu 转译 主.xy --to rust` 与 `xiuyu 转译 主.rs --to xiuyu`，词法级安全扫描，不碰字符串和注释。
- **🎨 格式化与 REPL**：`xiuyu 格式化`（4 空格、半角标点、保优先级括号、幂等）；`xiuyu 交互` 中文 REPL。
- **🧠 LSP + VS Code 插件**：零依赖 JSON-RPC 2.0 语言服务器，实时推送中文诊断，支持补全、悬停与格式化；`editors/vscode/` 提供 TextMate 语法高亮与中英文括号配对。
- **🪶 零外部依赖**：12 个 crate，全部 `std`。没有 proc-macro，没有 `serde`，没有 `clap`，没有 `regex`——连 JSON 解析器都是手写的。

---

## 代码示例

### 你好，世界（结构体 + 方法 + 范围循环）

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

### 中文输入法直出（全角标点）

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

### 枚举、模式匹配与借用检查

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

完整可运行示例见 [`examples/`](examples/)：

| 示例 | 演示内容 |
|---|---|
| [`你好世界.xy`](examples/你好世界.xy) | 结构体 `问候者`、`实现` 方法、`对于 序号 在 1..=自身.次数`、`打印行!` |
| [`斐波那契.xy`](examples/斐波那契.xy) | 递归与迭代双实现，`断言相等!(斐波那契(10), 55)` |
| [`所有权与借用.xy`](examples/所有权与借用.xy) | Move、`.克隆()`、`&`、`&可变`、NLL 非词法生命周期 |
| [`枚举与模式匹配.xy`](examples/枚举与模式匹配.xy) | `形状` 枚举 + `匹配` 求面积 + 内建 `选项`（`有`/`无`） |
| [`特质与多态.xy`](examples/特质与多态.xy) | `特质 可描述` 为 `猫`/`狗` 实现 + 泛型函数 `介绍<T: 可描述>` |
| [`冒泡排序.xy`](examples/冒泡排序.xy) | `向量![...]` + `&可变` 原地排序中文名字并打印前后对比 |
| [`全角标点容错.xy`](examples/全角标点容错.xy) | 全角 `；，：（）「」“”：：【】！。` 丝滑通关 |
| [`九九乘法表.xy`](examples/九九乘法表.xy) | 嵌套 `对于` 循环打印九九乘法表 |

---

## 快速上手

### 环境要求

- 稳定版 Rust 工具链（`cargo` / `rustc`，edition 2021，建议 1.75+）——**构建编译器本身**只需要它；
- 可选：GCC（C99 后端）与 `rustc`（Rust 后端，通常 Rust 工具链已自带）；
- 运行 `--backend mir`（默认）和所有前端检查**不需要任何额外工具**。

### 构建

```bash
git clone https://github.com/shuiyue-cmyk/xiuyu.git
cd xiuyu
cargo build --release
```

Windows 下把下面命令里的 `xiuyu` / `huocang` 加上 `.exe` 即可（`.\target\release\xiuyu.exe`）。也可以直接用 `cargo run --release -p xiuyu-cli -- …`。

### 运行示例

```bash
./target/release/xiuyu 运行 examples/你好世界.xy
./target/release/xiuyu 运行 examples/斐波那契.xy
./target/release/xiuyu 运行 examples/所有权与借用.xy
./target/release/xiuyu 运行 examples/全角标点容错.xy
./target/release/xiuyu 运行 examples/特质与多态.xy
./target/release/xiuyu 运行 examples/冒泡排序.xy
./target/release/xiuyu 运行 examples/枚举与模式匹配.xy
./target/release/xiuyu 运行 examples/九九乘法表.xy
```

所有中英文子命令通用，例如 `xiuyu run`、`xiuyu check`。

### 编译原生可执行文件

```bash
# 默认：C99 后端 + GCC，生成独立原生可执行文件（不依赖 rustc）
./target/release/xiuyu 编译 examples/冒泡排序.xy -o 冒泡排序
./冒泡排序

# 指定 Rust 后端 + rustc
./target/release/xiuyu 编译 examples/你好世界.xy --backend rust -o 你好世界
./你好世界

# 只看生成代码 / MIR 摘要
./target/release/xiuyu 编译 examples/你好世界.xy --emit-c
./target/release/xiuyu 检查 examples/冒泡排序.xy --mir
```

### 查看中文借用报错

```bash
./target/release/xiuyu 运行 examples/errors/移动后使用.xy        # 锈0382
./target/release/xiuyu 运行 examples/errors/借用冲突.xy          # 锈0502
./target/release/xiuyu 运行 examples/errors/修改不可变变量.xy    # 锈0384
./target/release/xiuyu 运行 examples/errors/类型不匹配.xy        # 锈0308
```

### 体验 `huocang` 货仓

```bash
./target/release/huocang 新建 我的第一个锈语项目
cd 我的第一个锈语项目
../target/release/huocang 运行
../target/release/huocang 检查
../target/release/huocang 测试
../target/release/huocang 编译
```

`huocang 新建` 会生成 `货仓.toml`、`源码/主.xy`（自带结构体 + 方法的示例）与 `.gitignore`；`huocang 测试` 会扫描所有 `测试_*` 函数并逐个执行，输出 Rust 风格中文测试报告。

### 其他好玩的东西

```bash
./target/release/xiuyu 格式化 examples/全角标点容错.xy           # 看全角如何被格式化成半角
./target/release/xiuyu 格式化 examples/所有权与借用.xy --write   # 原地格式化
./target/release/xiuyu 转译 examples/你好世界.xy --to rust        # 锈语 → Rust
./target/release/xiuyu 转译 你的代码.rs --to xiuyu                # Rust → 锈语
./target/release/xiuyu 交互                                      # 中文 REPL：锈语> 1 + 1
./target/release/xiuyu 帮助
```

---

## 关键字速查表

36 个关键字，全部来自 `SPEC.md`：

| 关键字 | 含义 | 关键字 | 含义 | 关键字 | 含义 |
|---|---|---|---|---|---|
| `函数` | `fn` 函数声明 | `让` | `let` 变量绑定 | `可变` | `mut` 可变 |
| `常量` | `const` | `静态` | `static` | `结构` | `struct` |
| `枚举` | `enum` | `特质` | `trait` | `实现` | `impl` |
| `为` | `for`（特质实现） | `类型` | `type` | `模块` | `mod` |
| `使用` | `use` | `作为` | `as` | `公开` | `pub` |
| `如果` | `if` | `否则` | `else` | `匹配` | `match` |
| `循环` | `loop` | `当` | `while` | `对于` | `for`（循环） |
| `在` | `in` | `返回` | `return` | `跳出` | `break` |
| `继续` | `continue` | `真` | `true` | `假` | `false` |
| `自身` | `self` | `本型` | `Self` | `不安全` | `unsafe` |
| `异步` | `async` | `等待` | `await` | `其中` | `where` |
| `移动` | `move` | `引用` | `ref` | `空` | `()` 单元 |

**内置类型**：`整8/16/32/64/长`（`整数` = `整64`）、`无8/16/32/64/长`、`浮32/64`（`浮点` = `浮64`）、`布尔`、`字符`、`空`、`字串`、`串片`、`向量<T>`、`箱<T>`、`选项<T>`、`结果<T, E>`。

**内置宏**：`打印!`、`打印行!`、`格式化!`、`向量![...]`、`断言!`、`断言相等!`、`恐慌!`。

**全角标点**：`；，：：（）【】「」｛｝！？。` 以及 `“...”` 字符串引号自动规范化。

完整语法、优先级、模式、内置方法与错误码索引请见 **[`docs/语法手册.md`](docs/语法手册.md)**。

---

## 12 个 crate，0 个外部依赖

| Crate | 职责 |
|---|---|
| `xiuyu-span` | `Span`（UTF-8 字节偏移）、`SourceMap`、`Diagnostic`、ANSI 彩色 + CJK 对齐渲染器 |
| `xiuyu-lexer` | 词法分析：全角标点、中文关键字、字面量、嵌套注释、生命周期 |
| `xiuyu-ast` | 锁定的 AST 契约 |
| `xiuyu-parser` | 递归下降 + Pratt + 错误恢复 |
| `xiuyu-hir` | 类型表示、多遍名称解析、内建前奏注册 |
| `xiuyu-typeck` | 类型检查、泛型推导、穷尽性检查 |
| `xiuyu-borrowck` | 所有权 / 借用 / NLL 生命周期检查 |
| `xiuyu-mir` | MIR dump + AST 解释器 |
| `xiuyu-codegen` | C99 后端、Rust 后端、`.rs → .xy` 逆向转译 |
| `xiuyu-fmt` | 幂等代码格式化器 |
| `xiuyu-cli` | `xiuyu` CLI + `huocang` 货仓包管理器 |
| `xiuyu-lsp` | 零依赖 JSON-RPC 2.0 语言服务器（附 `editors/vscode/`） |

```toml
# 没有意外，真的什么都没有
[dependencies]
# （均为工作区内部 crate，零 crates.io 依赖）
```

---

## 开发与测试

```bash
cargo test --workspace                       # 全工作区单元测试
cargo clippy --workspace -- -D warnings      # 零警告
cargo build -p xiuyu-cli --bin xiuyu --bin huocang
```

CI（`.github/workflows/ci.yml`）在 `ubuntu-latest` 与 `windows-latest` 上执行以上三步。各 crate 内嵌了丰富的单元测试：从 CJK 对齐渲染、全角词法、语法错误恢复、类型推导、借用冲突、MIR 执行，到格式化幂等与 LSP 协议会话。

---

## 一点点自嘲（以及认真的边界说明）

是的，这个项目诞生于一个「人人都能让 LLM 写一门语言」的年份。我们选择把算力花在**真的把编译器写出来**这件事上——由 DeepSeek Agent Swarm 的 8 个 Worker 分波并行完成：契约锁定 → 前端四件套 → 代码生成 / CLI / 格式化 / LSP / 示例与文档。它当然不是完美的：

- **异步**是真的语法糖：`异步 函数`、`等待` 能解析、能运行（解释器按同步求值），但还没有 tokio 那种运行时——毕竟我们连一个依赖都没有，不可能 `cargo add tokio`。
- **没有 `dyn 特质` 对象**：多态靠泛型与静态分发；特质用于接口约束与方法表检查。
- **模块系统很「v0.1」**：单文件扁平命名空间，`使用` 能被解析但还没做跨文件解析。
- **借用检查是 NLL 预扫描模型**，不是 Rust 那种完整的 MIR 数据流借用检查器；复杂的跨函数生命周期标注还是省省吧。
- **C99 / Rust 后端的覆盖面**以 SPEC 的核心特性集为准；语言特性的「参考答案」是 MIR 解释器。

但请你相信：**前端、类型检查、借用检查、MIR 解释器、双后端、LSP、VS Code 插件、包管理器、双向转译、格式化器、REPL，全都是真货。** 0 依赖，0 借口，0 个 crates.io 包在本次发布中受到伤害。

如果它让你想起 2026 年末的某个深夜——Rattle 和 Blood 在热搜上吵得不可开交，而你只想用中文变量名写个冒泡排序，还希望编译器能告诉你「兄弟，这个值被移动了」——那么，欢迎来到锈语。

---

## 许可证

[GNU AGPL-3.0](LICENSE) © 2026 Crino · Built with 🦀 and a DeepSeek Agent Swarm.（强传染性开源协议：修改、分发或作为网络服务部署均须以 AGPL-3.0 同等开源。）

[English README](README_EN.md) · [语法手册](docs/语法手册.md) · [架构设计](docs/架构设计.md) · [提交 Issue](https://github.com/shuiyue-cmyk/xiuyu/issues)
