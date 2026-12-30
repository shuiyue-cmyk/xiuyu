//! MIR 解释器（由 Wave 1 Worker 4 完善）。

use crate::{MirModule, MirValue};

#[derive(Debug, Clone)]
pub struct ExecResult {
    pub value: MirValue,
    pub stdout: String,
    pub exit_code: i32,
}

pub fn interpret(module: &MirModule) -> Result<ExecResult, String> {
    interpret_with_output(module, false)
}

pub fn interpret_with_output(_module: &MirModule, _print_live: bool) -> Result<ExecResult, String> {
    Ok(ExecResult {
        value: MirValue::Unit,
        stdout: String::new(),
        exit_code: 0,
    })
}
