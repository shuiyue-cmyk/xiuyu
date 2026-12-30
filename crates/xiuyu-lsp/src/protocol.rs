//! LSP 基础通信协议：`Content-Length` 消息头的读写与 JSON 负载编解码。

use std::io::{self, BufRead, Write};

use crate::json::{self, JsonValue};

/// 一次读取的结果。
#[derive(Debug)]
pub enum Incoming {
    /// 输入流正常结束（EOF），没有更多消息。
    Eof,
    /// 消息帧已被完整读取，但消息体不是合法的 UTF-8 或 JSON。
    Malformed(String),
    /// 一条合法的 JSON 消息。
    Message(JsonValue),
}

/// 从 `reader` 读取一条 LSP 消息。
///
/// 消息格式为若干 `Header: Value\r\n` 头行、一个空行，随后是 `Content-Length` 字节的
/// JSON 负载。若输入流在消息边界处结束返回 [`Incoming::Eof`]；若帧结构本身损坏
/// （如缺少或非法的 `Content-Length`、消息体被截断），返回 `io::Error`。
pub fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Incoming> {
    let mut content_length: Option<usize> = None;
    let mut saw_header = false;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            if !saw_header {
                return Ok(Incoming::Eof);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "消息头不完整：意外的输入结束",
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if !saw_header {
                // 容忍消息之间多余的空行。
                continue;
            }
            break;
        }
        saw_header = true;
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                let raw = value.trim();
                let len = raw.parse::<usize>().map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("非法的 Content-Length 消息头：`{raw}`"),
                    )
                })?;
                content_length = Some(len);
            }
            // 其余消息头（如 Content-Type）按规范忽略。
        }
    }

    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "消息缺少 Content-Length 消息头")
    })?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let text = match String::from_utf8(body) {
        Ok(text) => text,
        Err(_) => return Ok(Incoming::Malformed("消息体不是合法的 UTF-8".to_string())),
    };
    match json::parse(&text) {
        Ok(value) => Ok(Incoming::Message(value)),
        Err(err) => Ok(Incoming::Malformed(format!("JSON 解析失败：{err}"))),
    }
}

/// 将一条 JSON 消息按 `Content-Length` 帧格式写入 `writer` 并刷新。
///
/// `Content-Length` 的值是 JSON 负载的 UTF-8 字节数（而非字符数）。
pub fn write_message<W: Write>(writer: &mut W, message: &JsonValue) -> io::Result<()> {
    let body = message.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body.as_bytes())?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::object;
    use std::io::Cursor;

    fn encode(message: &JsonValue) -> Vec<u8> {
        let mut buf = Vec::new();
        write_message(&mut buf, message).unwrap();
        buf
    }

    #[test]
    fn test_write_and_read_single_message() {
        let original = object(vec![
            ("jsonrpc", JsonValue::from("2.0")),
            ("id", JsonValue::from(1i64)),
            ("result", JsonValue::from("你好，锈语！😀")),
        ]);
        let bytes = encode(&original);
        let text = String::from_utf8(bytes.clone()).unwrap();
        // 头部使用 \r\n 分隔，Content-Length 是 UTF-8 字节数。
        let body_start = text.find("\r\n\r\n").unwrap() + 4;
        let header = &text[..body_start];
        let body = &text[body_start..];
        assert!(header.starts_with("Content-Length: "));
        assert!(header.contains(&format!("Content-Length: {}", body.len())));
        assert!(header.ends_with("\r\n\r\n"));

        let mut cursor = Cursor::new(bytes);
        match read_message(&mut cursor).unwrap() {
            Incoming::Message(value) => assert_eq!(value, original),
            other => panic!("期望合法消息，实际为 {other:?}"),
        }
        assert!(matches!(read_message(&mut cursor).unwrap(), Incoming::Eof));
    }

    #[test]
    fn test_read_multiple_messages_then_eof() {
        let first = object(vec![("id", JsonValue::from(1i64)), ("method", JsonValue::from("initialize"))]);
        let second = object(vec![("id", JsonValue::from(2i64)), ("method", JsonValue::from("shutdown"))]);
        let mut stream = encode(&first);
        stream.extend(encode(&second));
        let mut cursor = Cursor::new(stream);

        let Incoming::Message(m1) = read_message(&mut cursor).unwrap() else {
            panic!("第一条消息解析失败");
        };
        let Incoming::Message(m2) = read_message(&mut cursor).unwrap() else {
            panic!("第二条消息解析失败");
        };
        assert_eq!(m1, first);
        assert_eq!(m2, second);
        assert!(matches!(read_message(&mut cursor).unwrap(), Incoming::Eof));
    }

    #[test]
    fn test_case_insensitive_header_and_extra_headers() {
        let body = r#"{"jsonrpc":"2.0","method":"initialized"}"#;
        let raw = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let mut cursor = Cursor::new(raw.into_bytes());
        match read_message(&mut cursor).unwrap() {
            Incoming::Message(value) => {
                assert_eq!(value.get_str("method"), Some("initialized"))
            }
            other => panic!("期望合法消息，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_malformed_json_returns_error_and_stream_continues() {
        let bad = b"{not json}";
        let good = object(vec![("id", JsonValue::from(7i64))]);
        let good_bytes = encode(&good);
        let mut stream = format!("Content-Length: {}\r\n\r\n", bad.len()).into_bytes();
        stream.extend_from_slice(bad);
        stream.extend(good_bytes);

        let mut cursor = Cursor::new(stream);
        match read_message(&mut cursor).unwrap() {
            Incoming::Malformed(message) => assert!(message.contains("JSON 解析失败")),
            other => panic!("期望 Malformed，实际为 {other:?}"),
        }
        // 由于帧长度已知，后续消息仍可正常读取。
        match read_message(&mut cursor).unwrap() {
            Incoming::Message(value) => assert_eq!(value, good),
            other => panic!("期望合法消息，实际为 {other:?}"),
        }
        assert!(matches!(read_message(&mut cursor).unwrap(), Incoming::Eof));
    }

    #[test]
    fn test_truncated_body_and_invalid_utf8() {
        let truncated = b"Content-Length: 50\r\n\r\n{}".to_vec();
        let mut cursor = Cursor::new(truncated);
        let err = read_message(&mut cursor).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

        let mut invalid_utf8 = b"Content-Length: 2\r\n\r\n".to_vec();
        invalid_utf8.extend_from_slice(&[0xFF, 0xFE]);
        let mut cursor = Cursor::new(invalid_utf8);
        match read_message(&mut cursor).unwrap() {
            Incoming::Malformed(message) => assert!(message.contains("UTF-8")),
            other => panic!("期望 Malformed，实际为 {other:?}"),
        }

        // 缺少 Content-Length 属于帧级错误。
        let mut cursor = Cursor::new(b"X-Test: 1\r\n\r\n{}".to_vec());
        assert!(read_message(&mut cursor).is_err());
    }
}
