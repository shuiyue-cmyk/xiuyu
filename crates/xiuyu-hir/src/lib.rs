//! 锈语 (Xiuyu) HIR、类型系统表示与名称解析契约。

use std::collections::HashMap;
use std::fmt;
use xiuyu_ast::Program;
use xiuyu_span::{Diagnostic, Span};

pub mod resolve;
pub use resolve::resolve_program;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SymbolId(pub u32);

/// 锈语静态类型表示。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int(IntWidth),
    UInt(IntWidth),
    Float(FloatWidth),
    Bool,
    Char,
    Unit,
    String,
    Str,
    Never,
    Ref {
        is_mut: bool,
        inner: Box<Type>,
    },
    Tuple(Vec<Type>),
    Array(Box<Type>, usize),
    Slice(Box<Type>),
    Vec(Box<Type>),
    Box(Box<Type>),
    Option(Box<Type>),
    Result(Box<Type>, Box<Type>),
    Struct {
        name: String,
        args: Vec<Type>,
    },
    Enum {
        name: String,
        args: Vec<Type>,
    },
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
    },
    TypeParam(String),
    Unknown,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntWidth {
    I8,
    I16,
    I32,
    I64,
    Isize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FloatWidth {
    F32,
    F64,
}

impl Type {
    /// 判断该类型在锈语所有权模型中是否具有 Copy 语义。
    pub fn is_copy(&self) -> bool {
        match self {
            Type::Int(_)
            | Type::UInt(_)
            | Type::Float(_)
            | Type::Bool
            | Type::Char
            | Type::Unit
            | Type::Never
            | Type::Fn { .. } => true,
            Type::Ref { is_mut, .. } => !is_mut,
            Type::Tuple(elems) => elems.iter().all(Type::is_copy),
            Type::Array(elem, _) => elem.is_copy(),
            Type::Option(inner) => inner.is_copy(),
            Type::Result(ok, err) => ok.is_copy() && err.is_copy(),
            Type::String
            | Type::Str
            | Type::Vec(_)
            | Type::Box(_)
            | Type::Struct { .. }
            | Type::Enum { .. }
            | Type::Slice(_)
            | Type::TypeParam(_) => false,
            Type::Unknown | Type::Error => true,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Type::Int(_) | Type::UInt(_) | Type::Float(_))
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, Type::Int(_) | Type::UInt(_))
    }

    /// 将内置中文类型名称映射为 Type。
    pub fn from_builtin_name(name: &str) -> Option<Type> {
        match name {
            "整8" | "i8" => Some(Type::Int(IntWidth::I8)),
            "整16" | "i16" => Some(Type::Int(IntWidth::I16)),
            "整32" | "i32" => Some(Type::Int(IntWidth::I32)),
            "整64" | "整数" | "i64" => Some(Type::Int(IntWidth::I64)),
            "整长" | "isize" => Some(Type::Int(IntWidth::Isize)),
            "无8" | "u8" => Some(Type::UInt(IntWidth::I8)),
            "无16" | "u16" => Some(Type::UInt(IntWidth::I16)),
            "无32" | "u32" => Some(Type::UInt(IntWidth::I32)),
            "无64" | "u64" => Some(Type::UInt(IntWidth::I64)),
            "无长" | "usize" => Some(Type::UInt(IntWidth::Isize)),
            "浮32" | "f32" => Some(Type::Float(FloatWidth::F32)),
            "浮64" | "浮点" | "f64" => Some(Type::Float(FloatWidth::F64)),
            "布尔" | "bool" => Some(Type::Bool),
            "字符" | "char" => Some(Type::Char),
            "空" => Some(Type::Unit),
            "字串" | "String" => Some(Type::String),
            "串片" | "str" => Some(Type::Str),
            _ => None,
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Int(IntWidth::I8) => write!(f, "整8"),
            Type::Int(IntWidth::I16) => write!(f, "整16"),
            Type::Int(IntWidth::I32) => write!(f, "整32"),
            Type::Int(IntWidth::I64) => write!(f, "整64"),
            Type::Int(IntWidth::Isize) => write!(f, "整长"),
            Type::UInt(IntWidth::I8) => write!(f, "无8"),
            Type::UInt(IntWidth::I16) => write!(f, "无16"),
            Type::UInt(IntWidth::I32) => write!(f, "无32"),
            Type::UInt(IntWidth::I64) => write!(f, "无64"),
            Type::UInt(IntWidth::Isize) => write!(f, "无长"),
            Type::Float(FloatWidth::F32) => write!(f, "浮32"),
            Type::Float(FloatWidth::F64) => write!(f, "浮64"),
            Type::Bool => write!(f, "布尔"),
            Type::Char => write!(f, "字符"),
            Type::Unit => write!(f, "空"),
            Type::String => write!(f, "字串"),
            Type::Str => write!(f, "串片"),
            Type::Never => write!(f, "!"),
            Type::Ref { is_mut: false, inner } => write!(f, "&{inner}"),
            Type::Ref { is_mut: true, inner } => write!(f, "&可变 {inner}"),
            Type::Tuple(elems) => {
                write!(f, "(")?;
                for (i, e) in elems.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{e}")?;
                }
                write!(f, ")")
            }
            Type::Array(elem, len) => write!(f, "[{elem}; {len}]"),
            Type::Slice(elem) => write!(f, "[{elem}]"),
            Type::Vec(elem) => write!(f, "向量<{elem}>"),
            Type::Box(elem) => write!(f, "箱<{elem}>"),
            Type::Option(elem) => write!(f, "选项<{elem}>"),
            Type::Result(ok, err) => write!(f, "结果<{ok}, {err}>"),
            Type::Struct { name, args } | Type::Enum { name, args } => {
                write!(f, "{name}")?;
                if !args.is_empty() {
                    write!(f, "<")?;
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{a}")?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            Type::Fn { params, ret } => {
                write!(f, "函数(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") -> {ret}")
            }
            Type::TypeParam(n) => write!(f, "{n}"),
            Type::Unknown => write!(f, "{{未知}}"),
            Type::Error => write!(f, "{{错误}}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    pub has_self: bool,
    pub self_is_mut: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub name: String,
    pub generics: Vec<String>,
    pub fields: Vec<(String, Type)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub name: String,
    pub generics: Vec<String>,
    pub variants: Vec<(String, Vec<Type>)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitInfo {
    pub name: String,
    pub methods: Vec<FnSig>,
    pub span: Span,
}

/// 名称解析与符号表产物（HIR 索引层）。
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    pub functions: HashMap<String, FnSig>,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub traits: HashMap<String, TraitInfo>,
    /// `(类型名, 方法名) -> FnSig`
    pub methods: HashMap<(String, String), FnSig>,
    /// 常量名 -> Type
    pub consts: HashMap<String, Type>,
    /// 类型别名 -> Type
    pub type_aliases: HashMap<String, Type>,
}

/// 类型检查输出：包含推导出的表达式/变量类型（供 Borrowck / MIR / Codegen / LSP 共享）。
#[derive(Debug, Clone, Default)]
pub struct TypeckOutput {
    pub hir: HirProgram,
    /// Span -> 推导类型
    pub expr_types: HashMap<(usize, usize), Type>,
    /// `(函数名, 变量名)` -> `(Type, is_mut)`
    pub var_types: HashMap<(String, String), (Type, bool)>,
    pub diagnostics: Vec<Diagnostic>,
}

impl TypeckOutput {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == xiuyu_span::Severity::Error)
    }
}

pub fn check_empty_program(_p: &Program) -> bool {
    _p.items.is_empty()
}
