//! 锈语 (Xiuyu) MIR（中级中间表示）与内建解释器契约。

use std::collections::HashMap;
use std::fmt;
use xiuyu_ast::Program;
use xiuyu_hir::TypeckOutput;
use xiuyu_span::Diagnostic;

pub mod interp;
pub mod lower;

pub use interp::{interpret, interpret_with_output, ExecResult};
pub use lower::lower_to_mir;

/// MIR 运行时值表示。
#[derive(Debug, Clone, PartialEq)]
pub enum MirValue {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(String),
    Tuple(Vec<MirValue>),
    Array(Vec<MirValue>),
    Struct {
        name: String,
        fields: HashMap<String, MirValue>,
    },
    Enum {
        enum_name: String,
        variant: String,
        fields: Vec<MirValue>,
    },
    Range {
        start: i64,
        end: i64,
        inclusive: bool,
    },
    /// 指向解释器变量槽的引用
    Ref(String),
}

impl fmt::Display for MirValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirValue::Unit => write!(f, "()"),
            MirValue::Int(v) => write!(f, "{v}"),
            MirValue::Float(v) => write!(f, "{v}"),
            MirValue::Bool(true) => write!(f, "真"),
            MirValue::Bool(false) => write!(f, "假"),
            MirValue::Char(c) => write!(f, "{c}"),
            MirValue::Str(s) => write!(f, "{s}"),
            MirValue::Tuple(vs) => {
                write!(f, "(")?;
                for (i, v) in vs.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, ")")
            }
            MirValue::Array(vs) => {
                write!(f, "[")?;
                for (i, v) in vs.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "]")
            }
            MirValue::Struct { name, fields } => {
                write!(f, "{name} {{ ")?;
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort();
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: {}", fields[*k])?;
                }
                write!(f, " }}")
            }
            MirValue::Enum {
                enum_name,
                variant,
                fields,
            } => {
                if enum_name.is_empty() {
                    write!(f, "{variant}")?;
                } else {
                    write!(f, "{enum_name}::{variant}")?;
                }
                if !fields.is_empty() {
                    write!(f, "(")?;
                    for (i, v) in fields.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{v}")?;
                    }
                    write!(f, ")")?;
                }
                Ok(())
            }
            MirValue::Range {
                start,
                end,
                inclusive,
            } => {
                if *inclusive {
                    write!(f, "{start}..={end}")
                } else {
                    write!(f, "{start}..{end}")
                }
            }
            MirValue::Ref(name) => write!(f, "&{name}"),
        }
    }
}

/// MIR 模块表示（包含函数表、方法表、常量表以及简化 CFG 摘要，便于 dump 与解释执行）。
#[derive(Debug, Clone)]
pub struct MirModule {
    pub program: Program,
    pub functions: Vec<MirFuncSummary>,
    pub mir_dump: String,
}

#[derive(Debug, Clone)]
pub struct MirFuncSummary {
    pub name: String,
    pub params: Vec<String>,
    pub basic_blocks: usize,
}

pub fn check_mir(_program: &Program, _typed: &TypeckOutput) -> Vec<Diagnostic> {
    Vec::new()
}
