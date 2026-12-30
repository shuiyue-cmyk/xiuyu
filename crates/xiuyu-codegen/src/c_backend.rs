//! C99 原生代码生成后端（由 Wave 2 Worker 5 完善）。

use std::path::Path;
use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;

pub fn emit_c99(_program: &Program, _typed: &TypeckOutput) -> Result<String, String> {
    Ok("int main(void) { return 0; }\n".to_string())
}

pub fn compile_c99_to_binary(_c_source: &str, _out_exe: &Path) -> Result<(), String> {
    Err("C99 后端尚未实现".to_string())
}
