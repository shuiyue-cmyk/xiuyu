//! 锈语词法单元 (Token) 锁定契约。

use xiuyu_span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub lexeme: String,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span, lexeme: impl Into<String>) -> Self {
        Self {
            kind,
            span,
            lexeme: lexeme.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // ── 关键字 ──
    KwFn,       // 函数
    KwLet,      // 让
    KwMut,      // 可变
    KwConst,    // 常量
    KwStatic,   // 静态
    KwStruct,   // 结构
    KwEnum,     // 枚举
    KwTrait,    // 特质
    KwImpl,     // 实现
    KwWei,      // 为 (impl Trait for Type)
    KwType,     // 类型
    KwMod,      // 模块
    KwUse,      // 使用
    KwAs,       // 作为
    KwPub,      // 公开
    KwIf,       // 如果
    KwElse,     // 否则
    KwMatch,    // 匹配
    KwLoop,     // 循环
    KwWhile,    // 当
    KwFor,      // 对于
    KwIn,       // 在
    KwReturn,   // 返回
    KwBreak,    // 跳出
    KwContinue, // 继续
    KwTrue,     // 真
    KwFalse,    // 假
    KwSelfVal,  // 自身
    KwSelfType, // 本型
    KwUnsafe,   // 不安全
    KwAsync,    // 异步
    KwAwait,    // 等待
    KwWhere,    // 其中
    KwMove,     // 移动
    KwRef,      // 引用
    KwUnit,     // 空

    // ── 标识符、生命周期与字面量 ──
    Ident(String),
    Lifetime(String), // 例如 '甲 或 'a
    IntLit(i128, Option<String>),
    FloatLit(f64, Option<String>),
    StringLit(String),
    CharLit(char),

    // ── 分隔符 ──
    LParen,   // ( 或 （
    RParen,   // ) 或 ）
    LBrace,   // { 或 「 或 ｛
    RBrace,   // } 或 」 或 ｝
    LBracket, // [ 或 【
    RBracket, // ] 或 】

    // ── 标点与运算符 ──
    Comma,        // , 或 ，
    Semi,         // ; 或 ；
    Colon,        // : 或 ：
    ColonColon,   // :: 或 ：：
    Dot,          // .
    DotDot,       // ..
    DotDotEq,     // ..=
    Arrow,        // ->
    FatArrow,     // =>
    Bang,         // ! 或 ！
    Question,     // ? 或 ？
    At,           // @
    Pound,        // #
    Underscore,   // _

    Plus,         // +
    Minus,        // -
    Star,         // *
    Slash,        // /
    Percent,      // %

    Eq,           // =
    EqEq,         // ==
    BangEq,       // !=
    Lt,           // <
    LtEq,         // <=
    Gt,           // >
    GtEq,         // >=

    PlusEq,       // +=
    MinusEq,      // -=
    StarEq,       // *=
    SlashEq,      // /=
    PercentEq,    // %=

    Amp,          // &
    AmpAmp,       // &&
    Pipe,         // |
    PipePipe,     // ||
    Caret,        // ^
    Shl,          // <<
    Shr,          // >>

    Eof,
}

impl TokenKind {
    pub fn keyword_from_str(s: &str) -> Option<TokenKind> {
        match s {
            "函数" => Some(TokenKind::KwFn),
            "让" => Some(TokenKind::KwLet),
            "可变" => Some(TokenKind::KwMut),
            "常量" => Some(TokenKind::KwConst),
            "静态" => Some(TokenKind::KwStatic),
            "结构" => Some(TokenKind::KwStruct),
            "枚举" => Some(TokenKind::KwEnum),
            "特质" => Some(TokenKind::KwTrait),
            "实现" => Some(TokenKind::KwImpl),
            "为" => Some(TokenKind::KwWei),
            "类型" => Some(TokenKind::KwType),
            "模块" => Some(TokenKind::KwMod),
            "使用" => Some(TokenKind::KwUse),
            "作为" => Some(TokenKind::KwAs),
            "公开" => Some(TokenKind::KwPub),
            "如果" => Some(TokenKind::KwIf),
            "否则" => Some(TokenKind::KwElse),
            "匹配" => Some(TokenKind::KwMatch),
            "循环" => Some(TokenKind::KwLoop),
            "当" => Some(TokenKind::KwWhile),
            "对于" => Some(TokenKind::KwFor),
            "在" => Some(TokenKind::KwIn),
            "返回" => Some(TokenKind::KwReturn),
            "跳出" => Some(TokenKind::KwBreak),
            "继续" => Some(TokenKind::KwContinue),
            "真" => Some(TokenKind::KwTrue),
            "假" => Some(TokenKind::KwFalse),
            "自身" => Some(TokenKind::KwSelfVal),
            "本型" => Some(TokenKind::KwSelfType),
            "不安全" => Some(TokenKind::KwUnsafe),
            "异步" => Some(TokenKind::KwAsync),
            "等待" => Some(TokenKind::KwAwait),
            "其中" => Some(TokenKind::KwWhere),
            "移动" => Some(TokenKind::KwMove),
            "引用" => Some(TokenKind::KwRef),
            "空" => Some(TokenKind::KwUnit),
            "_" => Some(TokenKind::Underscore),
            _ => None,
        }
    }
}
