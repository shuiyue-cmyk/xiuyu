# 锈语 Xiuyu

[![CI](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml/badge.svg)](https://github.com/shuiyue-cmyk/xiuyu/actions/workflows/ci.yml)
[![AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

简体中文 · [English](README_EN.md) · [语法手册](docs/语法手册.md) · [示例](examples/) · [自举](#用锈语编译锈语) · [编译器架构](docs/架构设计.md)

锈语是一门受 Rust 启发的静态类型编程语言。你可以用中文写函数、定义类型，也可以直接用中文输入法的标点。编译器会用中文指出一个值在哪里被移动、哪一次借用发生了冲突。

> **实验阶段 · v0.1.0**
>
> 语法和工具仍在演进。借用检查器能发现常见的所有权错误，对跨函数生命周期和部分移动的分析仍有限。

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

这里的 `&字串` 表示借用。函数 `问候` 只读取名字，调用结束后，`主` 还可以用它计算字数。把 `名字。长度（）` 写成 `名字.长度()`，结果相同。

## 快速开始

安装[稳定版 Rust](https://www.rust-lang.org/tools/install)，然后从源码构建。编译器的 Rust 工作区没有第三方包依赖。

```sh
git clone https://github.com/shuiyue-cmyk/xiuyu.git
cd xiuyu
cargo build --release
```

用内置解释器运行仓库里的第一个示例，或单独检查一个程序。两条命令都不需要安装 GCC。

```sh
./target/release/xiuyu 运行 examples/你好世界.xy
./target/release/xiuyu 检查 examples/所有权与借用.xy
```

也可以把上面的程序保存为 UTF-8 编码的 `问候.xy`，运行 `./target/release/xiuyu 运行 问候.xy`。Windows 下可执行文件带 `.exe` 后缀。源文件支持 `.xy` 和 `.锈`。

## 如果把借用改成移动

试着删掉问候程序里的两个 `&`。第 7 行把 `名字` 的所有权交给了 `问候`，第 8 行却还想读取它的长度。运行 `./target/release/xiuyu 检查 问候.xy`，编译器会同时标出这两处位置。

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

只想读取名字，保留原来的借用即可。如果函数需要自己的副本，可以把参数类型改为 `字串`，调用时写 `问候(名字.克隆())`。

## 从示例了解锈语

| 想试试什么 | 打开这个程序 |
|---|---|
| 用中文输入法写结构体和方法 | [全角标点容错](examples/全角标点容错.xy) |
| 用可变借用原地排序一组中文名字 | [冒泡排序](examples/冒泡排序.xy) |
| 匹配不同形状，计算各自的面积 | [枚举与模式匹配](examples/枚举与模式匹配.xy) |
| 让猫和狗实现同一个特质 | [特质与多态](examples/特质与多态.xy) |
| 让编译器指出一处借用冲突 | [借用冲突](examples/errors/借用冲突.xy) |

要生成独立的可执行文件，默认后端会把程序转成 C99 并调用 GCC。也可以用 `--backend rust` 转成 Rust，交给 `rustc` 编译。两个后端对复杂泛型和特质的支持仍有差异。

```sh
./target/release/xiuyu 编译 examples/冒泡排序.xy -o sort_names
./target/release/xiuyu 编译 examples/斐波那契.xy --backend rust -o fib
```

## 用锈语编译锈语

[自举编译器](bootstrap/主.xy)用锈语实现了编译自身所需的语言子集。可以从[词法分析器](bootstrap/词法.xy)读起，看看它怎样把中文标点和半角标点识别成同一种符号。

在仓库根目录用 Python 3.9 或更高版本运行[验证脚本](scripts/verify_bootstrap.py)。这一步还需要 Rust 和支持 C99 的 GCC。

```sh
python scripts/verify_bootstrap.py
```

1. Rust 编写的 `xiuyu` 编译自举编译器，得到 `stage1`。
2. `stage1` 编译同一套锈语源码，生成 `stage2.c`，再调用 GCC 构建 `stage2`。
3. `stage2` 再次编译这套源码，生成 `stage3.c`。

脚本逐字节比较两个 C 文件。在 Windows 和 Ubuntu 上，[`stage2.c` 与 `stage3.c` 的内容一致](https://github.com/shuiyue-cmyk/xiuyu/actions/runs/52914805554)。脚本还用 `stage2` 编译运行 8 个示例，将输出与解释器逐一比对，并检查中文错误诊断。

这个不动点验证的是**生成的 C 源码**。自举编译器与主编译器共用 [C 运行时](crates/xiuyu-codegen/src/c_runtime.c)，只提供 `检查` 和 `编译`，类型、借用和特质检查的覆盖范围较小。详见[自举过程与限制](docs/架构设计.md#8-三阶段自举)。

## 仓库与开发工具

| 入口 | 内容 |
|---|---|
| [语言规范](SPEC.md) · [语法手册](docs/语法手册.md) | 关键字、类型、内建方法与错误码 |
| [主编译器](crates/) · [自举编译器](bootstrap/) | Rust 实现的工具链与锈语实现的编译器子集 |
| [货仓](crates/xiuyu-cli/src/huocang.rs) | 用 `huocang 新建` 创建项目，用 `huocang 测试` 运行测试 |
| [编辑器扩展](editors/vscode/) · [语言服务器](crates/xiuyu-lsp/) | 在 Visual Studio Code 中编辑锈语程序 |
| [性能测试脚本](benches/bench.py) | 测量检查与运行耗时、编译产物大小等。解释执行和清空缓存后构建的耗时分别反映不同的开发流程 |

在本地运行工作区测试和静态检查。

```sh
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

锈语采用 [AGPL-3.0-or-later](LICENSE) 许可证。
