//! 锈语 (Xiuyu) 类型检查与推导器（由 Wave 1 Worker 3 完善）。

use xiuyu_ast::Program;
use xiuyu_hir::{resolve_program, TypeckOutput};

pub fn check_program(program: &Program) -> TypeckOutput {
    let (hir, diagnostics) = resolve_program(program);
    TypeckOutput {
        hir,
        expr_types: Default::default(),
        var_types: Default::default(),
        diagnostics,
    }
}
