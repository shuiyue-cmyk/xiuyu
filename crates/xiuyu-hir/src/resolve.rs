//! 名称解析与 HIR 降级（由 Wave 1 Worker 3 完善）。

use crate::HirProgram;
use xiuyu_ast::Program;
use xiuyu_span::Diagnostic;

pub fn resolve_program(_program: &Program) -> (HirProgram, Vec<Diagnostic>) {
    (HirProgram::default(), Vec::new())
}
