//! 词法作用域栈。

use std::collections::HashMap;

use xiuyu_hir::Type;
use xiuyu_span::Span;

/// 词法作用域中的变量信息。
#[derive(Debug, Clone)]
pub struct VarInfo {
    pub ty: Type,
    pub is_mut: bool,
    pub span: Span,
}

/// 词法作用域栈（支持嵌套作用域与变量遮蔽）。
#[derive(Debug, Clone, Default)]
pub struct ScopeStack {
    scopes: Vec<HashMap<String, VarInfo>>,
}

impl ScopeStack {
    pub fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
        }
    }

    /// 进入一个新的嵌套作用域。
    pub fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }

    /// 离开当前作用域。
    pub fn pop(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    /// 在当前作用域中定义变量。
    pub fn insert(&mut self, name: String, info: VarInfo) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, info);
        }
    }

    /// 从内向外查找变量。
    pub fn lookup(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    /// 当前作用域嵌套深度。
    pub fn depth(&self) -> usize {
        self.scopes.len()
    }
}
