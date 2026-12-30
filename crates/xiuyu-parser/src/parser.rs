//! 语法分析器核心实现（由 Wave 1 Worker 2 完善）。

use xiuyu_ast::Program;
use xiuyu_lexer::Token;
use xiuyu_span::{Diagnostic, FileId, Span};

pub fn parse_tokens(file: FileId, _tokens: &[Token]) -> (Program, Vec<Diagnostic>) {
    (
        Program {
            items: Vec::new(),
            span: Span::new(file, 0, 0),
        },
        Vec::new(),
    )
}
