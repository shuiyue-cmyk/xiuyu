//! 语法分析器核心实现：递归下降 + Pratt 表达式解析器 + 错误恢复。
//!
//! 所有语法错误均使用 `锈0100`~`锈0199` 错误码，并以简体中文报告。

use std::collections::HashSet;

use xiuyu_ast::*;
use xiuyu_lexer::{Token, TokenKind};
use xiuyu_span::{Diagnostic, FileId, Span};

const EOF_KIND: TokenKind = TokenKind::Eof;

// Pratt 运算符绑定强度（数值越大结合越紧）。
const PREC_ASSIGN: u8 = 1;
const PREC_RANGE: u8 = 2;
const PREC_OR: u8 = 3;
const PREC_AND: u8 = 4;
const PREC_CMP: u8 = 5;
const PREC_BITOR: u8 = 6;
const PREC_BITXOR: u8 = 7;
const PREC_BITAND: u8 = 8;
const PREC_SHIFT: u8 = 9;
const PREC_ADD: u8 = 10;
const PREC_MUL: u8 = 11;
const PREC_CAST: u8 = 12;

/// 解析入口：将词法单元流解析为 AST 并返回全部语法诊断。
pub fn parse_tokens(file: FileId, tokens: &[Token]) -> (Program, Vec<Diagnostic>) {
    let mut parser = Parser::new(file, tokens);
    let program = parser.parse_program();
    (program, parser.diags)
}

struct Parser {
    file: FileId,
    tokens: Vec<Token>,
    pos: usize,
    /// 泛型闭合 `>` 拆分 `>>` / `>=` 时压入的合成记号（栈顶为下一个待读取记号）。
    extra: Vec<Token>,
    diags: Vec<Diagnostic>,
    /// 在 `如果`/`当`/`对于`/`匹配` 的条件头部禁止歧义结构体字面量。
    no_struct_lit: bool,
    /// 预扫描得到的单元枚举变体名（模式解析时用于区分单元变体与变量绑定）。
    unit_variants: HashSet<String>,
    last_span: Span,
}

impl Parser {
    fn new(file: FileId, tokens: &[Token]) -> Self {
        let mut toks: Vec<Token> = tokens.to_vec();
        let eof_span = match toks.last() {
            Some(t) if t.kind == TokenKind::Eof => t.span,
            Some(t) => Span::new(file, t.span.end, t.span.end),
            None => Span::new(file, 0, 0),
        };
        if toks.last().map_or(true, |t| t.kind != TokenKind::Eof) {
            toks.push(Token::new(TokenKind::Eof, eof_span, ""));
        }
        let unit_variants = collect_unit_variants(&toks);
        Self {
            file,
            tokens: toks,
            pos: 0,
            extra: Vec::new(),
            diags: Vec::new(),
            no_struct_lit: false,
            unit_variants,
            last_span: eof_span,
        }
    }

    // ── 记号流访问 ──────────────────────────────────────────────────

    fn at_eof(&self) -> bool {
        matches!(self.peek(), TokenKind::Eof)
    }

    fn peek(&self) -> &TokenKind {
        &self.peek_token().kind
    }

    fn peek_token(&self) -> &Token {
        if let Some(t) = self.extra.last() {
            return t;
        }
        let idx = self.pos.min(self.tokens.len().saturating_sub(1));
        &self.tokens[idx]
    }

    fn nth_kind(&self, n: usize) -> &TokenKind {
        if n < self.extra.len() {
            return &self.extra[self.extra.len() - 1 - n].kind;
        }
        let idx = self.pos + (n - self.extra.len());
        self.tokens.get(idx).map_or(&EOF_KIND, |t| &t.kind)
    }

    fn nth_is(&self, n: usize, kind: &TokenKind) -> bool {
        self.nth_kind(n) == kind
    }

    fn cur_span(&self) -> Span {
        self.peek_token().span
    }

    fn check(&self, kind: &TokenKind) -> bool {
        self.peek() == kind
    }

    fn bump(&mut self) -> Token {
        let tok = if let Some(t) = self.extra.pop() {
            t
        } else if self.pos < self.tokens.len() {
            let t = self.tokens[self.pos].clone();
            self.pos += 1;
            t
        } else {
            self.tokens
                .last()
                .cloned()
                .unwrap_or_else(|| Token::new(TokenKind::Eof, self.last_span, ""))
        };
        self.last_span = tok.span;
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn finish_span(&self, start: Span) -> Span {
        let end = start.end.max(self.last_span.end);
        Span::new(start.file, start.start, end)
    }

    fn is_gt_like(&self) -> bool {
        matches!(self.peek(), TokenKind::Gt | TokenKind::Shr | TokenKind::GtEq)
    }

    // ── 诊断辅助 ────────────────────────────────────────────────────

    fn push_diag(
        &mut self,
        code: &str,
        message: impl Into<String>,
        span: Span,
        label: impl Into<String>,
        help: impl Into<String>,
    ) {
        let diag = Diagnostic::error(code, message)
            .with_primary(span, label)
            .with_help(help);
        self.diags.push(diag);
    }

    fn error_expected(&mut self, expected: &str, code: &str, help: &str) {
        let span = self.cur_span();
        let found = token_desc(self.peek());
        self.push_diag(
            code,
            format!("期望 {expected}，但找到了 {found}"),
            span,
            format!("此处出现了意外的 {found}"),
            help,
        );
    }

    fn expect(&mut self, kind: &TokenKind, expected: &str, code: &str, help: &str) -> bool {
        if self.eat(kind) {
            true
        } else {
            self.error_expected(expected, code, help);
            false
        }
    }

    fn expect_ident(&mut self, what: &str) -> Ident {
        let span = self.cur_span();
        if let TokenKind::Ident(s) = self.peek().clone() {
            self.bump();
            Ident::new(s, span)
        } else {
            let found = token_desc(self.peek());
            self.push_diag(
                "锈0104",
                format!("期望{what}，但找到了 {found}"),
                span,
                format!("此处需要一个{what}"),
                format!("请在此处填写有效的{what}"),
            );
            Ident::new("", span)
        }
    }

    fn expect_binding_name(&mut self, what: &str) -> Ident {
        if self.check(&TokenKind::Underscore) {
            let span = self.cur_span();
            self.bump();
            Ident::new("_", span)
        } else {
            self.expect_ident(what)
        }
    }

    fn normalize_lifetime(raw: &str) -> String {
        raw.strip_prefix('\'').unwrap_or(raw).to_string()
    }

    /// 尝试消费一个泛型闭合 `>`，必要时拆分 `>>` / `>=`（不会失败时消费）。
    fn expect_gt(&mut self) -> bool {
        match self.peek().clone() {
            TokenKind::Gt => {
                self.bump();
                true
            }
            TokenKind::Shr => {
                let tok = self.bump();
                // `>>` 的第一个 `>` 用于闭合当前泛型列表，第二个留待外层解析。
                self.extra
                    .push(Token::new(TokenKind::Gt, tok.span, ">"));
                true
            }
            TokenKind::GtEq => {
                let tok = self.bump();
                self.extra.push(Token::new(TokenKind::Eq, tok.span, "="));
                true
            }
            _ => false,
        }
    }
}

// ── 顶层辅助函数 ────────────────────────────────────────────────────

fn token_desc(kind: &TokenKind) -> String {
    match kind {
        TokenKind::KwFn => "关键字 `函数`".to_string(),
        TokenKind::KwLet => "关键字 `让`".to_string(),
        TokenKind::KwMut => "关键字 `可变`".to_string(),
        TokenKind::KwConst => "关键字 `常量`".to_string(),
        TokenKind::KwStatic => "关键字 `静态`".to_string(),
        TokenKind::KwStruct => "关键字 `结构`".to_string(),
        TokenKind::KwEnum => "关键字 `枚举`".to_string(),
        TokenKind::KwTrait => "关键字 `特质`".to_string(),
        TokenKind::KwImpl => "关键字 `实现`".to_string(),
        TokenKind::KwWei => "关键字 `为`".to_string(),
        TokenKind::KwType => "关键字 `类型`".to_string(),
        TokenKind::KwMod => "关键字 `模块`".to_string(),
        TokenKind::KwUse => "关键字 `使用`".to_string(),
        TokenKind::KwAs => "关键字 `作为`".to_string(),
        TokenKind::KwPub => "关键字 `公开`".to_string(),
        TokenKind::KwIf => "关键字 `如果`".to_string(),
        TokenKind::KwElse => "关键字 `否则`".to_string(),
        TokenKind::KwMatch => "关键字 `匹配`".to_string(),
        TokenKind::KwLoop => "关键字 `循环`".to_string(),
        TokenKind::KwWhile => "关键字 `当`".to_string(),
        TokenKind::KwFor => "关键字 `对于`".to_string(),
        TokenKind::KwIn => "关键字 `在`".to_string(),
        TokenKind::KwReturn => "关键字 `返回`".to_string(),
        TokenKind::KwBreak => "关键字 `跳出`".to_string(),
        TokenKind::KwContinue => "关键字 `继续`".to_string(),
        TokenKind::KwTrue => "关键字 `真`".to_string(),
        TokenKind::KwFalse => "关键字 `假`".to_string(),
        TokenKind::KwSelfVal => "关键字 `自身`".to_string(),
        TokenKind::KwSelfType => "关键字 `本型`".to_string(),
        TokenKind::KwUnsafe => "关键字 `不安全`".to_string(),
        TokenKind::KwAsync => "关键字 `异步`".to_string(),
        TokenKind::KwAwait => "关键字 `等待`".to_string(),
        TokenKind::KwWhere => "关键字 `其中`".to_string(),
        TokenKind::KwMove => "关键字 `移动`".to_string(),
        TokenKind::KwRef => "关键字 `引用`".to_string(),
        TokenKind::KwUnit => "关键字 `空`".to_string(),
        TokenKind::Ident(s) => format!("标识符 `{s}`"),
        TokenKind::Lifetime(s) => format!("生命周期 `{s}`"),
        TokenKind::IntLit(v, _) => format!("整数字面量 `{v}`"),
        TokenKind::FloatLit(v, _) => format!("浮点字面量 `{v}`"),
        TokenKind::StringLit(s) => format!("字符串字面量 \"{s}\""),
        TokenKind::CharLit(c) => format!("字符字面量 '{c}'"),
        TokenKind::LParen => "`(`".to_string(),
        TokenKind::RParen => "`)`".to_string(),
        TokenKind::LBrace => "`{`".to_string(),
        TokenKind::RBrace => "`}`".to_string(),
        TokenKind::LBracket => "`[`".to_string(),
        TokenKind::RBracket => "`]`".to_string(),
        TokenKind::Comma => "`,`".to_string(),
        TokenKind::Semi => "`;`".to_string(),
        TokenKind::Colon => "`:`".to_string(),
        TokenKind::ColonColon => "`::`".to_string(),
        TokenKind::Dot => "`.`".to_string(),
        TokenKind::DotDot => "`..`".to_string(),
        TokenKind::DotDotEq => "`..=`".to_string(),
        TokenKind::Arrow => "`->`".to_string(),
        TokenKind::FatArrow => "`=>`".to_string(),
        TokenKind::Bang => "`!`".to_string(),
        TokenKind::Question => "`?`".to_string(),
        TokenKind::At => "`@`".to_string(),
        TokenKind::Pound => "`#`".to_string(),
        TokenKind::Underscore => "`_`".to_string(),
        TokenKind::Plus => "`+`".to_string(),
        TokenKind::Minus => "`-`".to_string(),
        TokenKind::Star => "`*`".to_string(),
        TokenKind::Slash => "`/`".to_string(),
        TokenKind::Percent => "`%`".to_string(),
        TokenKind::Eq => "`=`".to_string(),
        TokenKind::EqEq => "`==`".to_string(),
        TokenKind::BangEq => "`!=`".to_string(),
        TokenKind::Lt => "`<`".to_string(),
        TokenKind::LtEq => "`<=`".to_string(),
        TokenKind::Gt => "`>`".to_string(),
        TokenKind::GtEq => "`>=`".to_string(),
        TokenKind::PlusEq => "`+=`".to_string(),
        TokenKind::MinusEq => "`-=`".to_string(),
        TokenKind::StarEq => "`*=`".to_string(),
        TokenKind::SlashEq => "`/=`".to_string(),
        TokenKind::PercentEq => "`%=`".to_string(),
        TokenKind::Amp => "`&`".to_string(),
        TokenKind::AmpAmp => "`&&`".to_string(),
        TokenKind::Pipe => "`|`".to_string(),
        TokenKind::PipePipe => "`||`".to_string(),
        TokenKind::Caret => "`^`".to_string(),
        TokenKind::Shl => "`<<`".to_string(),
        TokenKind::Shr => "`>>`".to_string(),
        TokenKind::Eof => "输入结尾".to_string(),
    }
}

/// 跳过与 `open` 配对的分组，返回其后一个记号的下标（若未闭合则返回 tokens.len()）。
fn skip_balanced(tokens: &[Token], start: usize, open: &TokenKind, close: &TokenKind) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        if &tokens[i].kind == open {
            depth += 1;
        } else if &tokens[i].kind == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

/// 跳过从 `start`（应为 `<`）开始的泛型参数列表，返回匹配的 `>` 之后的下标。
/// 正确处理 `>>`（`Shr`）与 `>=`（`GtEq`）等嵌套闭合记号。
fn skip_angle_generics(tokens: &[Token], start: usize) -> usize {
    let mut depth = 0i32;
    let mut j = start;
    while j < tokens.len() {
        match &tokens[j].kind {
            TokenKind::Lt => depth += 1,
            TokenKind::Gt | TokenKind::GtEq => {
                depth -= 1;
                if depth <= 0 {
                    return j + 1;
                }
            }
            TokenKind::Shr => {
                depth -= 2;
                if depth <= 0 {
                    return j + 1;
                }
            }
            TokenKind::LBrace | TokenKind::Semi | TokenKind::Eof => return j,
            _ => {}
        }
        j += 1;
    }
    j
}

/// 预扫描源码记号：收集所有枚举的单元变体名以及单元结构体名（含内置 `选项::无`）。
fn collect_unit_variants(tokens: &[Token]) -> HashSet<String> {
    let mut set = HashSet::new();
    set.insert("无".to_string());
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::KwEnum => {
                let mut j = i + 1;
                if !matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::Ident(_))) {
                    i += 1;
                    continue;
                }
                j += 1;
                // 跳过泛型参数与 `其中` 子句，直到 `{`
                while j < tokens.len()
                    && !matches!(
                        tokens[j].kind,
                        TokenKind::LBrace | TokenKind::Semi | TokenKind::Eof
                    )
                {
                    if tokens[j].kind == TokenKind::Lt {
                        j = skip_angle_generics(tokens, j);
                    } else {
                        j += 1;
                    }
                }
                if j >= tokens.len() || !matches!(tokens[j].kind, TokenKind::LBrace) {
                    i = j.max(i + 1);
                    continue;
                }
                j += 1;
                while j < tokens.len() {
                    match &tokens[j].kind {
                        TokenKind::RBrace | TokenKind::Eof => break,
                        TokenKind::Comma => j += 1,
                        TokenKind::Ident(name) => {
                            let vname = name.clone();
                            j += 1;
                            match tokens.get(j).map(|t| &t.kind) {
                                Some(TokenKind::LParen) => {
                                    j = skip_balanced(
                                        tokens,
                                        j,
                                        &TokenKind::LParen,
                                        &TokenKind::RParen,
                                    );
                                }
                                Some(TokenKind::LBrace) => {
                                    j = skip_balanced(
                                        tokens,
                                        j,
                                        &TokenKind::LBrace,
                                        &TokenKind::RBrace,
                                    );
                                }
                                _ => {
                                    set.insert(vname);
                                }
                            }
                        }
                        _ => j += 1,
                    }
                }
                i = j + 1;
            }
            TokenKind::KwStruct => {
                let mut j = i + 1;
                if let Some(TokenKind::Ident(name)) = tokens.get(j).map(|t| &t.kind) {
                    let sname = name.clone();
                    j += 1;
                    while j < tokens.len()
                        && !matches!(
                            tokens[j].kind,
                            TokenKind::LBrace | TokenKind::Semi | TokenKind::Eof
                        )
                    {
                        if tokens[j].kind == TokenKind::Lt {
                            j = skip_angle_generics(tokens, j);
                        } else {
                            j += 1;
                        }
                    }
                    if matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::Semi)) {
                        set.insert(sname);
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    set
}

// ── 顶层项与模块项解析 ──────────────────────────────────────────────

impl Parser {
    fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        while !self.at_eof() {
            let snapshot = (self.pos, self.extra.len());
            if let Some(item) = self.parse_item() {
                items.push(item);
            }
            if (self.pos, self.extra.len()) == snapshot {
                self.bump();
            }
        }
        let span = match (items.first(), items.last()) {
            (Some(first), Some(last)) => {
                Span::new(self.file, first.span.start, last.span.end)
            }
            _ => Span::new(self.file, 0, 0),
        };
        Program { items, span }
    }

    fn modifier_then_fn(&self, mut n: usize) -> bool {
        loop {
            match self.nth_kind(n) {
                TokenKind::KwAsync | TokenKind::KwUnsafe => n += 1,
                TokenKind::KwFn => return true,
                _ => return false,
            }
        }
    }

    fn is_item_start(&self) -> bool {
        match self.peek() {
            TokenKind::KwPub
            | TokenKind::KwFn
            | TokenKind::KwStruct
            | TokenKind::KwEnum
            | TokenKind::KwTrait
            | TokenKind::KwImpl
            | TokenKind::KwType
            | TokenKind::KwConst
            | TokenKind::KwStatic
            | TokenKind::KwMod
            | TokenKind::KwUse => true,
            TokenKind::KwAsync | TokenKind::KwUnsafe => self.modifier_then_fn(0),
            _ => false,
        }
    }

    fn parse_item(&mut self) -> Option<Item> {
        if self.at_eof() {
            return None;
        }
        let start = self.cur_span();
        let vis = if self.eat(&TokenKind::KwPub) {
            Visibility::Public
        } else {
            Visibility::Private
        };
        let mut is_async = false;
        let mut is_unsafe = false;
        loop {
            if self.check(&TokenKind::KwAsync) {
                is_async = true;
                self.bump();
            } else if self.check(&TokenKind::KwUnsafe) && self.modifier_then_fn(1) {
                is_unsafe = true;
                self.bump();
            } else {
                break;
            }
        }
        let kind = match self.peek().clone() {
            TokenKind::KwFn => {
                let f = self.parse_fn_after_prefix(start, is_async, is_unsafe);
                ItemKind::Fn(f)
            }
            TokenKind::KwStruct => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("结构");
                }
                ItemKind::Struct(self.parse_struct_item(start))
            }
            TokenKind::KwEnum => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("枚举");
                }
                ItemKind::Enum(self.parse_enum_item(start))
            }
            TokenKind::KwTrait => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("特质");
                }
                ItemKind::Trait(self.parse_trait_item(start))
            }
            TokenKind::KwImpl => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("实现");
                }
                ItemKind::Impl(self.parse_impl_item(start))
            }
            TokenKind::KwType => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("类型别名");
                }
                ItemKind::TypeAlias(self.parse_type_alias_item(start))
            }
            TokenKind::KwConst | TokenKind::KwStatic => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("常量/静态项");
                }
                ItemKind::Const(self.parse_const_item(start))
            }
            TokenKind::KwMod => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("模块");
                }
                ItemKind::Mod(self.parse_mod_item(start))
            }
            TokenKind::KwUse => {
                if is_async || is_unsafe {
                    self.error_modifier_on_item("使用声明");
                }
                ItemKind::Use(self.parse_use_item(start))
            }
            _ => {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0100",
                    format!("期望顶层项，但找到了 {found}"),
                    sp,
                    "此处无法开始一个顶层项",
                    "顶层项可以是 `函数`、`结构`、`枚举`、`特质`、`实现`、`类型`、`常量`、`静态`、`模块` 或 `使用`",
                );
                self.synchronize_item();
                return None;
            }
        };
        let span = self.finish_span(start);
        Some(Item { vis, kind, span })
    }

    fn error_modifier_on_item(&mut self, what: &str) {
        let sp = self.last_span;
        self.push_diag(
            "锈0107",
            format!("`异步`/`不安全` 修饰符只能用于函数，不能用于{what}"),
            sp,
            "此修饰符不适用于该定义",
            "请移除该修饰符，或将其用于 `函数` 定义之前",
        );
    }

    fn parse_fn_after_prefix(&mut self, start: Span, is_async: bool, is_unsafe: bool) -> FnItem {
        self.expect(
            &TokenKind::KwFn,
            "关键字 `函数`",
            "锈0100",
            "请在此处使用 `函数` 开始函数定义",
        );
        let name = self.expect_ident("函数名");
        let mut generics = self.parse_generics_opt();
        self.expect(
            &TokenKind::LParen,
            "`(`",
            "锈0100",
            "函数参数列表需要用圆括号 `(...)` 包围",
        );
        let params = self.parse_fn_params();
        self.expect(
            &TokenKind::RParen,
            "`)`",
            "锈0103",
            "请补全函数参数列表的右括号 `)`",
        );
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type())
        } else {
            None
        };
        self.parse_where_clause(&mut generics);
        let body = if self.check(&TokenKind::LBrace) {
            Some(self.parse_block())
        } else if self.eat(&TokenKind::Semi) {
            None
        } else {
            self.error_expected(
                "函数体 `{ ... }` 或分号 `;`",
                "锈0108",
                "请在函数签名后添加函数体 `{ ... }`，或在特质声明中以 `;` 结束",
            );
            None
        };
        let span = self.finish_span(start);
        FnItem {
            name,
            is_async,
            is_unsafe,
            generics,
            params,
            ret_ty,
            body,
            span,
        }
    }

    fn parse_fn_params(&mut self) -> Vec<FnParam> {
        let mut params = Vec::new();
        if self.check(&TokenKind::RParen) || self.at_eof() {
            return params;
        }
        loop {
            if self.check(&TokenKind::RParen) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            params.push(self.parse_fn_param());
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RParen) {
                break;
            }
            self.error_expected(
                "`,` 或 `)`",
                "锈0100",
                "函数参数之间需要用逗号 `,` 分隔",
            );
            if (self.pos, self.extra.len()) == iter {
                // 若无法继续解析参数，跳过噪声直到 `,` 或 `)`
                while !self.at_eof()
                    && !self.check(&TokenKind::Comma)
                    && !self.check(&TokenKind::RParen)
                {
                    self.bump();
                }
                let _ = self.eat(&TokenKind::Comma);
            }
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        params
    }

    fn parse_fn_param(&mut self) -> FnParam {
        let start = self.cur_span();
        if self.check(&TokenKind::Amp) {
            self.bump();
            if matches!(self.peek(), TokenKind::Lifetime(_)) {
                self.bump();
            }
            let is_mut = self.eat(&TokenKind::KwMut);
            if self.eat(&TokenKind::KwSelfVal) {
                return FnParam::SelfParam {
                    is_ref: true,
                    is_mut,
                    span: self.finish_span(start),
                };
            }
            self.error_expected(
                "`自身`",
                "锈0100",
                "引用接收者参数应写作 `&自身` 或 `&可变 自身`",
            );
            return FnParam::SelfParam {
                is_ref: true,
                is_mut,
                span: self.finish_span(start),
            };
        }
        if self.check(&TokenKind::KwMut) {
            self.bump();
            if self.eat(&TokenKind::KwSelfVal) {
                return FnParam::SelfParam {
                    is_ref: false,
                    is_mut: true,
                    span: self.finish_span(start),
                };
            }
            let name = self.expect_binding_name("参数名");
            self.expect(
                &TokenKind::Colon,
                "`:` 与参数类型",
                "锈0100",
                "带 `可变` 的参数需要类型标注，例如 `可变 x: 整64`",
            );
            let ty = self.parse_type();
            return FnParam::Typed {
                name,
                is_mut: true,
                ty,
                span: self.finish_span(start),
            };
        }
        if self.check(&TokenKind::KwSelfVal) {
            self.bump();
            return FnParam::SelfParam {
                is_ref: false,
                is_mut: false,
                span: self.finish_span(start),
            };
        }
        let name = self.expect_binding_name("参数名");
        self.expect(
            &TokenKind::Colon,
            "`:` 与参数类型",
            "锈0100",
            "函数参数需要类型标注，例如 `x: 整64`",
        );
        let ty = self.parse_type();
        FnParam::Typed {
            name,
            is_mut: false,
            ty,
            span: self.finish_span(start),
        }
    }

    // ── 泛型参数与 where 子句 ────────────────────────────────────────

    fn parse_generics_opt(&mut self) -> Vec<GenericParam> {
        let mut params = Vec::new();
        if !self.check(&TokenKind::Lt) {
            return params;
        }
        self.bump(); // <
        loop {
            if self.is_gt_like() || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            let start = self.cur_span();
            let (name, is_lifetime) = if let TokenKind::Lifetime(s) = self.peek().clone() {
                self.bump();
                (Ident::new(Self::normalize_lifetime(&s), start), true)
            } else if let TokenKind::Ident(s) = self.peek().clone() {
                self.bump();
                (Ident::new(s, start), false)
            } else {
                let found = token_desc(self.peek());
                self.push_diag(
                    "锈0110",
                    format!("期望泛型参数（类型参数或生命周期），但找到了 {found}"),
                    start,
                    "无效的泛型参数",
                    "类型参数写作 `T`，生命周期参数写作 `'甲`",
                );
                // 跳过当前无效参数直到逗号或 `>`
                while !self.at_eof()
                    && !self.check(&TokenKind::Comma)
                    && !self.is_gt_like()
                {
                    self.bump();
                }
                let _ = self.eat(&TokenKind::Comma);
                if (self.pos, self.extra.len()) == iter {
                    self.bump();
                }
                continue;
            };
            let mut bounds = Vec::new();
            if self.eat(&TokenKind::Colon) {
                if is_lifetime {
                    // 生命周期约束（如 `'甲: '乙`）在 AST 中不建模，仅解析跳过
                    self.skip_lifetime_bounds();
                } else {
                    bounds = self.parse_bounds();
                }
            }
            params.push(GenericParam {
                name,
                bounds,
                is_lifetime,
                span: self.finish_span(start),
            });
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            break;
        }
        if !self.expect_gt() {
            self.error_expected("`>`", "锈0103", "请补全泛型参数列表的右尖括号 `>`");
        }
        params
    }

    fn skip_lifetime_bounds(&mut self) {
        loop {
            if matches!(self.peek(), TokenKind::Lifetime(_)) {
                self.bump();
            } else if self.is_gt_like() || self.at_eof() {
                return;
            } else {
                return;
            }
            if !self.eat(&TokenKind::Plus) {
                return;
            }
        }
    }

    fn parse_bounds(&mut self) -> Vec<Path> {
        let mut bounds = Vec::new();
        loop {
            if matches!(self.peek(), TokenKind::Lifetime(_)) {
                self.bump();
            } else if matches!(self.peek(), TokenKind::Ident(_) | TokenKind::KwSelfType) {
                bounds.push(self.parse_type_path());
            } else {
                self.error_expected(
                    "特质名称",
                    "锈0110",
                    "泛型约束应为特质路径，例如 `T: 显示 + 克隆`",
                );
                break;
            }
            if !self.eat(&TokenKind::Plus) {
                break;
            }
        }
        bounds
    }

    fn parse_where_clause(&mut self, generics: &mut Vec<GenericParam>) {
        if !self.check(&TokenKind::KwWhere) {
            return;
        }
        self.bump(); // 其中
        loop {
            if self.check(&TokenKind::LBrace)
                || self.check(&TokenKind::Semi)
                || self.check(&TokenKind::Eq)
                || self.at_eof()
            {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if matches!(self.peek(), TokenKind::Lifetime(_)) {
                self.bump();
                if self.eat(&TokenKind::Colon) {
                    self.skip_lifetime_bounds();
                }
            } else if let TokenKind::Ident(name) = self.peek().clone() {
                let pspan = self.cur_span();
                self.bump();
                let mut bounds = Vec::new();
                if self.eat(&TokenKind::Colon) {
                    bounds = self.parse_bounds();
                }
                if let Some(g) = generics
                    .iter_mut()
                    .find(|g| !g.is_lifetime && g.name.name == name)
                {
                    g.bounds.extend(std::mem::take(&mut bounds));
                } else {
                    generics.push(GenericParam {
                        name: Ident::new(name, pspan),
                        bounds,
                        is_lifetime: false,
                        span: pspan,
                    });
                }
            } else {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0110",
                    format!("`其中` 子句中期望泛型参数名，但找到了 {found}"),
                    sp,
                    "无效的 `其中` 约束",
                    "`其中` 子句应写作 `其中 T: 特质`，多个约束用逗号分隔",
                );
                break;
            }
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::LBrace)
                || self.check(&TokenKind::Semi)
                || self.check(&TokenKind::Eq)
                || self.at_eof()
            {
                break;
            }
            self.error_expected(
                "`,` 或 `其中` 子句的结束",
                "锈0100",
                "用逗号 `,` 分隔多个 `其中` 约束",
            );
            let _ = self.eat(&TokenKind::Comma);
            if (self.pos, self.extra.len()) == iter {
                break;
            }
        }
    }

    /// 尝试解析 `< 类型, ... >`；若语法失败则回滚（不产生诊断）。
    fn try_parse_generic_args(&mut self) -> Option<Vec<TypeExpr>> {
        if !self.check(&TokenKind::Lt) {
            return None;
        }
        let snap_pos = self.pos;
        let snap_extra = self.extra.clone();
        let snap_diags = self.diags.len();
        let snap_last = self.last_span;

        self.bump(); // <
        let mut args = Vec::new();
        let mut ok = true;
        loop {
            if self.is_gt_like() {
                break;
            }
            if self.at_eof() {
                ok = false;
                break;
            }
            let iter = (self.pos, self.extra.len());
            args.push(self.parse_type());
            if (self.pos, self.extra.len()) == iter {
                ok = false;
                break;
            }
            if self.eat(&TokenKind::Comma) {
                if self.is_gt_like() {
                    break; // 尾逗号
                }
                continue;
            }
            if self.is_gt_like() {
                break;
            }
            ok = false;
            break;
        }
        if !ok || args.is_empty() || !self.is_gt_like() || !self.expect_gt() {
            self.pos = snap_pos;
            self.extra = snap_extra;
            self.diags.truncate(snap_diags);
            self.last_span = snap_last;
            return None;
        }
        Some(args)
    }

    /// 错误恢复：跳到下一个顶层项起始关键字之前或输入结尾。
    fn synchronize_item(&mut self) {
        let mut depth = 0i32;
        while !self.at_eof() {
            if depth <= 0 && self.is_item_start() {
                return;
            }
            match self.peek() {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    if depth == 0 && self.check(&TokenKind::RBrace) {
                        self.bump();
                        return;
                    }
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
}

// ── 结构体 / 枚举 / 特质 / 实现 / 类型别名 / 常量 / 模块 / 使用 ─────────

impl Parser {
    fn skip_to_field_boundary(&mut self) {
        let mut depth = 0i32;
        while !self.at_eof() {
            match self.peek() {
                TokenKind::Comma if depth == 0 => return,
                TokenKind::RBrace if depth == 0 => return,
                TokenKind::Semi if depth == 0 => return,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn parse_struct_fields_until_rbrace(&mut self) -> Vec<StructField> {
        let mut fields = Vec::new();
        loop {
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            let fstart = self.cur_span();
            let vis = if self.eat(&TokenKind::KwPub) {
                Visibility::Public
            } else {
                Visibility::Private
            };
            if !matches!(self.peek(), TokenKind::Ident(_)) {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0104",
                    format!("期望字段名，但找到了 {found}"),
                    sp,
                    "字段定义需要字段名",
                    "字段应写作 `名字: 类型`，例如 `x: 整64`",
                );
                self.skip_to_field_boundary();
                let _ = self.eat(&TokenKind::Comma);
                if (self.pos, self.extra.len()) == iter {
                    self.bump();
                }
                continue;
            }
            let name = self.expect_ident("字段名");
            self.expect(
                &TokenKind::Colon,
                "`:` 与字段类型",
                "锈0100",
                "字段定义需要冒号和类型，例如 `x: 整64`",
            );
            let ty = self.parse_type();
            let fspan = self.finish_span(fstart);
            fields.push(StructField {
                vis,
                name,
                ty,
                span: fspan,
            });
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RBrace) {
                break;
            }
            self.error_expected(
                "`,` 或 `}`",
                "锈0100",
                "结构体字段之间需要用逗号 `,` 分隔",
            );
            self.skip_to_field_boundary();
            let _ = self.eat(&TokenKind::Comma);
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        fields
    }

    fn parse_struct_item(&mut self, start: Span) -> StructItem {
        self.bump(); // 结构
        let name = self.expect_ident("结构体名");
        let mut generics = self.parse_generics_opt();
        self.parse_where_clause(&mut generics);
        let fields = if self.eat(&TokenKind::Semi) {
            Vec::new()
        } else {
            self.expect(
                &TokenKind::LBrace,
                "`{`",
                "锈0108",
                "结构体字段列表需要用花括号 `{ ... }` 包围",
            );
            let f = self.parse_struct_fields_until_rbrace();
            self.expect(
                &TokenKind::RBrace,
                "`}`",
                "锈0103",
                "请补全结构体定义末尾的 `}`",
            );
            f
        };
        StructItem {
            name,
            generics,
            fields,
            span: self.finish_span(start),
        }
    }

    fn parse_enum_item(&mut self, start: Span) -> EnumItem {
        self.bump(); // 枚举
        let name = self.expect_ident("枚举名");
        let mut generics = self.parse_generics_opt();
        self.parse_where_clause(&mut generics);
        self.expect(
            &TokenKind::LBrace,
            "`{`",
            "锈0108",
            "枚举变体列表需要用花括号 `{ ... }` 包围",
        );
        let mut variants = Vec::new();
        loop {
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            let vstart = self.cur_span();
            let _ = self.eat(&TokenKind::KwPub); // 容错忽略变体前的可见性
            if !matches!(self.peek(), TokenKind::Ident(_)) {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0104",
                    format!("期望枚举变体名，但找到了 {found}"),
                    sp,
                    "无效的枚举变体",
                    "枚举变体应写作 `名字`、`名字(类型)` 或 `名字 { 字段: 类型 }`",
                );
                self.skip_to_field_boundary();
                let _ = self.eat(&TokenKind::Comma);
                if (self.pos, self.extra.len()) == iter {
                    self.bump();
                }
                continue;
            }
            let vname = self.expect_ident("枚举变体名");
            let kind = if self.eat(&TokenKind::LParen) {
                let mut tys = Vec::new();
                loop {
                    if self.check(&TokenKind::RParen) || self.at_eof() {
                        break;
                    }
                    let it = (self.pos, self.extra.len());
                    tys.push(self.parse_type());
                    if (self.pos, self.extra.len()) == it {
                        break;
                    }
                    if self.eat(&TokenKind::Comma) {
                        continue;
                    }
                    if self.check(&TokenKind::RParen) {
                        break;
                    }
                    self.error_expected(
                        "`,` 或 `)`",
                        "锈0100",
                        "元组变体的类型字段之间需要用逗号 `,` 分隔",
                    );
                    self.skip_to_field_boundary();
                    let _ = self.eat(&TokenKind::Comma);
                    if (self.pos, self.extra.len()) == it {
                        break;
                    }
                }
                self.expect(
                    &TokenKind::RParen,
                    "`)`",
                    "锈0103",
                    "请补全元组变体的右括号 `)`",
                );
                VariantKind::Tuple(tys)
            } else if self.eat(&TokenKind::LBrace) {
                let fields = self.parse_struct_fields_until_rbrace();
                self.expect(
                    &TokenKind::RBrace,
                    "`}`",
                    "锈0103",
                    "请补全结构体变体的右花括号 `}`",
                );
                VariantKind::Struct(fields)
            } else {
                VariantKind::Unit
            };
            variants.push(EnumVariant {
                name: vname,
                kind,
                span: self.finish_span(vstart),
            });
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RBrace) {
                break;
            }
            self.error_expected(
                "`,` 或 `}`",
                "锈0100",
                "枚举变体之间需要用逗号 `,` 分隔",
            );
            self.skip_to_field_boundary();
            let _ = self.eat(&TokenKind::Comma);
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        self.expect(
            &TokenKind::RBrace,
            "`}`",
            "锈0103",
            "请补全枚举定义末尾的 `}`",
        );
        EnumItem {
            name,
            generics,
            variants,
            span: self.finish_span(start),
        }
    }

    fn parse_trait_item(&mut self, start: Span) -> TraitItem {
        self.bump(); // 特质
        let name = self.expect_ident("特质名");
        let mut generics = self.parse_generics_opt();
        if self.eat(&TokenKind::Colon) {
            // 父特质约束：解析并忽略（AST 未建模）
            let _ = self.parse_bounds();
        }
        self.parse_where_clause(&mut generics);
        self.expect(
            &TokenKind::LBrace,
            "`{`",
            "锈0108",
            "特质体需要用花括号 `{ ... }` 包围",
        );
        let methods = self.parse_method_list();
        self.expect(
            &TokenKind::RBrace,
            "`}`",
            "锈0103",
            "请补全特质定义末尾的 `}`",
        );
        TraitItem {
            name,
            generics,
            methods,
            span: self.finish_span(start),
        }
    }

    fn parse_impl_item(&mut self, start: Span) -> ImplItem {
        self.bump(); // 实现
        let mut generics = self.parse_generics_opt();
        let first_ty = self.parse_type();
        let (trait_path, target_ty) = if self.eat(&TokenKind::KwWei) {
            let tp = match &first_ty.kind {
                TypeKind::Path(p) => Some(p.clone()),
                _ => {
                    let sp = first_ty.span;
                    self.push_diag(
                        "锈0105",
                        "`实现 ... 为 ...` 中 `为` 之前必须是特质路径",
                        sp,
                        "此处不是有效的特质路径",
                        "特质实现的正确写法是 `实现 特质名 为 类型 { ... }`",
                    );
                    None
                }
            };
            let target = self.parse_type();
            (tp, target)
        } else {
            (None, first_ty)
        };
        self.parse_where_clause(&mut generics);
        self.expect(
            &TokenKind::LBrace,
            "`{`",
            "锈0108",
            "实现体需要用花括号 `{ ... }` 包围",
        );
        let methods = self.parse_method_list();
        self.expect(
            &TokenKind::RBrace,
            "`}`",
            "锈0103",
            "请补全实现块末尾的 `}`",
        );
        ImplItem {
            generics,
            trait_path,
            target_ty,
            methods,
            span: self.finish_span(start),
        }
    }

    fn parse_method_list(&mut self) -> Vec<FnItem> {
        let mut methods = Vec::new();
        loop {
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            if let Some(m) = self.parse_container_fn() {
                methods.push(m);
            }
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        methods
    }

    fn parse_container_fn(&mut self) -> Option<FnItem> {
        let start = self.cur_span();
        let _ = self.eat(&TokenKind::KwPub); // 方法可见性在 AST 中不建模，容错忽略
        let mut is_async = false;
        let mut is_unsafe = false;
        loop {
            if self.check(&TokenKind::KwAsync) {
                is_async = true;
                self.bump();
            } else if self.check(&TokenKind::KwUnsafe) && self.modifier_then_fn(1) {
                is_unsafe = true;
                self.bump();
            } else {
                break;
            }
        }
        if !self.check(&TokenKind::KwFn) {
            let found = token_desc(self.peek());
            let sp = self.cur_span();
            self.push_diag(
                "锈0100",
                format!("期望函数定义，但找到了 {found}"),
                sp,
                "特质与实现块中目前只支持函数项",
                "请使用 `函数` 关键字定义方法",
            );
            self.synchronize_member();
            return None;
        }
        Some(self.parse_fn_after_prefix(start, is_async, is_unsafe))
    }

    fn synchronize_member(&mut self) {
        let mut depth = 0i32;
        while !self.at_eof() {
            if depth == 0 {
                match self.peek() {
                    TokenKind::Semi => {
                        self.bump();
                        return;
                    }
                    TokenKind::RBrace => return,
                    TokenKind::KwFn => return,
                    _ => {}
                }
            }
            match self.peek() {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn parse_type_alias_item(&mut self, start: Span) -> TypeAliasItem {
        self.bump(); // 类型
        let name = self.expect_ident("类型别名");
        let mut generics = self.parse_generics_opt();
        self.parse_where_clause(&mut generics);
        self.expect(
            &TokenKind::Eq,
            "`=`",
            "锈0100",
            "类型别名应写作 `类型 名称 = 目标类型;`",
        );
        let ty = self.parse_type();
        self.expect(
            &TokenKind::Semi,
            "`;`",
            "锈0101",
            "类型别名定义需要以分号 `;` 结尾",
        );
        TypeAliasItem {
            name,
            generics,
            ty,
            span: self.finish_span(start),
        }
    }

    fn parse_const_item(&mut self, start: Span) -> ConstItem {
        let is_static = self.check(&TokenKind::KwStatic);
        self.bump(); // 常量 / 静态
        let is_mut = self.eat(&TokenKind::KwMut);
        let name = self.expect_ident("常量名");
        self.expect(
            &TokenKind::Colon,
            "`:` 与类型",
            "锈0100",
            "常量/静态项需要显式类型标注，例如 `常量 最大: 整64 = 100;`",
        );
        let ty = self.parse_type();
        self.expect(
            &TokenKind::Eq,
            "`=` 与初始值表达式",
            "锈0100",
            "常量/静态项需要一个初始值，例如 `= 100`",
        );
        let value = self.parse_expr_bp(0);
        self.expect(
            &TokenKind::Semi,
            "`;`",
            "锈0101",
            "常量/静态项需要以分号 `;` 结尾",
        );
        ConstItem {
            name,
            is_static,
            is_mut,
            ty,
            value,
            span: self.finish_span(start),
        }
    }

    fn parse_mod_item(&mut self, start: Span) -> ModItem {
        self.bump(); // 模块
        let name = self.expect_ident("模块名");
        let items = if self.eat(&TokenKind::Semi) {
            None
        } else {
            self.expect(
                &TokenKind::LBrace,
                "`{` 或 `;`",
                "锈0108",
                "内联模块需要用 `{ ... }` 包围，外部模块文件以 `;` 结尾",
            );
            let mut inner = Vec::new();
            while !self.check(&TokenKind::RBrace) && !self.at_eof() {
                let iter = (self.pos, self.extra.len());
                if let Some(item) = self.parse_item() {
                    inner.push(item);
                }
                if (self.pos, self.extra.len()) == iter {
                    self.bump();
                }
            }
            self.expect(
                &TokenKind::RBrace,
                "`}`",
                "锈0103",
                "请补全模块定义末尾的 `}`",
            );
            Some(inner)
        };
        ModItem {
            name,
            items,
            span: self.finish_span(start),
        }
    }

    fn parse_use_item(&mut self, start: Span) -> UseItem {
        self.bump(); // 使用
        let _ = self.eat(&TokenKind::ColonColon);
        let pstart = self.cur_span();
        let mut segments: Vec<PathSegment> = Vec::new();
        let mut glob = false;
        let mut alias: Option<Ident> = None;
        loop {
            if self.check(&TokenKind::Star) {
                self.bump();
                glob = true;
                break;
            }
            match self.peek().clone() {
                TokenKind::Ident(s) => {
                    let sp = self.cur_span();
                    self.bump();
                    segments.push(PathSegment {
                        ident: Ident::new(s, sp),
                        generics: Vec::new(),
                    });
                }
                _ => {
                    let found = token_desc(self.peek());
                    let sp = self.cur_span();
                    self.push_diag(
                        "锈0104",
                        format!("期望导入路径中的名称，但找到了 {found}"),
                        sp,
                        "无效的导入路径",
                        "导入路径形如 `使用 模块::名称;`、`使用 模块::名称 作为 别名;` 或 `使用 模块::*;`",
                    );
                    break;
                }
            }
            if self.eat(&TokenKind::ColonColon) {
                if self.check(&TokenKind::LBrace) {
                    let sp = self.cur_span();
                    self.push_diag(
                        "锈0107",
                        "暂不支持分组导入 `::{ ... }`",
                        sp,
                        "分组导入语法未实现",
                        "请将分组导入拆分为多条 `使用` 语句",
                    );
                    let mut depth = 0i32;
                    while !self.at_eof() {
                        match self.peek() {
                            TokenKind::LBrace => {
                                depth += 1;
                                self.bump();
                            }
                            TokenKind::RBrace => {
                                depth -= 1;
                                self.bump();
                                if depth <= 0 {
                                    break;
                                }
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                    break;
                }
                continue;
            }
            break;
        }
        if segments.is_empty() && !glob {
            let sp = self.cur_span();
            segments.push(PathSegment {
                ident: Ident::new("错误路径", sp),
                generics: Vec::new(),
            });
        }
        let path_end = self.last_span.end.max(pstart.end);
        let path = Path {
            segments,
            span: Span::new(self.file, pstart.start, path_end),
        };
        if self.eat(&TokenKind::KwAs) {
            alias = Some(self.expect_ident("导入别名"));
        }
        self.expect(
            &TokenKind::Semi,
            "`;`",
            "锈0101",
            "`使用` 语句需要以分号 `;` 结尾",
        );
        UseItem {
            path,
            alias,
            glob,
            span: self.finish_span(start),
        }
    }
}

// ── 类型表达式解析 ──────────────────────────────────────────────────

impl Parser {
    fn parse_type(&mut self) -> TypeExpr {
        let start = self.cur_span();
        let kind = match self.peek().clone() {
            TokenKind::Amp => {
                self.bump();
                let lifetime = if let TokenKind::Lifetime(s) = self.peek().clone() {
                    self.bump();
                    Some(Self::normalize_lifetime(&s))
                } else {
                    None
                };
                let is_mut = self.eat(&TokenKind::KwMut);
                let inner = self.parse_type();
                TypeKind::Ref {
                    lifetime,
                    is_mut,
                    inner: Box::new(inner),
                }
            }
            TokenKind::LParen => {
                self.bump();
                if self.eat(&TokenKind::RParen) {
                    TypeKind::Unit
                } else {
                    let mut tys = vec![self.parse_type()];
                    let mut had_comma = false;
                    while self.eat(&TokenKind::Comma) {
                        had_comma = true;
                        if self.check(&TokenKind::RParen) || self.at_eof() {
                            break;
                        }
                        let iter = (self.pos, self.extra.len());
                        tys.push(self.parse_type());
                        if (self.pos, self.extra.len()) == iter {
                            break;
                        }
                    }
                    self.expect(
                        &TokenKind::RParen,
                        "`)`",
                        "锈0103",
                        "请补全类型中的右括号 `)`",
                    );
                    if tys.len() == 1 && !had_comma {
                        return TypeExpr {
                            kind: tys.pop().unwrap().kind,
                            span: self.finish_span(start),
                        };
                    }
                    TypeKind::Tuple(tys)
                }
            }
            TokenKind::LBracket => {
                self.bump();
                let elem = self.parse_type();
                if self.eat(&TokenKind::Semi) {
                    let len = match self.peek().clone() {
                        TokenKind::IntLit(v, _) => {
                            self.bump();
                            match usize::try_from(v) {
                                Ok(n) => n,
                                Err(_) => {
                                    let sp = self.last_span;
                                    self.push_diag(
                                        "锈0105",
                                        "数组长度必须是非负整数",
                                        sp,
                                        "此数组长度无效",
                                        "数组类型写作 `[元素类型; 长度]`，例如 `[整32; 4]`",
                                    );
                                    0
                                }
                            }
                        }
                        _ => {
                            let found = token_desc(self.peek());
                            let sp = self.cur_span();
                            self.push_diag(
                                "锈0105",
                                format!("期望数组长度的整数字面量，但找到了 {found}"),
                                sp,
                                "数组长度必须是整数字面量",
                                "数组类型写作 `[元素类型; 长度]`，例如 `[整32; 4]`",
                            );
                            0
                        }
                    };
                    self.expect(
                        &TokenKind::RBracket,
                        "`]`",
                        "锈0103",
                        "请补全数组类型的右方括号 `]`",
                    );
                    TypeKind::Array {
                        elem: Box::new(elem),
                        len,
                    }
                } else {
                    self.expect(
                        &TokenKind::RBracket,
                        "`]`",
                        "锈0103",
                        "请补全切片类型的右方括号 `]`",
                    );
                    TypeKind::Slice(Box::new(elem))
                }
            }
            TokenKind::KwFn => {
                self.bump();
                self.expect(
                    &TokenKind::LParen,
                    "`(`",
                    "锈0100",
                    "函数指针类型写作 `函数(参数类型, ...) -> 返回类型`",
                );
                let mut params = Vec::new();
                loop {
                    if self.check(&TokenKind::RParen) || self.at_eof() {
                        break;
                    }
                    let iter = (self.pos, self.extra.len());
                    params.push(self.parse_type());
                    if (self.pos, self.extra.len()) == iter {
                        break;
                    }
                    if self.eat(&TokenKind::Comma) {
                        continue;
                    }
                    if self.check(&TokenKind::RParen) {
                        break;
                    }
                    self.error_expected(
                        "`,` 或 `)`",
                        "锈0100",
                        "函数指针类型的参数之间需要用逗号 `,` 分隔",
                    );
                    self.skip_until_close(&TokenKind::RParen);
                    let _ = self.eat(&TokenKind::Comma);
                    if (self.pos, self.extra.len()) == iter {
                        break;
                    }
                }
                self.expect(
                    &TokenKind::RParen,
                    "`)`",
                    "锈0103",
                    "请补全函数指针类型的右括号 `)`",
                );
                let ret = if self.eat(&TokenKind::Arrow) {
                    Some(Box::new(self.parse_type()))
                } else {
                    None
                };
                TypeKind::FnPtr { params, ret }
            }
            TokenKind::KwUnit => {
                self.bump();
                TypeKind::Unit
            }
            TokenKind::KwSelfType => {
                self.bump();
                TypeKind::SelfType
            }
            TokenKind::Underscore => {
                self.bump();
                TypeKind::Infer
            }
            TokenKind::Ident(_) => {
                let path = self.parse_type_path();
                TypeKind::Path(path)
            }
            other => {
                let found = token_desc(&other);
                let sp = self.cur_span();
                self.push_diag(
                    "锈0105",
                    format!("期望类型，但找到了 {found}"),
                    sp,
                    "此处需要一个类型",
                    "类型可以是 `整64`、`字串`、`&T`、`（T1, T2）`、`[T; N]`、`函数(...) -> T` 或自定义类型",
                );
                TypeKind::Infer
            }
        };
        TypeExpr {
            kind,
            span: self.finish_span(start),
        }
    }

    fn parse_type_path(&mut self) -> Path {
        let start = self.cur_span();
        let mut segments = Vec::new();
        loop {
            let seg_start = self.cur_span();
            let ident = match self.peek().clone() {
                TokenKind::Ident(s) => {
                    self.bump();
                    Ident::new(s, seg_start)
                }
                TokenKind::KwSelfType => {
                    self.bump();
                    Ident::new("本型", seg_start)
                }
                _ => {
                    let found = token_desc(self.peek());
                    self.push_diag(
                        "锈0104",
                        format!("期望类型名称，但找到了 {found}"),
                        seg_start,
                        "此处需要类型名称",
                        "类型名称应为标识符，例如 `整64`、`字串` 或自定义结构体名",
                    );
                    break;
                }
            };
            let mut generics = Vec::new();
            if self.check(&TokenKind::Lt) {
                if let Some(args) = self.try_parse_generic_args() {
                    generics = args;
                }
            }
            segments.push(PathSegment { ident, generics });
            if self.eat(&TokenKind::ColonColon) {
                continue;
            }
            break;
        }
        if segments.is_empty() {
            let sp = self.cur_span();
            segments.push(PathSegment {
                ident: Ident::new("错误类型", sp),
                generics: Vec::new(),
            });
        }
        Path {
            segments,
            span: self.finish_span(start),
        }
    }

    fn skip_until_close(&mut self, close: &TokenKind) {
        let mut depth = 0i32;
        while !self.at_eof() {
            if depth == 0 && self.peek() == close {
                return;
            }
            match self.peek() {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
}

// ── 模式解析 ────────────────────────────────────────────────────────

impl Parser {
    fn can_start_pattern_atom(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::Underscore
                | TokenKind::Ident(_)
                | TokenKind::IntLit(_, _)
                | TokenKind::CharLit(_)
                | TokenKind::StringLit(_)
                | TokenKind::KwTrue
                | TokenKind::KwFalse
                | TokenKind::KwRef
                | TokenKind::KwMut
                | TokenKind::KwSelfType
                | TokenKind::KwUnit
                | TokenKind::Minus
                | TokenKind::LParen
        )
    }

    fn can_start_pattern(&self) -> bool {
        self.can_start_pattern_atom() || self.check(&TokenKind::Pipe)
    }

    fn pattern_supports_range(kind: &PatternKind) -> bool {
        matches!(kind, PatternKind::IntLit(_) | PatternKind::CharLit(_))
    }

    fn parse_pattern(&mut self) -> Pattern {
        let start = self.cur_span();
        let first = self.parse_pattern_single();
        if !self.check(&TokenKind::Pipe) {
            return first;
        }
        let mut pats = vec![first];
        while self.eat(&TokenKind::Pipe) {
            if !self.can_start_pattern_atom() {
                self.error_expected(
                    "模式",
                    "锈0106",
                    "或模式 `|` 之后需要另一个模式，例如 `1 | 2 | 3`",
                );
                break;
            }
            pats.push(self.parse_pattern_single());
        }
        let span = self.finish_span(start);
        Pattern {
            kind: PatternKind::Or(pats),
            span,
        }
    }

    fn parse_pattern_single(&mut self) -> Pattern {
        let start = self.cur_span();
        let atom = self.parse_pattern_atom();
        if matches!(self.peek(), TokenKind::DotDot | TokenKind::DotDotEq)
            && Self::pattern_supports_range(&atom.kind)
        {
            let inclusive = self.check(&TokenKind::DotDotEq);
            self.bump();
            let end = if self.can_start_pattern_atom() {
                self.parse_pattern_atom()
            } else {
                self.error_expected(
                    "范围模式的结束模式",
                    "锈0106",
                    "范围模式应形如 `1..=5` 或 `'甲'..='癸'`",
                );
                Pattern {
                    kind: PatternKind::Wildcard,
                    span: self.cur_span(),
                }
            };
            let span = self.finish_span(start);
            Pattern {
                kind: PatternKind::Range {
                    start: Box::new(atom),
                    end: Box::new(end),
                    inclusive,
                },
                span,
            }
        } else {
            atom
        }
    }

    fn parse_pattern_atom(&mut self) -> Pattern {
        let start = self.cur_span();
        match self.peek().clone() {
            TokenKind::Underscore => {
                self.bump();
                Pattern {
                    kind: PatternKind::Wildcard,
                    span: start,
                }
            }
            TokenKind::Minus => {
                self.bump();
                match self.peek().clone() {
                    TokenKind::IntLit(v, _) => {
                        let sp = self.cur_span();
                        self.bump();
                        Pattern {
                            kind: PatternKind::IntLit(-v),
                            span: start.merge(sp),
                        }
                    }
                    _ => {
                        let found = token_desc(self.peek());
                        let sp = self.cur_span();
                        self.push_diag(
                            "锈0106",
                            format!("期望整数字面量，但找到了 {found}"),
                            sp,
                            "负数字模式中 `-` 后必须紧跟整数字面量",
                            "负数字模式应写作 `-1` 或 `-10..=0`",
                        );
                        Pattern {
                            kind: PatternKind::Wildcard,
                            span: self.finish_span(start),
                        }
                    }
                }
            }
            TokenKind::IntLit(v, _) => {
                self.bump();
                Pattern {
                    kind: PatternKind::IntLit(v),
                    span: start,
                }
            }
            TokenKind::CharLit(c) => {
                self.bump();
                Pattern {
                    kind: PatternKind::CharLit(c),
                    span: start,
                }
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Pattern {
                    kind: PatternKind::StringLit(s),
                    span: start,
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Pattern {
                    kind: PatternKind::BoolLit(true),
                    span: start,
                }
            }
            TokenKind::KwFalse => {
                self.bump();
                Pattern {
                    kind: PatternKind::BoolLit(false),
                    span: start,
                }
            }
            TokenKind::KwRef | TokenKind::KwMut => {
                let first_ref = self.check(&TokenKind::KwRef);
                let mut is_ref = false;
                let mut is_mut = false;
                if first_ref {
                    is_ref = true;
                    self.bump();
                    if self.check(&TokenKind::KwMut) {
                        is_mut = true;
                        self.bump();
                    }
                } else {
                    is_mut = true;
                    self.bump();
                    if self.check(&TokenKind::KwRef) {
                        is_ref = true;
                        self.bump();
                    }
                }
                let name = self.expect_ident("绑定变量名");
                Pattern {
                    kind: PatternKind::Ident {
                        is_mut,
                        is_ref,
                        name,
                    },
                    span: self.finish_span(start),
                }
            }
            TokenKind::Ident(name) => {
                if self.nth_is(1, &TokenKind::ColonColon) {
                    let path = self.parse_pattern_path();
                    self.finish_variant_or_struct_pattern(path, start)
                } else if self.nth_is(1, &TokenKind::LParen) {
                    let ident = Ident::new(name, start);
                    self.bump(); // 标识符
                    self.bump(); // (
                    let fields = self.parse_tuple_pattern_fields();
                    let path = Path::simple(ident);
                    Pattern {
                        kind: PatternKind::Variant { path, fields },
                        span: self.finish_span(start),
                    }
                } else if self.nth_is(1, &TokenKind::LBrace) {
                    let ident = Ident::new(name, start);
                    self.bump(); // 标识符
                    self.bump(); // {
                    self.parse_struct_pattern_body(Path::simple(ident), start)
                } else {
                    self.bump();
                    let ident = Ident::new(name.clone(), start);
                    if self.unit_variants.contains(&name) {
                        Pattern {
                            kind: PatternKind::Variant {
                                path: Path::simple(ident),
                                fields: Vec::new(),
                            },
                            span: start,
                        }
                    } else {
                        Pattern {
                            kind: PatternKind::Ident {
                                is_mut: false,
                                is_ref: false,
                                name: ident,
                            },
                            span: start,
                        }
                    }
                }
            }
            TokenKind::KwSelfType => {
                let ident = Ident::new("本型", start);
                self.bump();
                if self.nth_is(0, &TokenKind::ColonColon) {
                    let path = self.parse_pattern_path_after_first(ident);
                    self.finish_variant_or_struct_pattern(path, start)
                } else {
                    Pattern {
                        kind: PatternKind::Ident {
                            is_mut: false,
                            is_ref: false,
                            name: ident,
                        },
                        span: start,
                    }
                }
            }
            TokenKind::LParen => {
                self.bump();
                if self.eat(&TokenKind::RParen) {
                    return Pattern {
                        kind: PatternKind::Tuple(Vec::new()),
                        span: self.finish_span(start),
                    };
                }
                let mut pats = Vec::new();
                let mut had_comma = false;
                loop {
                    if self.check(&TokenKind::RParen) || self.at_eof() {
                        break;
                    }
                    let iter = (self.pos, self.extra.len());
                    if !self.can_start_pattern_atom() {
                        let found = token_desc(self.peek());
                        let sp = self.cur_span();
                        self.push_diag(
                            "锈0106",
                            format!("期望模式，但找到了 {found}"),
                            sp,
                            "元组模式中的元素必须是模式",
                            "元组模式写作 `(a, b)` 或 `(a, b, ...)`",
                        );
                        self.skip_until_close(&TokenKind::RParen);
                        break;
                    }
                    pats.push(self.parse_pattern());
                    if self.eat(&TokenKind::Comma) {
                        had_comma = true;
                        continue;
                    }
                    if self.check(&TokenKind::RParen) {
                        break;
                    }
                    self.error_expected(
                        "`,` 或 `)`",
                        "锈0100",
                        "元组模式中的子模式需要用逗号 `,` 分隔",
                    );
                    self.skip_until_close(&TokenKind::RParen);
                    let _ = self.eat(&TokenKind::Comma);
                    if (self.pos, self.extra.len()) == iter {
                        break;
                    }
                    break;
                }
                self.expect(
                    &TokenKind::RParen,
                    "`)`",
                    "锈0103",
                    "请补全元组模式的右括号 `)`",
                );
                let span = self.finish_span(start);
                if pats.len() == 1 && !had_comma {
                    return pats.pop().unwrap();
                }
                Pattern {
                    kind: PatternKind::Tuple(pats),
                    span,
                }
            }
            TokenKind::KwUnit => {
                // `空` 作为模式：容错视为单元模式（等价于 `()`）
                self.bump();
                Pattern {
                    kind: PatternKind::Tuple(Vec::new()),
                    span: start,
                }
            }
            _ => {
                let found = token_desc(self.peek());
                self.push_diag(
                    "锈0106",
                    format!("期望模式，但找到了 {found}"),
                    start,
                    "此处需要一个模式",
                    "模式可以是 `_`、变量名、字面量、`(a, b)`、`枚举::变体(...)` 或 `结构 { 字段 }`",
                );
                Pattern {
                    kind: PatternKind::Wildcard,
                    span: start,
                }
            }
        }
    }

    fn parse_pattern_path(&mut self) -> Path {
        let start = self.cur_span();
        let mut segments = Vec::new();
        loop {
            let sp = self.cur_span();
            match self.peek().clone() {
                TokenKind::Ident(s) => {
                    self.bump();
                    segments.push(PathSegment {
                        ident: Ident::new(s, sp),
                        generics: Vec::new(),
                    });
                }
                TokenKind::KwSelfType => {
                    self.bump();
                    segments.push(PathSegment {
                        ident: Ident::new("本型", sp),
                        generics: Vec::new(),
                    });
                }
                _ => {
                    let found = token_desc(self.peek());
                    self.push_diag(
                        "锈0104",
                        format!("期望路径中的名称，但找到了 {found}"),
                        sp,
                        "无效的路径模式",
                        "路径模式形如 `选项::有(x)` 或 `模块::变体`",
                    );
                    break;
                }
            }
            if !self.eat(&TokenKind::ColonColon) {
                break;
            }
        }
        if segments.is_empty() {
            segments.push(PathSegment {
                ident: Ident::new("错误路径", start),
                generics: Vec::new(),
            });
        }
        Path {
            segments,
            span: self.finish_span(start),
        }
    }

    fn parse_pattern_path_after_first(&mut self, first: Ident) -> Path {
        let start = first.span;
        let mut segments = vec![PathSegment {
            ident: first,
            generics: Vec::new(),
        }];
        while self.eat(&TokenKind::ColonColon) {
            let sp = self.cur_span();
            match self.peek().clone() {
                TokenKind::Ident(s) => {
                    self.bump();
                    segments.push(PathSegment {
                        ident: Ident::new(s, sp),
                        generics: Vec::new(),
                    });
                }
                TokenKind::KwSelfType => {
                    self.bump();
                    segments.push(PathSegment {
                        ident: Ident::new("本型", sp),
                        generics: Vec::new(),
                    });
                }
                _ => {
                    let found = token_desc(self.peek());
                    self.push_diag(
                        "锈0104",
                        format!("期望路径中的名称，但找到了 {found}"),
                        sp,
                        "无效的路径模式",
                        "路径模式形如 `选项::有(x)` 或 `模块::变体`",
                    );
                    break;
                }
            }
        }
        Path {
            segments,
            span: self.finish_span(start),
        }
    }

    fn finish_variant_or_struct_pattern(&mut self, path: Path, start: Span) -> Pattern {
        if self.eat(&TokenKind::LParen) {
            let fields = self.parse_tuple_pattern_fields();
            Pattern {
                kind: PatternKind::Variant { path, fields },
                span: self.finish_span(start),
            }
        } else if self.eat(&TokenKind::LBrace) {
            self.parse_struct_pattern_body(path, start)
        } else {
            Pattern {
                kind: PatternKind::Variant {
                    path,
                    fields: Vec::new(),
                },
                span: self.finish_span(start),
            }
        }
    }

    fn parse_tuple_pattern_fields(&mut self) -> Vec<Pattern> {
        let mut fields = Vec::new();
        loop {
            if self.check(&TokenKind::RParen) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if !self.can_start_pattern_atom() {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0106",
                    format!("期望模式，但找到了 {found}"),
                    sp,
                    "变体模式的子模式无效",
                    "变体模式写作 `有(x)`、`成功(值)` 等",
                );
                self.skip_until_close(&TokenKind::RParen);
                break;
            }
            fields.push(self.parse_pattern());
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RParen) {
                break;
            }
            self.error_expected(
                "`,` 或 `)`",
                "锈0100",
                "变体模式中的子模式需要用逗号 `,` 分隔",
            );
            self.skip_until_close(&TokenKind::RParen);
            let _ = self.eat(&TokenKind::Comma);
            if (self.pos, self.extra.len()) == iter {
                break;
            }
            break;
        }
        self.expect(
            &TokenKind::RParen,
            "`)`",
            "锈0103",
            "请补全变体模式的右括号 `)`",
        );
        fields
    }

    fn parse_struct_pattern_body(&mut self, path: Path, start: Span) -> Pattern {
        let mut fields: Vec<(Ident, Pattern)> = Vec::new();
        let mut rest = false;
        loop {
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if self.check(&TokenKind::DotDot) {
                self.bump();
                rest = true;
                let _ = self.eat(&TokenKind::Comma);
                if !self.check(&TokenKind::RBrace) {
                    self.error_expected(
                        "`}`",
                        "锈0100",
                        "`..` 必须位于结构体模式的末尾，例如 `点 { x, .. }`",
                    );
                    self.skip_until_close(&TokenKind::RBrace);
                }
                break;
            }
            let mut is_ref = false;
            let mut is_mut = false;
            if self.check(&TokenKind::KwRef) {
                is_ref = true;
                self.bump();
            }
            if self.check(&TokenKind::KwMut) {
                is_mut = true;
                self.bump();
            }
            if !matches!(self.peek(), TokenKind::Ident(_)) {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0104",
                    format!("期望结构体模式的字段名，但找到了 {found}"),
                    sp,
                    "结构体模式字段需要名称",
                    "结构体模式写作 `点 { x, y: 值, .. }`",
                );
                self.skip_to_field_boundary();
                let _ = self.eat(&TokenKind::Comma);
                if (self.pos, self.extra.len()) == iter {
                    self.bump();
                }
                continue;
            }
            let field_ident = self.expect_ident("字段名");
            let pat = if self.eat(&TokenKind::Colon) {
                self.parse_pattern()
            } else {
                let bind = Ident::new(field_ident.name.clone(), field_ident.span);
                Pattern {
                    kind: PatternKind::Ident {
                        is_mut,
                        is_ref,
                        name: bind,
                    },
                    span: field_ident.span,
                }
            };
            fields.push((field_ident, pat));
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RBrace) {
                break;
            }
            self.error_expected(
                "`,` 或 `}`",
                "锈0100",
                "结构体模式字段之间需要用逗号 `,` 分隔",
            );
            self.skip_to_field_boundary();
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        self.expect(
            &TokenKind::RBrace,
            "`}`",
            "锈0103",
            "请补全结构体模式的右花括号 `}`",
        );
        Pattern {
            kind: PatternKind::Struct {
                path,
                fields,
                rest,
            },
            span: self.finish_span(start),
        }
    }
}

// ── 代码块与语句解析 ────────────────────────────────────────────────

fn is_block_like_expr(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Block(_)
            | ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Loop { .. }
            | ExprKind::While { .. }
            | ExprKind::For { .. }
            | ExprKind::Unsafe(_)
    )
}

fn binary_op(kind: &TokenKind) -> Option<(BinOp, u8, u8)> {
    match kind {
        TokenKind::PipePipe => Some((BinOp::Or, PREC_OR, PREC_OR + 1)),
        TokenKind::AmpAmp => Some((BinOp::And, PREC_AND, PREC_AND + 1)),
        TokenKind::EqEq => Some((BinOp::Eq, PREC_CMP, PREC_CMP + 1)),
        TokenKind::BangEq => Some((BinOp::Ne, PREC_CMP, PREC_CMP + 1)),
        TokenKind::Lt => Some((BinOp::Lt, PREC_CMP, PREC_CMP + 1)),
        TokenKind::LtEq => Some((BinOp::Le, PREC_CMP, PREC_CMP + 1)),
        TokenKind::Gt => Some((BinOp::Gt, PREC_CMP, PREC_CMP + 1)),
        TokenKind::GtEq => Some((BinOp::Ge, PREC_CMP, PREC_CMP + 1)),
        TokenKind::Pipe => Some((BinOp::BitOr, PREC_BITOR, PREC_BITOR + 1)),
        TokenKind::Caret => Some((BinOp::BitXor, PREC_BITXOR, PREC_BITXOR + 1)),
        TokenKind::Amp => Some((BinOp::BitAnd, PREC_BITAND, PREC_BITAND + 1)),
        TokenKind::Shl => Some((BinOp::Shl, PREC_SHIFT, PREC_SHIFT + 1)),
        TokenKind::Shr => Some((BinOp::Shr, PREC_SHIFT, PREC_SHIFT + 1)),
        TokenKind::Plus => Some((BinOp::Add, PREC_ADD, PREC_ADD + 1)),
        TokenKind::Minus => Some((BinOp::Sub, PREC_ADD, PREC_ADD + 1)),
        TokenKind::Star => Some((BinOp::Mul, PREC_MUL, PREC_MUL + 1)),
        TokenKind::Slash => Some((BinOp::Div, PREC_MUL, PREC_MUL + 1)),
        TokenKind::Percent => Some((BinOp::Rem, PREC_MUL, PREC_MUL + 1)),
        _ => None,
    }
}

impl Parser {
    fn parse_block(&mut self) -> Block {
        let saved = self.no_struct_lit;
        self.no_struct_lit = false;
        let start = self.cur_span();
        let has_brace = self.expect(
            &TokenKind::LBrace,
            "`{`",
            "锈0108",
            "代码块需要用花括号 `{ ... }` 包围",
        );
        let mut stmts = Vec::new();
        let mut tail: Option<Box<Expr>> = None;
        if has_brace {
            loop {
                if self.check(&TokenKind::RBrace) || self.at_eof() {
                    break;
                }
                let iter = (self.pos, self.extra.len());
                if self.eat(&TokenKind::Semi) {
                    continue;
                }
                if self.is_item_start() {
                    if let Some(item) = self.parse_item() {
                        let span = item.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Item(Box::new(item)),
                            span,
                        });
                    }
                } else if self.check(&TokenKind::KwLet) {
                    stmts.push(self.parse_let_stmt());
                } else {
                    let expr = self.parse_expr_bp(0);
                    if self.eat(&TokenKind::Semi) {
                        let span = self.finish_span(expr.span);
                        stmts.push(Stmt {
                            kind: StmtKind::Expr {
                                expr,
                                has_semi: true,
                            },
                            span,
                        });
                    } else if self.check(&TokenKind::RBrace) || self.at_eof() {
                        tail = Some(Box::new(expr));
                        if self.at_eof() {
                            break;
                        }
                    } else if is_block_like_expr(&expr.kind) {
                        let span = expr.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Expr {
                                expr,
                                has_semi: false,
                            },
                            span,
                        });
                    } else {
                        let sp = self.cur_span();
                        let found = token_desc(self.peek());
                        self.push_diag(
                            "锈0101",
                            format!(
                                "缺少分号 `;`：表达式语句需要以 `;` 结尾，但找到了 {found}"
                            ),
                            sp,
                            "此表达式之后缺少分号",
                            "请在表达式末尾添加分号 `;`，或去掉分号将其作为代码块的返回值",
                        );
                        let span = expr.span;
                        stmts.push(Stmt {
                            kind: StmtKind::Expr {
                                expr,
                                has_semi: false,
                            },
                            span,
                        });
                        if !self.can_start_expr()
                            && !self.is_item_start()
                            && !self.check(&TokenKind::KwLet)
                        {
                            self.synchronize_stmt();
                        }
                    }
                }
                if (self.pos, self.extra.len()) == iter {
                    self.bump();
                }
            }
        }
        let end_span = if self.eat(&TokenKind::RBrace) {
            self.last_span
        } else {
            let sp = self.cur_span();
            self.push_diag(
                "锈0103",
                "未闭合的代码块：缺少对应的 `}`",
                sp,
                "此代码块缺少结束花括号 `}`",
                "请在此处添加 `}` 与开头的 `{` 配对",
            );
            self.last_span
        };
        self.no_struct_lit = saved;
        Block {
            stmts,
            tail,
            span: start.merge(end_span),
        }
    }

    fn parse_let_stmt(&mut self) -> Stmt {
        let start = self.cur_span();
        self.bump(); // 让
        let is_mut = self.eat(&TokenKind::KwMut);
        let pattern = self.parse_pattern();
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type())
        } else {
            None
        };
        let init = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr_bp(0))
        } else {
            None
        };
        let end = if self.eat(&TokenKind::Semi) {
            self.last_span
        } else {
            let sp = self.cur_span();
            let found = token_desc(self.peek());
            self.push_diag(
                "锈0101",
                format!("`让` 语句缺少分号 `;`，但找到了 {found}"),
                sp,
                "此 `让` 语句之后缺少分号",
                "请在 `让` 语句末尾添加分号 `;`",
            );
            sp
        };
        let span = start.merge(end);
        Stmt {
            kind: StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            },
            span,
        }
    }

    fn synchronize_stmt(&mut self) {
        let mut depth = 0i32;
        while !self.at_eof() {
            match self.peek() {
                TokenKind::Semi if depth == 0 => {
                    self.bump();
                    return;
                }
                TokenKind::RBrace if depth == 0 => return,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
}

// ── 表达式解析：Pratt 核心 ───────────────────────────────────────────

impl Parser {
    fn parse_expr_bp(&mut self, min_bp: u8) -> Expr {
        // 前缀范围表达式：`..end` / `..=end` / `..`
        if min_bp <= PREC_RANGE && matches!(self.peek(), TokenKind::DotDot | TokenKind::DotDotEq)
        {
            let tok = self.bump();
            let inclusive = tok.kind == TokenKind::DotDotEq;
            let end = if self.can_start_range_end() {
                Some(Box::new(self.parse_expr_bp(PREC_RANGE + 1)))
            } else {
                None
            };
            let span = self.finish_span(tok.span);
            let lhs = Expr {
                kind: ExprKind::Range {
                    start: None,
                    end,
                    inclusive,
                },
                span,
            };
            return self.parse_infix_from(lhs, min_bp);
        }
        let lhs = self.parse_unary();
        self.parse_infix_from(lhs, min_bp)
    }

    fn parse_infix_from(&mut self, mut lhs: Expr, min_bp: u8) -> Expr {
        loop {
            // 类型转换 `作为 类型`
            if self.check(&TokenKind::KwAs) {
                if PREC_CAST < min_bp {
                    break;
                }
                self.bump();
                let ty = self.parse_type();
                let span = lhs.span.merge(ty.span);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span,
                };
                continue;
            }
            // 赋值运算（右结合）
            if let Some(op) = self.assign_op() {
                if PREC_ASSIGN < min_bp {
                    break;
                }
                self.bump();
                let value = self.parse_expr_bp(PREC_ASSIGN);
                let span = lhs.span.merge(value.span);
                lhs = Expr {
                    kind: ExprKind::Assign {
                        op,
                        target: Box::new(lhs),
                        value: Box::new(value),
                    },
                    span,
                };
                continue;
            }
            // 范围运算符
            if matches!(self.peek(), TokenKind::DotDot | TokenKind::DotDotEq) {
                if PREC_RANGE < min_bp {
                    break;
                }
                let inclusive = self.check(&TokenKind::DotDotEq);
                self.bump();
                let end = if self.can_start_range_end() {
                    Some(Box::new(self.parse_expr_bp(PREC_RANGE + 1)))
                } else {
                    None
                };
                let span = self.finish_span(lhs.span);
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Some(Box::new(lhs)),
                        end,
                        inclusive,
                    },
                    span,
                };
                continue;
            }
            // 二元运算
            let Some((op, lbp, rbp)) = binary_op(self.peek()) else {
                break;
            };
            if lbp < min_bp {
                break;
            }
            self.bump();
            let right = self.parse_expr_bp(rbp);
            let span = lhs.span.merge(right.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(right),
                },
                span,
            };
        }
        lhs
    }

    fn assign_op(&self) -> Option<Option<BinOp>> {
        match self.peek() {
            TokenKind::Eq => Some(None),
            TokenKind::PlusEq => Some(Some(BinOp::Add)),
            TokenKind::MinusEq => Some(Some(BinOp::Sub)),
            TokenKind::StarEq => Some(Some(BinOp::Mul)),
            TokenKind::SlashEq => Some(Some(BinOp::Div)),
            TokenKind::PercentEq => Some(Some(BinOp::Rem)),
            _ => None,
        }
    }

    fn can_start_expr(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::IntLit(_, _)
                | TokenKind::FloatLit(_, _)
                | TokenKind::StringLit(_)
                | TokenKind::CharLit(_)
                | TokenKind::KwTrue
                | TokenKind::KwFalse
                | TokenKind::KwUnit
                | TokenKind::KwSelfVal
                | TokenKind::KwSelfType
                | TokenKind::Ident(_)
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::KwIf
                | TokenKind::KwMatch
                | TokenKind::KwLoop
                | TokenKind::KwWhile
                | TokenKind::KwFor
                | TokenKind::KwReturn
                | TokenKind::KwBreak
                | TokenKind::KwContinue
                | TokenKind::KwUnsafe
                | TokenKind::KwMove
                | TokenKind::KwAwait
                | TokenKind::Minus
                | TokenKind::Bang
                | TokenKind::Amp
                | TokenKind::Star
                | TokenKind::Pipe
                | TokenKind::PipePipe
                | TokenKind::DotDot
                | TokenKind::DotDotEq
        )
    }

    fn can_start_range_end(&self) -> bool {
        // 避免 `对于 i 在 0.. { ... }` 中的 `{` 被误当作范围结束表达式
        if self.check(&TokenKind::LBrace) {
            return false;
        }
        self.can_start_expr()
    }

    fn parse_expr_no_struct(&mut self) -> Expr {
        let saved = self.no_struct_lit;
        self.no_struct_lit = true;
        let expr = self.parse_expr_bp(0);
        self.no_struct_lit = saved;
        expr
    }

    fn parse_expr_allow_struct(&mut self) -> Expr {
        let saved = self.no_struct_lit;
        self.no_struct_lit = false;
        let expr = self.parse_expr_bp(0);
        self.no_struct_lit = saved;
        expr
    }

    fn parse_unary(&mut self) -> Expr {
        let start = self.cur_span();
        match self.peek().clone() {
            TokenKind::Minus => {
                self.bump();
                let operand = self.parse_unary();
                let span = start.merge(operand.span);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(operand),
                    },
                    span,
                }
            }
            TokenKind::Bang => {
                self.bump();
                let operand = self.parse_unary();
                let span = start.merge(operand.span);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(operand),
                    },
                    span,
                }
            }
            TokenKind::Amp => {
                self.bump();
                if matches!(self.peek(), TokenKind::Lifetime(_)) {
                    self.bump(); // 表达式中忽略显式生命周期标注
                }
                let is_mut = self.eat(&TokenKind::KwMut);
                let operand = self.parse_unary();
                let span = start.merge(operand.span);
                Expr {
                    kind: ExprKind::Ref {
                        is_mut,
                        expr: Box::new(operand),
                    },
                    span,
                }
            }
            TokenKind::Star => {
                self.bump();
                let operand = self.parse_unary();
                let span = start.merge(operand.span);
                Expr {
                    kind: ExprKind::Deref(Box::new(operand)),
                    span,
                }
            }
            TokenKind::KwAwait => {
                self.bump();
                let operand = self.parse_unary();
                let span = start.merge(operand.span);
                Expr {
                    kind: ExprKind::Await(Box::new(operand)),
                    span,
                }
            }
            _ => {
                let expr = self.parse_prefix();
                self.parse_postfix(expr)
            }
        }
    }

    fn parse_prefix(&mut self) -> Expr {
        let start = self.cur_span();
        match self.peek().clone() {
            TokenKind::IntLit(v, _) => {
                self.bump();
                Expr {
                    kind: ExprKind::IntLit(v),
                    span: start,
                }
            }
            TokenKind::FloatLit(v, _) => {
                self.bump();
                Expr {
                    kind: ExprKind::FloatLit(v),
                    span: start,
                }
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Expr {
                    kind: ExprKind::StringLit(s),
                    span: start,
                }
            }
            TokenKind::CharLit(c) => {
                self.bump();
                Expr {
                    kind: ExprKind::CharLit(c),
                    span: start,
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Expr {
                    kind: ExprKind::BoolLit(true),
                    span: start,
                }
            }
            TokenKind::KwFalse => {
                self.bump();
                Expr {
                    kind: ExprKind::BoolLit(false),
                    span: start,
                }
            }
            TokenKind::KwUnit => {
                self.bump();
                Expr {
                    kind: ExprKind::Unit,
                    span: start,
                }
            }
            TokenKind::KwSelfVal => {
                self.bump();
                Expr {
                    kind: ExprKind::SelfVal,
                    span: start,
                }
            }
            TokenKind::LParen => self.parse_paren_expr(),
            TokenKind::LBracket => self.parse_array_expr(),
            TokenKind::LBrace => {
                let blk = self.parse_block();
                let span = blk.span;
                Expr {
                    kind: ExprKind::Block(blk),
                    span,
                }
            }
            TokenKind::KwIf => self.parse_if_expr(),
            TokenKind::KwMatch => self.parse_match_expr(),
            TokenKind::KwLoop => {
                self.bump();
                let body = self.parse_block();
                let span = start.merge(body.span);
                Expr {
                    kind: ExprKind::Loop { body },
                    span,
                }
            }
            TokenKind::KwWhile => {
                self.bump();
                let cond = self.parse_expr_no_struct();
                let body = self.parse_block();
                let span = start.merge(body.span);
                Expr {
                    kind: ExprKind::While {
                        cond: Box::new(cond),
                        body,
                    },
                    span,
                }
            }
            TokenKind::KwFor => {
                self.bump();
                let pattern = self.parse_pattern();
                if !self.eat(&TokenKind::KwIn) {
                    self.error_expected(
                        "关键字 `在`",
                        "锈0100",
                        "`对于` 循环应写作 `对于 模式 在 迭代表达式 { ... }`",
                    );
                }
                let iter = self.parse_expr_no_struct();
                let body = self.parse_block();
                let span = start.merge(body.span);
                Expr {
                    kind: ExprKind::For {
                        pattern,
                        iter: Box::new(iter),
                        body,
                    },
                    span,
                }
            }
            TokenKind::KwReturn => {
                self.bump();
                let val = if self.can_start_expr() {
                    Some(Box::new(self.parse_expr_bp(0)))
                } else {
                    None
                };
                let span = self.finish_span(start);
                Expr {
                    kind: ExprKind::Return(val),
                    span,
                }
            }
            TokenKind::KwBreak => {
                self.bump();
                let val = if self.can_start_expr() {
                    Some(Box::new(self.parse_expr_bp(0)))
                } else {
                    None
                };
                let span = self.finish_span(start);
                Expr {
                    kind: ExprKind::Break(val),
                    span,
                }
            }
            TokenKind::KwContinue => {
                self.bump();
                Expr {
                    kind: ExprKind::Continue,
                    span: start,
                }
            }
            TokenKind::KwUnsafe => {
                self.bump();
                let blk = self.parse_block();
                let span = start.merge(blk.span);
                Expr {
                    kind: ExprKind::Unsafe(blk),
                    span,
                }
            }
            TokenKind::KwMove => {
                self.bump();
                if self.check(&TokenKind::Pipe) || self.check(&TokenKind::PipePipe) {
                    self.parse_closure(true, start)
                } else {
                    self.error_expected(
                        "闭包参数列表 `|...|`",
                        "锈0107",
                        "`移动` 只能用于闭包，例如 `移动 |x| x + 1`",
                    );
                    let blk = self.parse_block();
                    let span = start.merge(blk.span);
                    Expr {
                        kind: ExprKind::Block(blk),
                        span,
                    }
                }
            }
            TokenKind::Pipe | TokenKind::PipePipe => self.parse_closure(false, start),
            TokenKind::KwAsync => {
                // 当前 AST 未建模异步块；给出中文诊断并容错继续解析后续表达式
                self.bump();
                let found = token_desc(self.peek());
                self.push_diag(
                    "锈0107",
                    format!("当前上下文中不支持 `异步`，其后出现了 {found}"),
                    start,
                    "`异步` 在此处不能作为表达式使用",
                    "`异步` 目前只能写在 `函数` 定义之前，例如 `异步 函数 获取数据() { ... }`",
                );
                let inner = self.parse_unary();
                let span = start.merge(inner.span);
                Expr {
                    kind: inner.kind,
                    span,
                }
            }
            TokenKind::KwSelfType => {
                self.bump();
                let ident = Ident::new("本型", start);
                self.parse_path_expr_from_ident(ident)
            }
            TokenKind::Ident(name) => {
                if self.nth_is(1, &TokenKind::Bang) && self.macro_delim_ahead(2) {
                    return self.parse_macro_call();
                }
                self.bump();
                let ident = Ident::new(name, start);
                self.parse_path_expr_from_ident(ident)
            }
            _ => {
                let found = token_desc(self.peek());
                self.push_diag(
                    "锈0102",
                    format!("期望表达式，但找到了 {found}"),
                    start,
                    "此处需要一个表达式",
                    "表达式可以是字面量、变量、函数调用、运算符组合或代码块等",
                );
                Expr {
                    kind: ExprKind::Unit,
                    span: start,
                }
            }
        }
    }

    fn macro_delim_ahead(&self, n: usize) -> bool {
        matches!(
            self.nth_kind(n),
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace
        )
    }

    fn parse_paren_expr(&mut self) -> Expr {
        let start = self.bump().span; // (
        if self.eat(&TokenKind::RParen) {
            return Expr {
                kind: ExprKind::Unit,
                span: start.merge(self.last_span),
            };
        }
        let first = self.parse_expr_allow_struct();
        if self.eat(&TokenKind::Comma) {
            let mut elems = vec![first];
            loop {
                if self.check(&TokenKind::RParen) || self.at_eof() {
                    break;
                }
                let iter = (self.pos, self.extra.len());
                if !self.can_start_expr() {
                    let found = token_desc(self.peek());
                    let sp = self.cur_span();
                    self.push_diag(
                        "锈0102",
                        format!("期望元组元素表达式，但找到了 {found}"),
                        sp,
                        "元组元素不是有效的表达式",
                        "元组写作 `(a, b)`，单个元素元组写作 `(a,)`",
                    );
                    self.skip_until_close(&TokenKind::RParen);
                    break;
                }
                elems.push(self.parse_expr_allow_struct());
                if self.eat(&TokenKind::Comma) {
                    continue;
                }
                if self.check(&TokenKind::RParen) {
                    break;
                }
                self.error_expected(
                    "`,` 或 `)`",
                    "锈0100",
                    "元组元素之间需要用逗号 `,` 分隔",
                );
                self.skip_until_close(&TokenKind::RParen);
                if (self.pos, self.extra.len()) == iter {
                    break;
                }
                break;
            }
            self.expect(
                &TokenKind::RParen,
                "`)`",
                "锈0103",
                "请补全元组的右括号 `)`",
            );
            let span = self.finish_span(start);
            Expr {
                kind: ExprKind::Tuple(elems),
                span,
            }
        } else {
            self.expect(
                &TokenKind::RParen,
                "`)`",
                "锈0103",
                "请补全括号表达式的右括号 `)`",
            );
            let span = start.merge(self.last_span);
            Expr {
                kind: first.kind,
                span,
            }
        }
    }

    fn parse_array_expr(&mut self) -> Expr {
        let start = self.bump().span; // [
        if self.eat(&TokenKind::RBracket) {
            return Expr {
                kind: ExprKind::Array(Vec::new()),
                span: start.merge(self.last_span),
            };
        }
        if !self.can_start_expr() {
            let found = token_desc(self.peek());
            let sp = self.cur_span();
            self.push_diag(
                "锈0102",
                format!("期望数组元素表达式，但找到了 {found}"),
                sp,
                "数组元素不是有效的表达式",
                "数组字面量写作 `[1, 2, 3]` 或重复形式 `[0; 10]`",
            );
            self.skip_until_close(&TokenKind::RBracket);
            self.expect(
                &TokenKind::RBracket,
                "`]`",
                "锈0103",
                "请补全数组的右方括号 `]`",
            );
            return Expr {
                kind: ExprKind::Array(Vec::new()),
                span: self.finish_span(start),
            };
        }
        let first = self.parse_expr_allow_struct();
        if self.eat(&TokenKind::Semi) {
            let count = if self.can_start_expr() {
                self.parse_expr_allow_struct()
            } else {
                self.error_expected(
                    "数组重复次数表达式",
                    "锈0102",
                    "数组重复形式写作 `[值; 次数]`，例如 `[0; 10]`",
                );
                Expr {
                    kind: ExprKind::Unit,
                    span: self.cur_span(),
                }
            };
            self.expect(
                &TokenKind::RBracket,
                "`]`",
                "锈0103",
                "请补全数组的右方括号 `]`",
            );
            let span = self.finish_span(start);
            return Expr {
                kind: ExprKind::ArrayRepeat {
                    value: Box::new(first),
                    count: Box::new(count),
                },
                span,
            };
        }
        let mut elems = vec![first];
        while self.eat(&TokenKind::Comma) {
            if self.check(&TokenKind::RBracket) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if !self.can_start_expr() {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0102",
                    format!("期望数组元素表达式，但找到了 {found}"),
                    sp,
                    "数组元素不是有效的表达式",
                    "数组字面量写作 `[1, 2, 3]`，元素之间用逗号分隔",
                );
                break;
            }
            elems.push(self.parse_expr_allow_struct());
            if (self.pos, self.extra.len()) == iter {
                break;
            }
        }
        if !self.check(&TokenKind::RBracket) && !self.at_eof() {
            self.error_expected(
                "`,` 或 `]`",
                "锈0100",
                "数组元素之间需要用逗号 `,` 分隔",
            );
            self.skip_until_close(&TokenKind::RBracket);
        }
        self.expect(
            &TokenKind::RBracket,
            "`]`",
            "锈0103",
            "请补全数组的右方括号 `]`",
        );
        let span = self.finish_span(start);
        Expr {
            kind: ExprKind::Array(elems),
            span,
        }
    }

    fn parse_if_expr(&mut self) -> Expr {
        let start = self.cur_span();
        self.bump(); // 如果
        let cond = self.parse_expr_no_struct();
        let then_block = self.parse_block();
        let mut end = then_block.span;
        let else_branch = if self.eat(&TokenKind::KwElse) {
            if self.check(&TokenKind::KwIf) {
                let e = self.parse_if_expr();
                end = e.span;
                Some(Box::new(e))
            } else if self.check(&TokenKind::LBrace) {
                let blk = self.parse_block();
                let blk_span = blk.span;
                end = blk_span;
                Some(Box::new(Expr {
                    kind: ExprKind::Block(blk),
                    span: blk_span,
                }))
            } else if self.can_start_expr() {
                let e = self.parse_expr_allow_struct();
                end = e.span;
                Some(Box::new(e))
            } else {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0108",
                    format!("`否则` 之后期望代码块 `{{ ... }}` 或 `如果`，但找到了 {found}"),
                    sp,
                    "`否则` 分支缺少表达式",
                    "请写作 `否则 { ... }` 或 `否则 如果 ... { ... }`",
                );
                None
            }
        } else {
            None
        };
        let span = start.merge(end);
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span,
        }
    }

    fn parse_match_expr(&mut self) -> Expr {
        let start = self.cur_span();
        self.bump(); // 匹配
        let scrutinee = self.parse_expr_no_struct();
        self.expect(
            &TokenKind::LBrace,
            "`{`",
            "锈0108",
            "`匹配` 表达式需要用花括号 `{ ... }` 包围分支列表",
        );
        let mut arms = Vec::new();
        loop {
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            let arm = self.parse_match_arm();
            let block_like = is_block_like_expr(&arm.body.kind);
            arms.push(arm);
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            if block_like {
                continue;
            }
            self.error_expected(
                "`,` 或 `}`",
                "锈0100",
                "匹配分支之间需要用逗号 `,` 分隔",
            );
            if self.can_start_pattern() {
                continue;
            }
            self.skip_to_comma_or_rbrace();
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        self.expect(
            &TokenKind::RBrace,
            "`}`",
            "锈0103",
            "请补全 `匹配` 表达式的右花括号 `}`",
        );
        let span = self.finish_span(start);
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span,
        }
    }

    fn parse_match_arm(&mut self) -> MatchArm {
        let start = self.cur_span();
        let _ = self.eat(&TokenKind::Pipe); // 可选的起始 `|`
        let pattern = self.parse_pattern();
        let guard = if self.eat(&TokenKind::KwIf) {
            Some(self.parse_expr_no_struct())
        } else {
            None
        };
        if !self.eat(&TokenKind::FatArrow) {
            self.error_expected(
                "`=>`",
                "锈0109",
                "匹配分支应写作 `模式 => 表达式`，可在 `=>` 前添加 `如果 守卫条件`",
            );
            // 恢复：跳过噪声直到 `=>`、`,` 或 `}`（不消费 `,` / `}`）
            while !self.at_eof()
                && !self.check(&TokenKind::FatArrow)
                && !self.check(&TokenKind::Comma)
                && !self.check(&TokenKind::RBrace)
            {
                self.bump();
            }
            let _ = self.eat(&TokenKind::FatArrow);
        }
        let body = if self.can_start_expr() {
            self.parse_expr_allow_struct()
        } else {
            let found = token_desc(self.peek());
            let sp = self.cur_span();
            self.push_diag(
                "锈0102",
                format!("期望匹配分支的表达式，但找到了 {found}"),
                sp,
                "`=>` 之后需要一个表达式",
                "请在 `=>` 后编写该分支要执行的表达式或代码块",
            );
            Expr {
                kind: ExprKind::Unit,
                span: sp,
            }
        };
        let span = self.finish_span(start);
        MatchArm {
            pattern,
            guard,
            body,
            span,
        }
    }

    fn skip_to_comma_or_rbrace(&mut self) {
        let mut depth = 0i32;
        while !self.at_eof() {
            match self.peek() {
                TokenKind::Comma if depth == 0 => {
                    self.bump();
                    return;
                }
                TokenKind::RBrace if depth == 0 => return,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    // ── 后缀、路径、结构体字面量、宏与闭包 ──────────────────────────

    fn parse_postfix(&mut self, mut expr: Expr) -> Expr {
        loop {
            match self.peek().clone() {
                TokenKind::LParen => {
                    self.bump();
                    let args = self.parse_call_args();
                    let span = expr.span.merge(self.last_span);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.bump();
                    let index = self.parse_expr_allow_struct();
                    self.expect(
                        &TokenKind::RBracket,
                        "`]`",
                        "锈0103",
                        "请补全下标表达式的右方括号 `]`",
                    );
                    let span = expr.span.merge(self.last_span);
                    expr = Expr {
                        kind: ExprKind::Index {
                            receiver: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.bump(); // .
                    match self.peek().clone() {
                        TokenKind::IntLit(v, _) => {
                            let sp = self.cur_span();
                            self.bump();
                            let index = if v >= 0 { v as usize } else { 0 };
                            let span = expr.span.merge(sp);
                            expr = Expr {
                                kind: ExprKind::TupleIndex {
                                    receiver: Box::new(expr),
                                    index,
                                },
                                span,
                            };
                        }
                        TokenKind::FloatLit(_, _) => {
                            // 容错：`x.0.1` 可能被词法分析为 `x` `.` `0.1`
                            let raw = self.peek_token().lexeme.clone();
                            let sp = self.cur_span();
                            self.bump();
                            let parts: Vec<&str> = raw.split('.').collect();
                            let mut indices = Vec::new();
                            let mut ok = !parts.is_empty();
                            for part in &parts {
                                match part.parse::<usize>() {
                                    Ok(n) => indices.push(n),
                                    Err(_) => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if ok && !indices.is_empty() {
                                for index in indices {
                                    let span = expr.span.merge(sp);
                                    expr = Expr {
                                        kind: ExprKind::TupleIndex {
                                            receiver: Box::new(expr),
                                            index,
                                        },
                                        span,
                                    };
                                }
                            } else {
                                let span = expr.span.merge(sp);
                                self.push_diag(
                                    "锈0107",
                                    "无效的元组索引",
                                    sp,
                                    "`.` 后需要非负整数的元组索引",
                                    "例如 `元组.0` 或 `元组.1`",
                                );
                                expr = Expr {
                                    kind: ExprKind::TupleIndex {
                                        receiver: Box::new(expr),
                                        index: 0,
                                    },
                                    span,
                                };
                            }
                        }
                        TokenKind::Ident(name) => {
                            let sp = self.cur_span();
                            self.bump();
                            let ident = Ident::new(name, sp);
                            if self.check(&TokenKind::LParen) {
                                self.bump();
                                let args = self.parse_call_args();
                                let span = expr.span.merge(self.last_span);
                                expr = Expr {
                                    kind: ExprKind::MethodCall {
                                        receiver: Box::new(expr),
                                        method: ident,
                                        args,
                                    },
                                    span,
                                };
                            } else {
                                let span = expr.span.merge(sp);
                                expr = Expr {
                                    kind: ExprKind::Field {
                                        receiver: Box::new(expr),
                                        field: ident,
                                    },
                                    span,
                                };
                            }
                        }
                        TokenKind::KwAwait => {
                            let sp = self.cur_span();
                            self.bump();
                            let span = expr.span.merge(sp);
                            expr = Expr {
                                kind: ExprKind::Await(Box::new(expr)),
                                span,
                            };
                        }
                        _ => {
                            let found = token_desc(self.peek());
                            let sp = self.cur_span();
                            self.push_diag(
                                "锈0104",
                                format!(
                                    "期望字段名、方法名或元组索引，但找到了 {found}"
                                ),
                                sp,
                                "`.` 之后需要字段名、方法名或数字索引",
                                "例如 `点.x`、`值.方法()` 或 `元组.0`",
                            );
                            break;
                        }
                    }
                }
                TokenKind::Question => {
                    let sp = self.cur_span();
                    self.bump();
                    let span = expr.span.merge(sp);
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span,
                    };
                }
                TokenKind::KwAwait => {
                    let sp = self.cur_span();
                    self.bump();
                    let span = expr.span.merge(sp);
                    expr = Expr {
                        kind: ExprKind::Await(Box::new(expr)),
                        span,
                    };
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_call_args(&mut self) -> Vec<Expr> {
        let saved = self.no_struct_lit;
        self.no_struct_lit = false;
        let mut args = Vec::new();
        loop {
            if self.check(&TokenKind::RParen) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if !self.can_start_expr() {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0102",
                    format!("期望函数调用的实参表达式，但找到了 {found}"),
                    sp,
                    "此处的实参不是有效的表达式",
                    "请检查参数列表中是否有多余的逗号或缺失的表达式",
                );
                self.skip_until_close(&TokenKind::RParen);
                break;
            }
            args.push(self.parse_expr_bp(0));
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RParen) {
                break;
            }
            self.error_expected(
                "`,` 或 `)`",
                "锈0100",
                "函数调用的实参之间需要用逗号 `,` 分隔",
            );
            self.skip_until_close(&TokenKind::RParen);
            if (self.pos, self.extra.len()) == iter {
                break;
            }
            break;
        }
        self.expect(
            &TokenKind::RParen,
            "`)`",
            "锈0103",
            "请补全函数调用的右括号 `)`",
        );
        self.no_struct_lit = saved;
        args
    }

    fn parse_expr_path(&mut self, first: Ident) -> Path {
        let start = first.span;
        let mut segments = Vec::new();
        let mut current = first;
        loop {
            let mut generics = Vec::new();
            if self.check(&TokenKind::ColonColon) && self.nth_is(1, &TokenKind::Lt) {
                self.bump(); // ::
                if let Some(args) = self.try_parse_generic_args() {
                    generics = args;
                }
            }
            segments.push(PathSegment {
                ident: current,
                generics,
            });
            if self.check(&TokenKind::ColonColon) && !self.nth_is(1, &TokenKind::Lt) {
                self.bump(); // ::
                match self.peek().clone() {
                    TokenKind::Ident(s) => {
                        let sp = self.cur_span();
                        self.bump();
                        current = Ident::new(s, sp);
                    }
                    TokenKind::KwSelfType => {
                        let sp = self.cur_span();
                        self.bump();
                        current = Ident::new("本型", sp);
                    }
                    _ => {
                        let found = token_desc(self.peek());
                        let sp = self.cur_span();
                        self.push_diag(
                            "锈0104",
                            format!("期望 `::` 之后的名称，但找到了 {found}"),
                            sp,
                            "路径段缺失",
                            "`::` 后面应紧跟模块名、类型名或变体名",
                        );
                        break;
                    }
                }
            } else {
                break;
            }
        }
        Path {
            segments,
            span: self.finish_span(start),
        }
    }

    fn parse_path_expr_from_ident(&mut self, ident: Ident) -> Expr {
        let start = ident.span;
        let path = self.parse_expr_path(ident);
        if self.check(&TokenKind::LBrace) && !self.no_struct_lit {
            return self.parse_struct_lit(path, start);
        }
        let span = self.finish_span(start);
        Expr {
            kind: ExprKind::Path(path),
            span,
        }
    }

    fn parse_struct_lit(&mut self, path: Path, start: Span) -> Expr {
        let _ = self.expect(
            &TokenKind::LBrace,
            "`{`",
            "锈0108",
            "结构体字面量需要用花括号 `{ ... }` 包围",
        );
        let saved = self.no_struct_lit;
        self.no_struct_lit = false;
        let mut fields = Vec::new();
        loop {
            if self.check(&TokenKind::RBrace) || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if self.check(&TokenKind::DotDot) {
                let sp = self.cur_span();
                self.push_diag(
                    "锈0107",
                    "暂不支持结构体字面量的 `..` 字段更新语法",
                    sp,
                    "此处不能使用 `..`",
                    "请显式写出结构体的全部字段",
                );
                self.skip_until_close(&TokenKind::RBrace);
                break;
            }
            let fstart = self.cur_span();
            let fname = match self.peek().clone() {
                TokenKind::Ident(s) => {
                    self.bump();
                    Ident::new(s, fstart)
                }
                _ => {
                    let found = token_desc(self.peek());
                    self.push_diag(
                        "锈0104",
                        format!("期望字段名，但找到了 {found}"),
                        fstart,
                        "结构体字面量的字段需要名称",
                        "字段应写作 `名字: 值` 或简写为 `名字`",
                    );
                    self.skip_to_field_boundary();
                    let _ = self.eat(&TokenKind::Comma);
                    if (self.pos, self.extra.len()) == iter {
                        self.bump();
                    }
                    continue;
                }
            };
            let value = if self.eat(&TokenKind::Colon) {
                self.parse_expr_allow_struct()
            } else {
                // 字段简写：`y` => `y: y`
                Expr {
                    kind: ExprKind::Path(Path::simple(fname.clone())),
                    span: fname.span,
                }
            };
            let fspan = fstart.merge(self.last_span);
            fields.push(StructLitField {
                name: fname,
                value,
                span: fspan,
            });
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.check(&TokenKind::RBrace) {
                break;
            }
            self.error_expected(
                "`,` 或 `}`",
                "锈0100",
                "结构体字面量的字段之间需要用逗号 `,` 分隔",
            );
            self.skip_to_field_boundary();
            if (self.pos, self.extra.len()) == iter {
                self.bump();
            }
        }
        self.expect(
            &TokenKind::RBrace,
            "`}`",
            "锈0103",
            "请补全结构体字面量的右花括号 `}`",
        );
        self.no_struct_lit = saved;
        let span = self.finish_span(start);
        Expr {
            kind: ExprKind::StructLit { path, fields },
            span,
        }
    }

    fn parse_closure(&mut self, is_move: bool, start: Span) -> Expr {
        let mut params: Vec<(Ident, Option<TypeExpr>)> = Vec::new();
        if self.eat(&TokenKind::PipePipe) {
            // 无参数闭包 `|| expr`
        } else {
            self.expect(
                &TokenKind::Pipe,
                "`|`",
                "锈0100",
                "闭包参数列表需要用竖线 `|...|` 包围",
            );
            if !self.check(&TokenKind::Pipe) {
                loop {
                    if self.check(&TokenKind::Pipe) || self.at_eof() {
                        break;
                    }
                    let iter = (self.pos, self.extra.len());
                    let _ = self.eat(&TokenKind::KwMut);
                    if self.check(&TokenKind::KwRef) {
                        self.bump();
                    }
                    let name = self.expect_binding_name("闭包参数名");
                    let ty = if self.eat(&TokenKind::Colon) {
                        Some(self.parse_type())
                    } else {
                        None
                    };
                    params.push((name, ty));
                    if self.eat(&TokenKind::Comma) {
                        continue;
                    }
                    if self.check(&TokenKind::Pipe) {
                        break;
                    }
                    self.error_expected(
                        "`,` 或 `|`",
                        "锈0100",
                        "闭包参数之间需要用逗号 `,` 分隔",
                    );
                    if (self.pos, self.extra.len()) == iter {
                        break;
                    }
                    break;
                }
            }
            self.expect(
                &TokenKind::Pipe,
                "`|`",
                "锈0100",
                "请补全闭包参数列表的结束竖线 `|`",
            );
        }
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type())
        } else {
            None
        };
        let saved = self.no_struct_lit;
        self.no_struct_lit = false;
        let body = if self.check(&TokenKind::LBrace) {
            let blk = self.parse_block();
            let span = blk.span;
            Expr {
                kind: ExprKind::Block(blk),
                span,
            }
        } else {
            self.parse_expr_bp(0)
        };
        self.no_struct_lit = saved;
        let span = start.merge(body.span);
        Expr {
            kind: ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body: Box::new(body),
            },
            span,
        }
    }

    fn parse_macro_call(&mut self) -> Expr {
        let name_span = self.cur_span();
        let name_text = match self.peek().clone() {
            TokenKind::Ident(s) => s,
            _ => String::new(),
        };
        self.bump(); // 宏名
        let name = Ident::new(name_text, name_span);
        self.bump(); // !
        let (close, close_desc, help) = match self.peek() {
            TokenKind::LParen => {
                self.bump();
                (TokenKind::RParen, "`)`", "请补全宏调用的右括号 `)`")
            }
            TokenKind::LBracket => {
                self.bump();
                (TokenKind::RBracket, "`]`", "请补全宏调用的右方括号 `]`")
            }
            TokenKind::LBrace => {
                self.bump();
                (TokenKind::RBrace, "`}`", "请补全宏调用的右花括号 `}`")
            }
            _ => {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0107",
                    format!("宏调用缺少参数分隔符，但找到了 {found}"),
                    sp,
                    "`!` 之后需要 `(...)`、`[...]` 或 `{...}`",
                    "例如 `打印行!(\"你好\")` 或 `向量![1, 2, 3]`",
                );
                return Expr {
                    kind: ExprKind::MacroCall {
                        name,
                        args: Vec::new(),
                    },
                    span: self.finish_span(name_span),
                };
            }
        };
        let saved = self.no_struct_lit;
        self.no_struct_lit = false;
        let mut args = Vec::new();
        loop {
            if self.peek() == &close || self.at_eof() {
                break;
            }
            let iter = (self.pos, self.extra.len());
            if !self.can_start_expr() {
                let found = token_desc(self.peek());
                let sp = self.cur_span();
                self.push_diag(
                    "锈0102",
                    format!("期望宏参数表达式，但找到了 {found}"),
                    sp,
                    "此处的宏参数不是有效的表达式",
                    "宏参数应为以逗号分隔的表达式列表",
                );
                self.skip_until_close(&close);
                break;
            }
            args.push(self.parse_expr_bp(0));
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            if self.peek() == &close {
                break;
            }
            self.error_expected(
                "`,` 或宏调用的结束分隔符",
                "锈0100",
                "宏调用的参数之间需要用逗号 `,` 分隔",
            );
            self.skip_until_close(&close);
            if (self.pos, self.extra.len()) == iter {
                break;
            }
            break;
        }
        self.expect(&close, close_desc, "锈0103", help);
        self.no_struct_lit = saved;
        let span = self.finish_span(name_span);
        Expr {
            kind: ExprKind::MacroCall { name, args },
            span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiuyu_lexer::TokenKind::*;

    fn id(s: &str) -> TokenKind {
        TokenKind::Ident(s.to_string())
    }
    fn int(n: i128) -> TokenKind {
        IntLit(n, None)
    }
    fn flt(v: f64) -> TokenKind {
        FloatLit(v, None)
    }
    fn str_lit(s: &str) -> TokenKind {
        StringLit(s.to_string())
    }
    fn chr(c: char) -> TokenKind {
        CharLit(c)
    }
    fn life(s: &str) -> TokenKind {
        Lifetime(s.to_string())
    }

    /// 轻量 `Token` 构造器：为每个记号分配递增的 Span（UTF-8 字节偏移）。
    fn parse_kinds(kinds: Vec<TokenKind>) -> (Program, Vec<Diagnostic>) {
        let mut toks: Vec<Token> = Vec::new();
        for (i, kind) in kinds.into_iter().enumerate() {
            let start = i * 8;
            toks.push(Token::new(
                kind,
                Span::new(FileId(0), start, start + 4),
                "",
            ));
        }
        parse_tokens(FileId(0), &toks)
    }

    fn parse_ok(kinds: Vec<TokenKind>) -> Program {
        let (prog, diags) = parse_kinds(kinds);
        assert!(
            diags.is_empty(),
            "期望 0 个诊断，实际得到: {diags:#?}"
        );
        prog
    }

    fn first_fn(prog: &Program) -> &FnItem {
        match prog.items.first().map(|i| &i.kind) {
            Some(ItemKind::Fn(f)) => f,
            other => panic!("期望顶层函数，实际为 {other:?}"),
        }
    }

    fn body_stmts(f: &FnItem) -> &[Stmt] {
        &f.body.as_ref().expect("函数应有函数体").stmts
    }

    fn stmt_exprs<'a>(f: &'a FnItem) -> Vec<&'a Expr> {
        body_stmts(f)
            .iter()
            .map(|s| match &s.kind {
                StmtKind::Expr { expr, .. } => expr,
                other => panic!("期望表达式语句，实际为 {other:?}"),
            })
            .collect()
    }

    fn as_binary<'a>(e: &'a Expr) -> (BinOp, &'a Expr, &'a Expr) {
        match &e.kind {
            ExprKind::Binary { op, left, right } => (*op, left, right),
            other => panic!("期望二元表达式，实际为 {other:?}"),
        }
    }

    fn as_path_name(e: &Expr) -> &str {
        match &e.kind {
            ExprKind::Path(p) => p.last_name().unwrap_or(""),
            other => panic!("期望路径表达式，实际为 {other:?}"),
        }
    }

    fn has_code(diags: &[Diagnostic], code: &str) -> bool {
        diags.iter().any(|d| d.code.as_deref() == Some(code))
    }

    #[test]
    fn test_parse_main_function_with_macro() {
        let prog = parse_ok(vec![
            KwPub,
            KwFn,
            id("主"),
            LParen,
            RParen,
            LBrace,
            id("打印行"),
            Bang,
            LParen,
            str_lit("你好，锈语！"),
            RParen,
            Semi,
            RBrace,
        ]);
        assert_eq!(prog.items.len(), 1);
        assert_eq!(prog.items[0].vis, Visibility::Public);
        let f = first_fn(&prog);
        assert_eq!(f.name.name, "主");
        assert!(!f.is_async && !f.is_unsafe);
        assert!(f.params.is_empty());
        assert!(f.ret_ty.is_none());
        let stmts = body_stmts(f);
        assert_eq!(stmts.len(), 1);
        match &stmts[0].kind {
            StmtKind::Expr { expr, has_semi } => {
                assert!(has_semi);
                match &expr.kind {
                    ExprKind::MacroCall { name, args } => {
                        assert_eq!(name.name, "打印行");
                        assert_eq!(args.len(), 1);
                        assert_eq!(args[0].kind, ExprKind::StringLit("你好，锈语！".into()));
                    }
                    other => panic!("期望宏调用，实际为 {other:?}"),
                }
            }
            other => panic!("期望表达式语句，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_fn_generics_where_params_and_return() {
        let prog = parse_ok(vec![
            KwFn,
            id("泛型"),
            Lt,
            life("'甲"),
            Comma,
            id("T"),
            Colon,
            id("特质"),
            Plus,
            id("另一个"),
            Gt,
            LParen,
            KwMut,
            id("x"),
            Colon,
            Amp,
            life("'甲"),
            id("T"),
            Comma,
            id("旗"),
            Colon,
            id("布尔"),
            RParen,
            Arrow,
            id("结果"),
            Lt,
            id("T"),
            Comma,
            id("整32"),
            Gt,
            KwWhere,
            id("T"),
            Colon,
            id("额外"),
            LBrace,
            KwReturn,
            id("旗"),
            Semi,
            RBrace,
        ]);
        let f = first_fn(&prog);
        assert_eq!(f.generics.len(), 2);
        assert!(f.generics[0].is_lifetime);
        assert_eq!(f.generics[0].name.name, "甲");
        assert!(!f.generics[1].is_lifetime);
        assert_eq!(f.generics[1].name.name, "T");
        let bounds: Vec<String> = f.generics[1]
            .bounds
            .iter()
            .map(|p| p.full_name())
            .collect();
        assert_eq!(bounds, vec!["特质", "另一个", "额外"]);

        assert_eq!(f.params.len(), 2);
        match &f.params[0] {
            FnParam::Typed {
                name,
                is_mut,
                ty,
                ..
            } => {
                assert_eq!(name.name, "x");
                assert!(is_mut);
                match &ty.kind {
                    TypeKind::Ref {
                        lifetime,
                        is_mut,
                        inner,
                    } => {
                        assert_eq!(lifetime.as_deref(), Some("甲"));
                        assert!(!is_mut);
                        match &inner.kind {
                            TypeKind::Path(p) => assert_eq!(p.full_name(), "T"),
                            other => panic!("期望路径类型，实际为 {other:?}"),
                        }
                    }
                    other => panic!("期望引用类型，实际为 {other:?}"),
                }
            }
            other => panic!("期望类型化参数，实际为 {other:?}"),
        }
        match &f.params[1] {
            FnParam::Typed { name, is_mut, ty, .. } => {
                assert_eq!(name.name, "旗");
                assert!(!is_mut);
                match &ty.kind {
                    TypeKind::Path(p) => assert_eq!(p.full_name(), "布尔"),
                    other => panic!("期望路径类型，实际为 {other:?}"),
                }
            }
            other => panic!("期望类型化参数，实际为 {other:?}"),
        }

        let ret = f.ret_ty.as_ref().expect("应有返回类型");
        match &ret.kind {
            TypeKind::Path(p) => {
                assert_eq!(p.full_name(), "结果");
                assert_eq!(p.segments.len(), 1);
                let args = &p.segments[0].generics;
                assert_eq!(args.len(), 2);
                assert!(matches!(&args[0].kind, TypeKind::Path(q) if q.full_name() == "T"));
                assert!(matches!(&args[1].kind, TypeKind::Path(q) if q.full_name() == "整32"));
            }
            other => panic!("期望路径类型，实际为 {other:?}"),
        }

        let stmts = body_stmts(f);
        assert_eq!(stmts.len(), 1);
        match &stmts[0].kind {
            StmtKind::Expr { expr, has_semi } => {
                assert!(has_semi);
                match &expr.kind {
                    ExprKind::Return(Some(v)) => assert_eq!(as_path_name(v), "旗"),
                    other => panic!("期望返回语句，实际为 {other:?}"),
                }
            }
            other => panic!("期望表达式语句，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_self_params_and_methods() {
        let prog = parse_ok(vec![
            KwStruct,
            id("问候者"),
            LBrace,
            id("名字"),
            Colon,
            id("字串"),
            Comma,
            RBrace,
            KwImpl,
            id("问候者"),
            LBrace,
            KwFn,
            id("甲"),
            LParen,
            KwSelfVal,
            RParen,
            LBrace,
            RBrace,
            KwFn,
            id("乙"),
            LParen,
            Amp,
            KwSelfVal,
            RParen,
            LBrace,
            RBrace,
            KwFn,
            id("丙"),
            LParen,
            Amp,
            KwMut,
            KwSelfVal,
            RParen,
            LBrace,
            RBrace,
            KwFn,
            id("丁"),
            LParen,
            KwMut,
            KwSelfVal,
            RParen,
            Arrow,
            KwSelfType,
            LBrace,
            KwSelfType,
            LBrace,
            RBrace,
            RBrace,
            RBrace,
        ]);
        assert_eq!(prog.items.len(), 2);
        let imp = match &prog.items[1].kind {
            ItemKind::Impl(i) => i,
            other => panic!("期望实现块，实际为 {other:?}"),
        };
        assert!(imp.trait_path.is_none());
        match &imp.target_ty.kind {
            TypeKind::Path(p) => assert_eq!(p.full_name(), "问候者"),
            other => panic!("期望路径类型，实际为 {other:?}"),
        }
        assert_eq!(imp.methods.len(), 4);
        let expect_self = |f: &FnItem, is_ref: bool, is_mut: bool| match f.params.as_slice() {
            [FnParam::SelfParam {
                is_ref: r,
                is_mut: m,
                ..
            }] => {
                assert_eq!(*r, is_ref, "方法 {} 的 is_ref 不匹配", f.name.name);
                assert_eq!(*m, is_mut, "方法 {} 的 is_mut 不匹配", f.name.name);
            }
            other => panic!("期望单个自身参数，实际为 {other:?}"),
        };
        expect_self(&imp.methods[0], false, false);
        expect_self(&imp.methods[1], true, false);
        expect_self(&imp.methods[2], true, true);
        expect_self(&imp.methods[3], false, true);

        let body = imp.methods[3].body.as_ref().unwrap();
        let tail = body.tail.as_ref().expect("应有尾表达式");
        match &tail.kind {
            ExprKind::StructLit { path, fields } => {
                assert_eq!(path.full_name(), "本型");
                assert!(fields.is_empty());
            }
            other => panic!("期望结构体字面量，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_struct_fields_with_visibility_and_trailing_comma() {
        let prog = parse_ok(vec![
            KwPub,
            KwStruct,
            id("点"),
            Lt,
            id("T"),
            Gt,
            LBrace,
            KwPub,
            id("x"),
            Colon,
            id("T"),
            Comma,
            id("y"),
            Colon,
            id("整64"),
            Comma,
            RBrace,
        ]);
        let item = &prog.items[0];
        assert_eq!(item.vis, Visibility::Public);
        let s = match &item.kind {
            ItemKind::Struct(s) => s,
            other => panic!("期望结构体，实际为 {other:?}"),
        };
        assert_eq!(s.name.name, "点");
        assert_eq!(s.generics.len(), 1);
        assert_eq!(s.generics[0].name.name, "T");
        assert_eq!(s.fields.len(), 2);
        assert_eq!(s.fields[0].vis, Visibility::Public);
        assert_eq!(s.fields[0].name.name, "x");
        assert_eq!(s.fields[1].vis, Visibility::Private);
        assert_eq!(s.fields[1].name.name, "y");
        assert!(matches!(&s.fields[1].ty.kind, TypeKind::Path(p) if p.full_name() == "整64"));
    }

    #[test]
    fn test_enum_unit_tuple_struct_variants() {
        let prog = parse_ok(vec![
            KwEnum,
            id("形状"),
            LBrace,
            id("圆"),
            Comma,
            id("矩形"),
            LParen,
            id("浮64"),
            Comma,
            id("浮64"),
            RParen,
            Comma,
            id("点"),
            LBrace,
            id("x"),
            Colon,
            id("整64"),
            Comma,
            id("y"),
            Colon,
            id("整64"),
            Comma,
            RBrace,
            Comma,
            id("空"),
            Comma,
            RBrace,
        ]);
        let e = match &prog.items[0].kind {
            ItemKind::Enum(e) => e,
            other => panic!("期望枚举，实际为 {other:?}"),
        };
        assert_eq!(e.name.name, "形状");
        let names: Vec<&str> = e.variants.iter().map(|v| v.name.name.as_str()).collect();
        assert_eq!(names, vec!["圆", "矩形", "点", "空"]);
        assert_eq!(e.variants[0].kind, VariantKind::Unit);
        match &e.variants[1].kind {
            VariantKind::Tuple(tys) => {
                assert_eq!(tys.len(), 2);
                assert!(matches!(&tys[0].kind, TypeKind::Path(p) if p.full_name() == "浮64"));
            }
            other => panic!("期望元组变体，实际为 {other:?}"),
        }
        match &e.variants[2].kind {
            VariantKind::Struct(fields) => {
                assert_eq!(fields.len(), 2);
                assert_eq!(fields[0].name.name, "x");
                assert_eq!(fields[1].name.name, "y");
            }
            other => panic!("期望结构体变体，实际为 {other:?}"),
        }
        assert_eq!(e.variants[3].kind, VariantKind::Unit);
    }

    #[test]
    fn test_trait_declaration_and_default_method() {
        let prog = parse_ok(vec![
            KwTrait,
            id("问候"),
            LBrace,
            KwFn,
            id("问候"),
            LParen,
            Amp,
            KwSelfVal,
            RParen,
            Arrow,
            id("字串"),
            Semi,
            KwFn,
            id("名称"),
            LParen,
            Amp,
            KwSelfVal,
            RParen,
            Arrow,
            id("字串"),
            LBrace,
            KwReturn,
            str_lit("无名"),
            Semi,
            RBrace,
            RBrace,
        ]);
        let t = match &prog.items[0].kind {
            ItemKind::Trait(t) => t,
            other => panic!("期望特质，实际为 {other:?}"),
        };
        assert_eq!(t.name.name, "问候");
        assert_eq!(t.methods.len(), 2);
        assert!(t.methods[0].body.is_none());
        assert_eq!(t.methods[0].name.name, "问候");
        assert!(matches!(
            &t.methods[0].ret_ty.as_ref().unwrap().kind,
            TypeKind::Path(p) if p.full_name() == "字串"
        ));
        assert!(t.methods[1].body.is_some());
        assert_eq!(t.methods[1].name.name, "名称");
    }

    #[test]
    fn test_impl_trait_with_generics_and_shr_split() {
        let prog = parse_ok(vec![
            KwImpl,
            Lt,
            id("T"),
            Gt,
            id("特质"),
            Lt,
            id("向量"),
            Lt,
            id("T"),
            Shr,
            KwWei,
            id("箱"),
            Lt,
            id("T"),
            Gt,
            LBrace,
            KwFn,
            id("取"),
            LParen,
            Amp,
            KwSelfVal,
            RParen,
            Arrow,
            id("结果"),
            Lt,
            id("向量"),
            Lt,
            id("整64"),
            Gt,
            Comma,
            id("整数"),
            Gt,
            LBrace,
            KwReturn,
            id("选项"),
            ColonColon,
            id("无"),
            Semi,
            RBrace,
            RBrace,
        ]);
        let imp = match &prog.items[0].kind {
            ItemKind::Impl(i) => i,
            other => panic!("期望实现块，实际为 {other:?}"),
        };
        assert_eq!(imp.generics.len(), 1);
        assert_eq!(imp.generics[0].name.name, "T");
        let tp = imp.trait_path.as_ref().expect("应有特质路径");
        assert_eq!(tp.full_name(), "特质");
        match &tp.segments[0].generics[0].kind {
            TypeKind::Path(p) => {
                assert_eq!(p.full_name(), "向量");
                assert_eq!(p.segments[0].generics.len(), 1);
                assert!(matches!(&p.segments[0].generics[0].kind, TypeKind::Path(q) if q.full_name() == "T"));
            }
            other => panic!("期望路径类型，实际为 {other:?}"),
        }
        match &imp.target_ty.kind {
            TypeKind::Path(p) => {
                assert_eq!(p.full_name(), "箱");
                assert_eq!(p.segments[0].generics.len(), 1);
            }
            other => panic!("期望路径类型，实际为 {other:?}"),
        }
        assert_eq!(imp.methods.len(), 1);
        let ret = imp.methods[0].ret_ty.as_ref().unwrap();
        match &ret.kind {
            TypeKind::Path(p) => {
                assert_eq!(p.full_name(), "结果");
                let args = &p.segments[0].generics;
                assert_eq!(args.len(), 2);
                match &args[0].kind {
                    TypeKind::Path(inner) => {
                        assert_eq!(inner.full_name(), "向量");
                        assert!(matches!(&inner.segments[0].generics[0].kind, TypeKind::Path(q) if q.full_name() == "整64"));
                    }
                    other => panic!("期望路径类型，实际为 {other:?}"),
                }
                assert!(matches!(&args[1].kind, TypeKind::Path(q) if q.full_name() == "整数"));
            }
            other => panic!("期望路径类型，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_type_alias_const_static_mod_use() {
        let prog = parse_ok(vec![
            // 类型 列表<T> = 向量<T>;
            KwType,
            id("列表"),
            Lt,
            id("T"),
            Gt,
            Eq,
            id("向量"),
            Lt,
            id("T"),
            Gt,
            Semi,
            // 公开 常量 最大: 整64 = 100;
            KwPub,
            KwConst,
            id("最大"),
            Colon,
            id("整64"),
            Eq,
            int(100),
            Semi,
            // 静态 可变 计数: 整32 = 0;
            KwStatic,
            KwMut,
            id("计数"),
            Colon,
            id("整32"),
            Eq,
            int(0),
            Semi,
            // 模块 工具;
            KwMod,
            id("工具"),
            Semi,
            // 模块 内部 { 函数 辅助() {} }
            KwMod,
            id("内部"),
            LBrace,
            KwFn,
            id("辅助"),
            LParen,
            RParen,
            LBrace,
            RBrace,
            RBrace,
            // 使用 工具::辅助;
            KwUse,
            id("工具"),
            ColonColon,
            id("辅助"),
            Semi,
            // 使用 工具::名字 作为 别名;
            KwUse,
            id("工具"),
            ColonColon,
            id("名字"),
            KwAs,
            id("别名"),
            Semi,
            // 使用 工具::*;
            KwUse,
            id("工具"),
            ColonColon,
            Star,
            Semi,
        ]);
        assert_eq!(prog.items.len(), 8);
        match &prog.items[0].kind {
            ItemKind::TypeAlias(t) => {
                assert_eq!(t.name.name, "列表");
                assert_eq!(t.generics.len(), 1);
                match &t.ty.kind {
                    TypeKind::Path(p) => {
                        assert_eq!(p.full_name(), "向量");
                        assert_eq!(p.segments[0].generics.len(), 1);
                    }
                    other => panic!("期望路径类型，实际为 {other:?}"),
                }
            }
            other => panic!("期望类型别名，实际为 {other:?}"),
        }
        assert_eq!(prog.items[1].vis, Visibility::Public);
        match &prog.items[1].kind {
            ItemKind::Const(c) => {
                assert!(!c.is_static && !c.is_mut);
                assert_eq!(c.name.name, "最大");
                assert_eq!(c.value.kind, ExprKind::IntLit(100));
            }
            other => panic!("期望常量，实际为 {other:?}"),
        }
        match &prog.items[2].kind {
            ItemKind::Const(c) => {
                assert!(c.is_static && c.is_mut);
                assert_eq!(c.name.name, "计数");
            }
            other => panic!("期望静态项，实际为 {other:?}"),
        }
        match &prog.items[3].kind {
            ItemKind::Mod(m) => {
                assert_eq!(m.name.name, "工具");
                assert!(m.items.is_none());
            }
            other => panic!("期望模块，实际为 {other:?}"),
        }
        match &prog.items[4].kind {
            ItemKind::Mod(m) => {
                assert_eq!(m.name.name, "内部");
                let inner = m.items.as_ref().expect("内联模块应有子项");
                assert_eq!(inner.len(), 1);
                assert!(matches!(inner[0].kind, ItemKind::Fn(_)));
            }
            other => panic!("期望模块，实际为 {other:?}"),
        }
        match &prog.items[5].kind {
            ItemKind::Use(u) => {
                assert_eq!(u.path.full_name(), "工具::辅助");
                assert!(u.alias.is_none() && !u.glob);
            }
            other => panic!("期望使用声明，实际为 {other:?}"),
        }
        match &prog.items[6].kind {
            ItemKind::Use(u) => {
                assert_eq!(u.path.full_name(), "工具::名字");
                assert_eq!(u.alias.as_ref().unwrap().name, "别名");
                assert!(!u.glob);
            }
            other => panic!("期望使用声明，实际为 {other:?}"),
        }
        match &prog.items[7].kind {
            ItemKind::Use(u) => {
                assert_eq!(u.path.full_name(), "工具");
                assert!(u.alias.is_none() && u.glob);
            }
            other => panic!("期望使用声明，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_type_expressions_comprehensive() {
        let cases: Vec<(Vec<TokenKind>, Box<dyn Fn(&TypeExpr)>)> = vec![
            (
                vec![KwType, id("A"), Eq, Amp, life("'甲"), KwMut, id("向量"), Lt, id("整64"), Gt, Semi],
                Box::new(|ty| match &ty.kind {
                    TypeKind::Ref { lifetime, is_mut, inner } => {
                        assert_eq!(lifetime.as_deref(), Some("甲"));
                        assert!(*is_mut);
                        assert!(matches!(&inner.kind, TypeKind::Path(p) if p.full_name() == "向量"));
                    }
                    other => panic!("期望引用类型，实际为 {other:?}"),
                }),
            ),
            (
                vec![KwType, id("B"), Eq, LParen, RParen, Semi],
                Box::new(|ty| assert_eq!(ty.kind, TypeKind::Unit)),
            ),
            (
                vec![KwType, id("C"), Eq, KwUnit, Semi],
                Box::new(|ty| assert_eq!(ty.kind, TypeKind::Unit)),
            ),
            (
                vec![KwType, id("D"), Eq, LParen, id("整32"), Comma, id("字串"), Comma, id("布尔"), RParen, Semi],
                Box::new(|ty| match &ty.kind {
                    TypeKind::Tuple(tys) => assert_eq!(tys.len(), 3),
                    other => panic!("期望元组类型，实际为 {other:?}"),
                }),
            ),
            (
                vec![KwType, id("E"), Eq, LBracket, id("整32"), Semi, int(4), RBracket, Semi],
                Box::new(|ty| match &ty.kind {
                    TypeKind::Array { elem, len } => {
                        assert_eq!(*len, 4);
                        assert!(matches!(&elem.kind, TypeKind::Path(p) if p.full_name() == "整32"));
                    }
                    other => panic!("期望数组类型，实际为 {other:?}"),
                }),
            ),
            (
                vec![KwType, id("F"), Eq, LBracket, id("无8"), RBracket, Semi],
                Box::new(|ty| match &ty.kind {
                    TypeKind::Slice(elem) => {
                        assert!(matches!(&elem.kind, TypeKind::Path(p) if p.full_name() == "无8"));
                    }
                    other => panic!("期望切片类型，实际为 {other:?}"),
                }),
            ),
            (
                vec![KwType, id("G"), Eq, KwFn, LParen, id("整32"), Comma, id("布尔"), RParen, Arrow, KwUnit, Semi],
                Box::new(|ty| match &ty.kind {
                    TypeKind::FnPtr { params, ret } => {
                        assert_eq!(params.len(), 2);
                        assert_eq!(ret.as_ref().unwrap().kind, TypeKind::Unit);
                    }
                    other => panic!("期望函数指针类型，实际为 {other:?}"),
                }),
            ),
            (
                vec![KwType, id("H"), Eq, KwSelfType, Semi],
                Box::new(|ty| assert_eq!(ty.kind, TypeKind::SelfType)),
            ),
            (
                vec![KwType, id("I"), Eq, Underscore, Semi],
                Box::new(|ty| assert_eq!(ty.kind, TypeKind::Infer)),
            ),
            (
                vec![KwType, id("J"), Eq, id("向量"), Lt, id("结果"), Lt, id("整64"), Comma, id("整32"), Shr, Semi],
                Box::new(|ty| match &ty.kind {
                    TypeKind::Path(p) => {
                        assert_eq!(p.full_name(), "向量");
                        let inner = &p.segments[0].generics[0];
                        match &inner.kind {
                            TypeKind::Path(q) => {
                                assert_eq!(q.full_name(), "结果");
                                assert_eq!(q.segments[0].generics.len(), 2);
                            }
                            other => panic!("期望嵌套泛型路径，实际为 {other:?}"),
                        }
                    }
                    other => panic!("期望路径类型，实际为 {other:?}"),
                }),
            ),
        ];
        for (tokens, check) in cases {
            let prog = parse_ok(tokens);
            let t = match &prog.items[0].kind {
                ItemKind::TypeAlias(t) => t,
                other => panic!("期望类型别名，实际为 {other:?}"),
            };
            check(&t.ty);
        }
    }

    #[test]
    fn test_let_statements_and_tail_expression() {
        let prog = parse_ok(vec![
            KwFn,
            id("加一"),
            LParen,
            id("x"),
            Colon,
            id("整64"),
            RParen,
            Arrow,
            id("整64"),
            LBrace,
            // 让 y = x + 1;
            KwLet,
            id("y"),
            Eq,
            id("x"),
            Plus,
            int(1),
            Semi,
            // 让 可变 z: 整64 = y;
            KwLet,
            KwMut,
            id("z"),
            Colon,
            id("整64"),
            Eq,
            id("y"),
            Semi,
            // 让 未初始化: 布尔;
            KwLet,
            id("未初始化"),
            Colon,
            id("布尔"),
            Semi,
            // z + 1（尾表达式）
            id("z"),
            Plus,
            int(1),
            RBrace,
        ]);
        let f = first_fn(&prog);
        let stmts = body_stmts(f);
        assert_eq!(stmts.len(), 3);
        match &stmts[0].kind {
            StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            } => {
                assert!(!is_mut);
                assert!(ty.is_none());
                assert!(matches!(&pattern.kind, PatternKind::Ident { name, .. } if name.name == "y"));
                let (op, _, _) = as_binary(init.as_ref().unwrap());
                assert_eq!(op, BinOp::Add);
            }
            other => panic!("期望让语句，实际为 {other:?}"),
        }
        match &stmts[1].kind {
            StmtKind::Let {
                is_mut,
                ty,
                pattern,
                ..
            } => {
                assert!(is_mut);
                assert!(ty.is_some());
                assert!(matches!(&pattern.kind, PatternKind::Ident { name, is_mut: false, .. } if name.name == "z"));
            }
            other => panic!("期望让语句，实际为 {other:?}"),
        }
        match &stmts[2].kind {
            StmtKind::Let { init, ty, .. } => {
                assert!(init.is_none());
                assert!(ty.is_some());
            }
            other => panic!("期望让语句，实际为 {other:?}"),
        }
        let tail = f.body.as_ref().unwrap().tail.as_ref().expect("应有尾表达式");
        let (op, left, right) = as_binary(tail);
        assert_eq!(op, BinOp::Add);
        assert_eq!(as_path_name(left), "z");
        assert_eq!(right.kind, ExprKind::IntLit(1));
    }

    fn parse_fn_body(stmts: Vec<TokenKind>) -> Program {
        let mut kinds = vec![KwFn, id("测试"), LParen, RParen, LBrace];
        kinds.extend(stmts);
        kinds.push(RBrace);
        parse_ok(kinds)
    }

    #[test]
    fn test_operator_precedence_and_associativity() {
        let prog = parse_fn_body(vec![
            // a + b * c;
            id("a"), Plus, id("b"), Star, id("c"), Semi,
            // a || b && c;
            id("a"), PipePipe, id("b"), AmpAmp, id("c"), Semi,
            // a | b ^ c & d;
            id("a"), Pipe, id("b"), Caret, id("c"), Amp, id("d"), Semi,
            // a << 1 + 2;
            id("a"), Shl, int(1), Plus, int(2), Semi,
            // a * b 作为 整64;
            id("a"), Star, id("b"), KwAs, id("整64"), Semi,
            // -x 作为 整64;
            Minus, id("x"), KwAs, id("整64"), Semi,
            // a = b = c;
            id("a"), Eq, id("b"), Eq, id("c"), Semi,
            // a -= b + c;
            id("a"), MinusEq, id("b"), Plus, id("c"), Semi,
            // a + b < c && d || e;
            id("a"), Plus, id("b"), Lt, id("c"), AmpAmp, id("d"), PipePipe, id("e"), Semi,
            // a = 0..=10;
            id("a"), Eq, int(0), DotDotEq, int(10), Semi,
            // a..b + 1;
            id("a"), DotDot, id("b"), Plus, int(1), Semi,
        ]);
        let f = first_fn(&prog);
        let exprs = stmt_exprs(f);
        assert_eq!(exprs.len(), 11);

        // 1. a + b * c
        let (op, l, r) = as_binary(exprs[0]);
        assert_eq!(op, BinOp::Add);
        assert_eq!(as_path_name(l), "a");
        let (rop, rl, rr) = as_binary(r);
        assert_eq!(rop, BinOp::Mul);
        assert_eq!(as_path_name(rl), "b");
        assert_eq!(as_path_name(rr), "c");

        // 2. a || b && c
        let (op, l, r) = as_binary(exprs[1]);
        assert_eq!(op, BinOp::Or);
        assert_eq!(as_path_name(l), "a");
        let (rop, _, _) = as_binary(r);
        assert_eq!(rop, BinOp::And);

        // 3. a | b ^ c & d
        let (op, _, r) = as_binary(exprs[2]);
        assert_eq!(op, BinOp::BitOr);
        let (op2, _, r2) = as_binary(r);
        assert_eq!(op2, BinOp::BitXor);
        let (op3, _, _) = as_binary(r2);
        assert_eq!(op3, BinOp::BitAnd);

        // 4. a << (1 + 2)
        let (op, l, r) = as_binary(exprs[3]);
        assert_eq!(op, BinOp::Shl);
        assert_eq!(as_path_name(l), "a");
        let (rop, _, _) = as_binary(r);
        assert_eq!(rop, BinOp::Add);

        // 5. a * (b as 整64)
        let (op, l, r) = as_binary(exprs[4]);
        assert_eq!(op, BinOp::Mul);
        assert_eq!(as_path_name(l), "a");
        match &r.kind {
            ExprKind::Cast { expr, ty } => {
                assert_eq!(as_path_name(expr), "b");
                assert!(matches!(&ty.kind, TypeKind::Path(p) if p.full_name() == "整64"));
            }
            other => panic!("期望类型转换，实际为 {other:?}"),
        }

        // 6. (-x) as 整64
        match &exprs[5].kind {
            ExprKind::Cast { expr, ty } => {
                assert!(matches!(
                    &expr.kind,
                    ExprKind::Unary { op: UnaryOp::Neg, .. }
                ));
                assert!(matches!(&ty.kind, TypeKind::Path(p) if p.full_name() == "整64"));
            }
            other => panic!("期望类型转换，实际为 {other:?}"),
        }

        // 7. a = (b = c)
        match &exprs[6].kind {
            ExprKind::Assign { op: None, target, value } => {
                assert_eq!(as_path_name(target), "a");
                match &value.kind {
                    ExprKind::Assign { op: None, target: t2, value: v2 } => {
                        assert_eq!(as_path_name(t2), "b");
                        assert_eq!(as_path_name(v2), "c");
                    }
                    other => panic!("期望嵌套赋值，实际为 {other:?}"),
                }
            }
            other => panic!("期望赋值表达式，实际为 {other:?}"),
        }

        // 8. a -= b + c
        match &exprs[7].kind {
            ExprKind::Assign { op: Some(BinOp::Sub), target, value } => {
                assert_eq!(as_path_name(target), "a");
                let (vop, _, _) = as_binary(value);
                assert_eq!(vop, BinOp::Add);
            }
            other => panic!("期望复合赋值表达式，实际为 {other:?}"),
        }

        // 9. ((a + b) < c) && d || e
        let (op, l, r) = as_binary(exprs[8]);
        assert_eq!(op, BinOp::Or);
        assert_eq!(as_path_name(r), "e");
        let (op2, l2, r2) = as_binary(l);
        assert_eq!(op2, BinOp::And);
        assert_eq!(as_path_name(r2), "d");
        let (op3, l3, r3) = as_binary(l2);
        assert_eq!(op3, BinOp::Lt);
        assert_eq!(as_path_name(r3), "c");
        let (op4, _, _) = as_binary(l3);
        assert_eq!(op4, BinOp::Add);

        // 10. a = 0..=10
        match &exprs[9].kind {
            ExprKind::Assign { op: None, value, .. } => match &value.kind {
                ExprKind::Range { start, end, inclusive } => {
                    assert_eq!(start.as_ref().unwrap().kind, ExprKind::IntLit(0));
                    assert_eq!(end.as_ref().unwrap().kind, ExprKind::IntLit(10));
                    assert!(*inclusive);
                }
                other => panic!("期望范围表达式，实际为 {other:?}"),
            },
            other => panic!("期望赋值表达式，实际为 {other:?}"),
        }

        // 11. a..(b + 1)
        match &exprs[10].kind {
            ExprKind::Range { start, end, inclusive } => {
                assert_eq!(as_path_name(start.as_ref().unwrap()), "a");
                assert!(!*inclusive);
                let (eop, _, _) = as_binary(end.as_ref().unwrap());
                assert_eq!(eop, BinOp::Add);
            }
            other => panic!("期望范围表达式，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_postfix_chain_and_borrow_deref() {
        let prog = parse_fn_body(vec![
            // x.字段.方法(1,).0[2]?;
            id("x"), Dot, id("字段"), Dot, id("方法"), LParen, int(1), Comma, RParen,
            Dot, int(0), LBracket, int(2), RBracket, Question, Semi,
            // &可变 y;
            Amp, KwMut, id("y"), Semi,
            // &z;
            Amp, id("z"), Semi,
            // *p = -q;
            Star, id("p"), Eq, Minus, id("q"), Semi,
            // !旗;
            Bang, id("旗"), Semi,
            // f(1, 2);
            id("f"), LParen, int(1), Comma, int(2), RParen, Semi,
            // 值 等待;
            id("值"), KwAwait, Semi,
            // f() 等待;
            id("f"), LParen, RParen, KwAwait, Semi,
        ]);
        let f = first_fn(&prog);
        let exprs = stmt_exprs(f);
        assert_eq!(exprs.len(), 8);

        // 1. x.字段.方法(1,).0[2]?
        match &exprs[0].kind {
            ExprKind::Try(inner) => match &inner.kind {
                ExprKind::Index { receiver, index } => {
                    assert_eq!(index.kind, ExprKind::IntLit(2));
                    match &receiver.kind {
                        ExprKind::TupleIndex { receiver: r2, index: 0 } => match &r2.kind {
                            ExprKind::MethodCall { receiver: r3, method, args } => {
                                assert_eq!(method.name, "方法");
                                assert_eq!(args.len(), 1);
                                assert_eq!(args[0].kind, ExprKind::IntLit(1));
                                match &r3.kind {
                                    ExprKind::Field { receiver: r4, field } => {
                                        assert_eq!(field.name, "字段");
                                        assert_eq!(as_path_name(r4), "x");
                                    }
                                    other => panic!("期望字段访问，实际为 {other:?}"),
                                }
                            }
                            other => panic!("期望方法调用，实际为 {other:?}"),
                        },
                        other => panic!("期望元组索引，实际为 {other:?}"),
                    }
                }
                other => panic!("期望下标表达式，实际为 {other:?}"),
            },
            other => panic!("期望 `?` 表达式，实际为 {other:?}"),
        }

        // 2. &可变 y
        match &exprs[1].kind {
            ExprKind::Ref { is_mut, expr } => {
                assert!(*is_mut);
                assert_eq!(as_path_name(expr), "y");
            }
            other => panic!("期望可变引用，实际为 {other:?}"),
        }

        // 3. &z
        match &exprs[2].kind {
            ExprKind::Ref { is_mut, expr } => {
                assert!(!*is_mut);
                assert_eq!(as_path_name(expr), "z");
            }
            other => panic!("期望引用，实际为 {other:?}"),
        }

        // 4. *p = -q
        match &exprs[3].kind {
            ExprKind::Assign { op: None, target, value } => {
                assert!(matches!(&target.kind, ExprKind::Deref(inner) if matches!(&inner.kind, ExprKind::Path(p) if p.full_name() == "p")));
                match &value.kind {
                    ExprKind::Unary { op: UnaryOp::Neg, expr } => {
                        assert_eq!(as_path_name(expr), "q");
                    }
                    other => panic!("期望一元负号，实际为 {other:?}"),
                }
            }
            other => panic!("期望赋值表达式，实际为 {other:?}"),
        }

        // 5. !旗
        match &exprs[4].kind {
            ExprKind::Unary { op: UnaryOp::Not, expr } => {
                assert_eq!(as_path_name(expr), "旗");
            }
            other => panic!("期望逻辑非，实际为 {other:?}"),
        }

        // 6. f(1, 2)
        match &exprs[5].kind {
            ExprKind::Call { callee, args } => {
                assert_eq!(as_path_name(callee), "f");
                assert_eq!(args.len(), 2);
            }
            other => panic!("期望函数调用，实际为 {other:?}"),
        }

        // 7. 值 等待
        match &exprs[6].kind {
            ExprKind::Await(inner) => assert_eq!(as_path_name(inner), "值"),
            other => panic!("期望等待表达式，实际为 {other:?}"),
        }

        // 8. f() 等待
        match &exprs[7].kind {
            ExprKind::Await(inner) => assert!(matches!(inner.kind, ExprKind::Call { .. })),
            other => panic!("期望等待表达式，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_struct_literal_shorthand_and_self_type() {
        let prog = parse_ok(vec![
            // 函数 f() -> 点 { 点 { x: 1, y, z: 计算(), } }
            KwFn, id("f"), LParen, RParen, Arrow, id("点"), LBrace,
            id("点"), LBrace, id("x"), Colon, int(1), Comma, id("y"), Comma,
            id("z"), Colon, id("计算"), LParen, RParen, Comma, RBrace,
            RBrace,
            // 函数 g() -> 本型 { 本型 { 值: 2 } }
            KwFn, id("g"), LParen, RParen, Arrow, KwSelfType, LBrace,
            KwSelfType, LBrace, id("值"), Colon, int(2), RBrace,
            RBrace,
        ]);
        assert_eq!(prog.items.len(), 2);

        let f = match &prog.items[0].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望函数，实际为 {other:?}"),
        };
        assert!(matches!(
            f.ret_ty.as_ref().unwrap().kind,
            TypeKind::Path(_)
        ));
        let tail = f.body.as_ref().unwrap().tail.as_ref().unwrap();
        match &tail.kind {
            ExprKind::StructLit { path, fields } => {
                assert_eq!(path.full_name(), "点");
                assert_eq!(fields.len(), 3);
                assert_eq!(fields[0].name.name, "x");
                assert_eq!(fields[0].value.kind, ExprKind::IntLit(1));
                // 简写字段 `y` => `y: y`
                assert_eq!(fields[1].name.name, "y");
                assert_eq!(as_path_name(&fields[1].value), "y");
                assert_eq!(fields[2].name.name, "z");
                assert!(matches!(fields[2].value.kind, ExprKind::Call { .. }));
            }
            other => panic!("期望结构体字面量，实际为 {other:?}"),
        }

        let g = match &prog.items[1].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望函数，实际为 {other:?}"),
        };
        assert_eq!(g.ret_ty.as_ref().unwrap().kind, TypeKind::SelfType);
        let tail = g.body.as_ref().unwrap().tail.as_ref().unwrap();
        match &tail.kind {
            ExprKind::StructLit { path, fields } => {
                assert_eq!(path.full_name(), "本型");
                assert_eq!(fields.len(), 1);
                assert_eq!(fields[0].name.name, "值");
            }
            other => panic!("期望结构体字面量，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_if_else_if_and_match_with_guards() {
        let prog = parse_ok(vec![
            // 函数 f(x: 整64) -> 整64 { 如果 ... 否则 如果 ... 否则 { ... } }
            KwFn, id("f"), LParen, id("x"), Colon, id("整64"), RParen, Arrow, id("整64"),
            LBrace,
            KwIf, id("x"), Lt, int(0), LBrace, KwReturn, Minus, int(1), Semi, RBrace,
            KwElse, KwIf, id("x"), EqEq, int(0), LBrace, KwReturn, int(0), Semi, RBrace,
            KwElse, LBrace, KwReturn, int(1), Semi, RBrace,
            RBrace,
            // 函数 g(x: 选项<整64>) -> 整64 { 匹配 x { ... } }
            KwFn, id("g"), LParen, id("x"), Colon, id("选项"), Lt, id("整64"), Gt, RParen,
            Arrow, id("整64"), LBrace,
            KwMatch, id("x"), LBrace,
            id("有"), LParen, id("v"), RParen, KwIf, id("v"), Gt, int(10), FatArrow, id("v"), Comma,
            id("有"), LParen, int(0), RParen, FatArrow, int(0), Comma,
            id("无"), FatArrow, int(1), Comma,
            int(1), Pipe, int(2), Pipe, int(3), FatArrow, int(2), Comma,
            int(10), DotDotEq, int(20), FatArrow, int(3), Comma,
            Minus, int(5), DotDotEq, Minus, int(1), FatArrow, int(4), Comma,
            Underscore, FatArrow, LBrace, int(0), RBrace,
            RBrace,
            RBrace,
        ]);
        assert_eq!(prog.items.len(), 2);

        let f = match &prog.items[0].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望函数，实际为 {other:?}"),
        };
        let tail = f.body.as_ref().unwrap().tail.as_ref().unwrap();
        let (cond, then_block, else_branch) = match &tail.kind {
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => (cond, then_block, else_branch),
            other => panic!("期望如果表达式，实际为 {other:?}"),
        };
        let (cop, _, _) = as_binary(cond);
        assert_eq!(cop, BinOp::Lt);
        assert_eq!(then_block.stmts.len(), 1);
        let else_if = match &else_branch.as_ref().unwrap().kind {
            ExprKind::If {
                cond: cond2,
                else_branch: else2,
                ..
            } => {
                let (cop2, _, _) = as_binary(cond2);
                assert_eq!(cop2, BinOp::Eq);
                else2
            }
            other => panic!("期望否则如果分支，实际为 {other:?}"),
        };
        assert!(matches!(
            else_if.as_ref().unwrap().kind,
            ExprKind::Block(_)
        ));

        let g = match &prog.items[1].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望函数，实际为 {other:?}"),
        };
        let tail = g.body.as_ref().unwrap().tail.as_ref().unwrap();
        let arms = match &tail.kind {
            ExprKind::Match { scrutinee, arms } => {
                assert_eq!(as_path_name(scrutinee), "x");
                arms
            }
            other => panic!("期望匹配表达式，实际为 {other:?}"),
        };
        assert_eq!(arms.len(), 7);

        // 有(v) 如果 v > 10 => v
        match &arms[0].pattern.kind {
            PatternKind::Variant { path, fields } => {
                assert_eq!(path.full_name(), "有");
                assert_eq!(fields.len(), 1);
                assert!(matches!(&fields[0].kind, PatternKind::Ident { name, .. } if name.name == "v"));
            }
            other => panic!("期望枚举变体模式，实际为 {other:?}"),
        }
        assert!(arms[0].guard.is_some());
        assert_eq!(as_binary(arms[0].guard.as_ref().unwrap()).0, BinOp::Gt);

        // 有(0) => 0
        match &arms[1].pattern.kind {
            PatternKind::Variant { fields, .. } => {
                assert_eq!(fields[0].kind, PatternKind::IntLit(0));
            }
            other => panic!("期望枚举变体模式，实际为 {other:?}"),
        }

        // 无 => 1（内置单元变体）
        match &arms[2].pattern.kind {
            PatternKind::Variant { path, fields } => {
                assert_eq!(path.full_name(), "无");
                assert!(fields.is_empty());
            }
            other => panic!("期望单元变体模式，实际为 {other:?}"),
        }

        // 1 | 2 | 3 => 2
        match &arms[3].pattern.kind {
            PatternKind::Or(pats) => {
                assert_eq!(pats.len(), 3);
                assert_eq!(pats[0].kind, PatternKind::IntLit(1));
                assert_eq!(pats[2].kind, PatternKind::IntLit(3));
            }
            other => panic!("期望或模式，实际为 {other:?}"),
        }

        // 10..=20 => 3
        match &arms[4].pattern.kind {
            PatternKind::Range { start, end, inclusive } => {
                assert_eq!(start.kind, PatternKind::IntLit(10));
                assert_eq!(end.kind, PatternKind::IntLit(20));
                assert!(*inclusive);
            }
            other => panic!("期望范围模式，实际为 {other:?}"),
        }

        // -5..=-1 => 4
        match &arms[5].pattern.kind {
            PatternKind::Range { start, end, inclusive } => {
                assert_eq!(start.kind, PatternKind::IntLit(-5));
                assert_eq!(end.kind, PatternKind::IntLit(-1));
                assert!(*inclusive);
            }
            other => panic!("期望范围模式，实际为 {other:?}"),
        }

        // _ => { 0 }
        assert_eq!(arms[6].pattern.kind, PatternKind::Wildcard);
        assert!(matches!(arms[6].body.kind, ExprKind::Block(_)));
    }

    #[test]
    fn test_closures() {
        let prog = parse_fn_body(vec![
            // 让 a = 移动 |x, y: 整64| -> 整64 { x + y };
            KwLet, id("a"), Eq, KwMove, Pipe, id("x"), Comma, id("y"), Colon, id("整64"), Pipe,
            Arrow, id("整64"), LBrace, id("x"), Plus, id("y"), RBrace, Semi,
            // 让 b = || 42;
            KwLet, id("b"), Eq, PipePipe, int(42), Semi,
            // 让 c = |v| v * 2;
            KwLet, id("c"), Eq, Pipe, id("v"), Pipe, id("v"), Star, int(2), Semi,
        ]);
        let f = first_fn(&prog);
        let stmts = body_stmts(f);
        assert_eq!(stmts.len(), 3);
        let init_of = |i: usize| -> &Expr {
            match &stmts[i].kind {
                StmtKind::Let { init: Some(e), .. } => e,
                other => panic!("期望带初始值的让语句，实际为 {other:?}"),
            }
        };

        match &init_of(0).kind {
            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => {
                assert!(*is_move);
                assert_eq!(params.len(), 2);
                assert_eq!(params[0].0.name, "x");
                assert!(params[0].1.is_none());
                assert_eq!(params[1].0.name, "y");
                assert!(matches!(
                    params[1].1.as_ref().unwrap().kind,
                    TypeKind::Path(_)
                ));
                assert!(matches!(
                    ret_ty.as_ref().unwrap().kind,
                    TypeKind::Path(_)
                ));
                assert!(matches!(body.kind, ExprKind::Block(_)));
            }
            other => panic!("期望闭包表达式，实际为 {other:?}"),
        }

        match &init_of(1).kind {
            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => {
                assert!(!*is_move);
                assert!(params.is_empty());
                assert!(ret_ty.is_none());
                assert_eq!(body.kind, ExprKind::IntLit(42));
            }
            other => panic!("期望闭包表达式，实际为 {other:?}"),
        }

        match &init_of(2).kind {
            ExprKind::Closure { params, body, .. } => {
                assert_eq!(params.len(), 1);
                assert_eq!(params[0].0.name, "v");
                let (op, _, _) = as_binary(body);
                assert_eq!(op, BinOp::Mul);
            }
            other => panic!("期望闭包表达式，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_macros_parentheses_brackets_braces() {
        let prog = parse_fn_body(vec![
            // 打印!("a = {}", 1);
            id("打印"), Bang, LParen, str_lit("a = {}"), Comma, int(1), RParen, Semi,
            // 向量![1, 2, 3];
            id("向量"), Bang, LBracket, int(1), Comma, int(2), Comma, int(3), RBracket, Semi,
            // 断言相等!(a, b);
            id("断言相等"), Bang, LParen, id("a"), Comma, id("b"), RParen, Semi,
            // 打印行!{"你"};
            id("打印行"), Bang, LBrace, str_lit("你"), RBrace, Semi,
        ]);
        let f = first_fn(&prog);
        let exprs = stmt_exprs(f);
        assert_eq!(exprs.len(), 4);
        let expected = [("打印", 2), ("向量", 3), ("断言相等", 2), ("打印行", 1)];
        for (expr, (name, argc)) in exprs.iter().zip(expected.iter()) {
            match &expr.kind {
                ExprKind::MacroCall { name: n, args } => {
                    assert_eq!(n.name, *name);
                    assert_eq!(args.len(), *argc);
                }
                other => panic!("期望宏调用，实际为 {other:?}"),
            }
        }
    }

    #[test]
    fn test_struct_literal_restriction_in_conditions() {
        // 括号内允许结构体字面量
        let prog = parse_ok(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwIf, LParen, id("点"), LBrace, id("x"), Colon, int(1), RBrace, RParen,
            Dot, id("x"), EqEq, int(1), LBrace, RBrace,
            RBrace,
        ]);
        let f = first_fn(&prog);
        let tail = f.body.as_ref().unwrap().tail.as_ref().unwrap();
        let cond = match &tail.kind {
            ExprKind::If { cond, .. } => cond,
            other => panic!("期望如果表达式，实际为 {other:?}"),
        };
        let (op, left, _) = as_binary(cond);
        assert_eq!(op, BinOp::Eq);
        match &left.kind {
            ExprKind::Field { receiver, field } => {
                assert_eq!(field.name, "x");
                assert!(matches!(
                    receiver.kind,
                    ExprKind::StructLit { .. }
                ));
            }
            other => panic!("期望字段访问，实际为 {other:?}"),
        }

        // 条件头部（无括号）禁止歧义结构体字面量
        let (_, diags) = parse_kinds(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwIf, id("点"), LBrace, id("x"), Colon, int(1), RBrace,
            EqEq, int(1), LBrace, RBrace,
            RBrace,
        ]);
        assert!(!diags.is_empty(), "条件头部的歧义结构体字面量应产生语法错误");

        // 当 / 对于 / 匹配 头部同样禁止歧义结构体字面量
        let (_, while_diags) = parse_kinds(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwWhile, id("点"), LBrace, id("x"), Colon, int(1), RBrace,
            LBrace, RBrace, RBrace,
        ]);
        assert!(!while_diags.is_empty());
        let (_, for_diags) = parse_kinds(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwFor, id("i"), KwIn, id("点"), LBrace, id("x"), Colon, int(1), RBrace,
            LBrace, RBrace, RBrace,
        ]);
        assert!(!for_diags.is_empty());
        let (_, match_diags) = parse_kinds(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwMatch, id("点"), LBrace, id("x"), Colon, int(1), RBrace,
            LBrace, RBrace, RBrace,
        ]);
        assert!(!match_diags.is_empty());
    }

    #[test]
    fn test_for_while_loop_break_continue_unsafe() {
        let prog = parse_fn_body(vec![
            // 对于 (i, v) 在 0..10 { 如果 i == 5 { 跳出; } 继续; }
            KwFor, LParen, id("i"), Comma, id("v"), RParen, KwIn,
            int(0), DotDot, int(10), LBrace,
            KwIf, id("i"), EqEq, int(5), LBrace, KwBreak, Semi, RBrace,
            KwContinue, Semi,
            RBrace,
            // 当 真 { 跳出; }
            KwWhile, KwTrue, LBrace, KwBreak, Semi, RBrace,
            // 循环 { 跳出 v; }
            KwLoop, LBrace, KwBreak, id("v"), Semi, RBrace,
            // 不安全 { *p; }
            KwUnsafe, LBrace, Star, id("p"), Semi, RBrace,
            // 对于 i 在 0.. { 继续; }
            KwFor, id("i"), KwIn, int(0), DotDot, LBrace, KwContinue, Semi, RBrace,
        ]);
        let f = first_fn(&prog);
        let body = f.body.as_ref().unwrap();
        let stmts = &body.stmts;
        assert_eq!(stmts.len(), 4);

        // 对于 (i, v) 在 0..10
        match &stmts[0].kind {
            StmtKind::Expr { expr, has_semi: false } => match &expr.kind {
                ExprKind::For { pattern, iter, body } => {
                    match &pattern.kind {
                        PatternKind::Tuple(pats) => {
                            assert_eq!(pats.len(), 2);
                            assert!(matches!(&pats[0].kind, PatternKind::Ident { name, .. } if name.name == "i"));
                            assert!(matches!(&pats[1].kind, PatternKind::Ident { name, .. } if name.name == "v"));
                        }
                        other => panic!("期望元组模式，实际为 {other:?}"),
                    }
                    match &iter.kind {
                        ExprKind::Range { start, end, inclusive } => {
                            assert_eq!(start.as_ref().unwrap().kind, ExprKind::IntLit(0));
                            assert_eq!(end.as_ref().unwrap().kind, ExprKind::IntLit(10));
                            assert!(!*inclusive);
                        }
                        other => panic!("期望范围表达式，实际为 {other:?}"),
                    }
                    assert_eq!(body.stmts.len(), 2);
                    match &body.stmts[0].kind {
                        StmtKind::Expr { expr, has_semi: false } => match &expr.kind {
                            ExprKind::If { then_block, .. } => {
                                assert_eq!(then_block.stmts.len(), 1);
                                match &then_block.stmts[0].kind {
                                    StmtKind::Expr { expr: e, has_semi: true } => {
                                        assert!(matches!(e.kind, ExprKind::Break(None)));
                                    }
                                    other => panic!("期望跳出语句，实际为 {other:?}"),
                                }
                            }
                            other => panic!("期望如果表达式，实际为 {other:?}"),
                        },
                        other => panic!("期望表达式语句，实际为 {other:?}"),
                    }
                    match &body.stmts[1].kind {
                        StmtKind::Expr { expr, has_semi: true } => {
                            assert!(matches!(expr.kind, ExprKind::Continue));
                        }
                        other => panic!("期望继续语句，实际为 {other:?}"),
                    }
                }
                other => panic!("期望对于循环，实际为 {other:?}"),
            },
            other => panic!("期望表达式语句，实际为 {other:?}"),
        }

        // 当 真 { 跳出; }
        match &stmts[1].kind {
            StmtKind::Expr { expr, .. } => match &expr.kind {
                ExprKind::While { cond, body } => {
                    assert_eq!(cond.kind, ExprKind::BoolLit(true));
                    assert_eq!(body.stmts.len(), 1);
                    match &body.stmts[0].kind {
                        StmtKind::Expr { expr: e, .. } => {
                            assert!(matches!(e.kind, ExprKind::Break(None)));
                        }
                        other => panic!("期望跳出语句，实际为 {other:?}"),
                    }
                }
                other => panic!("期望当循环，实际为 {other:?}"),
            },
            other => panic!("期望表达式语句，实际为 {other:?}"),
        }

        // 循环 { 跳出 v; }
        match &stmts[2].kind {
            StmtKind::Expr { expr, .. } => match &expr.kind {
                ExprKind::Loop { body } => match &body.stmts[0].kind {
                    StmtKind::Expr { expr: e, .. } => match &e.kind {
                        ExprKind::Break(Some(v)) => assert_eq!(as_path_name(v), "v"),
                        other => panic!("期望带值的跳出，实际为 {other:?}"),
                    },
                    other => panic!("期望表达式语句，实际为 {other:?}"),
                },
                other => panic!("期望循环表达式，实际为 {other:?}"),
            },
            other => panic!("期望表达式语句，实际为 {other:?}"),
        }

        // 不安全 { *p; }
        match &stmts[3].kind {
            StmtKind::Expr { expr, .. } => match &expr.kind {
                ExprKind::Unsafe(blk) => match &blk.stmts[0].kind {
                    StmtKind::Expr { expr: e, .. } => {
                        assert!(matches!(e.kind, ExprKind::Deref(_)));
                    }
                    other => panic!("期望解引用语句，实际为 {other:?}"),
                },
                other => panic!("期望不安全块，实际为 {other:?}"),
            },
            other => panic!("期望表达式语句，实际为 {other:?}"),
        }

        // 对于 i 在 0.. { 继续; }（开区间范围与后续代码块不歧义；
        // 它位于代码块末尾且无分号，因此作为尾表达式）
        let tail = body.tail.as_ref().expect("应有尾表达式");
        match &tail.kind {
            ExprKind::For { pattern, iter, body } => {
                assert!(matches!(&pattern.kind, PatternKind::Ident { name, .. } if name.name == "i"));
                match &iter.kind {
                    ExprKind::Range { start, end, inclusive } => {
                        assert_eq!(start.as_ref().unwrap().kind, ExprKind::IntLit(0));
                        assert!(end.is_none());
                        assert!(!*inclusive);
                    }
                    other => panic!("期望开区间范围，实际为 {other:?}"),
                }
                match &body.stmts[0].kind {
                    StmtKind::Expr { expr: e, .. } => {
                        assert!(matches!(e.kind, ExprKind::Continue));
                    }
                    other => panic!("期望继续语句，实际为 {other:?}"),
                }
            }
            other => panic!("期望对于循环，实际为 {other:?}"),
        }
    }

    #[test]
    fn test_error_recovery_missing_semicolon_and_top_level() {
        // 代码块内缺少分号后仍可继续解析后续语句与尾表达式
        let (prog, diags) = parse_kinds(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwLet, id("x"), Eq, int(1),
            KwLet, id("y"), Eq, int(2), Semi,
            id("x"), Plus, id("y"),
            RBrace,
        ]);
        assert!(has_code(&diags, "锈0101"), "诊断: {diags:#?}");
        assert_eq!(prog.items.len(), 1);
        let f = first_fn(&prog);
        let body = f.body.as_ref().unwrap();
        assert_eq!(body.stmts.len(), 2);
        assert!(body.tail.is_some());

        // 顶层非法记号恢复：跳过噪声后继续解析后续顶层项
        let (prog, diags) = parse_kinds(vec![
            id("垃圾"),
            KwFn, id("b"), LParen, RParen, LBrace, RBrace,
        ]);
        assert!(has_code(&diags, "锈0100"), "诊断: {diags:#?}");
        assert_eq!(prog.items.len(), 1);
        assert_eq!(first_fn(&prog).name.name, "b");

        let (prog, diags) = parse_kinds(vec![
            KwFn, id("a"), LParen, RParen, LBrace, RBrace,
            int(123),
            KwFn, id("b"), LParen, RParen, LBrace, RBrace,
        ]);
        assert!(has_code(&diags, "锈0100"), "诊断: {diags:#?}");
        assert_eq!(prog.items.len(), 2);
        assert_eq!(first_fn(&prog).name.name, "a");
    }

    #[test]
    fn test_unclosed_brace_and_missing_expr_recovery() {
        let (prog, diags) = parse_kinds(vec![
            KwFn, id("f"), LParen, RParen, LBrace,
            KwIf, KwTrue, LBrace, int(1), RBrace,
        ]);
        assert!(has_code(&diags, "锈0103"), "诊断: {diags:#?}");
        assert_eq!(prog.items.len(), 1);
        let f = first_fn(&prog);
        let body = f.body.as_ref().unwrap();
        assert!(matches!(
            body.tail.as_ref().unwrap().kind,
            ExprKind::If { .. }
        ));

        let (prog, diags) = parse_kinds(vec![
            KwFn, id("g"), LParen, RParen, LBrace,
            KwLet, id("x"), Eq, Semi,
            RBrace,
        ]);
        assert!(has_code(&diags, "锈0102"), "诊断: {diags:#?}");
        assert_eq!(prog.items.len(), 1);
        let g = first_fn(&prog);
        assert_eq!(body_stmts(g).len(), 1);
    }

    #[test]
    fn test_async_unsafe_fn_and_await() {
        let prog = parse_ok(vec![
            KwPub, KwAsync, KwUnsafe, KwFn, id("取数"), LParen, RParen,
            Arrow, id("整64"), LBrace,
            KwUnsafe, LBrace, Star, id("指针"), RBrace,
            RBrace,
        ]);
        assert_eq!(prog.items[0].vis, Visibility::Public);
        let f = first_fn(&prog);
        assert!(f.is_async);
        assert!(f.is_unsafe);
        assert!(matches!(
            &f.ret_ty.as_ref().unwrap().kind,
            TypeKind::Path(p) if p.full_name() == "整64"
        ));
        let tail = f.body.as_ref().unwrap().tail.as_ref().unwrap();
        match &tail.kind {
            ExprKind::Unsafe(blk) => {
                assert!(blk.stmts.is_empty());
                assert!(matches!(
                    blk.tail.as_ref().unwrap().kind,
                    ExprKind::Deref(_)
                ));
            }
            other => panic!("期望不安全块，实际为 {other:?}"),
        }

        // `等待 表达式`（前缀）与 `表达式 等待`（后缀）
        let prog = parse_fn_body(vec![
            KwAwait, id("获取"), LParen, RParen, Semi,
            id("获取"), LParen, RParen, KwAwait, Semi,
        ]);
        let f = first_fn(&prog);
        let exprs = stmt_exprs(f);
        assert_eq!(exprs.len(), 2);
        for expr in &exprs {
            match &expr.kind {
                ExprKind::Await(inner) => {
                    assert!(matches!(inner.kind, ExprKind::Call { .. }));
                }
                other => panic!("期望等待表达式，实际为 {other:?}"),
            }
        }
    }

    #[test]
    fn test_patterns_in_let_and_match() {
        let prog = parse_ok(vec![
            KwEnum, id("颜色"), LBrace, id("红"), Comma, id("绿"), Comma, id("蓝"), RBrace,
            KwFn, id("f"), LParen, RParen, LBrace,
            // 让 (a, 可变 b) = (1, 2);
            KwLet, LParen, id("a"), Comma, KwMut, id("b"), RParen, Eq,
            LParen, int(1), Comma, int(2), RParen, Semi,
            // 让 点 { x, y: yy, .. } = 原点 { x: 0, y: 0 };
            KwLet, id("点"), LBrace, id("x"), Comma, id("y"), Colon, id("yy"), Comma, DotDot, RBrace,
            Eq, id("原点"), LBrace, id("x"), Colon, int(0), Comma, id("y"), Colon, int(0), RBrace, Semi,
            // 让 引用 可变 r = &可变 a;
            KwLet, KwRef, KwMut, id("r"), Eq, Amp, KwMut, id("a"), Semi,
            // 匹配 选项::有(a) { 选项::有(引用 x) => x, 有(y) => y, 无 => 0, _ => 1 }
            KwMatch, id("选项"), ColonColon, id("有"), LParen, id("a"), RParen, LBrace,
            id("选项"), ColonColon, id("有"), LParen, KwRef, id("x"), RParen, FatArrow, id("x"), Comma,
            id("有"), LParen, id("y"), RParen, FatArrow, id("y"), Comma,
            id("无"), FatArrow, int(0), Comma,
            Underscore, FatArrow, int(1),
            RBrace,
            RBrace,
        ]);
        assert_eq!(prog.items.len(), 2);
        let f = match &prog.items[1].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望函数，实际为 {other:?}"),
        };
        let stmts = body_stmts(f);
        assert_eq!(stmts.len(), 3);

        // 让 (a, 可变 b) = (1, 2);
        match &stmts[0].kind {
            StmtKind::Let { pattern, init: Some(init), .. } => {
                match &pattern.kind {
                    PatternKind::Tuple(pats) => {
                        assert_eq!(pats.len(), 2);
                        assert!(matches!(&pats[0].kind, PatternKind::Ident { name, is_mut: false, is_ref: false, .. } if name.name == "a"));
                        assert!(matches!(&pats[1].kind, PatternKind::Ident { name, is_mut: true, is_ref: false, .. } if name.name == "b"));
                    }
                    other => panic!("期望元组模式，实际为 {other:?}"),
                }
                assert!(matches!(init.kind, ExprKind::Tuple(_)));
            }
            other => panic!("期望让语句，实际为 {other:?}"),
        }

        // 让 点 { x, y: yy, .. } = 原点 { x: 0, y: 0 };
        match &stmts[1].kind {
            StmtKind::Let { pattern, init: Some(init), .. } => {
                match &pattern.kind {
                    PatternKind::Struct { path, fields, rest } => {
                        assert_eq!(path.full_name(), "点");
                        assert!(*rest);
                        assert_eq!(fields.len(), 2);
                        assert_eq!(fields[0].0.name, "x");
                        assert!(matches!(&fields[0].1.kind, PatternKind::Ident { name, .. } if name.name == "x"));
                        assert_eq!(fields[1].0.name, "y");
                        assert!(matches!(&fields[1].1.kind, PatternKind::Ident { name, .. } if name.name == "yy"));
                    }
                    other => panic!("期望结构体模式，实际为 {other:?}"),
                }
                assert!(matches!(init.kind, ExprKind::StructLit { .. }));
            }
            other => panic!("期望让语句，实际为 {other:?}"),
        }

        // 让 引用 可变 r = &可变 a;
        match &stmts[2].kind {
            StmtKind::Let { pattern, init: Some(init), .. } => {
                match &pattern.kind {
                    PatternKind::Ident { name, is_mut, is_ref } => {
                        assert_eq!(name.name, "r");
                        assert!(*is_mut && *is_ref);
                    }
                    other => panic!("期望标识符模式，实际为 {other:?}"),
                }
                match &init.kind {
                    ExprKind::Ref { is_mut, expr } => {
                        assert!(*is_mut);
                        assert_eq!(as_path_name(expr), "a");
                    }
                    other => panic!("期望可变引用，实际为 {other:?}"),
                }
            }
            other => panic!("期望让语句，实际为 {other:?}"),
        }

        let tail = f.body.as_ref().unwrap().tail.as_ref().unwrap();
        let arms = match &tail.kind {
            ExprKind::Match { arms, .. } => arms,
            other => panic!("期望匹配表达式，实际为 {other:?}"),
        };
        assert_eq!(arms.len(), 4);
        match &arms[0].pattern.kind {
            PatternKind::Variant { path, fields } => {
                assert_eq!(path.full_name(), "选项::有");
                assert!(matches!(&fields[0].kind, PatternKind::Ident { name, is_ref: true, .. } if name.name == "x"));
            }
            other => panic!("期望枚举变体模式，实际为 {other:?}"),
        }
        match &arms[1].pattern.kind {
            PatternKind::Variant { path, fields } => {
                assert_eq!(path.full_name(), "有");
                assert!(matches!(&fields[0].kind, PatternKind::Ident { name, .. } if name.name == "y"));
            }
            other => panic!("期望枚举变体模式，实际为 {other:?}"),
        }
        match &arms[2].pattern.kind {
            PatternKind::Variant { path, fields } => {
                assert_eq!(path.full_name(), "无");
                assert!(fields.is_empty());
            }
            other => panic!("期望单元变体模式，实际为 {other:?}"),
        }
        assert_eq!(arms[3].pattern.kind, PatternKind::Wildcard);

        // 预扫描枚举单元变体：裸 `红`/`绿`/`蓝` 解析为枚举变体模式
        let prog = parse_ok(vec![
            KwEnum, id("颜色"), LBrace, id("红"), Comma, id("绿"), Comma, id("蓝"), RBrace,
            KwFn, id("g"), LParen, id("c"), Colon, id("颜色"), RParen, LBrace,
            KwMatch, id("c"), LBrace,
            id("红"), FatArrow, int(1), Comma,
            id("绿"), FatArrow, int(2), Comma,
            id("蓝"), FatArrow, int(3),
            RBrace,
            RBrace,
        ]);
        let g = match &prog.items[1].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望函数，实际为 {other:?}"),
        };
        let tail = g.body.as_ref().unwrap().tail.as_ref().unwrap();
        let arms = match &tail.kind {
            ExprKind::Match { arms, .. } => arms,
            other => panic!("期望匹配表达式，实际为 {other:?}"),
        };
        let names: Vec<String> = arms
            .iter()
            .map(|a| match &a.pattern.kind {
                PatternKind::Variant { path, fields } => {
                    assert!(fields.is_empty());
                    path.full_name()
                }
                other => panic!("期望单元变体模式，实际为 {other:?}"),
            })
            .collect();
        assert_eq!(names, vec!["红", "绿", "蓝"]);
    }

    #[test]
    fn test_char_string_bool_patterns_and_impl_recovery() {
        let prog = parse_fn_body(vec![
            KwLet, id("c"), Eq, chr('甲'), Semi,
            KwMatch, id("c"), LBrace,
            chr('a'), DotDotEq, chr('z'), FatArrow, int(1), Comma,
            str_lit("锈"), FatArrow, int(2), Comma,
            KwTrue, FatArrow, int(3), Comma,
            Underscore, FatArrow, int(4),
            RBrace, Semi,
        ]);
        let f = first_fn(&prog);
        let stmts = body_stmts(f);
        assert_eq!(stmts.len(), 2);
        let tail_expr = match &stmts[1].kind {
            StmtKind::Expr { expr, has_semi: true } => expr,
            other => panic!("期望表达式语句，实际为 {other:?}"),
        };
        let arms = match &tail_expr.kind {
            ExprKind::Match { arms, .. } => arms,
            other => panic!("期望匹配表达式，实际为 {other:?}"),
        };
        match &arms[0].pattern.kind {
            PatternKind::Range { start, end, inclusive } => {
                assert_eq!(start.kind, PatternKind::CharLit('a'));
                assert_eq!(end.kind, PatternKind::CharLit('z'));
                assert!(*inclusive);
            }
            other => panic!("期望字符范围模式，实际为 {other:?}"),
        }
        assert_eq!(arms[1].pattern.kind, PatternKind::StringLit("锈".into()));
        assert_eq!(arms[2].pattern.kind, PatternKind::BoolLit(true));

        // 实现块内的噪声项恢复
        let (prog, diags) = parse_kinds(vec![
            KwImpl, id("点"), LBrace,
            id("垃圾"), Semi,
            KwFn, id("f"), LParen, Amp, KwSelfVal, RParen, LBrace, RBrace,
            RBrace,
        ]);
        assert!(has_code(&diags, "锈0100"), "诊断: {diags:#?}");
        let imp = match &prog.items[0].kind {
            ItemKind::Impl(i) => i,
            other => panic!("期望实现块，实际为 {other:?}"),
        };
        assert_eq!(imp.methods.len(), 1);
        assert_eq!(imp.methods[0].name.name, "f");
    }

    #[test]
    fn test_parse_source_end_to_end() {
        let src = r#"
公开 结构 问候者 {
    名字: 字串,
}

实现 问候者 {
    函数 新建(名字: 字串) -> 本型 {
        本型 { 名字 }
    }

    函数 问候(&自身) -> 字串 {
        格式化!("你好，{}！", 自身.名字)
    }
}

特质 可问候 {
    函数 问候(&自身) -> 字串;
}

公开 函数 主() {
    让 g = 问候者::新建("锈语");
    打印行!("{}", g.问候());
}
"#;
        let (prog, diags) = crate::parse_source(FileId(0), src);
        assert!(diags.is_empty(), "期望 0 个诊断，实际得到: {diags:#?}");
        assert_eq!(prog.items.len(), 4);
        assert!(prog.span.end > prog.span.start);
        let main = match &prog.items[3].kind {
            ItemKind::Fn(f) => f,
            other => panic!("期望主函数，实际为 {other:?}"),
        };
        assert_eq!(main.name.name, "主");
        assert_eq!(body_stmts(main).len(), 2);
    }

    #[test]
    fn test_literal_expressions() {
        let prog = parse_fn_body(vec![
            flt(3.14), Semi,
            KwTrue, Semi,
            KwFalse, Semi,
            LParen, RParen, Semi,
            KwUnit, Semi,
            KwSelfVal, Semi,
            int(255), Semi,
        ]);
        let f = first_fn(&prog);
        let exprs = stmt_exprs(f);
        assert_eq!(exprs.len(), 7);
        assert_eq!(exprs[0].kind, ExprKind::FloatLit(3.14));
        assert_eq!(exprs[1].kind, ExprKind::BoolLit(true));
        assert_eq!(exprs[2].kind, ExprKind::BoolLit(false));
        assert_eq!(exprs[3].kind, ExprKind::Unit);
        assert_eq!(exprs[4].kind, ExprKind::Unit);
        assert_eq!(exprs[5].kind, ExprKind::SelfVal);
        assert_eq!(exprs[6].kind, ExprKind::IntLit(255));
    }
}
