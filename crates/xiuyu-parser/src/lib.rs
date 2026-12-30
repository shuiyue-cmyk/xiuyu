//! 锈语 (Xiuyu) 语法分析器（递归下降 + Pratt 表达式解析器）。

use xiuyu_ast::Program;
use xiuyu_span::{Diagnostic, FileId, Span};

pub mod parser;
pub use parser::parse_tokens;

/// 便捷入口：直接从源码词法+语法解析。
pub fn parse_source(file: FileId, source: &str) -> (Program, Vec<Diagnostic>) {
    let (tokens, mut diags) = xiuyu_lexer::lex(file, source);
    let (program, parse_diags) = parse_tokens(file, &tokens);
    diags.extend(parse_diags);
    (program, diags)
}

pub fn empty_program(file: FileId) -> Program {
    Program {
        items: Vec::new(),
        span: Span::new(file, 0, 0),
    }
}
