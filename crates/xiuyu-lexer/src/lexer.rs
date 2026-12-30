//! 词法分析器实现（由 Wave 1 Worker 1 完善）。

use crate::token::{Token, TokenKind};
use xiuyu_span::{Diagnostic, FileId, Span};

pub fn lex(file: FileId, source: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let end = source.len();
    (vec![Token::new(TokenKind::Eof, Span::new(file, end, end), "")], Vec::new())
}
