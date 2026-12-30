//! 锈语 (Xiuyu) 类型检查与推导器。
//!
//! 入口为 [`check_program`]：先调用 `xiuyu-hir` 完成名称解析，再对每个函数、
//! 方法、特质默认方法、常量进行完整的类型检查，并输出：
//! - `HirProgram`（符号表与签名）；
//! - `var_types`（`(函数名, 变量名) -> (Type, is_mut)`）；
//! - `expr_types`（`(span.start, span.end) -> Type`）；
//! - 全中文诊断列表 `diagnostics`。

use std::collections::HashMap;

use xiuyu_ast::{Item, ItemKind, Program};
use xiuyu_hir::resolve::resolve_program;
use xiuyu_hir::TypeckOutput;

pub mod checker;
pub mod scope;
pub mod type_utils;

#[cfg(test)]
mod tests;

pub use checker::TypeChecker;
pub use scope::{ScopeStack, VarInfo};

/// 对程序执行名称解析与完整类型检查。
pub fn check_program(program: &Program) -> TypeckOutput {
    let (hir, diagnostics) = resolve_program(program);
    let mut alias_generics: HashMap<String, Vec<String>> = HashMap::new();
    collect_alias_generics(&program.items, &mut alias_generics);
    let mut checker = TypeChecker::new(&hir, diagnostics, alias_generics);
    checker.run(program);
    let expr_types = std::mem::take(&mut checker.expr_types);
    let var_types = std::mem::take(&mut checker.var_types);
    let diagnostics = std::mem::take(&mut checker.diagnostics);
    drop(checker);
    TypeckOutput {
        hir,
        expr_types,
        var_types,
        diagnostics,
    }
}

fn collect_alias_generics(items: &[Item], out: &mut HashMap<String, Vec<String>>) {
    for item in items {
        match &item.kind {
            ItemKind::TypeAlias(a) => {
                let names: Vec<String> = a
                    .generics
                    .iter()
                    .filter(|g| !g.is_lifetime)
                    .map(|g| g.name.name.clone())
                    .collect();
                out.insert(a.name.name.clone(), names);
            }
            ItemKind::Mod(m) => {
                if let Some(inner) = &m.items {
                    collect_alias_generics(inner, out);
                }
            }
            _ => {}
        }
    }
}
