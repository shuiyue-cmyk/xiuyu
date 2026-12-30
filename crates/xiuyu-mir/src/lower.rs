//! AST/HIR -> MIR 降级（由 Wave 1 Worker 4 完善）。

use crate::MirModule;
use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;

pub fn lower_to_mir(program: &Program, _typed: &TypeckOutput) -> MirModule {
    MirModule {
        program: program.clone(),
        functions: Vec::new(),
        mir_dump: String::new(),
    }
}
