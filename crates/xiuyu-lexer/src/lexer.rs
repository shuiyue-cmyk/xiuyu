//! 词法分析器实现（由 Wave 1 Worker 1 完善）。

use crate::token::TokenKind::*;
use crate::token::{Token, TokenKind};
use xiuyu_span::{Diagnostic, FileId, Span};

pub fn lex(file: FileId, source: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut lexer = Lexer::new(file, source);
    lexer.run();
    (lexer.tokens, lexer.diags)
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn radix_name(radix: u32) -> (&'static str, &'static str) {
    match radix {
        2 => ("二进制", "0b"),
        8 => ("八进制", "0o"),
        16 => ("十六进制", "0x"),
        _ => ("十进制", ""),
    }
}

fn radix_digit_hint(radix: u32) -> &'static str {
    match radix {
        2 => "二进制字面量只能包含数字 `0` 和 `1`",
        8 => "八进制字面量只能包含数字 `0` 到 `7`",
        16 => "十六进制字面量只能包含数字 `0`-`9` 与字母 `a`-`f`",
        _ => "请检查数字字面量的写法",
    }
}

struct Lexer<'a> {
    file: FileId,
    source: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    diags: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(file: FileId, source: &'a str) -> Self {
        // 兼容 UTF-8 BOM：静默跳过文件开头的 BOM。
        let pos = if source.starts_with('\u{FEFF}') { 3 } else { 0 };
        Self {
            file,
            source,
            pos,
            tokens: Vec::new(),
            diags: Vec::new(),
        }
    }

    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_after(&self, c: char) -> Option<char> {
        let next = self.pos + c.len_utf8();
        self.source.get(next..).and_then(|s| s.chars().next())
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn push_span_token(&mut self, start: usize, kind: TokenKind) {
        let span = Span::new(self.file, start, self.pos);
        let lexeme = self.source[start..self.pos].to_string();
        self.tokens.push(Token::new(kind, span, lexeme));
    }

    fn push_simple(&mut self, start: usize, kind: TokenKind) {
        self.bump();
        self.push_span_token(start, kind);
    }

    fn run(&mut self) {
        while self.pos < self.source.len() {
            let start = self.pos;
            let c = match self.peek() {
                Some(c) => c,
                None => break,
            };

            if c.is_whitespace() {
                self.bump();
                continue;
            }

            if c == '/' {
                if self.rest().starts_with("//") {
                    self.skip_line_comment();
                    continue;
                }
                if self.rest().starts_with("/*") {
                    self.skip_block_comment();
                    continue;
                }
            }

            if is_ident_start(c) {
                if c == 'r' {
                    if let Some(token) = self.try_lex_raw_string() {
                        self.tokens.push(token);
                        continue;
                    }
                }
                self.lex_ident_or_keyword(start);
                continue;
            }

            if c.is_ascii_digit() {
                self.lex_number(start);
                continue;
            }

            match c {
                '"' | '“' => self.lex_string(start),
                '\'' => self.lex_char_or_lifetime(start),
                _ => self.lex_punct_or_error(start, c),
            }
        }

        let end = self.source.len();
        self.tokens
            .push(Token::new(Eof, Span::new(self.file, end, end), ""));
    }

    // ── 注释 ──────────────────────────────────────────────────────────

    fn skip_line_comment(&mut self) {
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.bump();
        }
    }

    fn skip_block_comment(&mut self) {
        let start = self.pos;
        self.pos += 2; // "/*"
        let mut depth = 1usize;
        while self.pos < self.source.len() && depth > 0 {
            if self.rest().starts_with("/*") {
                depth += 1;
                self.pos += 2;
            } else if self.rest().starts_with("*/") {
                depth -= 1;
                self.pos += 2;
            } else {
                self.bump();
            }
        }
        if depth > 0 {
            let span = Span::new(self.file, start, self.pos);
            let mut diag = Diagnostic::error("锈0002", "未闭合的块注释")
                .with_primary(span, "此块注释缺少结束标记 `*/`")
                .with_help("请在此处添加 `*/` 以闭合块注释");
            if depth > 1 {
                diag = diag.with_note(format!("仍有 {} 层嵌套块注释未闭合", depth));
            }
            self.diags.push(diag);
        }
    }

    // ── 标识符 / 关键字 / 原始字符串 ─────────────────────────────────

    fn lex_ident_or_keyword(&mut self, start: usize) {
        self.bump();
        while let Some(c) = self.peek() {
            if is_ident_continue(c) {
                self.bump();
            } else {
                break;
            }
        }
        let text = &self.source[start..self.pos];
        let kind = TokenKind::keyword_from_str(text)
            .unwrap_or_else(|| Ident(text.to_string()));
        let span = Span::new(self.file, start, self.pos);
        self.tokens
            .push(Token::new(kind, span, text.to_string()));
    }

    fn try_lex_raw_string(&mut self) -> Option<Token> {
        let start = self.pos;
        let bytes = self.source.as_bytes();
        let mut p = start + 1; // 跳过 'r'
        let mut hashes = 0usize;
        while p < bytes.len() && bytes[p] == b'#' {
            hashes += 1;
            p += 1;
        }
        if p >= bytes.len() || bytes[p] != b'"' {
            return None;
        }

        self.pos = p + 1; // 跳过开头的 `"`（以及 `#`）
        let content_start = self.pos;
        loop {
            if self.pos >= self.source.len() {
                let span = Span::new(self.file, start, self.pos);
                let closing = format!("\"{}", "#".repeat(hashes));
                let diag = Diagnostic::error("锈0001", "未闭合的原始字符串字面量")
                    .with_primary(span, format!("此原始字符串缺少结束标记 `{}`", closing))
                    .with_help(format!("请添加 `{}` 以闭合原始字符串字面量", closing));
                self.diags.push(diag);
                let content = self.source[content_start..self.pos].to_string();
                let lexeme = self.source[start..self.pos].to_string();
                return Some(Token::new(StringLit(content), span, lexeme));
            }
            if self.source.as_bytes()[self.pos] == b'"' {
                let after = &self.source.as_bytes()[self.pos + 1..];
                if after.len() >= hashes && after[..hashes].iter().all(|&b| b == b'#') {
                    let content_end = self.pos;
                    self.pos += 1 + hashes;
                    let span = Span::new(self.file, start, self.pos);
                    let content = self.source[content_start..content_end].to_string();
                    let lexeme = self.source[start..self.pos].to_string();
                    return Some(Token::new(StringLit(content), span, lexeme));
                }
            }
            self.bump();
        }
    }

    // ── 数字字面量 ────────────────────────────────────────────────────

    fn lex_number(&mut self, start: usize) {
        let rest = self.rest();
        let radix = if rest.starts_with("0x") || rest.starts_with("0X") {
            Some(16)
        } else if rest.starts_with("0b") || rest.starts_with("0B") {
            Some(2)
        } else if rest.starts_with("0o") || rest.starts_with("0O") {
            Some(8)
        } else {
            None
        };

        if let Some(radix) = radix {
            self.pos += 2;
            self.lex_radix_number(start, radix);
        } else {
            self.lex_decimal_number(start);
        }
    }

    fn consume_suffix(&mut self) -> Option<String> {
        let c = self.peek()?;
        if !is_ident_start(c) {
            return None;
        }
        let sstart = self.pos;
        self.bump();
        while let Some(ch) = self.peek() {
            if is_ident_continue(ch) {
                self.bump();
            } else {
                break;
            }
        }
        Some(self.source[sstart..self.pos].to_string())
    }

    fn lex_radix_number(&mut self, start: usize, radix: u32) {
        let mut digits = String::new();
        let mut invalid_digit: Option<char> = None;

        while let Some(c) = self.peek() {
            if c == '_' {
                self.bump();
                continue;
            }
            if c.is_digit(radix) {
                digits.push(c);
                self.bump();
                continue;
            }
            if c.is_ascii_digit() {
                // 对该进制而言越界的十进制数字
                if invalid_digit.is_none() {
                    invalid_digit = Some(c);
                }
                self.bump();
                continue;
            }
            break;
        }

        let suffix = self.consume_suffix();
        let span = Span::new(self.file, start, self.pos);
        let lexeme = self.source[start..self.pos].to_string();
        let (name, prefix) = radix_name(radix);

        if let Some(bad) = invalid_digit {
            let diag = Diagnostic::error("锈0004", format!("非法的数字字面量 `{}`", lexeme))
                .with_primary(span, format!("数字 `{}` 不是有效的{}数字", bad, name))
                .with_help(radix_digit_hint(radix));
            self.diags.push(diag);
            self.tokens
                .push(Token::new(IntLit(0, None), span, lexeme));
            return;
        }

        if digits.is_empty() {
            let diag = Diagnostic::error("锈0004", format!("非法的数字字面量 `{}`", lexeme))
                .with_primary(
                    span,
                    format!("进制前缀 `{}` 后缺少有效的{}数字", prefix, name),
                )
                .with_help(radix_digit_hint(radix));
            self.diags.push(diag);
            self.tokens
                .push(Token::new(IntLit(0, None), span, lexeme));
            return;
        }

        match i128::from_str_radix(&digits, radix) {
            Ok(value) => {
                self.tokens
                    .push(Token::new(IntLit(value, suffix), span, lexeme));
            }
            Err(_) => {
                let diag = Diagnostic::error("锈0004", format!("整数字面量 `{}` 超出范围", lexeme))
                    .with_primary(span, "该整数无法用 128 位有符号整数表示")
                    .with_help("请减小字面量的数值，或将其拆分为多个较小的数进行计算");
                self.diags.push(diag);
                self.tokens
                    .push(Token::new(IntLit(0, suffix), span, lexeme));
            }
        }
    }

    fn lex_decimal_number(&mut self, start: usize) {
        while let Some(c) = self.peek() {
            if c == '_' || c.is_ascii_digit() {
                self.bump();
            } else {
                break;
            }
        }

        let mut is_float = false;

        // 只有 `.` 后紧跟数字时才视为小数部分，避免把 `1..10`、`0..=5` 误判为浮点数。
        if self.peek() == Some('.') {
            let after_dot = self.source[self.pos + 1..].chars().next();
            if matches!(after_dot, Some(d) if d.is_ascii_digit()) {
                is_float = true;
                self.bump(); // '.'
                while let Some(c) = self.peek() {
                    if c == '_' || c.is_ascii_digit() {
                        self.bump();
                    } else {
                        break;
                    }
                }
            }
        }

        let mut exp_invalid: Option<char> = None;
        if matches!(self.peek(), Some('e') | Some('E')) {
            let e = self.bump().unwrap();
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.bump();
            }
            if self.peek().map_or(false, |c| c.is_ascii_digit()) {
                is_float = true;
                while let Some(c) = self.peek() {
                    if c == '_' || c.is_ascii_digit() {
                        self.bump();
                    } else {
                        break;
                    }
                }
            } else {
                exp_invalid = Some(e);
            }
        }

        let num_end = self.pos;
        let suffix = self.consume_suffix();
        let span = Span::new(self.file, start, self.pos);
        let lexeme = self.source[start..self.pos].to_string();

        if let Some(e) = exp_invalid {
            let head = self.source[start..num_end].to_string();
            let diag = Diagnostic::error("锈0004", format!("非法的浮点数指数部分 `{}`", head))
                .with_primary(span, format!("指数标记 `{}` 后缺少数字", e))
                .with_help("请写成如 `1e5`、`2.5e-3` 这类合法形式");
            self.diags.push(diag);
            self.tokens
                .push(Token::new(FloatLit(0.0, None), span, lexeme));
            return;
        }

        let normalized: String = self.source[start..num_end]
            .chars()
            .filter(|&c| c != '_')
            .collect();

        let float_suffix = suffix
            .as_deref()
            .map_or(false, |s| s.starts_with('f') || s.starts_with('浮'));

        if is_float || float_suffix {
            match normalized.parse::<f64>() {
                Ok(value) => {
                    self.tokens
                        .push(Token::new(FloatLit(value, suffix), span, lexeme));
                }
                Err(_) => {
                    let diag = Diagnostic::error("锈0004", format!("非法的浮点数字面量 `{}`", lexeme))
                        .with_primary(span, "该字面量无法解析为浮点数")
                        .with_help("请检查浮点数的小数部分与指数部分是否完整");
                    self.diags.push(diag);
                    self.tokens
                        .push(Token::new(FloatLit(0.0, suffix), span, lexeme));
                }
            }
        } else {
            match normalized.parse::<i128>() {
                Ok(value) => {
                    self.tokens
                        .push(Token::new(IntLit(value, suffix), span, lexeme));
                }
                Err(_) => {
                    let diag = Diagnostic::error("锈0004", format!("整数字面量 `{}` 超出范围", lexeme))
                        .with_primary(span, "该整数无法用 128 位有符号整数表示")
                        .with_help("请减小字面量的数值，或将其拆分为多个较小的数进行计算");
                    self.diags.push(diag);
                    self.tokens
                        .push(Token::new(IntLit(0, suffix), span, lexeme));
                }
            }
        }
    }

    // ── 字符串字面量 ──────────────────────────────────────────────────

    fn lex_string(&mut self, start: usize) {
        let open = self.bump().unwrap(); // `"` 或 `“`
        let fullwidth = open == '“';
        let mut value = String::new();

        loop {
            match self.peek() {
                None => {
                    let span = Span::new(self.file, start, self.pos);
                    let closing = if fullwidth { "”" } else { "\"" };
                    let diag = Diagnostic::error("锈0001", "未闭合的字符串字面量")
                        .with_primary(span, format!("此字符串缺少结束引号 `{}`", closing))
                        .with_help(format!("请在此处添加结束引号 `{}`", closing));
                    self.diags.push(diag);
                    let lexeme = self.source[start..self.pos].to_string();
                    self.tokens
                        .push(Token::new(StringLit(value), span, lexeme));
                    return;
                }
                Some(c) if c == '"' || (fullwidth && c == '”') => {
                    self.bump();
                    let span = Span::new(self.file, start, self.pos);
                    let lexeme = self.source[start..self.pos].to_string();
                    self.tokens
                        .push(Token::new(StringLit(value), span, lexeme));
                    return;
                }
                Some('\\') => {
                    let esc_start = self.pos;
                    self.bump(); // '\\'
                    match self.peek() {
                        None => {
                            // 交给外层循环的 EOF 分支统一报告未闭合字符串
                        }
                        Some('n') => {
                            self.bump();
                            value.push('\n');
                        }
                        Some('r') => {
                            self.bump();
                            value.push('\r');
                        }
                        Some('t') => {
                            self.bump();
                            value.push('\t');
                        }
                        Some('\\') => {
                            self.bump();
                            value.push('\\');
                        }
                        Some('"') => {
                            self.bump();
                            value.push('"');
                        }
                        Some('”') => {
                            self.bump();
                            value.push('”');
                        }
                        Some('\'') => {
                            self.bump();
                            value.push('\'');
                        }
                        Some('0') => {
                            self.bump();
                            value.push('\0');
                        }
                        Some('u') => {
                            self.bump();
                            match self.parse_unicode_escape_raw() {
                                Some(ch) => value.push(ch),
                                None => {
                                    let span = Span::new(self.file, esc_start, self.pos);
                                    let diag = Diagnostic::error("锈0006", "无效的 Unicode 转义序列")
                                        .with_primary(span, "`\\u{...}` 中的码点无效")
                                        .with_help("请提供有效的 Unicode 码点，例如 `\\u{4E2D}` 表示「中」");
                                    self.diags.push(diag);
                                }
                            }
                        }
                        Some('\n') => {
                            // 行继续：反斜杠 + 换行不产生字符内容
                            self.bump();
                        }
                        Some('\r') => {
                            self.bump();
                            if self.peek() == Some('\n') {
                                self.bump();
                            }
                        }
                        Some(other) => {
                            self.bump();
                            let span = Span::new(self.file, esc_start, self.pos);
                            let diag = Diagnostic::error("锈0006", "无效的转义序列")
                                .with_primary(span, format!("无法识别的转义序列 `\\{}`", other))
                                .with_help("支持的转义序列有：\\n、\\r、\\t、\\\\、\\\"、\\'、\\0、\\u{...}");
                            self.diags.push(diag);
                            value.push(other);
                        }
                    }
                }
                Some(c) => {
                    self.bump();
                    value.push(c);
                }
            }
        }
    }

    /// 解析 `\u{XXXX}` 的码点部分（调用时 `u` 已被消费）。
    /// 成功时返回对应字符并推进扫描位置，失败时返回 `None`。
    fn parse_unicode_escape_raw(&mut self) -> Option<char> {
        if self.peek() != Some('{') {
            return None;
        }
        self.bump(); // '{'
        let mut hex = String::new();
        let mut closed = false;
        while let Some(c) = self.peek() {
            if c == '}' {
                self.bump();
                closed = true;
                break;
            }
            if c.is_ascii_hexdigit() && hex.len() < 6 {
                hex.push(c);
                self.bump();
            } else {
                break;
            }
        }
        if !closed || hex.is_empty() {
            return None;
        }
        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
    }

    // ── 字符字面量 / 生命周期 ─────────────────────────────────────────

    fn lex_char_or_lifetime(&mut self, start: usize) {
        self.bump(); // 开头的 `'`
        match self.peek() {
            None => {
                self.emit_bad_char(
                    start,
                    "未闭合的字符字面量",
                    "缺少字符内容与结束引号 `'`",
                    "字符字面量必须形如 `'甲'` 或 `'\\n'`",
                );
                self.push_placeholder_char(start);
            }
            Some('\'') => {
                self.bump(); // 结束引号
                self.emit_bad_char(
                    start,
                    "非法的字符字面量",
                    "字符字面量不能为空",
                    "请在引号之间填入恰好一个字符，例如 `'甲'`",
                );
                self.push_placeholder_char(start);
            }
            Some('\n') | Some('\r') => {
                self.emit_bad_char(
                    start,
                    "未闭合的字符字面量",
                    "字符字面量不能跨行，缺少结束引号 `'`",
                    "请在同一行内补全结束引号 `'`",
                );
                self.push_placeholder_char(start);
            }
            Some('\\') => self.lex_escaped_char_literal(start),
            Some(c) => {
                let after = self.source[self.pos + c.len_utf8()..].chars().next();
                if after == Some('\'') {
                    self.bump(); // 字符内容
                    self.bump(); // 结束引号
                    let span = Span::new(self.file, start, self.pos);
                    let lexeme = self.source[start..self.pos].to_string();
                    self.tokens.push(Token::new(CharLit(c), span, lexeme));
                } else if is_ident_start(c) {
                    // 生命周期（如 `'甲`、`'静态`、`'a`），或形如 `'ab'` 的非法字符字面量
                    self.bump();
                    while let Some(ch) = self.peek() {
                        if is_ident_continue(ch) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    if self.peek() == Some('\'') {
                        self.bump();
                        self.emit_bad_char(
                            start,
                            "非法的字符字面量",
                            "字符字面量只能包含一个字符",
                            "如需多个字符请使用双引号字符串 `\"...\"`；若为生命周期请去掉末尾的 `'`",
                        );
                        self.push_placeholder_char(start);
                    } else {
                        let name = self.source[start..self.pos].to_string();
                        let span = Span::new(self.file, start, self.pos);
                        self.tokens
                            .push(Token::new(Lifetime(name.clone()), span, name));
                    }
                } else {
                    // 例如 `'1`（未闭合）或 `'+`（缺少结束引号）
                    self.bump();
                    if self.peek() == Some('\'') {
                        self.bump();
                    }
                    self.emit_bad_char(
                        start,
                        "非法的字符字面量",
                        format!("`{}` 不能构成有效的字符字面量", c),
                        "字符字面量必须形如 `'甲'`、`'1'` 或 `'\\n'`",
                    );
                    self.push_placeholder_char(start);
                }
            }
        }
    }

    fn lex_escaped_char_literal(&mut self, start: usize) {
        self.bump(); // '\\'
        let value: Option<char> = match self.peek() {
            Some('n') => {
                self.bump();
                Some('\n')
            }
            Some('r') => {
                self.bump();
                Some('\r')
            }
            Some('t') => {
                self.bump();
                Some('\t')
            }
            Some('\\') => {
                self.bump();
                Some('\\')
            }
            Some('\'') => {
                self.bump();
                Some('\'')
            }
            Some('"') => {
                self.bump();
                Some('"')
            }
            Some('0') => {
                self.bump();
                Some('\0')
            }
            Some('u') => {
                self.bump();
                let cp = self.parse_unicode_escape_raw();
                if cp.is_none() {
                    self.consume_bad_char_tail();
                    let span = Span::new(self.file, start, self.pos);
                    let diag = Diagnostic::error("锈0005", "非法的字符字面量")
                        .with_primary(span, "无效的 Unicode 转义序列")
                        .with_help("请使用 `\\u{4E2D}` 这样的形式表示 Unicode 字符，例如「中」");
                    self.diags.push(diag);
                }
                cp
            }
            Some(other) => {
                self.bump();
                if self.peek() == Some('\'') {
                    self.bump();
                }
                let span = Span::new(self.file, start, self.pos);
                let diag = Diagnostic::error("锈0005", "非法的字符字面量")
                    .with_primary(span, format!("无法识别的转义序列 `\\{}`", other))
                    .with_help("支持的转义序列有：\\n、\\r、\\t、\\\\、\\'、\\\"、\\0、\\u{...}");
                self.diags.push(diag);
                None
            }
            None => {
                let span = Span::new(self.file, start, self.pos);
                let diag = Diagnostic::error("锈0005", "未闭合的字符字面量")
                    .with_primary(span, "转义序列后缺少结束引号 `'`")
                    .with_help("请补全字符字面量，例如 `'\\n'`");
                self.diags.push(diag);
                None
            }
        };

        match value {
            Some(ch) => self.finish_char_literal(start, ch),
            None => self.push_placeholder_char(start),
        }
    }

    fn finish_char_literal(&mut self, start: usize, ch: char) {
        if self.peek() == Some('\'') {
            self.bump();
            let span = Span::new(self.file, start, self.pos);
            let lexeme = self.source[start..self.pos].to_string();
            self.tokens.push(Token::new(CharLit(ch), span, lexeme));
        } else {
            self.consume_bad_char_tail();
            let span = Span::new(self.file, start, self.pos);
            let diag = Diagnostic::error("锈0005", "非法的字符字面量")
                .with_primary(span, "字符字面量只能包含一个字符，且必须以 `'` 闭合")
                .with_help("请检查是否多写了字符或缺少结束引号 `'`");
            self.diags.push(diag);
            self.push_placeholder_char(start);
        }
    }

    fn consume_bad_char_tail(&mut self) {
        while let Some(c) = self.peek() {
            if c == '\'' {
                self.bump();
                break;
            }
            if c == '\n' || c == '\r' {
                break;
            }
            self.bump();
        }
    }

    fn emit_bad_char(
        &mut self,
        start: usize,
        message: impl Into<String>,
        label: impl Into<String>,
        help: impl Into<String>,
    ) {
        let span = Span::new(self.file, start, self.pos);
        let diag = Diagnostic::error("锈0005", message)
            .with_primary(span, label)
            .with_help(help);
        self.diags.push(diag);
    }

    fn push_placeholder_char(&mut self, start: usize) {
        let span = Span::new(self.file, start, self.pos);
        let lexeme = self.source[start..self.pos].to_string();
        self.tokens
            .push(Token::new(CharLit('\0'), span, lexeme));
    }

    // ── 标点与运算符 ──────────────────────────────────────────────────

    fn lex_punct_or_error(&mut self, start: usize, c: char) {
        match c {
            '(' | '（' => self.push_simple(start, LParen),
            ')' | '）' => self.push_simple(start, RParen),
            '{' | '「' | '｛' => self.push_simple(start, LBrace),
            '}' | '」' | '｝' => self.push_simple(start, RBrace),
            '[' | '【' => self.push_simple(start, LBracket),
            ']' | '】' => self.push_simple(start, RBracket),
            ',' | '，' => self.push_simple(start, Comma),
            ';' | '；' => self.push_simple(start, Semi),
            '?' | '？' => self.push_simple(start, Question),
            '。' => self.push_simple(start, Dot),
            '！' => self.push_simple(start, Bang),
            ':' | '：' => {
                if matches!(self.peek_after(c), Some(':') | Some('：')) {
                    self.bump();
                    self.bump();
                    self.push_span_token(start, ColonColon);
                } else {
                    self.push_simple(start, Colon);
                }
            }
            _ => self.lex_ascii_or_illegal(start, c),
        }
    }

    fn lex_ascii_or_illegal(&mut self, start: usize, c: char) {
        let rest = &self.source[self.pos + c.len_utf8()..];
        let op: Option<(usize, TokenKind)> = match c {
            '.' => {
                if rest.starts_with(".=") {
                    Some((3, DotDotEq))
                } else if rest.starts_with('.') {
                    Some((2, DotDot))
                } else {
                    Some((1, Dot))
                }
            }
            '-' => {
                if rest.starts_with('>') {
                    Some((2, Arrow))
                } else if rest.starts_with('=') {
                    Some((2, MinusEq))
                } else {
                    Some((1, Minus))
                }
            }
            '=' => {
                if rest.starts_with('>') {
                    Some((2, FatArrow))
                } else if rest.starts_with('=') {
                    Some((2, EqEq))
                } else {
                    Some((1, Eq))
                }
            }
            '<' => {
                if rest.starts_with('=') {
                    Some((2, LtEq))
                } else if rest.starts_with('<') {
                    Some((2, Shl))
                } else {
                    Some((1, Lt))
                }
            }
            '>' => {
                if rest.starts_with('=') {
                    Some((2, GtEq))
                } else if rest.starts_with('>') {
                    Some((2, Shr))
                } else {
                    Some((1, Gt))
                }
            }
            '+' => {
                if rest.starts_with('=') {
                    Some((2, PlusEq))
                } else {
                    Some((1, Plus))
                }
            }
            '*' => {
                if rest.starts_with('=') {
                    Some((2, StarEq))
                } else {
                    Some((1, Star))
                }
            }
            '/' => {
                if rest.starts_with('=') {
                    Some((2, SlashEq))
                } else {
                    Some((1, Slash))
                }
            }
            '%' => {
                if rest.starts_with('=') {
                    Some((2, PercentEq))
                } else {
                    Some((1, Percent))
                }
            }
            '&' => {
                if rest.starts_with('&') {
                    Some((2, AmpAmp))
                } else {
                    Some((1, Amp))
                }
            }
            '|' => {
                if rest.starts_with('|') {
                    Some((2, PipePipe))
                } else {
                    Some((1, Pipe))
                }
            }
            '!' => {
                if rest.starts_with('=') {
                    Some((2, BangEq))
                } else {
                    Some((1, Bang))
                }
            }
            '^' => Some((1, Caret)),
            '@' => Some((1, At)),
            '#' => Some((1, Pound)),
            _ => None,
        };

        if let Some((len, kind)) = op {
            self.pos = start + len;
            self.push_span_token(start, kind);
        } else {
            self.emit_illegal_char(start, c);
        }
    }

    fn emit_illegal_char(&mut self, start: usize, c: char) {
        self.bump();
        let span = Span::new(self.file, start, self.pos);
        let shown = if c.is_control() {
            format!("\\u{{{:X}}}", c as u32)
        } else {
            c.to_string()
        };
        let diag = Diagnostic::error("锈0003", format!("非法字符 `{}`", shown))
            .with_primary(span, "此处出现了无法识别的字符")
            .with_help("请检查是否误用了全角符号或不可见字符；锈语支持常见全角标点的自动规范化");
        self.diags.push(diag);
    }
}

#[cfg(test)]
mod tests {
    use super::lex;
    use crate::token::{Token, TokenKind};
    use crate::token::TokenKind::*;
    use xiuyu_span::{FileId, Span};

    fn lex_tokens(src: &str) -> (Vec<Token>, Vec<xiuyu_span::Diagnostic>) {
        lex(FileId(0), src)
    }

    fn kinds(tokens: &[Token]) -> Vec<TokenKind> {
        tokens.iter().map(|t| t.kind.clone()).collect()
    }

    #[test]
    fn test_empty_source_eof() {
        let (tokens, diags) = lex(FileId(0), "");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, Eof);
        assert_eq!(tokens[0].span, Span::new(FileId(0), 0, 0));
        assert_eq!(tokens[0].lexeme, "");
        assert!(diags.is_empty());
    }

    #[test]
    fn test_utf8_bom_skipped() {
        let src = "\u{FEFF}让 甲 = 1;";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty());
        assert_eq!(tokens[0].kind, KwLet);
        assert_eq!(tokens[0].span.start, 3);
        assert_eq!(tokens[0].lexeme, "让");
        assert_eq!(tokens[1].kind, Ident("甲".into()));
        assert_eq!(tokens[2].kind, Eq);
        assert_eq!(tokens[3].kind, IntLit(1, None));
        assert_eq!(tokens[4].kind, Semi);
        assert_eq!(tokens[5].kind, Eof);
    }

    #[test]
    fn test_all_chinese_keywords() {
        let pairs: &[(&str, TokenKind)] = &[
            ("函数", KwFn),
            ("让", KwLet),
            ("可变", KwMut),
            ("常量", KwConst),
            ("静态", KwStatic),
            ("结构", KwStruct),
            ("枚举", KwEnum),
            ("特质", KwTrait),
            ("实现", KwImpl),
            ("为", KwWei),
            ("类型", KwType),
            ("模块", KwMod),
            ("使用", KwUse),
            ("作为", KwAs),
            ("公开", KwPub),
            ("如果", KwIf),
            ("否则", KwElse),
            ("匹配", KwMatch),
            ("循环", KwLoop),
            ("当", KwWhile),
            ("对于", KwFor),
            ("在", KwIn),
            ("返回", KwReturn),
            ("跳出", KwBreak),
            ("继续", KwContinue),
            ("真", KwTrue),
            ("假", KwFalse),
            ("自身", KwSelfVal),
            ("本型", KwSelfType),
            ("不安全", KwUnsafe),
            ("异步", KwAsync),
            ("等待", KwAwait),
            ("其中", KwWhere),
            ("移动", KwMove),
            ("引用", KwRef),
            ("空", KwUnit),
        ];
        let src = pairs
            .iter()
            .map(|(s, _)| *s)
            .collect::<Vec<_>>()
            .join(" ");
        let (tokens, diags) = lex_tokens(&src);
        assert!(diags.is_empty());
        let expected: Vec<TokenKind> = pairs
            .iter()
            .map(|(_, k)| k.clone())
            .chain(std::iter::once(Eof))
            .collect();
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_identifiers_chinese_ascii_and_underscore() {
        let src = "变量1 你好_世界 foo_bar _私有 _ 私有2 r 变量";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty());
        let expected = vec![
            Ident("变量1".into()),
            Ident("你好_世界".into()),
            Ident("foo_bar".into()),
            Ident("_私有".into()),
            Underscore,
            Ident("私有2".into()),
            Ident("r".into()),
            Ident("变量".into()),
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_lifetimes_and_char_literals() {
        let src = "'甲 '静态 'a 'a' '中' '\\n' '\\'' '\\\\' '\\u{4E2D}' '🦀' ' '";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            Lifetime("'甲".into()),
            Lifetime("'静态".into()),
            Lifetime("'a".into()),
            CharLit('a'),
            CharLit('中'),
            CharLit('\n'),
            CharLit('\''),
            CharLit('\\'),
            CharLit('中'),
            CharLit('🦀'),
            CharLit(' '),
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);

        let (tokens, diags) = lex_tokens("&'甲 字串");
        assert!(diags.is_empty());
        assert_eq!(
            kinds(&tokens),
            vec![Amp, Lifetime("'甲".into()), Ident("字串".into()), Eof]
        );
    }

    #[test]
    fn test_integer_literals() {
        let src = "0 42 1_000_000 0xFF 0x1A_2B 0b1010_1010 0o755 42整32 42i64 10无长 0xffu8";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            IntLit(0, None),
            IntLit(42, None),
            IntLit(1_000_000, None),
            IntLit(255, None),
            IntLit(0x1A2B, None),
            IntLit(0b1010_1010, None),
            IntLit(0o755, None),
            IntLit(42, Some("整32".into())),
            IntLit(42, Some("i64".into())),
            IntLit(10, Some("无长".into())),
            IntLit(255, Some("u8".into())),
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_float_literals() {
        let src = "3.14 1e5 2.5e-3 1E+2 2.5浮64 1_000.5 42f64";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            FloatLit(3.14, None),
            FloatLit(1e5, None),
            FloatLit(2.5e-3, None),
            FloatLit(1e2, None),
            FloatLit(2.5, Some("浮64".into())),
            FloatLit(1000.5, None),
            FloatLit(42.0, Some("f64".into())),
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_ranges_are_not_floats() {
        let (tokens, diags) = lex_tokens("1..10 0..=5 1...3");
        assert!(diags.is_empty());
        let expected = vec![
            IntLit(1, None),
            DotDot,
            IntLit(10, None),
            IntLit(0, None),
            DotDotEq,
            IntLit(5, None),
            IntLit(1, None),
            DotDot,
            Dot,
            IntLit(3, None),
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_string_literals_escapes_and_fullwidth() {
        let src = "\"你好\\n世界\\t笑\\\"\\\\\\0\\u{4E2D}\"";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        assert_eq!(
            tokens[0].kind,
            StringLit("你好\n世界\t笑\"\\\0中".to_string())
        );
        assert_eq!(tokens[0].lexeme, src);
        assert_eq!(tokens[1].kind, Eof);

        let src2 = "“中文引号，内含；标点！”";
        let (tokens, diags) = lex_tokens(src2);
        assert!(diags.is_empty());
        assert_eq!(
            tokens[0].kind,
            StringLit("中文引号，内含；标点！".to_string())
        );
        assert_eq!(tokens[0].lexeme, src2);
        assert_eq!(tokens[1].kind, Eof);
    }

    #[test]
    fn test_raw_strings() {
        let src = "r\"原始\\n字符串\" r#\"含 \"引号\" 的内容\"# r##\"包含 \"# 序列\"##";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            StringLit("原始\\n字符串".into()),
            StringLit("含 \"引号\" 的内容".into()),
            StringLit("包含 \"# 序列".into()),
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_unclosed_raw_string_diagnostic() {
        let src = "r#\"原始未闭合";
        let (tokens, diags) = lex_tokens(src);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0001"));
        assert!(diags[0].message.contains("原始字符串"));
        assert_eq!(tokens[0].kind, StringLit("原始未闭合".into()));
        assert_eq!(tokens.last().unwrap().kind, Eof);
    }

    #[test]
    fn test_fullwidth_punctuation_tolerance() {
        let src = "函数 主（）「让 甲，乙；甲：：乙！？（甲）【1】」 。 ： ｛｝";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            KwFn,
            Ident("主".into()),
            LParen,
            RParen,
            LBrace,
            KwLet,
            Ident("甲".into()),
            Comma,
            Ident("乙".into()),
            Semi,
            Ident("甲".into()),
            ColonColon,
            Ident("乙".into()),
            Bang,
            Question,
            LParen,
            Ident("甲".into()),
            RParen,
            LBracket,
            IntLit(1, None),
            RBracket,
            RBrace,
            Dot,
            Colon,
            LBrace,
            RBrace,
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_fullwidth_colon_pairs_and_mixed() {
        let (tokens, diags) = lex_tokens("甲：：乙：丙::丁:：戊");
        assert!(diags.is_empty());
        assert_eq!(
            kinds(&tokens),
            vec![
                Ident("甲".into()),
                ColonColon,
                Ident("乙".into()),
                Colon,
                Ident("丙".into()),
                ColonColon,
                Ident("丁".into()),
                ColonColon,
                Ident("戊".into()),
                Eof,
            ]
        );
    }

    #[test]
    fn test_all_operators() {
        let src = ":: .. ..= -> => == != <= >= += -= *= /= %= && || << >> < > = + - * / % & | ^ ! @ # . , ; : ?";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            ColonColon,
            DotDot,
            DotDotEq,
            Arrow,
            FatArrow,
            EqEq,
            BangEq,
            LtEq,
            GtEq,
            PlusEq,
            MinusEq,
            StarEq,
            SlashEq,
            PercentEq,
            AmpAmp,
            PipePipe,
            Shl,
            Shr,
            Lt,
            Gt,
            Eq,
            Plus,
            Minus,
            Star,
            Slash,
            Percent,
            Amp,
            Pipe,
            Caret,
            Bang,
            At,
            Pound,
            Dot,
            Comma,
            Semi,
            Colon,
            Question,
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_comments_line_and_nested_block() {
        let src = "// 行注释 /* 不是块注释 */\n让 甲 = 1; /* 外层 /* 内层 /* 最深 */ 仍在内层 */ 回到外层 */ 返回 甲; // 结尾";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty(), "诊断: {:?}", diags);
        let expected = vec![
            KwLet,
            Ident("甲".into()),
            Eq,
            IntLit(1, None),
            Semi,
            KwReturn,
            Ident("甲".into()),
            Semi,
            Eof,
        ];
        assert_eq!(kinds(&tokens), expected);
    }

    #[test]
    fn test_unclosed_string_diagnostic() {
        let src = "让 甲 = \"未闭合的字符串";
        let open = src.find('"').unwrap();
        let (tokens, diags) = lex_tokens(src);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0001"));
        assert!(diags[0].message.contains("未闭合"));
        assert_eq!(diags[0].labels.len(), 1);
        assert_eq!(
            diags[0].labels[0].span,
            Span::new(FileId(0), open, src.len())
        );
        assert_eq!(tokens[3].kind, StringLit("未闭合的字符串".into()));
        assert_eq!(tokens.last().unwrap().kind, Eof);

        let (tokens2, diags2) = lex_tokens("“全角未闭合");
        assert_eq!(diags2.len(), 1);
        assert_eq!(diags2[0].code.as_deref(), Some("锈0001"));
        assert_eq!(tokens2[0].kind, StringLit("全角未闭合".into()));
        assert_eq!(tokens2.last().unwrap().kind, Eof);
    }

    #[test]
    fn test_unclosed_block_comment_diagnostic() {
        let src = "让 甲 = 1; /* 外层 /* 内层";
        let (tokens, diags) = lex_tokens(src);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0002"));
        assert!(diags[0].message.contains("未闭合的块注释"));
        assert!(diags[0].notes.iter().any(|n| n.contains("嵌套")));
        assert_eq!(
            kinds(&tokens),
            vec![KwLet, Ident("甲".into()), Eq, IntLit(1, None), Semi, Eof]
        );
    }

    #[test]
    fn test_illegal_char_recovery() {
        let src = "让 甲 = 1 $ ; 让 乙 = 2;";
        let (tokens, diags) = lex_tokens(src);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0003"));
        assert!(diags[0].message.contains('$'));
        assert_eq!(
            kinds(&tokens),
            vec![
                KwLet,
                Ident("甲".into()),
                Eq,
                IntLit(1, None),
                Semi,
                KwLet,
                Ident("乙".into()),
                Eq,
                IntLit(2, None),
                Semi,
                Eof,
            ]
        );
    }

    #[test]
    fn test_invalid_number_literals() {
        let (tokens, diags) = lex_tokens("0x 0b 0o");
        assert_eq!(diags.len(), 3);
        assert!(diags.iter().all(|d| d.code.as_deref() == Some("锈0004")));
        assert!(diags[0].message.contains("非法的数字字面量"));
        assert_eq!(
            kinds(&tokens),
            vec![IntLit(0, None), IntLit(0, None), IntLit(0, None), Eof]
        );

        let (_, diags) = lex_tokens("0b102");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0004"));
        assert!(diags[0].labels[0].message.contains('2'));

        let (_, diags) = lex_tokens("0o78");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0004"));

        let (_, diags) = lex_tokens("0xZZ");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0004"));

        let (tokens, diags) = lex_tokens("1e ; 返回 0;");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0004"));
        assert!(diags[0].message.contains("指数"));
        assert_eq!(
            kinds(&tokens),
            vec![
                FloatLit(0.0, None),
                Semi,
                KwReturn,
                IntLit(0, None),
                Semi,
                Eof,
            ]
        );

        let (_, diags) = lex_tokens("340282366920938463463374607431768211456");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0004"));
        assert!(diags[0].message.contains("超出范围"));
    }

    #[test]
    fn test_invalid_char_literals() {
        let (_, diags) = lex_tokens("''");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0005"));
        assert!(diags[0].message.contains("非法的字符字面量"));

        let (_, diags) = lex_tokens("'ab'");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0005"));
        assert!(diags[0].labels[0].message.contains("只能包含一个字符"));

        let (_, diags) = lex_tokens("'\\q'");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0005"));
        assert!(diags[0].labels[0].message.contains("\\q"));

        let (_, diags) = lex_tokens("'\\u{110000}'");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0005"));

        let (tokens, diags) = lex_tokens("''；返回 0；");
        assert_eq!(diags.len(), 1);
        assert_eq!(
            kinds(&tokens),
            vec![CharLit('\0'), Semi, KwReturn, IntLit(0, None), Semi, Eof]
        );

        let (tokens, diags) = lex_tokens("让 甲 = '");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0005"));
        assert!(diags[0].message.contains("未闭合"));
        assert_eq!(tokens.last().unwrap().kind, Eof);
    }

    #[test]
    fn test_invalid_string_escape_diagnostic() {
        let src = "\"甲\\q乙\" 返回 0;";
        let (tokens, diags) = lex_tokens(src);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0006"));
        assert!(diags[0].labels[0].message.contains("\\q"));
        assert_eq!(tokens[0].kind, StringLit("甲q乙".into()));
        assert_eq!(tokens[1].kind, KwReturn);
        assert_eq!(tokens.last().unwrap().kind, Eof);
    }

    #[test]
    fn test_token_spans_are_utf8_byte_offsets() {
        let src = "让 甲 = 1;";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty());
        assert_eq!(tokens[0].span, Span::new(FileId(0), 0, 3));
        assert_eq!(tokens[1].span, Span::new(FileId(0), 4, 7));
        assert_eq!(tokens[2].span, Span::new(FileId(0), 8, 9));
        assert_eq!(tokens[3].span, Span::new(FileId(0), 10, 11));
        assert_eq!(tokens[4].span, Span::new(FileId(0), 11, 12));
        assert_eq!(tokens[5].span, Span::new(FileId(0), 12, 12));
        assert_eq!(tokens[5].lexeme, "");
    }

    #[test]
    fn test_crlf_and_unicode_whitespace() {
        let src = "让\t甲 =\u{3000}1;\r\n\u{2003}返回 甲;\r\n";
        let (tokens, diags) = lex_tokens(src);
        assert!(diags.is_empty());
        assert_eq!(
            kinds(&tokens),
            vec![
                KwLet,
                Ident("甲".into()),
                Eq,
                IntLit(1, None),
                Semi,
                KwReturn,
                Ident("甲".into()),
                Semi,
                Eof,
            ]
        );
    }

    #[test]
    fn test_unterminated_char_across_lines() {
        let src = "让 甲 = '\n返回 0;";
        let (tokens, diags) = lex_tokens(src);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("锈0005"));
        assert_eq!(
            kinds(&tokens),
            vec![
                KwLet,
                Ident("甲".into()),
                Eq,
                CharLit('\0'),
                KwReturn,
                IntLit(0, None),
                Semi,
                Eof,
            ]
        );
    }
}
