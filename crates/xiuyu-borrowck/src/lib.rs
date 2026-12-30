//! 锈语 (Xiuyu) 所有权、可变性与借用检查器。
//!
//! 本检查器对 `Program` 中每个顶层函数与 `实现` 块方法执行：
//! - 不可变变量修改检查（`锈0384`）
//! - 所有权 Move 检查（`锈0382`）
//! - 可变借用权限检查（`锈0596`）
//! - 借用冲突检查（`锈0499` / `锈0502`）
//! - 借用期间移动/修改检查（`锈0505` / `锈0506`）
//! - 悬垂引用检查（`锈0597`）

use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;
use xiuyu_span::Diagnostic;

mod checker;

#[cfg(test)]
mod tests;

pub fn check_borrows(program: &Program, typed: &TypeckOutput) -> Vec<Diagnostic> {
    checker::check_borrows(program, typed)
}
