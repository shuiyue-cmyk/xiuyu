# 锈语 (Xiuyu) DeepSeek Swarm 实施计划

## 架构总览
- 0 外部依赖纯 Rust `std` Cargo Workspace（12 个 crate），确保秒级编译与完全独立审计。
- 严格采用「契约先行 + 分波并行 Swarm」模式：
  - **Wave 0（已完成）**：锁定 `xiuyu-span` / `xiuyu-lexer::token` / `xiuyu-ast` / `xiuyu-hir` / `xiuyu-mir` 核心数据结构与 trait 契约，保证 `cargo check --workspace` 初始即绿。
  - **Wave 1（4 个 Claude Code DeepSeek Worker 并行）**：
    1. `worker-lexer-diag`: 完善 `xiuyu-span` 彩色全中文报错渲染器 + 实现 `xiuyu-lexer` 完整分词器与单元测试。
    2. `worker-parser`: 实现 `xiuyu-parser` 完整递归下降 + Pratt 解析器、全角标点/中文宏/模式/泛型支持与单元测试。
    3. `worker-hir-typeck`: 实现 `xiuyu-hir` 名称解析 + `xiuyu-typeck` 完整类型检查、结构体/枚举/特质/方法/模式检查与单元测试。
    4. `worker-borrowck-mir`: 实现 `xiuyu-borrowck` 所有权移动/借用冲突/可变性/悬垂引用检查 + `xiuyu-mir` 降级与 MIR 解释器（可执行完整锈语程序！）。
  - **Wave 2（4 个 Claude Code DeepSeek Worker 并行）**：
    5. `worker-codegen`: 实现 `xiuyu-codegen` 双后端（C99 -> GCC 原生可执行文件后端 + Rust 转译 -> rustc 后端 + `.rs -> .xy` 逆向转译器）。
    6. `worker-cli-fmt`: 实现 `xiuyu-fmt` 代码格式化器 + `xiuyu-cli` (`xiuyu` & `huocang` 双二进制，支持中英文子命令、REPL、`货仓.toml` 项目管理)。
    7. `worker-lsp-vscode`: 实现 `xiuyu-lsp` 标准 JSON-RPC stdio 语言服务器 + `editors/vscode/` 完整语法高亮插件。
    8. `worker-examples-docs`: 编写 `examples/` 丰富示例程序与 `examples/errors/` 报错演示、端到端集成测试 `crates/xiuyu-cli/tests/`、`README.md`、`README_EN.md`、`docs/语法手册.md`、`.github/workflows/ci.yml`。
  - **Wave 3（集成验证与发布）**：
    - 全工作区 `cargo test --workspace` 与 `cargo clippy` 验证。
    - 用 `xiuyu` 真实编译并运行所有 `.xy` 示例（覆盖 MIR 解释器、C99+GCC 原生 exe、Rust+rustc 原生 exe 三种模式）。
    - 验证 `examples/errors/` 全部触发精准全中文借用/类型报错。
    - 创建并推送公开 GitHub 仓库 `shuiyue-cmyk/xiuyu`。
