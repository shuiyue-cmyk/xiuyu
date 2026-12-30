# 锈语 (Xiuyu) — VS Code 扩展

为「锈语 (Xiuyu)」中文系统级编程语言提供完整的 VS Code 支持：

- **语法高亮**：控制流 / 声明关键字、全部内置类型（`整64`、`字串`、`向量`…）、内置宏（`打印行!`、`格式化!`…）、生命周期 `'甲`、数字（含 `整64` 等中文后缀）、字符串（`"..."`、全角 `“...”` 与原始字符串 `r#"..."#`）、**嵌套块注释**、运算符与全角标点。
- **语言配置**：行注释 `//`、块注释 `/* */`、中英文括号配对与自动闭合（`()` `[]` `{}` `（）` `【】` `「」` `｛｝`）、双引号自动闭合、中文标识符分词、自动缩进与区域折叠。
- **语言服务器（`xiuyu-lsp`）**：
  - 实时全中文诊断（`锈0001`–`锈0599`，含错误码、严重级别与修复建议）；
  - 自动补全：36 个关键字、内置类型、内置宏，以及当前文档定义的函数 / 结构体 / 枚举 / 特质等；
  - 悬停提示：中文文档 + Rust 对应写法 + 示例；自定义项显示签名、字段与枚举变体列表；
  - 文档格式化：`Shift+Alt+F`（调用 `xiuyu-fmt`）。

扩展目录结构：

```
editors/vscode/
├── package.json                  # 扩展清单：注册 xiuyu 语言、.xy/.锈 扩展名、语法与配置
├── language-configuration.json   # 注释、括号配对、自动闭合、缩进与中文分词规则
├── extension.js                  # 零 npm 依赖的轻量 LSP 客户端（spawn xiuyu-lsp）
├── syntaxes/
│   └── xiuyu.tmLanguage.json     # TextMate 语法高亮（scope: source.xiuyu）
└── README.md
```

## 安装

### 1. 构建语言服务器

在仓库根目录执行：

```bash
cargo build --release -p xiuyu-lsp
```

构建产物位于 `target/release/xiuyu-lsp`（Windows 下为 `xiuyu-lsp.exe`）。请将其所在目录加入 `PATH`，或在 VS Code 设置中通过 `xiuyu.lsp.path` 指定可执行文件的绝对路径。可运行 `xiuyu-lsp --version` 验证。

### 2. 安装扩展

扩展本身是纯声明式 + 内置轻量 LSP 客户端，**无需 `npm install`、无任何第三方依赖**。

**方式 A：直接复制到扩展目录（推荐，最快捷）**

将整个 `editors/vscode/` 文件夹复制（或创建符号链接）到 VS Code 的扩展目录下的 `xiuyu-0.1.0/`：

- Windows：`%USERPROFILE%\.vscode\extensions\xiuyu-0.1.0\`
- macOS / Linux：`~/.vscode/extensions/xiuyu-0.1.0/`

然后重启 VS Code（或执行 `开发人员: 重新加载窗口`）。

**方式 B：打包为 `.vsix` 后安装**

如果本机安装了 `@vscode/vsce`：

```bash
cd editors/vscode
vsce package
code --install-extension xiuyu-0.1.0.vsix
```

**方式 C：从源码调试（开发模式）**

用 VS Code 打开 `editors/vscode/` 目录，按 `F5`（选择 “Extension Development Host”）即可在扩展开发宿主窗口中打开任意 `.xy` / `.锈` 文件体验。

> 若 `vsce package` 检查缺少图标或仓库字段而报错，请以方式 A 安装。

## 使用

打开任意 `.xy` 或 `.锈` 文件，VS Code 会自动识别为「锈语」语言并启动 `xiuyu-lsp`：

1. **实时诊断**：编辑时立即在问题面板与编辑器波浪线中看到全中文诊断，例如：
   - `锈0308`：类型不匹配（期望 `整64`，实际找到 `串片`）；
   - `锈0382`：使用了已被移动的值 `甲`，并附带 `&甲` / `.克隆()` 修复建议；
   - `锈0499` / `锈0502`：借用冲突；`锈0384`：不可变变量重新赋值；
   - `锈0100`–`锈0199`：语法错误；`锈0001`–`锈0099`：词法错误。
2. **自动补全**：输入时补全关键字、内置类型、内置宏与当前文档自定义项（函数、结构体、枚举、特质、常量、类型别名、模块内项）。
3. **悬停提示**：将鼠标停在关键字 / 内置类型 / 内置宏上查看中文说明、Rust 对照与示例；停在自定义函数、结构体、枚举、特质上查看签名与字段 / 变体列表。
4. **文档格式化**：`Shift+Alt+F` 调用 `xiuyu-fmt` 返回整文档替换编辑（源码存在语法错误时不做修改，避免破坏代码）。

> 说明：单引号 `'` 既用于字符字面量 `'锈'`，也用于生命周期 `'甲`，为避免输入生命周期时被自动补全成 `'甲'`，扩展**不会**自动闭合单引号；双引号 `"` 与全角引号 `“”` 会自动闭合。

## 配置项

可在 VS Code 设置（`Ctrl+,`）中搜索 `xiuyu`：

| 配置项 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `xiuyu.lsp.enabled` | `boolean` | `true` | 是否自动启动 `xiuyu-lsp`。关闭后仅保留语法高亮与语言配置。 |
| `xiuyu.lsp.path` | `string` | `xiuyu-lsp` | 语言服务器可执行文件路径，可填写绝对路径或依赖 `PATH`。修改配置后请重新加载窗口。 |
| `xiuyu.lsp.trace.server` | `"off" \| "messages" \| "verbose"` | `"off"` | 在「输出 → 锈语语言服务器 (xiuyu-lsp)」中记录 JSON-RPC 消息，便于排查问题。 |

## 配合 `xiuyu-lsp` 手动运行（不使用扩展时）

`xiuyu-lsp` 是标准 JSON-RPC 2.0（`Content-Length` 帧）stdio 语言服务器，可接入任何支持 LSP 的客户端（Neovim、Helix、Emacs 等）。手动启动示例：

```bash
xiuyu-lsp
```

手动发送一条 `initialize` 消息验证（消息体为 UTF-8 JSON，`Content-Length` 为字节数）：

```json
Content-Length: 58

{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
```

（实际长度请以字节数为准；服务器会返回 `capabilities`，包括 `textDocumentSync: 1`（全量同步）、`completionProvider`、`hoverProvider` 与 `documentFormattingProvider`。）

支持的方法：

- 生命周期：`initialize`、`initialized`、`shutdown`、`exit`；
- 文档同步：`textDocument/didOpen`、`didChange`（全量或带 `range` 的增量变更均兼容）、`didSave`、`didClose`；
- 诊断：`textDocument/publishDiagnostics`；
- 能力：`textDocument/completion`、`textDocument/hover`、`textDocument/formatting`。

## 故障排查

- **没有诊断 / 补全**：查看「输出 → 锈语语言服务器 (xiuyu-lsp)」面板。若提示找不到可执行文件，请确认已执行 `cargo build --release -p xiuyu-lsp`，并将 `target/release` 加入 `PATH`，或在设置中填写 `xiuyu.lsp.path` 的绝对路径，然后重新加载窗口。
- **悬停位置错位**：请确认 `xiuyu-lsp` 与扩展版本一致；服务器内部以 UTF-8 字节偏移定位源码，并按 LSP 规范换算为 0-based 行号与 UTF-16 列号（中文占 1 unit，emoji 占 2 units）。
- **格式化没有变化**：若当前文档存在语法错误，`xiuyu-fmt` 会拒绝格式化；请先根据诊断修复语法错误。
