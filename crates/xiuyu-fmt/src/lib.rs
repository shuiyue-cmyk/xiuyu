//! 锈语 (Xiuyu) 代码格式化器（由 Wave 2 Worker 6 完善）。

use xiuyu_ast::Program;
use xiuyu_span::FileId;

pub fn format_program(_program: &Program) -> String {
    String::new()
}

pub fn format_source(source: &str) -> Result<String, String> {
    let (program, diags) = xiuyu_parser::parse_source(FileId(0), source);
    if !diags.is_empty() {
        return Err(format!("格式化失败：存在 {} 个语法错误", diags.len()));
    }
    Ok(format_program(&program))
}
