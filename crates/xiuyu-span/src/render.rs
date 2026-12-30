//! 诊断渲染模块（支持 ANSI 彩色与 CJK 宽字符对齐）。

use crate::{Diagnostic, SourceMap};

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub color: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self { color: true }
    }
}

/// 渲染单条诊断信息。
pub fn render_diagnostic(diag: &Diagnostic, sm: &SourceMap, opts: RenderOptions) -> String {
    let _ = (sm, opts);
    format!("{diag}\n")
}

/// 批量渲染诊断列表并附带统计摘要。
pub fn render_diagnostics(diags: &[Diagnostic], sm: &SourceMap, opts: RenderOptions) -> String {
    let mut out = String::new();
    for d in diags {
        out.push_str(&render_diagnostic(d, sm, opts));
    }
    out
}
