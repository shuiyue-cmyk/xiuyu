//! 端到端集成测试：通过 `Content-Length` 帧在内存流上驱动完整 LSP 会话。

use std::io::Cursor;

use crate::json::{object, JsonValue};
use crate::protocol::{self, Incoming};
use crate::server::{position_at, LanguageServer};

fn frame(message: &JsonValue) -> Vec<u8> {
    let mut buf = Vec::new();
    protocol::write_message(&mut buf, message).unwrap();
    buf
}

fn read_all_output(bytes: &[u8]) -> Vec<JsonValue> {
    let mut cursor = Cursor::new(bytes);
    let mut messages = Vec::new();
    loop {
        match protocol::read_message(&mut cursor).unwrap() {
            Incoming::Eof => break,
            Incoming::Message(value) => messages.push(value),
            Incoming::Malformed(reason) => panic!("服务器输出了非法消息：{reason}"),
        }
    }
    messages
}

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

fn position_param(text: &str, needle: &str) -> JsonValue {
    let byte_offset = text
        .find(needle)
        .unwrap_or_else(|| panic!("测试源码中找不到 `{needle}`"));
    let pos = position_at(text, byte_offset);
    object(vec![
        ("line", JsonValue::from(pos.line as i64)),
        ("character", JsonValue::from(pos.character as i64)),
    ])
}

#[test]
fn test_full_session_over_content_length_transport() {
    let uri = "file:///示例.xy";
    // 同时包含类型不匹配（锈0308）与移动后使用（锈0382）的示例程序。
    let src = r#"函数 主() {
    让 甲: 整64 = "你好";
    让 乙 = 字串::从("锈语");
    让 丙 = 乙;
    让 丁 = 乙;
}
"#;
    let mut input = Vec::new();
    input.extend(frame(&request(
        1,
        "initialize",
        object(vec![
            ("processId", JsonValue::Null),
            ("rootUri", JsonValue::Null),
            (
                "capabilities",
                object(vec![("textDocument", object(vec![]))]),
            ),
        ]),
    )));
    input.extend(frame(&notification("initialized", object(vec![]))));
    input.extend(frame(&notification(
        "textDocument/didOpen",
        object(vec![(
            "textDocument",
            object(vec![
                ("uri", JsonValue::from(uri)),
                ("languageId", JsonValue::from("xiuyu")),
                ("version", JsonValue::from(1i64)),
                ("text", JsonValue::from(src)),
            ]),
        )]),
    )));
    input.extend(frame(&request(
        2,
        "textDocument/completion",
        object(vec![
            (
                "textDocument",
                object(vec![("uri", JsonValue::from(uri))]),
            ),
            ("position", position_param(src, "整64")),
        ]),
    )));
    input.extend(frame(&request(
        3,
        "textDocument/hover",
        object(vec![
            (
                "textDocument",
                object(vec![("uri", JsonValue::from(uri))]),
            ),
            ("position", position_param(src, "字串")),
        ]),
    )));
    input.extend(frame(&request(
        4,
        "textDocument/hover",
        object(vec![
            (
                "textDocument",
                object(vec![("uri", JsonValue::from(uri))]),
            ),
            ("position", position_param(src, "主")),
        ]),
    )));
    input.extend(frame(&request(
        5,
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
    )));
    input.extend(frame(&request(6, "shutdown", object(vec![]))));
    input.extend(frame(&notification("exit", object(vec![]))));

    let mut server = LanguageServer::new();
    let mut output = Vec::new();
    let exit_code = server
        .run(&mut Cursor::new(input), &mut output)
        .expect("stdio 会话不应出现 IO 错误");
    assert_eq!(exit_code, 0, "shutdown 后再 exit 应以退出码 0 结束");

    let messages = read_all_output(&output);
    let responses: Vec<&JsonValue> = messages
        .iter()
        .filter(|m| m.get("id").is_some())
        .collect();
    assert_eq!(responses.len(), 6, "应对 6 个请求各返回一条响应");

    let response_by_id = |id: i64| -> &JsonValue {
        responses
            .iter()
            .find(|m| m.get("id").and_then(JsonValue::as_i64) == Some(id))
            .unwrap_or_else(|| panic!("缺少 id={id} 的响应：{responses:#?}"))
    };

    // 1. initialize 能力声明。
    let init = response_by_id(1);
    let caps = init
        .get("result")
        .and_then(|r| r.get("capabilities"))
        .expect("initialize 响应应包含 capabilities");
    assert_eq!(caps.get_i64("textDocumentSync"), Some(1));
    assert!(caps.get("completionProvider").is_some());
    assert_eq!(caps.get("hoverProvider"), Some(&JsonValue::Bool(true)));
    assert_eq!(
        caps.get("documentFormattingProvider"),
        Some(&JsonValue::Bool(true))
    );

    // 2. 诊断通知：应包含 锈0308 与 锈0382，且带 source/severity/中文消息/建议。
    let publish = messages
        .iter()
        .find(|m| m.get_str("method") == Some("textDocument/publishDiagnostics"))
        .expect("未收到 textDocument/publishDiagnostics 通知");
    let params = publish.get("params").unwrap();
    assert_eq!(params.get_str("uri"), Some(uri));
    assert_eq!(params.get_i64("version"), Some(1));
    let diagnostics = params.get("diagnostics").and_then(JsonValue::as_array).unwrap();
    let codes: Vec<&str> = diagnostics
        .iter()
        .filter_map(|d| d.get_str("code"))
        .collect();
    assert!(codes.contains(&"锈0308"), "缺少类型不匹配诊断：{codes:?}");
    assert!(codes.contains(&"锈0382"), "缺少移动后使用诊断：{codes:?}");
    for diag in diagnostics {
        assert_eq!(diag.get_str("source"), Some("xiuyu"));
        assert_eq!(diag.get_i64("severity"), Some(1));
        let message = diag.get_str("message").unwrap();
        assert!(!message.is_empty());
        assert!(
            message.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "诊断消息应为中文：{message}"
        );
        let range = diag.get("range").unwrap();
        let start = range.get("start").unwrap();
        let end = range.get("end").unwrap();
        assert!(start.get_i64("line").unwrap() >= 0);
        assert!(start.get_i64("character").unwrap() >= 0);
        assert!(end.get_i64("line").unwrap() >= start.get_i64("line").unwrap());
    }
    let move_diag = diagnostics
        .iter()
        .find(|d| d.get_str("code") == Some("锈0382"))
        .unwrap();
    let move_msg = move_diag.get_str("message").unwrap();
    assert!(move_msg.contains("使用了已被移动的值 `乙`"), "{move_msg}");
    assert!(move_msg.contains("建议"), "应附带修复建议：{move_msg}");

    // 3. 自动补全。
    let completion = response_by_id(2);
    let items = completion
        .get("result")
        .and_then(JsonValue::as_array)
        .expect("completion 应返回数组");
    let has_label = |label: &str| items.iter().any(|it| it.get_str("label") == Some(label));
    for expected in ["函数", "整64", "字串", "打印行!", "主"] {
        assert!(has_label(expected), "补全缺少 `{expected}`");
    }

    // 4. 悬停内置类型 `字串`。
    let hover_type = response_by_id(3);
    let hover_value = hover_type
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(|c| c.get_str("value"))
        .expect("悬停应返回 markdown 文档");
    assert!(hover_value.contains("内置类型"), "{hover_value}");
    assert!(hover_value.contains("`String`"), "{hover_value}");

    // 5. 悬停用户定义的函数 `主`。
    let hover_fn = response_by_id(4);
    let hover_value = hover_fn
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(|c| c.get_str("value"))
        .expect("悬停应返回 markdown 文档");
    assert!(hover_value.contains("函数 主()"), "{hover_value}");

    // 6. 格式化：整文档 TextEdit（若格式化器可用）。
    let formatting = response_by_id(5);
    let edits = formatting
        .get("result")
        .and_then(JsonValue::as_array)
        .expect("formatting 应返回 TextEdit 数组");
    match xiuyu_fmt::format_source(src) {
        Ok(formatted) if !formatted.is_empty() => {
            assert_eq!(edits.len(), 1);
            assert_eq!(edits[0].get_str("newText"), Some(formatted.as_str()));
        }
        _ => assert!(edits.is_empty()),
    }

    // 7. shutdown 返回 null。
    let shutdown = response_by_id(6);
    assert_eq!(shutdown.get("result"), Some(&JsonValue::Null));
}

#[test]
fn test_malformed_json_frame_returns_parse_error_and_continues() {
    let mut input = b"Content-Length: 5\r\n\r\n{nope".to_vec();
    input.extend(frame(&request(1, "initialize", object(vec![]))));
    input.extend(frame(&request(2, "shutdown", object(vec![]))));
    input.extend(frame(&notification("exit", object(vec![]))));

    let mut server = LanguageServer::new();
    let mut output = Vec::new();
    let exit_code = server.run(&mut Cursor::new(input), &mut output).unwrap();
    assert_eq!(exit_code, 0);
    let messages = read_all_output(&output);
    assert_eq!(messages.len(), 3);
    // 第一条：解析错误响应，id 为 null，错误码 -32700。
    assert_eq!(messages[0].get("id"), Some(&JsonValue::Null));
    assert_eq!(
        messages[0].get("error").and_then(|e| e.get_i64("code")),
        Some(-32700)
    );
    assert!(messages[0]
        .get("error")
        .and_then(|e| e.get_str("message"))
        .unwrap()
        .contains("解析错误"));
    // 后续消息仍能正常处理。
    assert!(messages[1].get("result").is_some());
    assert_eq!(messages[2].get("result"), Some(&JsonValue::Null));
}

#[test]
fn test_exit_without_shutdown_returns_code_1() {
    let mut input = frame(&request(1, "initialize", object(vec![])));
    input.extend(frame(&notification("exit", object(vec![]))));
    let mut server = LanguageServer::new();
    let mut output = Vec::new();
    let exit_code = server.run(&mut Cursor::new(input), &mut output).unwrap();
    assert_eq!(exit_code, 1, "未收到 shutdown 就 exit 应返回退出码 1");
}

#[test]
fn test_notifications_ignored_before_initialize() {
    let mut input = frame(&notification(
        "textDocument/didOpen",
        object(vec![(
            "textDocument",
            object(vec![
                ("uri", JsonValue::from("file:///未初始化.xy")),
                ("text", JsonValue::from("函数 主() {}")),
            ]),
        )]),
    ));
    input.extend(frame(&request(1, "initialize", object(vec![]))));
    input.extend(frame(&request(2, "shutdown", object(vec![]))));
    input.extend(frame(&notification("exit", object(vec![]))));

    let mut server = LanguageServer::new();
    let mut output = Vec::new();
    let exit_code = server.run(&mut Cursor::new(input), &mut output).unwrap();
    assert_eq!(exit_code, 0);
    let messages = read_all_output(&output);
    assert_eq!(messages.len(), 2, "初始化前的通知应被忽略：{messages:#?}");
    assert_eq!(messages[0].get("id").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(messages[1].get("id").and_then(JsonValue::as_i64), Some(2));
}
