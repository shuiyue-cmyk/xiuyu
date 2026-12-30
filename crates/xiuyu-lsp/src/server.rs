//! 锈语 LSP 服务器核心处理器。
//!
//! 负责 JSON-RPC 生命周期管理、文档同步、实时中文诊断发布、自动补全、悬停提示与
//! 文档格式化。所有源码位置在内部使用 UTF-8 字节偏移，输出到 LSP 客户端时转换为
//! 0-based 行号 + UTF-16 code unit 列号（中文占 1 unit，emoji 代理对占 2 units）。

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use xiuyu_ast::{
    ConstItem, EnumItem, FnItem, FnParam, GenericParam, Item, ItemKind, Program, StructItem,
    TraitItem, TypeAliasItem, TypeExpr, TypeKind, VariantKind, Visibility,
};
use xiuyu_span::{Diagnostic, FileId, Severity, Span};

use crate::builtins;
use crate::json::{object, JsonValue};
use crate::protocol::{self, Incoming};

pub const SERVER_NAME: &str = "xiuyu-lsp";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

// JSON-RPC 2.0 错误码。
const ERR_PARSE_ERROR: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;
const ERR_SERVER_NOT_INITIALIZED: i64 = -32002;

// LSP CompletionItemKind 取值。
const KIND_FUNCTION: i64 = 3;
const KIND_CLASS: i64 = 7;
const KIND_INTERFACE: i64 = 8;
const KIND_ENUM: i64 = 13;
const KIND_KEYWORD: i64 = 14;
const KIND_CONSTANT: i64 = 21;
const KIND_STRUCT: i64 = 22;

// ────────────────────────────── 位置换算 ──────────────────────────────

/// LSP 位置：0-based 行号 + 0-based UTF-16 code unit 列号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

/// 将 UTF-8 字节偏移转换为 LSP 位置。
///
/// - 行号按 `\n` 计数，从 0 开始；
/// - 列号按 UTF-16 code unit 计数：BMP 字符（含中文）占 1 unit，emoji 等增补平面字符占 2 units；
/// - 偏移超出文本长度或落在多字节字符中间时，自动钳制到最近的合法字符边界。
pub fn position_at(text: &str, byte_offset: usize) -> Position {
    let mut offset = byte_offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let mut line = 0u32;
    let mut character = 0u32;
    for ch in text[..offset].chars() {
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position { line, character }
}

/// 将 LSP 位置转换为 UTF-8 字节偏移。
///
/// 若行号或列号越界，则钳制到该行末尾或文档末尾；若列号落在代理对中间，
/// 则钳制到该字符的起始字节，保证返回值总是合法的字符边界。
pub fn offset_at(text: &str, position: Position) -> usize {
    let mut cur_line = 0u32;
    let mut cur_col = 0u32;
    for (offset, ch) in text.char_indices() {
        if cur_line == position.line {
            if ch == '\n' {
                // 行尾：钳制到换行符之前。
                return offset;
            }
            if cur_col >= position.character {
                return offset;
            }
            let width = ch.len_utf16() as u32;
            if cur_col + width > position.character {
                // 落在代理对中间：钳制到字符起始处。
                return offset;
            }
            cur_col += width;
        } else if ch == '\n' {
            cur_line += 1;
        }
    }
    text.len()
}

fn is_ident_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// 查找 `offset` 处的标识符字节区间 `[start, end)`。
///
/// 若光标位于标识符内部，返回整个标识符；若光标紧跟在标识符之后（例如停在右括号上），
/// 返回紧邻左侧的标识符。找不到标识符时返回 `None`。
pub fn word_at(text: &str, offset: usize) -> Option<(usize, usize)> {
    let mut off = offset.min(text.len());
    while off > 0 && !text.is_char_boundary(off) {
        off -= 1;
    }
    let char_at = text[off..].chars().next();
    let on_ident = char_at.is_some_and(is_ident_char);
    let mut start: usize;
    let mut end: usize;
    if on_ident {
        start = off;
        end = off;
    } else {
        if off == 0 {
            return None;
        }
        let prev = text[..off].chars().next_back()?;
        if !is_ident_char(prev) {
            return None;
        }
        start = off - prev.len_utf8();
        end = off;
    }
    while start > 0 {
        let prev = text[..start].chars().next_back()?;
        if is_ident_char(prev) {
            start -= prev.len_utf8();
        } else {
            break;
        }
    }
    while end < text.len() {
        let next = text[end..].chars().next()?;
        if is_ident_char(next) {
            end += next.len_utf8();
        } else {
            break;
        }
    }
    if start < end {
        Some((start, end))
    } else {
        None
    }
}

fn position_json(position: Position) -> JsonValue {
    object(vec![
        ("line", JsonValue::from(position.line as i64)),
        ("character", JsonValue::from(position.character as i64)),
    ])
}

fn range_json(start: Position, end: Position) -> JsonValue {
    object(vec![
        ("start", position_json(start)),
        ("end", position_json(end)),
    ])
}

/// 计算一个 `Span` 对应的 LSP 范围；空区间会扩展一个字符以便编辑器显示波浪线。
fn span_range_json(text: &str, span: Span) -> JsonValue {
    let len = text.len();
    let mut start = span.start.min(len);
    let mut end = span.end.min(len);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    if end < start {
        end = start;
    }
    if end == start && start < len {
        if let Some(ch) = text[start..].chars().next() {
            end = start + ch.len_utf8();
        }
    }
    range_json(position_at(text, start), position_at(text, end))
}

fn parse_position(value: Option<&JsonValue>) -> Option<Position> {
    let value = value?;
    let line = value.get("line")?.as_u32()?;
    let character = value.get("character")?.as_u32()?;
    Some(Position { line, character })
}

fn markup_content(markdown: &str) -> JsonValue {
    object(vec![
        ("kind", JsonValue::from("markdown")),
        ("value", JsonValue::from(markdown)),
    ])
}

// ────────────────────────────── 编译器流水线 ──────────────────────────────

struct Analysis {
    program: Program,
    diagnostics: Vec<Diagnostic>,
}

/// 运行真实编译器流水线：词法/语法分析 -> 类型检查 -> 借用检查。
fn analyze(source: &str) -> Analysis {
    let (program, mut diagnostics) = xiuyu_parser::parse_source(FileId(0), source);
    let typed = xiuyu_typeck::check_program(&program);
    diagnostics.extend(typed.diagnostics.iter().cloned());
    let borrow_diagnostics = xiuyu_borrowck::check_borrows(&program, &typed);
    diagnostics.extend(borrow_diagnostics);
    Analysis {
        program,
        diagnostics,
    }
}

struct Document {
    text: String,
    version: Option<i64>,
    analysis: Option<Analysis>,
}

fn primary_span(diag: &Diagnostic) -> Span {
    diag.labels
        .iter()
        .find(|label| label.is_primary)
        .or_else(|| diag.labels.first())
        .map(|label| label.span)
        .unwrap_or(Span::DUMMY)
}

/// 组装完整的中文诊断消息：主消息 + 附加标注 + 提示 + 建议。
fn diagnostic_message(diag: &Diagnostic) -> String {
    let mut full = diag.message.clone();
    for label in &diag.labels {
        if !label.message.is_empty()
            && !full.contains(label.message.as_str())
            && !diag.message.contains(label.message.as_str())
        {
            full.push('\n');
            full.push_str(&label.message);
        }
    }
    for note in &diag.notes {
        if !full.contains(note.as_str()) {
            full.push_str("\n提示：");
            full.push_str(note);
        }
    }
    if let Some(help) = &diag.help {
        if !full.contains(help.as_str()) {
            if help.starts_with("建议") || help.starts_with("请") {
                full.push('\n');
                full.push_str(help);
            } else {
                full.push_str("\n建议：");
                full.push_str(help);
            }
        }
    }
    full
}

fn diagnostic_to_json(text: &str, diag: &Diagnostic) -> JsonValue {
    let range = span_range_json(text, primary_span(diag));
    let severity: i64 = match diag.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::Note => 3,
        Severity::Help => 4,
    };
    let mut entries = vec![
        ("range", range),
        ("severity", JsonValue::from(severity)),
        ("source", JsonValue::from("xiuyu")),
        ("message", JsonValue::from(diagnostic_message(diag))),
    ];
    if let Some(code) = &diag.code {
        entries.insert(2, ("code", JsonValue::from(code.as_str())));
    }
    object(entries)
}

fn publish_diagnostics_notification(
    uri: &str,
    version: Option<i64>,
    diagnostics: Vec<JsonValue>,
) -> JsonValue {
    let mut params = vec![
        ("uri".to_string(), JsonValue::from(uri)),
        ("diagnostics".to_string(), JsonValue::Array(diagnostics)),
    ];
    if let Some(version) = version {
        params.insert(1, ("version".to_string(), JsonValue::from(version)));
    }
    object(vec![
        ("jsonrpc", JsonValue::from("2.0")),
        (
            "method",
            JsonValue::from("textDocument/publishDiagnostics"),
        ),
        ("params", JsonValue::Object(params)),
    ])
}

// ────────────────────────────── JSON-RPC 辅助 ──────────────────────────────

struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: ERR_INVALID_PARAMS,
            message: message.into(),
        }
    }
}

fn success_response(id: JsonValue, result: JsonValue) -> JsonValue {
    object(vec![
        ("jsonrpc", JsonValue::from("2.0")),
        ("id", id),
        ("result", result),
    ])
}

fn error_response(id: JsonValue, code: i64, message: impl Into<String>) -> JsonValue {
    object(vec![
        ("jsonrpc", JsonValue::from("2.0")),
        ("id", id),
        (
            "error",
            object(vec![
                ("code", JsonValue::from(code)),
                ("message", JsonValue::from(message.into())),
            ]),
        ),
    ])
}

fn request_response(id: Option<JsonValue>, result: Result<JsonValue, RpcError>) -> Vec<JsonValue> {
    match id {
        Some(id) => match result {
            Ok(value) => vec![success_response(id, value)],
            Err(err) => vec![error_response(id, err.code, err.message)],
        },
        None => Vec::new(),
    }
}

fn extract_uri(params: Option<&JsonValue>) -> Option<String> {
    params?
        .get("textDocument")?
        .get_str("uri")
        .map(str::to_string)
}

fn apply_incremental_change(text: &mut String, range: &JsonValue, new_text: &str) {
    let start = parse_position(range.get("start"));
    let end = parse_position(range.get("end"));
    if let (Some(start), Some(end)) = (start, end) {
        let start_offset = offset_at(text, start);
        let end_offset = offset_at(text, end).max(start_offset);
        if text.is_char_boundary(start_offset) && text.is_char_boundary(end_offset) {
            text.replace_range(start_offset..end_offset, new_text);
        }
    }
}

// ────────────────────────────── 语言服务器 ──────────────────────────────

pub struct LanguageServer {
    documents: HashMap<String, Document>,
    initialized: bool,
    shutdown_requested: bool,
    exit_requested: bool,
}

impl Default for LanguageServer {
    fn default() -> Self {
        Self::new()
    }
}

impl LanguageServer {
    pub fn new() -> Self {
        Self {
            documents: HashMap::new(),
            initialized: false,
            shutdown_requested: false,
            exit_requested: false,
        }
    }

    /// 在给定的输入/输出流上运行语言服务器主循环，返回进程退出码。
    ///
    /// 收到 `exit` 通知时：若此前收到过 `shutdown` 请求返回 0，否则返回 1（符合 LSP 规范）。
    pub fn run<R: BufRead, W: Write>(&mut self, reader: &mut R, writer: &mut W) -> io::Result<i32> {
        loop {
            match protocol::read_message(reader)? {
                Incoming::Eof => break,
                Incoming::Malformed(reason) => {
                    let response = error_response(
                        JsonValue::Null,
                        ERR_PARSE_ERROR,
                        format!("解析错误：{reason}"),
                    );
                    protocol::write_message(writer, &response)?;
                }
                Incoming::Message(message) => {
                    for outgoing in self.handle_message(&message) {
                        protocol::write_message(writer, &outgoing)?;
                    }
                    if self.exit_requested {
                        break;
                    }
                }
            }
        }
        Ok(if self.exit_requested && !self.shutdown_requested {
            1
        } else {
            0
        })
    }

    /// 处理一条 JSON-RPC 消息，返回需要发回客户端的响应与通知列表。
    pub fn handle_message(&mut self, message: &JsonValue) -> Vec<JsonValue> {
        let Some(method) = message.get_str("method") else {
            // 客户端发来的响应（本服务器不主动发起请求）或无关消息，忽略。
            return Vec::new();
        };
        let id = message.get("id").cloned();
        let params = message.get("params");

        if method == "exit" {
            self.exit_requested = true;
            return Vec::new();
        }
        if self.shutdown_requested {
            return match id {
                Some(id) => vec![error_response(
                    id,
                    ERR_INVALID_REQUEST,
                    format!("服务器已关闭，不再处理请求 `{method}`"),
                )],
                None => Vec::new(),
            };
        }
        if method == "initialize" {
            return match id {
                Some(id) => {
                    if self.initialized {
                        vec![error_response(
                            id,
                            ERR_INVALID_REQUEST,
                            "服务器已经完成初始化，不能重复处理 `initialize` 请求",
                        )]
                    } else {
                        self.initialized = true;
                        vec![success_response(id, self.initialize_result())]
                    }
                }
                None => Vec::new(),
            };
        }
        if method == "initialized" {
            return Vec::new();
        }
        if !self.initialized {
            return match id {
                Some(id) => vec![error_response(
                    id,
                    ERR_SERVER_NOT_INITIALIZED,
                    format!("服务器尚未初始化，无法处理请求 `{method}`"),
                )],
                None => Vec::new(),
            };
        }
        self.dispatch(method, id, params)
    }

    fn initialize_result(&self) -> JsonValue {
        object(vec![
            (
                "capabilities",
                object(vec![
                    ("textDocumentSync", JsonValue::from(1i64)),
                    (
                        "completionProvider",
                        object(vec![
                            ("resolveProvider", JsonValue::from(false)),
                            (
                                "triggerCharacters",
                                JsonValue::Array(vec![
                                    JsonValue::from("."),
                                    JsonValue::from(":"),
                                ]),
                            ),
                        ]),
                    ),
                    ("hoverProvider", JsonValue::from(true)),
                    ("documentFormattingProvider", JsonValue::from(true)),
                ]),
            ),
            (
                "serverInfo",
                object(vec![
                    ("name", JsonValue::from(SERVER_NAME)),
                    ("version", JsonValue::from(SERVER_VERSION)),
                ]),
            ),
        ])
    }

    fn dispatch(
        &mut self,
        method: &str,
        id: Option<JsonValue>,
        params: Option<&JsonValue>,
    ) -> Vec<JsonValue> {
        match method {
            "textDocument/didOpen" => self.handle_did_open(params),
            "textDocument/didChange" => self.handle_did_change(params),
            "textDocument/didSave" => self.handle_did_save(params),
            "textDocument/didClose" => self.handle_did_close(params),
            "textDocument/completion" => request_response(id, self.handle_completion(params)),
            "textDocument/hover" => request_response(id, self.handle_hover(params)),
            "textDocument/formatting" => request_response(id, self.handle_formatting(params)),
            "$/cancelRequest"
            | "$/setTrace"
            | "workspace/didChangeConfiguration"
            | "workspace/didChangeWatchedFiles" => Vec::new(),
            "shutdown" => {
                self.shutdown_requested = true;
                match id {
                    Some(id) => vec![success_response(id, JsonValue::Null)],
                    None => Vec::new(),
                }
            }
            _ => match id {
                Some(id) => vec![error_response(
                    id,
                    ERR_METHOD_NOT_FOUND,
                    format!("未找到方法 `{method}`"),
                )],
                None => Vec::new(),
            },
        }
    }

    // ── 文档同步与诊断 ──

    fn ensure_analysis(&mut self, uri: &str) {
        if let Some(doc) = self.documents.get_mut(uri) {
            if doc.analysis.is_none() {
                doc.analysis = Some(analyze(&doc.text));
            }
        }
    }

    fn analyze_and_publish(&mut self, uri: &str) -> Vec<JsonValue> {
        let Some(doc) = self.documents.get_mut(uri) else {
            return Vec::new();
        };
        let analysis = analyze(&doc.text);
        let diagnostics: Vec<JsonValue> = analysis
            .diagnostics
            .iter()
            .map(|diag| diagnostic_to_json(&doc.text, diag))
            .collect();
        let version = doc.version;
        doc.analysis = Some(analysis);
        vec![publish_diagnostics_notification(uri, version, diagnostics)]
    }

    fn handle_did_open(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(td) = params.and_then(|p| p.get("textDocument")) else {
            return Vec::new();
        };
        let Some(uri) = td.get_str("uri").map(str::to_string) else {
            return Vec::new();
        };
        let text = td.get_str("text").unwrap_or("").to_string();
        let version = td.get_i64("version");
        self.documents.insert(
            uri.clone(),
            Document {
                text,
                version,
                analysis: None,
            },
        );
        self.analyze_and_publish(&uri)
    }

    fn handle_did_change(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(params) = params else {
            return Vec::new();
        };
        let Some(td) = params.get("textDocument") else {
            return Vec::new();
        };
        let Some(uri) = td.get_str("uri").map(str::to_string) else {
            return Vec::new();
        };
        let version = td.get_i64("version");
        let Some(changes) = params.get("contentChanges").and_then(JsonValue::as_array) else {
            return Vec::new();
        };
        let Some(doc) = self.documents.get_mut(&uri) else {
            return Vec::new();
        };
        for change in changes {
            let new_text = change.get_str("text").unwrap_or("");
            match change.get("range") {
                Some(range) => apply_incremental_change(&mut doc.text, range, new_text),
                None => doc.text = new_text.to_string(),
            }
        }
        if version.is_some() {
            doc.version = version;
        }
        self.analyze_and_publish(&uri)
    }

    fn handle_did_save(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(params) = params else {
            return Vec::new();
        };
        let Some(uri) = params
            .get("textDocument")
            .and_then(|td| td.get_str("uri"))
            .map(str::to_string)
        else {
            return Vec::new();
        };
        if let Some(text) = params.get_str("text") {
            if let Some(doc) = self.documents.get_mut(&uri) {
                doc.text = text.to_string();
            }
        }
        if !self.documents.contains_key(&uri) {
            return Vec::new();
        }
        self.analyze_and_publish(&uri)
    }

    fn handle_did_close(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(uri) = params
            .and_then(|p| p.get("textDocument"))
            .and_then(|td| td.get_str("uri"))
            .map(str::to_string)
        else {
            return Vec::new();
        };
        self.documents.remove(&uri);
        vec![publish_diagnostics_notification(
            &uri,
            None,
            Vec::new(),
        )]
    }

    // ── 自动补全 ──

    fn handle_completion(&mut self, params: Option<&JsonValue>) -> Result<JsonValue, RpcError> {
        let uri = extract_uri(params).ok_or_else(|| {
            RpcError::invalid_params("`textDocument/completion` 缺少 `textDocument.uri`")
        })?;
        self.ensure_analysis(&uri);
        let mut items = Vec::new();
        if let Some(program) = self
            .documents
            .get(&uri)
            .and_then(|doc| doc.analysis.as_ref())
            .map(|analysis| &analysis.program)
        {
            collect_user_completions(&program.items, &mut items);
        }
        for ty in builtins::TYPES {
            // `空` 已作为关键字提供合并文档，避免重复补全项。
            if ty.name == "空" {
                continue;
            }
            items.push(completion_item(
                ty.name,
                KIND_CLASS,
                &builtins::type_detail(ty),
                &builtins::type_markdown(ty),
                "2_",
            ));
        }
        for mac in builtins::MACROS {
            items.push(completion_item(
                mac.name,
                KIND_FUNCTION,
                &builtins::macro_detail(mac),
                &builtins::macro_markdown(mac),
                "3_",
            ));
        }
        for kw in builtins::KEYWORDS {
            let mut doc = builtins::keyword_markdown(kw);
            if let Some(ty) = builtins::find_type(kw.name) {
                doc.push_str("\n\n---\n\n");
                doc.push_str(&builtins::type_markdown(ty));
            }
            items.push(completion_item(
                kw.name,
                KIND_KEYWORD,
                &builtins::keyword_detail(kw),
                &doc,
                "4_",
            ));
        }
        Ok(JsonValue::Array(items))
    }

    // ── 悬停提示 ──

    fn handle_hover(&mut self, params: Option<&JsonValue>) -> Result<JsonValue, RpcError> {
        let uri = extract_uri(params).ok_or_else(|| {
            RpcError::invalid_params("`textDocument/hover` 缺少 `textDocument.uri`")
        })?;
        let position = params
            .and_then(|p| parse_position(p.get("position")))
            .ok_or_else(|| {
                RpcError::invalid_params("`textDocument/hover` 缺少合法的 `position`")
            })?;
        self.ensure_analysis(&uri);
        let Some(doc) = self.documents.get(&uri) else {
            return Ok(JsonValue::Null);
        };
        let offset = offset_at(&doc.text, position);
        let Some((start, end)) = word_at(&doc.text, offset) else {
            return Ok(JsonValue::Null);
        };
        let name = &doc.text[start..end];
        let rest = doc.text[end..].trim_start();
        let followed_by_bang = rest.starts_with('!') || rest.starts_with('！');
        let program = doc.analysis.as_ref().map(|analysis| &analysis.program);
        let Some(markdown) = hover_markdown(name, followed_by_bang, program) else {
            return Ok(JsonValue::Null);
        };
        let range = range_json(position_at(&doc.text, start), position_at(&doc.text, end));
        Ok(object(vec![
            ("contents", markup_content(&markdown)),
            ("range", range),
        ]))
    }

    // ── 文档格式化 ──

    fn handle_formatting(&self, params: Option<&JsonValue>) -> Result<JsonValue, RpcError> {
        let uri = extract_uri(params).ok_or_else(|| {
            RpcError::invalid_params("`textDocument/formatting` 缺少 `textDocument.uri`")
        })?;
        let text = match self.documents.get(&uri) {
            Some(doc) => doc.text.clone(),
            None => return Err(RpcError::invalid_params(format!("文档尚未打开：{uri}"))),
        };
        match xiuyu_fmt::format_source(&text) {
            Ok(formatted) => {
                // 防御性处理：若格式化器仍为占位实现并返回空串，绝不覆盖非空文档。
                if formatted.is_empty() && !text.trim().is_empty() {
                    return Ok(JsonValue::Array(Vec::new()));
                }
                let range = range_json(
                    Position {
                        line: 0,
                        character: 0,
                    },
                    position_at(&text, text.len()),
                );
                Ok(JsonValue::Array(vec![object(vec![
                    ("range", range),
                    ("newText", JsonValue::from(formatted)),
                ])]))
            }
            Err(_) => Ok(JsonValue::Array(Vec::new())),
        }
    }
}

// ────────────────────────────── 悬停与补全内容构建 ──────────────────────────────

fn hover_markdown(name: &str, followed_by_bang: bool, program: Option<&Program>) -> Option<String> {
    // 1. 关键字（`空` 同时是内置单元类型，合并展示两份文档）。
    if let Some(doc) = builtins::find_keyword(name) {
        let mut text = builtins::keyword_markdown(doc);
        if let Some(ty) = builtins::find_type(name) {
            text.push_str("\n\n---\n\n");
            text.push_str(&builtins::type_markdown(ty));
        }
        return Some(text);
    }
    // 2. 宏调用：名字后紧跟 `!`（兼容全角 `！`）。
    if followed_by_bang {
        if let Some(doc) = builtins::find_macro(&format!("{name}!")) {
            return Some(builtins::macro_markdown(doc));
        }
    }
    // 3. 当前文档定义的函数、结构体、枚举、特质、常量与类型别名。
    if let Some(program) = program {
        if let Some(text) = user_item_markdown(program, name) {
            return Some(text);
        }
    }
    // 4. 内置类型。
    if let Some(doc) = builtins::find_type(name) {
        return Some(builtins::type_markdown(doc));
    }
    // 5. 兜底：即使未检测到 `!`，若名字是内置宏名也给出文档。
    if let Some(doc) = builtins::find_macro(&format!("{name}!")) {
        return Some(builtins::macro_markdown(doc));
    }
    None
}

fn find_user_item<'a>(items: &'a [Item], name: &str) -> Option<(&'a Item, &'a ItemKind)> {
    for item in items {
        let matched = match &item.kind {
            ItemKind::Fn(f) => f.name.name == name,
            ItemKind::Struct(s) => s.name.name == name,
            ItemKind::Enum(e) => e.name.name == name,
            ItemKind::Trait(t) => t.name.name == name,
            ItemKind::Const(c) => c.name.name == name,
            ItemKind::TypeAlias(a) => a.name.name == name,
            _ => false,
        };
        if matched {
            return Some((item, &item.kind));
        }
        if let ItemKind::Mod(m) = &item.kind {
            if let Some(inner) = &m.items {
                if let Some(found) = find_user_item(inner, name) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn user_item_markdown(program: &Program, name: &str) -> Option<String> {
    let (item, kind) = find_user_item(&program.items, name)?;
    let vis = vis_prefix(&item.vis);
    match kind {
        ItemKind::Fn(f) => Some(format!(
            "**`{}`** — 函数（定义于当前文档）\n\n```xiuyu\n{}{}\n```",
            f.name.name,
            vis,
            fn_signature(f)
        )),
        ItemKind::Struct(s) => Some(format!(
            "**`{}`** — 结构体（定义于当前文档）\n\n```xiuyu\n{}\n```",
            s.name.name,
            struct_definition_text(&item.vis, s)
        )),
        ItemKind::Enum(e) => Some(format!(
            "**`{}`** — 枚举（定义于当前文档）\n\n```xiuyu\n{}\n```",
            e.name.name,
            enum_definition_text(&item.vis, e)
        )),
        ItemKind::Trait(t) => Some(format!(
            "**`{}`** — 特质（定义于当前文档）\n\n```xiuyu\n{}\n```",
            t.name.name,
            trait_definition_text(&item.vis, t)
        )),
        ItemKind::Const(c) => {
            let keyword = if c.is_static { "静态" } else { "常量" };
            Some(format!(
                "**`{}`** — {}（定义于当前文档）\n\n```xiuyu\n{}{}\n```",
                c.name.name,
                keyword,
                vis,
                const_signature(c)
            ))
        }
        ItemKind::TypeAlias(a) => Some(format!(
            "**`{}`** — 类型别名（定义于当前文档）\n\n```xiuyu\n{}{}\n```",
            a.name.name,
            vis,
            alias_signature(a)
        )),
        ItemKind::Impl(_) | ItemKind::Mod(_) | ItemKind::Use(_) => None,
    }
}

fn collect_user_completions(items: &[Item], out: &mut Vec<JsonValue>) {
    for item in items {
        let vis = vis_prefix(&item.vis);
        match &item.kind {
            ItemKind::Fn(f) => {
                let sig = format!("{}{}", vis, fn_signature(f));
                let doc = format!("```xiuyu\n{sig}\n```");
                out.push(completion_item(&f.name.name, KIND_FUNCTION, &sig, &doc, "1_"));
            }
            ItemKind::Struct(s) => {
                let detail = format!("结构 {}{}", s.name.name, generics_text(&s.generics));
                let doc = format!("```xiuyu\n{}\n```", struct_definition_text(&item.vis, s));
                out.push(completion_item(&s.name.name, KIND_STRUCT, &detail, &doc, "1_"));
            }
            ItemKind::Enum(e) => {
                let detail = format!("枚举 {}{}", e.name.name, generics_text(&e.generics));
                let doc = format!("```xiuyu\n{}\n```", enum_definition_text(&item.vis, e));
                out.push(completion_item(&e.name.name, KIND_ENUM, &detail, &doc, "1_"));
            }
            ItemKind::Trait(t) => {
                let detail = format!("特质 {}{}", t.name.name, generics_text(&t.generics));
                let doc = format!("```xiuyu\n{}\n```", trait_definition_text(&item.vis, t));
                out.push(completion_item(
                    &t.name.name,
                    KIND_INTERFACE,
                    &detail,
                    &doc,
                    "1_",
                ));
            }
            ItemKind::Const(c) => {
                let sig = format!("{}{}", vis, const_signature(c));
                let doc = format!("```xiuyu\n{sig}\n```");
                out.push(completion_item(&c.name.name, KIND_CONSTANT, &sig, &doc, "1_"));
            }
            ItemKind::TypeAlias(a) => {
                let sig = format!("{}{}", vis, alias_signature(a));
                let doc = format!("```xiuyu\n{sig}\n```");
                out.push(completion_item(&a.name.name, KIND_CLASS, &sig, &doc, "1_"));
            }
            ItemKind::Impl(_) | ItemKind::Use(_) => {}
            ItemKind::Mod(m) => {
                if let Some(inner) = &m.items {
                    collect_user_completions(inner, out);
                }
            }
        }
    }
}

fn completion_item(
    label: &str,
    kind: i64,
    detail: &str,
    documentation: &str,
    sort_prefix: &str,
) -> JsonValue {
    object(vec![
        ("label", JsonValue::from(label)),
        ("kind", JsonValue::from(kind)),
        ("detail", JsonValue::from(detail)),
        ("documentation", markup_content(documentation)),
        ("sortText", JsonValue::from(format!("{sort_prefix}{label}"))),
    ])
}

// ────────────────────────────── AST 文本渲染 ──────────────────────────────

fn vis_prefix(vis: &Visibility) -> &'static str {
    match vis {
        Visibility::Public => "公开 ",
        Visibility::Private => "",
    }
}

fn generics_text(generics: &[GenericParam]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = generics
        .iter()
        .map(|g| {
            let mut text = String::new();
            if g.is_lifetime && !g.name.name.starts_with('\'') {
                text.push('\'');
            }
            text.push_str(&g.name.name);
            if !g.bounds.is_empty() {
                let bounds: Vec<String> = g.bounds.iter().map(|b| b.full_name()).collect();
                text.push_str(": ");
                text.push_str(&bounds.join(" + "));
            }
            text
        })
        .collect();
    format!("<{}>", parts.join(", "))
}

fn type_expr_to_text(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeKind::Path(path) => path
            .segments
            .iter()
            .map(|seg| {
                if seg.generics.is_empty() {
                    seg.ident.name.clone()
                } else {
                    let args: Vec<String> = seg.generics.iter().map(type_expr_to_text).collect();
                    format!("{}<{}>", seg.ident.name, args.join(", "))
                }
            })
            .collect::<Vec<_>>()
            .join("::"),
        TypeKind::Ref {
            lifetime,
            is_mut,
            inner,
        } => {
            let mut text = String::from("&");
            if let Some(lt) = lifetime {
                if !lt.starts_with('\'') {
                    text.push('\'');
                }
                text.push_str(lt);
                text.push(' ');
            }
            if *is_mut {
                text.push_str("可变 ");
            }
            text.push_str(&type_expr_to_text(inner));
            text
        }
        TypeKind::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(type_expr_to_text).collect();
            format!("({})", parts.join(", "))
        }
        TypeKind::Array { elem, len } => {
            format!("[{}; {}]", type_expr_to_text(elem), len)
        }
        TypeKind::Slice(elem) => format!("[{}]", type_expr_to_text(elem)),
        TypeKind::FnPtr { params, ret } => {
            let parts: Vec<String> = params.iter().map(type_expr_to_text).collect();
            match ret {
                Some(ret) => format!("函数({}) -> {}", parts.join(", "), type_expr_to_text(ret)),
                None => format!("函数({})", parts.join(", ")),
            }
        }
        TypeKind::Unit => "空".to_string(),
        TypeKind::SelfType => "本型".to_string(),
        TypeKind::Infer => "_".to_string(),
    }
}

fn fn_param_text(param: &FnParam) -> String {
    match param {
        FnParam::SelfParam { is_ref, is_mut, .. } => {
            let mut text = String::new();
            if *is_ref {
                text.push('&');
                if *is_mut {
                    text.push_str("可变 ");
                }
            } else if *is_mut {
                text.push_str("可变 ");
            }
            text.push_str("自身");
            text
        }
        FnParam::Typed {
            name, is_mut, ty, ..
        } => {
            let mut text = String::new();
            if *is_mut {
                text.push_str("可变 ");
            }
            text.push_str(&name.name);
            text.push_str(": ");
            text.push_str(&type_expr_to_text(ty));
            text
        }
    }
}

fn fn_signature(f: &FnItem) -> String {
    let mut text = String::new();
    if f.is_async {
        text.push_str("异步 ");
    }
    if f.is_unsafe {
        text.push_str("不安全 ");
    }
    text.push_str("函数 ");
    text.push_str(&f.name.name);
    text.push_str(&generics_text(&f.generics));
    text.push('(');
    let params: Vec<String> = f.params.iter().map(fn_param_text).collect();
    text.push_str(&params.join(", "));
    text.push(')');
    if let Some(ret) = &f.ret_ty {
        text.push_str(" -> ");
        text.push_str(&type_expr_to_text(ret));
    }
    if f.body.is_none() {
        text.push(';');
    }
    text
}

fn struct_definition_text(vis: &Visibility, s: &StructItem) -> String {
    let mut text = format!(
        "{}结构 {}{}",
        vis_prefix(vis),
        s.name.name,
        generics_text(&s.generics)
    );
    if s.fields.is_empty() {
        text.push(';');
    } else {
        text.push_str(" {\n");
        for field in &s.fields {
            text.push_str(&format!(
                "    {}{}: {},\n",
                vis_prefix(&field.vis),
                field.name.name,
                type_expr_to_text(&field.ty)
            ));
        }
        text.push('}');
    }
    text
}

fn enum_definition_text(vis: &Visibility, e: &EnumItem) -> String {
    let mut text = format!(
        "{}枚举 {}{} {{\n",
        vis_prefix(vis),
        e.name.name,
        generics_text(&e.generics)
    );
    for variant in &e.variants {
        match &variant.kind {
            VariantKind::Unit => {
                text.push_str(&format!("    {},\n", variant.name.name));
            }
            VariantKind::Tuple(types) => {
                let parts: Vec<String> = types.iter().map(type_expr_to_text).collect();
                text.push_str(&format!("    {}({}),\n", variant.name.name, parts.join(", ")));
            }
            VariantKind::Struct(fields) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|field| {
                        format!(
                            "{}{}: {}",
                            vis_prefix(&field.vis),
                            field.name.name,
                            type_expr_to_text(&field.ty)
                        )
                    })
                    .collect();
                text.push_str(&format!(
                    "    {} {{ {} }},\n",
                    variant.name.name,
                    parts.join(", ")
                ));
            }
        }
    }
    text.push('}');
    text
}

fn trait_definition_text(vis: &Visibility, t: &TraitItem) -> String {
    let mut text = format!(
        "{}特质 {}{} {{\n",
        vis_prefix(vis),
        t.name.name,
        generics_text(&t.generics)
    );
    for method in &t.methods {
        let sig = fn_signature(method);
        if method.body.is_some() {
            text.push_str(&format!(
                "    {} {{ ... }}\n",
                sig.trim_end_matches(';')
            ));
        } else {
            text.push_str(&format!("    {sig}\n"));
        }
    }
    text.push('}');
    text
}

fn const_signature(c: &ConstItem) -> String {
    let mut text = String::new();
    if c.is_static {
        text.push_str("静态 ");
    } else {
        text.push_str("常量 ");
    }
    if c.is_mut {
        text.push_str("可变 ");
    }
    text.push_str(&c.name.name);
    text.push_str(": ");
    text.push_str(&type_expr_to_text(&c.ty));
    text
}

fn alias_signature(a: &TypeAliasItem) -> String {
    format!(
        "类型 {}{} = {}",
        a.name.name,
        generics_text(&a.generics),
        type_expr_to_text(&a.ty)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── 位置换算测试 ──

    #[test]
    fn test_position_at_utf16_chinese() {
        let text = "让 甲 = 1;\n打印行!(\"你好\");";
        assert_eq!(position_at(text, 0), Position { line: 0, character: 0 });
        // "让 " 占 1 + 1 个 UTF-16 unit，"甲" 从字符列 2 开始。
        assert_eq!(position_at(text, 4), Position { line: 0, character: 2 });
        // 第二行起始字节偏移为 13（UTF-8 字节）。
        assert_eq!(text.as_bytes()[13], b'\xe6');
        assert_eq!(position_at(text, 13), Position { line: 1, character: 0 });
        // "打印行" 共 3 个中文 => 3 个 UTF-16 unit。
        assert_eq!(position_at(text, 13 + 9), Position { line: 1, character: 3 });
        // 文本末尾：打印行!( "你好" ); => 3 + 1 + 1 + 1 + 2 + 1 + 1 + 1 = 11
        assert_eq!(position_at(text, text.len()), Position { line: 1, character: 11 });
        // 越过末尾与落在多字节字符中间时钳制到合法边界。
        assert_eq!(position_at(text, text.len() + 99), Position { line: 1, character: 11 });
        assert_eq!(position_at(text, 14), Position { line: 1, character: 0 });
    }

    #[test]
    fn test_position_at_utf16_emoji() {
        // emoji（U+1F600）在 UTF-8 中占 4 字节，在 UTF-16 中占 2 个 code unit。
        let text = "😀甲";
        assert_eq!(position_at(text, 0), Position { line: 0, character: 0 });
        assert_eq!(position_at(text, 4), Position { line: 0, character: 2 });
        assert_eq!(position_at(text, 7), Position { line: 0, character: 3 });
        let multi = "a😀b\n😀c";
        assert_eq!(position_at(multi, 5), Position { line: 0, character: 3 });
        assert_eq!(position_at(multi, 7), Position { line: 1, character: 0 });
        assert_eq!(position_at(multi, 11), Position { line: 1, character: 2 });
        assert_eq!(position_at(multi, multi.len()), Position { line: 1, character: 3 });
    }

    #[test]
    fn test_offset_at_roundtrip_and_clamping() {
        let text = "让 甲 = \"你好😀\";\n打印行!(\"🚀\", 甲);";
        for (offset, _) in text.char_indices() {
            let pos = position_at(text, offset);
            assert_eq!(
                offset_at(text, pos),
                offset,
                "字节偏移 {offset} 经 UTF-16 位置往返后不一致"
            );
        }
        // 行号越界钳制到文档末尾。
        assert_eq!(offset_at(text, Position { line: 99, character: 0 }), text.len());
        // 列号越界钳制到行尾（换行符之前）。
        let first_line_end = text.find('\n').unwrap();
        assert_eq!(
            offset_at(text, Position { line: 0, character: 999 }),
            first_line_end
        );
        // 落在 emoji 代理对中间时钳制到字符起始处。
        assert_eq!(offset_at("😀x", Position { line: 0, character: 1 }), 0);
        assert_eq!(offset_at("😀x", Position { line: 0, character: 2 }), 4);
    }

    #[test]
    fn test_word_at_identifiers() {
        let text = "让 计数器_甲 = 42;";
        // 光标落在标识符内部。
        let start = text.find("计数器").unwrap();
        assert_eq!(word_at(text, start), Some((start, start + "计数器_甲".len())));
        // 光标紧跟在标识符之后（停在空格上）也能命中左侧标识符。
        let after = start + "计数器_甲".len();
        assert_eq!(word_at(text, after), Some((start, after)));
        // 光标停在分号上时命中紧邻左侧的数字字面量 `42`。
        let semi = text.find(';').unwrap();
        assert_eq!(word_at(text, semi), Some((semi - 2, semi)));
        // 落在多字节字符中间时先钳制到字符边界，命中该字符所在的标识符。
        assert_eq!(word_at(text, 2), Some((0, 3)));
        // 运算符 `=`（左右均非标识符字符）处没有可悬停的标识符。
        let eq = text.find('=').unwrap();
        assert_eq!(word_at(text, eq), None);
        assert_eq!(word_at("让 甲", 0), Some((0, 3)));
        assert_eq!(word_at("()", 0), None);
        assert_eq!(word_at("", 0), None);
        // `主()`：光标在括号上应命中 `主`。
        assert_eq!(word_at("函数 主()", "函数 主".len()), Some((7, 10)));
    }

    #[test]
    fn test_span_range_json_utf16_and_zero_width() {
        let text = "😀错误";
        // "😀" 占 4 字节 / 2 units；"错误" 从字节 4 到 10，UTF-16 列 2..4。
        let range = span_range_json(text, Span::new(FileId(0), 4, 10));
        assert_eq!(range.get("start").unwrap().get_i64("line"), Some(0));
        assert_eq!(range.get("start").unwrap().get_i64("character"), Some(2));
        assert_eq!(range.get("end").unwrap().get_i64("character"), Some(4));
        // 空区间（如文件末尾缺分号）扩展一个字符以避免不可见。
        let zero = span_range_json(text, Span::new(FileId(0), 0, 0));
        assert_eq!(zero.get("start").unwrap().get_i64("character"), Some(0));
        assert_eq!(zero.get("end").unwrap().get_i64("character"), Some(2));
        // 越界区间被钳制到文档末尾。
        let clamped = span_range_json(text, Span::new(FileId(0), 100, 200));
        assert_eq!(clamped.get("start").unwrap().get_i64("character"), Some(4));
        assert_eq!(clamped.get("end").unwrap().get_i64("character"), Some(4));
    }

    // ── 编译器流水线测试 ──

    #[test]
    fn test_analyze_clean_program() {
        let src = r#"函数 加(甲: 整64, 乙: 整64) -> 整64 {
    甲 + 乙
}

函数 主() {
    让 结果 = 加(1, 2);
    打印行!("{}", 结果);
}
"#;
        let analysis = analyze(src);
        assert!(
            analysis.diagnostics.is_empty(),
            "合法程序不应产生诊断：{:#?}",
            analysis.diagnostics
        );
    }

    #[test]
    fn test_analyze_type_mismatch_0308() {
        let src = "函数 主() {\n    让 甲: 整64 = \"你好\";\n}\n";
        let analysis = analyze(src);
        let diag = analysis
            .diagnostics
            .iter()
            .find(|d| d.code.as_deref() == Some("锈0308"))
            .unwrap_or_else(|| panic!("期望 锈0308，实际得到：{:#?}", analysis.diagnostics));
        assert_eq!(diag.severity, Severity::Error);
        assert!(diag.message.contains("类型不匹配"), "{}", diag.message);
        assert!(diag.help.is_some() || !diag.notes.is_empty());
        let message = diagnostic_message(diag);
        assert!(message.contains("类型不匹配"), "{message}");
    }

    #[test]
    fn test_analyze_move_error_0382() {
        let src = "函数 主() {\n    让 甲 = 字串::从(\"你好\");\n    让 乙 = 甲;\n    让 丙 = 甲;\n}\n";
        let analysis = analyze(src);
        let diag = analysis
            .diagnostics
            .iter()
            .find(|d| d.code.as_deref() == Some("锈0382"))
            .unwrap_or_else(|| panic!("期望 锈0382，实际得到：{:#?}", analysis.diagnostics));
        assert!(diag.message.contains("已被移动"), "{}", diag.message);
        let message = diagnostic_message(diag);
        assert!(message.contains("建议"), "诊断消息应包含修复建议：{message}");
        assert!(message.contains("克隆") || message.contains("引用"), "{message}");
    }

    #[test]
    fn test_analyze_syntax_error_is_reported() {
        let src = "函数 主() {\n    让 甲 = ;\n}\n";
        let analysis = analyze(src);
        assert!(!analysis.diagnostics.is_empty());
        assert!(analysis
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Error));
        assert!(analysis
            .diagnostics
            .iter()
            .filter_map(|d| d.code.as_deref())
            .any(|code| code.starts_with("锈01") || code.starts_with("锈00")));
    }

    // ── 协议处理测试 ──

    fn request(id: i64, method: &str, params: JsonValue) -> JsonValue {
        object(vec![
            ("jsonrpc", JsonValue::from("2.0")),
            ("id", JsonValue::from(id)),
            ("method", JsonValue::from(method)),
            ("params", params),
        ])
    }

    fn notification(method: &str, params: JsonValue) -> JsonValue {
        object(vec![
            ("jsonrpc", JsonValue::from("2.0")),
            ("method", JsonValue::from(method)),
            ("params", params),
        ])
    }

    fn did_open_params(uri: &str, version: i64, text: &str) -> JsonValue {
        object(vec![(
            "textDocument",
            object(vec![
                ("uri", JsonValue::from(uri)),
                ("languageId", JsonValue::from("xiuyu")),
                ("version", JsonValue::from(version)),
                ("text", JsonValue::from(text)),
            ]),
        )])
    }

    fn init_server() -> LanguageServer {
        let mut server = LanguageServer::new();
        let out = server.handle_message(&request(
            1,
            "initialize",
            object(vec![("processId", JsonValue::Null)]),
        ));
        assert_eq!(out.len(), 1);
        assert!(out[0].get("result").is_some());
        server
    }

    fn open_and_diagnostics(server: &mut LanguageServer, uri: &str, text: &str) -> Vec<JsonValue> {
        let out = server.handle_message(&notification(
            "textDocument/didOpen",
            did_open_params(uri, 1, text),
        ));
        assert_eq!(out.len(), 1, "didOpen 应发布一条诊断通知");
        assert_eq!(
            out[0].get_str("method"),
            Some("textDocument/publishDiagnostics")
        );
        out[0]
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JsonValue::as_array)
            .expect("诊断通知应包含 diagnostics 数组")
            .to_vec()
    }

    fn diagnostic_codes(diagnostics: &[JsonValue]) -> Vec<String> {
        diagnostics
            .iter()
            .filter_map(|d| d.get_str("code").map(str::to_string))
            .collect()
    }

    #[test]
    fn test_lifecycle_and_capabilities() {
        let mut server = LanguageServer::new();
        // 未初始化时的请求应返回 -32002。
        let out = server.handle_message(&request(
            1,
            "textDocument/hover",
            object(vec![]),
        ));
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].get("error").and_then(|e| e.get_i64("code")),
            Some(ERR_SERVER_NOT_INITIALIZED)
        );

        // initialize 请求返回能力声明。
        let out = server.handle_message(&request(
            1,
            "initialize",
            object(vec![("clientInfo", object(vec![("name", JsonValue::from("vscode"))]))]),
        ));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].get("id").and_then(JsonValue::as_i64), Some(1));
        let caps = out[0]
            .get("result")
            .and_then(|r| r.get("capabilities"))
            .expect("initialize 结果应包含 capabilities");
        assert_eq!(caps.get_i64("textDocumentSync"), Some(1));
        assert!(caps.get("completionProvider").is_some());
        assert_eq!(
            caps.get("hoverProvider").and_then(|v| match v {
                JsonValue::Bool(b) => Some(*b),
                _ => None,
            }),
            Some(true)
        );
        assert_eq!(
            caps.get("documentFormattingProvider").and_then(|v| match v {
                JsonValue::Bool(b) => Some(*b),
                _ => None,
            }),
            Some(true)
        );
        assert_eq!(
            out[0]
                .get("result")
                .and_then(|r| r.get("serverInfo"))
                .and_then(|s| s.get_str("name")),
            Some("xiuyu-lsp")
        );

        // initialized 通知不产生响应。
        assert!(server
            .handle_message(&notification("initialized", object(vec![])))
            .is_empty());

        // 未知请求返回 -32601。
        let out = server.handle_message(&request(2, "textDocument/不存在的请求", object(vec![])));
        assert_eq!(
            out[0].get("error").and_then(|e| e.get_i64("code")),
            Some(ERR_METHOD_NOT_FOUND)
        );

        // shutdown 返回 null 结果。
        let out = server.handle_message(&request(3, "shutdown", object(vec![])));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].get("result"), Some(&JsonValue::Null));
        // shutdown 之后的请求应返回 -32600。
        let out = server.handle_message(&request(4, "textDocument/completion", object(vec![])));
        assert_eq!(
            out[0].get("error").and_then(|e| e.get_i64("code")),
            Some(ERR_INVALID_REQUEST)
        );
        // exit 不产生响应，并标记退出。
        assert!(server.handle_message(&notification("exit", object(vec![]))).is_empty());
        assert!(server.exit_requested);
    }

    #[test]
    fn test_did_open_type_error_with_utf16_positions() {
        let mut server = init_server();
        let src = "函数 主() {\n    让 甲乙: 整64 = \"锈语😀\";\n}\n";
        let diagnostics = open_and_diagnostics(&mut server, "file:///类型.xy", src);
        let type_diag = diagnostics
            .iter()
            .find(|d| d.get_str("code") == Some("锈0308"))
            .unwrap_or_else(|| panic!("期望 锈0308 诊断，实际为 {diagnostics:#?}"));
        assert_eq!(type_diag.get_str("source"), Some("xiuyu"));
        assert_eq!(type_diag.get_i64("severity"), Some(1));
        let message = type_diag.get_str("message").unwrap();
        assert!(message.contains("类型不匹配"), "{message}");
        assert!(
            message.contains("整64") && (message.contains("串片") || message.contains("字串")),
            "{message}"
        );
        assert!(message.contains("建议") || message.contains("请"), "{message}");

        let range = type_diag.get("range").unwrap();
        let start = range.get("start").unwrap();
        let end = range.get("end").unwrap();
        assert_eq!(start.get_i64("line"), Some(1));
        assert_eq!(end.get_i64("line"), Some(1));
        // 行前缀 `    让 甲乙: 整64 = ` 的 UTF-16 长度为 16。
        assert_eq!(start.get_i64("character"), Some(16));
        // 字面量 `"锈语😀"` 的 UTF-16 长度为 1 + 1 + 1 + 2 + 1 = 6，因此结束列为 22。
        assert_eq!(end.get_i64("character"), Some(22));

        // 发布通知应携带文档版本。
        let out = server.handle_message(&notification(
            "textDocument/didOpen",
            did_open_params("file:///类型.xy", 7, src),
        ));
        assert_eq!(
            out[0]
                .get("params")
                .and_then(|p| p.get_i64("version")),
            Some(7)
        );
    }

    #[test]
    fn test_did_open_move_error_and_full_change_clears() {
        let mut server = init_server();
        let uri = "file:///借用.xy";
        let bad = "函数 主() {\n    让 甲 = 字串::从(\"你好\");\n    让 乙 = 甲;\n    让 丙 = 甲;\n}\n";
        let diagnostics = open_and_diagnostics(&mut server, uri, bad);
        let codes = diagnostic_codes(&diagnostics);
        assert!(codes.iter().any(|c| c == "锈0382"), "期望 锈0382，实际为 {codes:?}");
        let move_diag = diagnostics
            .iter()
            .find(|d| d.get_str("code") == Some("锈0382"))
            .unwrap();
        let msg = move_diag.get_str("message").unwrap();
        assert!(msg.contains("使用了已被移动的值"), "{msg}");
        assert!(msg.contains("建议"), "诊断消息应附带修复建议：{msg}");

        // 全量同步修复代码：再次发布时诊断清空，版本号更新为 2。
        let fixed = "函数 主() {\n    让 甲 = 字串::从(\"你好\");\n    让 乙 = 甲;\n    让 丙 = 乙;\n}\n";
        let out = server.handle_message(&notification(
            "textDocument/didChange",
            object(vec![
                (
                    "textDocument",
                    object(vec![
                        ("uri", JsonValue::from(uri)),
                        ("version", JsonValue::from(2i64)),
                    ]),
                ),
                (
                    "contentChanges",
                    JsonValue::Array(vec![object(vec![("text", JsonValue::from(fixed))])]),
                ),
            ]),
        ));
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].get("params").and_then(|p| p.get_i64("version")),
            Some(2)
        );
        let diagnostics = out[0]
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JsonValue::as_array)
            .unwrap();
        assert!(
            diagnostics.is_empty(),
            "修复后的代码不应有诊断：{diagnostics:#?}"
        );
    }

    #[test]
    fn test_did_change_incremental_range_change() {
        let mut server = init_server();
        let uri = "file:///增量.xy";
        let src = "函数 主() {\n    让 甲: 整64 = 1;\n}\n";
        let diagnostics = open_and_diagnostics(&mut server, uri, src);
        assert!(diagnostics.is_empty(), "初始代码应无诊断：{diagnostics:#?}");

        // 第 1 行（0-based）中 `1` 位于 UTF-16 列 15..16（UTF-8 字节偏移为 21）。
        let line1 = src.lines().nth(1).unwrap();
        let one_offset = line1.find('1').unwrap();
        assert_eq!(one_offset, 21);
        assert_eq!(position_at(line1, one_offset).character, 15);
        let out = server.handle_message(&notification(
            "textDocument/didChange",
            object(vec![
                (
                    "textDocument",
                    object(vec![
                        ("uri", JsonValue::from(uri)),
                        ("version", JsonValue::from(2i64)),
                    ]),
                ),
                (
                    "contentChanges",
                    JsonValue::Array(vec![object(vec![
                        (
                            "range",
                            object(vec![
                                (
                                    "start",
                                    object(vec![
                                        ("line", JsonValue::from(1i64)),
                                        ("character", JsonValue::from(15i64)),
                                    ]),
                                ),
                                (
                                    "end",
                                    object(vec![
                                        ("line", JsonValue::from(1i64)),
                                        ("character", JsonValue::from(16i64)),
                                    ]),
                                ),
                            ]),
                        ),
                        ("text", JsonValue::from("\"你好\"")),
                    ])]),
                ),
            ]),
        ));
        assert_eq!(out.len(), 1);
        let diagnostics = out[0]
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JsonValue::as_array)
            .unwrap();
        assert!(
            diagnostic_codes(diagnostics).iter().any(|c| c == "锈0308"),
            "增量修改为字符串后应产生 锈0308：{diagnostics:#?}"
        );
    }

    #[test]
    fn test_did_save_and_did_close() {
        let mut server = init_server();
        let uri = "file:///保存.xy";
        let clean = "函数 主() {\n    让 甲: 整64 = 1;\n}\n";
        let diagnostics = open_and_diagnostics(&mut server, uri, clean);
        assert!(diagnostics.is_empty());

        // didSave 携带新文本（含类型错误）时重新分析并发布诊断。
        let bad = "函数 主() {\n    让 甲: 整64 = \"错误\";\n}\n";
        let out = server.handle_message(&notification(
            "textDocument/didSave",
            object(vec![
                (
                    "textDocument",
                    object(vec![("uri", JsonValue::from(uri))]),
                ),
                ("text", JsonValue::from(bad)),
            ]),
        ));
        assert_eq!(out.len(), 1);
        let diagnostics = out[0]
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JsonValue::as_array)
            .unwrap();
        assert!(diagnostic_codes(diagnostics).iter().any(|c| c == "锈0308"));

        // didClose 清除文档并发布空诊断列表（不带 version）。
        let out = server.handle_message(&notification(
            "textDocument/didClose",
            object(vec![(
                "textDocument",
                object(vec![("uri", JsonValue::from(uri))]),
            )]),
        ));
        assert_eq!(out.len(), 1);
        let params = out[0].get("params").unwrap();
        assert_eq!(params.get_str("uri"), Some(uri));
        assert!(params.get("version").is_none());
        let diagnostics = params.get("diagnostics").and_then(JsonValue::as_array).unwrap();
        assert!(diagnostics.is_empty());
        assert!(!server.documents.contains_key(uri));
    }

    #[test]
    fn test_completion_includes_builtins_and_user_items() {
        let mut server = init_server();
        let uri = "file:///补全.xy";
        let src = r#"结构 问候者 {
    名字: 字串,
}

枚举 形状 {
    圆形(浮64),
    矩形 { 宽: 浮64, 高: 浮64 },
}

特质 可问候 {
    函数 问候(&自身) -> 字串;
}

模块 工具 {
    公开 函数 平方(数: 整64) -> 整64 {
        数 * 数
    }
}

函数 主() {
    空
}
"#;
        open_and_diagnostics(&mut server, uri, src);
        let out = server.handle_message(&request(
            2,
            "textDocument/completion",
            object(vec![
                (
                    "textDocument",
                    object(vec![("uri", JsonValue::from(uri))]),
                ),
                (
                    "position",
                    object(vec![
                        ("line", JsonValue::from(1i64)),
                        ("character", JsonValue::from(4i64)),
                    ]),
                ),
            ]),
        ));
        assert_eq!(out.len(), 1);
        let items = out[0]
            .get("result")
            .and_then(JsonValue::as_array)
            .expect("completion 应返回补全项数组");

        let find = |label: &str| {
            items
                .iter()
                .find(|item| item.get_str("label") == Some(label))
                .unwrap_or_else(|| panic!("补全项缺少 `{label}`"))
        };

        // 关键字。
        for kw in ["函数", "让", "可变", "匹配", "异步", "等待", "空"] {
            let item = find(kw);
            assert_eq!(item.get_i64("kind"), Some(KIND_KEYWORD), "{kw}");
            assert!(item.get_str("detail").unwrap().contains("关键字"));
        }
        // 36 个关键字 + 22 个非空内置类型 + 7 个内置宏 + 7 个用户项 + 1 个模块内函数。
        let keyword_count = items
            .iter()
            .filter(|i| i.get_i64("kind") == Some(KIND_KEYWORD))
            .count();
        assert_eq!(keyword_count, 36);

        // 内置类型。
        for ty in ["整64", "整数", "字串", "串片", "向量", "选项", "结果", "箱", "布尔"] {
            let item = find(ty);
            assert_eq!(item.get_i64("kind"), Some(KIND_CLASS), "{ty}");
            assert!(item.get_str("detail").unwrap().contains("内置类型"), "{ty}");
        }
        assert!(find("整64").get_str("detail").unwrap().contains("i64"));
        assert!(find("选项").get_str("detail").unwrap().contains("Option<T>"));

        // 内置宏。
        for mac in ["打印!", "打印行!", "格式化!", "向量!", "断言!", "断言相等!", "恐慌!"] {
            let item = find(mac);
            assert_eq!(item.get_i64("kind"), Some(KIND_FUNCTION), "{mac}");
            assert!(item.get_str("detail").unwrap().contains("内置宏"), "{mac}");
        }
        assert!(find("打印行!").get_str("detail").unwrap().contains("println!"));

        // 当前文档中定义的函数、结构体、枚举、特质（含模块内函数）。
        let struct_item = find("问候者");
        assert_eq!(struct_item.get_i64("kind"), Some(KIND_STRUCT));
        assert_eq!(struct_item.get_str("detail"), Some("结构 问候者"));
        let struct_doc = struct_item
            .get("documentation")
            .and_then(|d| d.get_str("value"))
            .unwrap();
        assert!(struct_doc.contains("名字: 字串"), "{struct_doc}");

        let enum_item = find("形状");
        assert_eq!(enum_item.get_i64("kind"), Some(KIND_ENUM));
        let enum_doc = enum_item
            .get("documentation")
            .and_then(|d| d.get_str("value"))
            .unwrap();
        assert!(enum_doc.contains("圆形(浮64)"), "{enum_doc}");
        assert!(enum_doc.contains("矩形 { 宽: 浮64, 高: 浮64 }"), "{enum_doc}");

        let trait_item = find("可问候");
        assert_eq!(trait_item.get_i64("kind"), Some(KIND_INTERFACE));
        let trait_doc = trait_item
            .get("documentation")
            .and_then(|d| d.get_str("value"))
            .unwrap();
        assert!(trait_doc.contains("函数 问候(&自身) -> 字串;"), "{trait_doc}");

        let fn_item = find("主");
        assert_eq!(fn_item.get_i64("kind"), Some(KIND_FUNCTION));
        assert_eq!(fn_item.get_str("detail"), Some("函数 主()"));

        let nested_fn = find("平方");
        assert_eq!(nested_fn.get_str("detail"), Some("公开 函数 平方(数: 整64) -> 整64"));

        // 标签不重复（例如 `空` 只出现一次）。
        let mut labels: Vec<&str> = items.iter().filter_map(|i| i.get_str("label")).collect();
        let total = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), total, "补全项标签不应重复");
    }

    fn hover_at(server: &mut LanguageServer, uri: &str, text: &str, needle: &str, id: i64) -> JsonValue {
        let byte_offset = text.find(needle).unwrap_or_else(|| panic!("找不到 {needle}"));
        let pos = position_at(text, byte_offset);
        let out = server.handle_message(&request(
            id,
            "textDocument/hover",
            object(vec![
                (
                    "textDocument",
                    object(vec![("uri", JsonValue::from(uri))]),
                ),
                (
                    "position",
                    object(vec![
                        ("line", JsonValue::from(pos.line as i64)),
                        ("character", JsonValue::from(pos.character as i64)),
                    ]),
                ),
            ]),
        ));
        assert_eq!(out.len(), 1, "hover 应返回一条响应");
        out[0].get("result").cloned().expect("响应应包含 result")
    }

    #[test]
    fn test_hover_builtin_keyword_type_and_macro() {
        let mut server = init_server();
        let uri = "file:///悬停内置.xy";
        let src = "函数 主() {\n    让 文本: 字串 = 字串::从(\"你好\");\n    打印行!(\"{}\", 文本);\n    让 单位: 空 = 空;\n}\n";
        open_and_diagnostics(&mut server, uri, src);

        // 关键字 `函数`。
        let result = hover_at(&mut server, uri, src, "函数", 10);
        let value = result
            .get("contents")
            .and_then(|c| c.get_str("value"))
            .unwrap();
        assert!(value.contains("关键字"), "{value}");
        assert!(value.contains("`fn`"), "{value}");
        assert!(value.contains("```xiuyu"), "{value}");
        assert!(result.get("range").is_some());

        // 内置类型 `字串`。
        let result = hover_at(&mut server, uri, src, "字串", 11);
        let value = result
            .get("contents")
            .and_then(|c| c.get_str("value"))
            .unwrap();
        assert!(value.contains("内置类型"), "{value}");
        assert!(value.contains("`String`"), "{value}");
        assert!(value.contains("Move"), "{value}");

        // 内置宏 `打印行!`（光标停在宏名上）。
        let result = hover_at(&mut server, uri, src, "打印行", 12);
        let value = result
            .get("contents")
            .and_then(|c| c.get_str("value"))
            .unwrap();
        assert!(value.contains("内置宏"), "{value}");
        assert!(value.contains("`println!`"), "{value}");
        assert!(value.contains("打印行!(格式串"), "{value}");

        // `空` 同时是关键字与内置单元类型，悬停合并文档。
        let result = hover_at(&mut server, uri, src, "空", 13);
        let value = result
            .get("contents")
            .and_then(|c| c.get_str("value"))
            .unwrap();
        assert!(value.contains("关键字"), "{value}");
        assert!(value.contains("内置类型"), "{value}");
        assert!(value.contains("`()`"), "{value}");

        // 光标位于标点符号 `)` 上（左右均非标识符字符）返回 null。
        let out = server.handle_message(&request(
            14,
            "textDocument/hover",
            object(vec![
                (
                    "textDocument",
                    object(vec![("uri", JsonValue::from(uri))]),
                ),
                (
                    "position",
                    object(vec![
                        ("line", JsonValue::from(0i64)),
                        ("character", JsonValue::from(5i64)),
                    ]),
                ),
            ]),
        ));
        assert_eq!(out[0].get("result"), Some(&JsonValue::Null));
    }

    #[test]
    fn test_hover_user_defined_items() {
        let mut server = init_server();
        let uri = "file:///悬停用户.xy";
        let src = r#"结构 点 {
    横: 浮64,
    纵: 浮64,
}

枚举 形状 {
    圆形(浮64),
    矩形 { 宽: 浮64, 高: 浮64 },
}

特质 可问候 {
    函数 问候(&自身) -> 字串;
}

公开 异步 函数 求面积(形状值: 形状) -> 浮64 {
    0.0
}
"#;
        open_and_diagnostics(&mut server, uri, src);

        let value = |result: &JsonValue| -> String {
            result
                .get("contents")
                .and_then(|c| c.get_str("value"))
                .map(str::to_string)
                .unwrap_or_else(|| panic!("hover 没有返回文档：{result:#?}"))
        };

        // 结构体：签名 + 字段列表（光标停在 `点 {` 的标识符上）。
        let result = hover_at(&mut server, uri, src, "点 {", 20);
        let md = value(&result);
        assert!(md.contains("结构体"), "{md}");
        assert!(md.contains("结构 点 {"), "{md}");
        assert!(md.contains("横: 浮64"), "{md}");
        assert!(md.contains("纵: 浮64"), "{md}");

        // 悬停在引用处（函数参数类型 `形状`）也能解析到枚举定义。
        let shape_use = src.rfind("形状").unwrap();
        let pos = position_at(src, shape_use);
        let out = server.handle_message(&request(
            21,
            "textDocument/hover",
            object(vec![
                (
                    "textDocument",
                    object(vec![("uri", JsonValue::from(uri))]),
                ),
                (
                    "position",
                    object(vec![
                        ("line", JsonValue::from(pos.line as i64)),
                        ("character", JsonValue::from(pos.character as i64)),
                    ]),
                ),
            ]),
        ));
        let md = value(&out[0].get("result").cloned().unwrap());
        assert!(md.contains("枚举"), "{md}");
        assert!(md.contains("圆形(浮64)"), "{md}");
        assert!(md.contains("矩形 { 宽: 浮64, 高: 浮64 }"), "{md}");

        // 函数：完整签名（含公开、异步修饰与参数/返回类型）。
        let result = hover_at(&mut server, uri, src, "求面积", 22);
        let md = value(&result);
        assert!(md.contains("函数"), "{md}");
        assert!(
            md.contains("公开 异步 函数 求面积(形状值: 形状) -> 浮64"),
            "{md}"
        );

        // 特质：方法签名列表。
        let result = hover_at(&mut server, uri, src, "可问候", 23);
        let md = value(&result);
        assert!(md.contains("特质"), "{md}");
        assert!(md.contains("函数 问候(&自身) -> 字串;"), "{md}");
    }

    #[test]
    fn test_formatting_returns_full_document_edit() {
        let mut server = init_server();
        let uri = "file:///格式化.xy";
        // 空文档：format_source 返回 Ok("")，应得到一个整文档 TextEdit。
        open_and_diagnostics(&mut server, uri, "");
        let out = server.handle_message(&request(
            30,
            "textDocument/formatting",
            object(vec![
                (
                    "textDocument",
                    object(vec![("uri", JsonValue::from(uri))]),
                ),
                (
                    "options",
                    object(vec![
                        ("tabSize", JsonValue::from(4i64)),
                        ("insertSpaces", JsonValue::from(true)),
                    ]),
                ),
            ]),
        ));
        assert_eq!(out.len(), 1);
        let edits = out[0]
            .get("result")
            .and_then(JsonValue::as_array)
            .expect("formatting 应返回 TextEdit 数组");
        assert_eq!(edits.len(), 1);
        let edit = &edits[0];
        assert_eq!(
            edit.get("newText").and_then(JsonValue::as_str),
            Some(xiuyu_fmt::format_source("").unwrap().as_str())
        );
        let range = edit.get("range").unwrap();
        assert_eq!(range.get("start").unwrap().get_i64("line"), Some(0));
        assert_eq!(range.get("start").unwrap().get_i64("character"), Some(0));
        assert_eq!(range.get("end").unwrap().get_i64("line"), Some(0));
        assert_eq!(range.get("end").unwrap().get_i64("character"), Some(0));

        // 非空合法文档：若格式化器可用则返回整文档替换编辑，范围覆盖末尾。
        let src = "函数 主() {\n    让 甲 = 1;\n}\n";
        open_and_diagnostics(&mut server, uri, src);
        let out = server.handle_message(&request(
            31,
            "textDocument/formatting",
            object(vec![(
                "textDocument",
                object(vec![("uri", JsonValue::from(uri))]),
            )]),
        ));
        let edits = out[0].get("result").and_then(JsonValue::as_array).unwrap();
        match xiuyu_fmt::format_source(src) {
            Ok(formatted) if !formatted.is_empty() => {
                assert_eq!(edits.len(), 1);
                assert_eq!(edits[0].get_str("newText"), Some(formatted.as_str()));
                let end = edits[0].get("range").unwrap().get("end").unwrap();
                // 原文以换行结尾，共 3 行（0-based），文档末尾位于第 3 行第 0 列。
                assert_eq!(end.get_i64("line"), Some(3));
                assert_eq!(end.get_i64("character"), Some(0));
            }
            _ => assert!(edits.is_empty(), "格式化器不可用时不应返回编辑：{edits:#?}"),
        }

        // 语法错误时 format_source 返回 Err，应返回空编辑数组。
        let broken = "函数 主( {";
        open_and_diagnostics(&mut server, uri, broken);
        let out = server.handle_message(&request(
            32,
            "textDocument/formatting",
            object(vec![(
                "textDocument",
                object(vec![("uri", JsonValue::from(uri))]),
            )]),
        ));
        assert!(out[0]
            .get("result")
            .and_then(JsonValue::as_array)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_invalid_params_return_errors() {
        let mut server = init_server();
        let out = server.handle_message(&request(40, "textDocument/hover", object(vec![])));
        assert_eq!(
            out[0].get("error").and_then(|e| e.get_i64("code")),
            Some(ERR_INVALID_PARAMS)
        );
        let out = server.handle_message(&request(
            41,
            "textDocument/completion",
            object(vec![]),
        ));
        assert_eq!(
            out[0].get("error").and_then(|e| e.get_i64("code")),
            Some(ERR_INVALID_PARAMS)
        );
        // 请求作为通知发送时不返回任何响应。
        let out = server.handle_message(&object(vec![
            ("jsonrpc", JsonValue::from("2.0")),
            ("method", JsonValue::from("textDocument/hover")),
            ("params", object(vec![])),
        ]));
        assert!(out.is_empty());
    }
}
