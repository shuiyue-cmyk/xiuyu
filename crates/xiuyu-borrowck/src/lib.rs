//! 锈语 (Xiuyu) 所有权与借用检查器（由 Wave 1 Worker 4 完善）。

use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;
use xiuyu_span::Diagnostic;

pub fn check_borrows(_program: &Program, _typed: &TypeckOutput) -> Vec<Diagnostic> {
    Vec::new()
}
