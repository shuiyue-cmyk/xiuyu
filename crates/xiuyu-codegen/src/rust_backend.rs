//! Rust 转译代码生成后端（由 Wave 2 Worker 5 完善）。

use std::path::Path;
use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;

pub fn emit_rust(_program: &Program, _typed: &TypeckOutput) -> Result<String, String> {
    Ok("fn main() {}\n".to_string())
}

pub fn compile_rust_to_binary(_rs_source: &str, _out_exe: &Path) -> Result<(), String> {
    Err("Rust 后端尚未实现".to_string())
}
