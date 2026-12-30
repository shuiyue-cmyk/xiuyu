//! 锈语 (Xiuyu) 双后端代码生成器：
//! 1. C99 原生后端（生成 C99 并调用 GCC 编译为独立原生可执行文件）
//! 2. Rust 转译后端（生成地道 Rust 源码并调用 rustc 编译，支持逆向 .rs -> .xy 转译）

use std::path::Path;
use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;

pub mod c_backend;
pub mod rust_backend;
pub mod rs_to_xy;

#[cfg(test)]
pub(crate) mod test_support;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Mir,
    C99,
    Rust,
}

pub fn emit_c99(program: &Program, typed: &TypeckOutput) -> Result<String, String> {
    c_backend::emit_c99(program, typed)
}

pub fn emit_rust(program: &Program, typed: &TypeckOutput) -> Result<String, String> {
    rust_backend::emit_rust(program, typed)
}

pub fn compile_c99_to_binary(c_source: &str, out_exe: &Path) -> Result<(), String> {
    c_backend::compile_c99_to_binary(c_source, out_exe)
}

pub fn compile_rust_to_binary(rs_source: &str, out_exe: &Path) -> Result<(), String> {
    rust_backend::compile_rust_to_binary(rs_source, out_exe)
}

pub fn transpile_rs_to_xiuyu(rs_source: &str) -> String {
    rs_to_xy::transpile_rs_to_xiuyu(rs_source)
}
