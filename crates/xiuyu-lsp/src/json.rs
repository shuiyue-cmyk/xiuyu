//! 轻量级零依赖 JSON 解析与序列化（用于 LSP JSON-RPC 2.0 通信）。
//!
//! - 解析器完整支持 RFC 8259：对象、数组、字符串（含 `\uXXXX` 与 UTF-16 代理对）、
//!   数字、布尔与 `null`，并带有中文错误信息与字节位置。
//! - 序列化器保留对象键的插入顺序，输出紧凑 JSON，中文与非 ASCII 字符按 UTF-8 原样输出。

use std::fmt;

/// JSON 值。对象使用有序键值对列表保存，保证序列化结果稳定可预测。
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

/// 便捷构造函数：由 `(&str, JsonValue)` 列表创建 JSON 对象。
pub fn object(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

impl JsonValue {
    /// 若为对象且存在键 `key`，返回对应值。
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            JsonValue::Object(entries) => entries
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// 若为对象且 `key` 对应字符串，返回该字符串。
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(JsonValue::as_str)
    }

    /// 若为对象且 `key` 对应整数，返回该整数。
    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(JsonValue::as_i64)
    }

    /// 若为字符串，返回内部 `&str`。
    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// 若为整数值数字，返回 `i64`。
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Number(n) if n.is_finite() && n.fract() == 0.0 => Some(*n as i64),
            _ => None,
        }
    }

    /// 若为非负整数值数字且能放入 `u32`，返回 `u32`。
    pub fn as_u32(&self) -> Option<u32> {
        self.as_i64().and_then(|n| u32::try_from(n).ok())
    }

    /// 若为数组，返回元素切片。
    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

impl From<&str> for JsonValue {
    fn from(value: &str) -> Self {
        JsonValue::String(value.to_string())
    }
}

impl From<String> for JsonValue {
    fn from(value: String) -> Self {
        JsonValue::String(value)
    }
}

impl From<bool> for JsonValue {
    fn from(value: bool) -> Self {
        JsonValue::Bool(value)
    }
}

impl From<i64> for JsonValue {
    fn from(value: i64) -> Self {
        JsonValue::Number(value as f64)
    }
}

impl fmt::Display for JsonValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JsonValue::Null => f.write_str("null"),
            JsonValue::Bool(true) => f.write_str("true"),
            JsonValue::Bool(false) => f.write_str("false"),
            JsonValue::Number(n) => {
                if !n.is_finite() {
                    f.write_str("null")
                } else if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
                    write!(f, "{}", *n as i64)
                } else {
                    write!(f, "{n}")
                }
            }
            JsonValue::String(s) => write_json_string(s, f),
            JsonValue::Array(items) => {
                f.write_str("[")?;
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            JsonValue::Object(entries) => {
                f.write_str("{")?;
                for (idx, (key, value)) in entries.iter().enumerate() {
                    if idx > 0 {
                        f.write_str(",")?;
                    }
                    write_json_string(key, f)?;
                    f.write_str(":")?;
                    write!(f, "{value}")?;
                }
                f.write_str("}")
            }
        }
    }
}

fn write_json_string(s: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("\"")?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            '\u{0008}' => f.write_str("\\b")?,
            '\u{000C}' => f.write_str("\\f")?,
            c if (c as u32) < 0x20 => write!(f, "\\u{:04x}", c as u32)?,
            c => write!(f, "{c}")?,
        }
    }
    f.write_str("\"")
}

/// JSON 解析错误（包含中文描述与出错处的字节偏移）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    pub message: String,
    pub position: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "位置 {}：{}", self.position, self.message)
    }
}

/// 解析一段 JSON 文本。输入结束后的多余非空白字符会报错。
pub fn parse(input: &str) -> Result<JsonValue, JsonError> {
    let mut parser = Parser {
        input,
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos < input.len() {
        return Err(parser.error("JSON 值之后存在多余字符"));
    }
    Ok(value)
}

const MAX_DEPTH: usize = 128;

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: impl Into<String>) -> JsonError {
        JsonError {
            message: message.into(),
            position: self.pos,
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn enter(&mut self) -> Result<(), JsonError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error("JSON 嵌套层级过深"));
        }
        Ok(())
    }

    fn parse_value(&mut self) -> Result<JsonValue, JsonError> {
        self.skip_ws();
        let c = match self.peek() {
            Some(c) => c,
            None => return Err(self.error("意外的输入结束，期望一个 JSON 值")),
        };
        match c {
            'n' => self.parse_keyword("null", JsonValue::Null),
            't' => self.parse_keyword("true", JsonValue::Bool(true)),
            'f' => self.parse_keyword("false", JsonValue::Bool(false)),
            '"' => self.parse_string().map(JsonValue::String),
            '[' => self.parse_array(),
            '{' => self.parse_object(),
            '-' | '0'..='9' => self.parse_number(),
            other => Err(self.error(format!("非法字符 `{other}`，期望一个 JSON 值"))),
        }
    }

    fn parse_keyword(&mut self, keyword: &str, value: JsonValue) -> Result<JsonValue, JsonError> {
        if self.input[self.pos..].starts_with(keyword) {
            self.pos += keyword.len();
            Ok(value)
        } else {
            Err(self.error(format!("非法的字面量，期望 `{keyword}`")))
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, JsonError> {
        self.enter()?;
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(']') {
                        return Err(self.error("数组末尾不允许多余的逗号"));
                    }
                }
                Some(']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Array(items));
                }
                Some(other) => {
                    return Err(
                        self.error(format!("数组元素之间期望 `,` 或 `]`，但找到了 `{other}`"))
                    )
                }
                None => return Err(self.error("未闭合的数组：缺少 `]`")),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, JsonError> {
        self.enter()?;
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some('"') {
                return Err(self.error("对象的键必须是双引号字符串"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(':') {
                return Err(self.error("对象的键之后期望 `:`"));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some('}') {
                        return Err(self.error("对象末尾不允许多余的逗号"));
                    }
                }
                Some('}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Object(entries));
                }
                Some(other) => {
                    return Err(
                        self.error(format!("对象成员之间期望 `,` 或 `}}`，但找到了 `{other}`"))
                    )
                }
                None => return Err(self.error("未闭合的对象：缺少 `}`")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        debug_assert_eq!(self.peek(), Some('"'));
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = match self.peek() {
                Some(c) => c,
                None => return Err(self.error("未闭合的字符串：缺少结束引号 `\"`")),
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    let esc = match self.bump() {
                        Some(e) => e,
                        None => return Err(self.error("字符串转义序列不完整")),
                    };
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let unit = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&unit) {
                                // 高代理项：必须紧跟 `\uXXXX` 形式的低代理项。
                                if !self.input[self.pos..].starts_with("\\u") {
                                    return Err(
                                        self.error("无效的 Unicode 转义：高代理项后缺少低代理项")
                                    );
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(
                                        self.error("无效的 Unicode 转义：低代理项超出范围")
                                    );
                                }
                                let code = 0x10000
                                    + (((unit as u32) - 0xD800) << 10)
                                    + ((low as u32) - 0xDC00);
                                char::from_u32(code)
                                    .ok_or_else(|| self.error("无效的 Unicode 码点"))?
                            } else if (0xDC00..=0xDFFF).contains(&unit) {
                                return Err(
                                    self.error("无效的 Unicode 转义：出现了孤立的低代理项")
                                );
                            } else {
                                char::from_u32(unit as u32)
                                    .ok_or_else(|| self.error("无效的 Unicode 码点"))?
                            };
                            out.push(ch);
                        }
                        other => {
                            return Err(self.error(format!("非法的转义序列 `\\{other}`")))
                        }
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err(self.error("字符串中不允许包含未转义的控制字符"));
                }
                other => {
                    out.push(other);
                    self.pos += other.len_utf8();
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        let start = self.pos;
        let mut value: u16 = 0;
        for _ in 0..4 {
            let c = match self.peek() {
                Some(c) => c,
                None => return Err(self.error("Unicode 转义 `\\u` 后需要 4 位十六进制数字")),
            };
            let digit = match c.to_digit(16) {
                Some(d) => d as u16,
                None => {
                    return Err(self.error(format!(
                        "Unicode 转义 `\\u{}` 包含非十六进制字符 `{c}`",
                        &self.input[start..self.pos]
                    )))
                }
            };
            value = (value << 4) | digit;
            self.pos += 1; // 十六进制数字均为 ASCII，占 1 字节。
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        match self.peek() {
            Some('0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    return Err(self.error("数字不允许有前导零"));
                }
            }
            Some('1'..='9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error("非法的数字字面量")),
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                return Err(self.error("小数点后至少需要一位数字"));
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            self.pos += 1;
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                return Err(self.error("指数部分至少需要一位数字"));
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let text = &self.input[start..self.pos];
        let value: f64 = text
            .parse()
            .map_err(|_| self.error(format!("无法解析数字 `{text}`")))?;
        if !value.is_finite() {
            return Err(self.error(format!("数字 `{text}` 超出可表示范围")));
        }
        Ok(JsonValue::Number(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_primitives() {
        assert_eq!(parse("null").unwrap(), JsonValue::Null);
        assert_eq!(parse(" true ").unwrap(), JsonValue::Bool(true));
        assert_eq!(parse("false").unwrap(), JsonValue::Bool(false));
        assert_eq!(parse("42").unwrap(), JsonValue::Number(42.0));
        assert_eq!(parse("-3.5").unwrap(), JsonValue::Number(-3.5));
        assert_eq!(parse("1e3").unwrap(), JsonValue::Number(1000.0));
        assert_eq!(parse(r#""你好""#).unwrap(), JsonValue::from("你好"));
    }

    #[test]
    fn test_parse_object_and_array() {
        let input = r#"{
            "jsonrpc": "2.0",
            "id": 1,
            "params": {
                "items": [true, null, 3, "锈语"],
                "nested": []
            }
        }"#;
        let value = parse(input).unwrap();
        assert_eq!(value.get_str("jsonrpc"), Some("2.0"));
        assert_eq!(value.get_i64("id"), Some(1));
        let items = value
            .get("params")
            .and_then(|p| p.get("items"))
            .and_then(JsonValue::as_array)
            .unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], JsonValue::Bool(true));
        assert_eq!(items[1], JsonValue::Null);
        assert_eq!(items[2].as_i64(), Some(3));
        assert_eq!(items[3].as_str(), Some("锈语"));
        let nested = value
            .get("params")
            .and_then(|p| p.get("nested"))
            .and_then(JsonValue::as_array)
            .unwrap();
        assert!(nested.is_empty());
    }

    #[test]
    fn test_parse_unicode_escapes_and_surrogates() {
        // 中文 BMP 字符：\u4f60 = 你，\u597d = 好
        assert_eq!(parse(r#""\u4f60\u597d""#).unwrap(), JsonValue::from("你好"));
        // emoji U+1F600 由 UTF-16 代理对 \ud83d\ude00 表示
        assert_eq!(parse(r#""\ud83d\ude00""#).unwrap(), JsonValue::from("😀"));
        // 混合转义与常规转义
        assert_eq!(
            parse(r#""甲\t\n\"\\\/\u0041""#).unwrap(),
            JsonValue::from("甲\t\n\"\\/A")
        );
        // 孤立的代理项必须报错
        assert!(parse(r#""\ud83d""#).is_err());
        assert!(parse(r#""\ude00""#).is_err());
        assert!(parse(r#""\u12""#).is_err());
        assert!(parse(r#""\uZZZZ""#).is_err());
    }

    #[test]
    fn test_serialize_escapes_and_roundtrip() {
        let value = object(vec![
            ("消息", JsonValue::from("你好，\"锈语\"\n第二行\\路径")),
            ("控制", JsonValue::from("\u{0001}\t\r")),
            ("数字", JsonValue::from(42i64)),
            ("布尔", JsonValue::from(true)),
            ("空", JsonValue::Null),
            (
                "数组",
                JsonValue::Array(vec![JsonValue::from(1i64), JsonValue::from("😀")]),
            ),
        ]);
        let text = value.to_string();
        assert!(text.contains(r#"\"锈语\""#));
        assert!(text.contains(r"\n"));
        assert!(text.contains(r"\\路径"));
        assert!(text.contains(r"\u0001"));
        // 中文字符与 emoji 按 UTF-8 原样输出（不强制转义）
        assert!(text.contains("你好"));
        assert!(text.contains("😀"));
        // 重新解析得到完全相同的值
        assert_eq!(parse(&text).unwrap(), value);
    }

    #[test]
    fn test_number_serialization() {
        assert_eq!(JsonValue::Number(1.0).to_string(), "1");
        assert_eq!(JsonValue::Number(-42.0).to_string(), "-42");
        assert_eq!(JsonValue::Number(1.5).to_string(), "1.5");
        assert_eq!(JsonValue::Number(f64::NAN).to_string(), "null");
        assert_eq!(parse("[1, 2.5, -0.25, 6e2]").unwrap().to_string(), "[1,2.5,-0.25,600]");
    }

    #[test]
    fn test_parse_rejects_invalid_json() {
        let bad_inputs = [
            "",
            "{",
            "[1, 2,]",
            r#"{"a": 1,}"#,
            r#"{"a" 1}"#,
            r#"{a: 1}"#,
            r#""未闭合"#,
            r#""\q""#,
            "01",
            "1.",
            "1e",
            "true false",
            "[1 2]",
            "\"包含\u{0001}控制字符\"",
        ];
        for input in bad_inputs {
            let err = parse(input).expect_err(&format!("应当拒绝非法 JSON：{input:?}"));
            assert!(!err.message.is_empty());
        }
        // 嵌套过深
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        assert!(parse(&deep).is_err());
    }
}
