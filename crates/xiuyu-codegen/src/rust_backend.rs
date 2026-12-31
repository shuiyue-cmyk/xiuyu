//! Rust 转译后端：将锈语 AST 转译为干净、可直接通过 `rustc` 编译的 Rust 源码。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path as StdPath;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use xiuyu_ast::*;
use xiuyu_hir::resolve::impl_target_key;
use xiuyu_hir::{FloatWidth, IntWidth, Type, TypeckOutput};

/// 纯标准库运行时辅助函数：为自举阶段所需的内建全局函数与字串字节方法提供实现。
const BUILTIN_HELPERS: &str = r#"fn __xy_args() -> Vec<String> {
    std::env::args().collect()
}

fn __xy_read_file(path: impl AsRef<str>) -> Result<String, String> {
    let path = path.as_ref();
    std::fs::read_to_string(path).map_err(|e| format!("无法读取文件 `{}`：{}", path, e))
}

fn __xy_write_file(path: impl AsRef<str>, content: impl AsRef<str>) -> Result<(), String> {
    let path = path.as_ref();
    std::fs::write(path, content.as_ref()).map_err(|e| format!("无法写入文件 `{}`：{}", path, e))
}

fn __xy_exec(program: impl AsRef<str>, args: impl AsRef<[String]>) -> i64 {
    match std::process::Command::new(program.as_ref())
        .args(args.as_ref())
        .status()
    {
        Ok(status) => status.code().map(|c| c as i64).unwrap_or(-1),
        Err(_) => -1,
    }
}

fn __xy_exit(code: i64) {
    std::process::exit(code as i32)
}

fn __xy_i64_to_string(value: i64) -> String {
    value.to_string()
}

fn __xy_string_to_i64(text: impl AsRef<str>) -> i64 {
    text.as_ref().trim().parse::<i64>().unwrap_or(0)
}

fn __xy_str_byte_len(text: impl AsRef<str>) -> i64 {
    text.as_ref().len() as i64
}

fn __xy_str_byte_at(text: impl AsRef<str>, index: i64) -> i64 {
    if index < 0 {
        return -1;
    }
    text.as_ref()
        .as_bytes()
        .get(index as usize)
        .map(|&b| b as i64)
        .unwrap_or(-1)
}

fn __xy_str_slice(text: impl AsRef<str>, start: i64, end: i64) -> String {
    if start < 0 || end < 0 || start > end {
        return String::new();
    }
    let text = text.as_ref();
    match text.get(start as usize..end as usize) {
        Some(part) => part.to_string(),
        None => String::new(),
    }
}

fn __xy_str_push_byte(text: &mut String, byte: i64) {
    if (0..=127).contains(&byte) {
        text.push(byte as u8 as char);
    }
}

fn __xy_str_eq(a: impl AsRef<str>, b: impl AsRef<str>) -> bool {
    a.as_ref() == b.as_ref()
}

"#;

pub fn emit_rust(program: &Program, typed: &TypeckOutput) -> Result<String, String> {
    let (fn_params, method_params, enum_params, struct_fields) = collect_program_meta(program);
    let gen = RustGen {
        typed,
        fn_params,
        method_params,
        enum_params,
        struct_fields,
    };
    let mut out = String::new();
    out.push_str("#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals, dead_code, unused_variables, unused_mut, unused_parens, unreachable_code)]\n\n");
    out.push_str(BUILTIN_HELPERS);
    for item in &program.items {
        gen.emit_item(item, &mut out, 0)?;
        out.push('\n');
    }
    Ok(out)
}

struct RustGen<'a> {
    typed: &'a TypeckOutput,
    fn_params: HashMap<String, Vec<Option<Type>>>,
    method_params: HashMap<(String, String), Vec<Option<Type>>>,
    enum_params: HashMap<(String, String), Vec<Option<Type>>>,
    struct_fields: HashMap<String, Vec<(String, Option<Type>)>>,
}

fn type_name_of(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeKind::Path(p) => p.last_name().unwrap_or("").to_string(),
        TypeKind::Ref { inner, .. } => type_name_of(inner),
        _ => String::new(),
    }
}

fn type_expr_hint(ty: &TypeExpr) -> Option<Type> {
    match &ty.kind {
        TypeKind::Path(p) => {
            let seg = p.segments.last()?;
            let name = seg.ident.name.as_str();
            let arg = |i: usize| -> Type {
                seg.generics
                    .get(i)
                    .and_then(type_expr_hint)
                    .unwrap_or(Type::Unknown)
            };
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
                "空" | "()" => Some(Type::Unit),
                "字串" | "String" => Some(Type::String),
                "串片" | "str" => Some(Type::Str),
                "向量" | "Vec" => Some(Type::Vec(Box::new(arg(0)))),
                "箱" | "Box" => Some(Type::Box(Box::new(arg(0)))),
                "选项" | "Option" => Some(Type::Option(Box::new(arg(0)))),
                "结果" | "Result" => Some(Type::Result(Box::new(arg(0)), Box::new(arg(1)))),
                other => Some(Type::Struct {
                    name: other.to_string(),
                    args: seg
                        .generics
                        .iter()
                        .map(|g| type_expr_hint(g).unwrap_or(Type::Unknown))
                        .collect(),
                }),
            }
        }
        TypeKind::Ref { is_mut, inner, .. } => Some(Type::Ref {
            is_mut: *is_mut,
            inner: Box::new(type_expr_hint(inner).unwrap_or(Type::Unknown)),
        }),
        TypeKind::Tuple(ts) => Some(Type::Tuple(
            ts.iter()
                .map(|t| type_expr_hint(t).unwrap_or(Type::Unknown))
                .collect(),
        )),
        TypeKind::Array { elem, len } => Some(Type::Array(
            Box::new(type_expr_hint(elem).unwrap_or(Type::Unknown)),
            *len,
        )),
        TypeKind::Slice(elem) => Some(Type::Slice(Box::new(
            type_expr_hint(elem).unwrap_or(Type::Unknown),
        ))),
        TypeKind::Unit => Some(Type::Unit),
        TypeKind::SelfType | TypeKind::FnPtr { .. } | TypeKind::Infer => None,
    }
}

type MetaTuple = (
    HashMap<String, Vec<Option<Type>>>,
    HashMap<(String, String), Vec<Option<Type>>>,
    HashMap<(String, String), Vec<Option<Type>>>,
    HashMap<String, Vec<(String, Option<Type>)>>,
);

fn collect_program_meta(program: &Program) -> MetaTuple {
    let mut fn_params = HashMap::new();
    let mut method_params = HashMap::new();
    let mut enum_params = HashMap::new();
    let mut struct_fields = HashMap::new();
    collect_items_meta(
        &program.items,
        &mut fn_params,
        &mut method_params,
        &mut enum_params,
        &mut struct_fields,
    );
    (fn_params, method_params, enum_params, struct_fields)
}

fn collect_items_meta(
    items: &[Item],
    fn_params: &mut HashMap<String, Vec<Option<Type>>>,
    method_params: &mut HashMap<(String, String), Vec<Option<Type>>>,
    enum_params: &mut HashMap<(String, String), Vec<Option<Type>>>,
    struct_fields: &mut HashMap<String, Vec<(String, Option<Type>)>>,
) {
    for it in items {
        match &it.kind {
            ItemKind::Fn(f) => {
                let ps = f
                    .params
                    .iter()
                    .filter(|p| matches!(p, FnParam::Typed { .. }))
                    .map(|p| match p {
                        FnParam::Typed { ty, .. } => type_expr_hint(ty),
                        FnParam::SelfParam { .. } => None,
                    })
                    .collect();
                fn_params.insert(f.name.name.clone(), ps);
            }
            ItemKind::Impl(im) => {
                let tname = type_name_of(&im.target_ty);
                for m in &im.methods {
                    let ps = m
                        .params
                        .iter()
                        .filter(|p| matches!(p, FnParam::Typed { .. }))
                        .map(|p| match p {
                            FnParam::Typed { ty, .. } => type_expr_hint(ty),
                            FnParam::SelfParam { .. } => None,
                        })
                        .collect();
                    method_params.insert((tname.clone(), m.name.name.clone()), ps);
                }
            }
            ItemKind::Enum(e) => {
                for v in &e.variants {
                    match &v.kind {
                        VariantKind::Unit => {}
                        VariantKind::Tuple(tys) => {
                            enum_params.insert(
                                (e.name.name.clone(), v.name.name.clone()),
                                tys.iter().map(type_expr_hint).collect(),
                            );
                        }
                        VariantKind::Struct(fields) => {
                            let fmap: Vec<(String, Option<Type>)> = fields
                                .iter()
                                .map(|f| (f.name.name.clone(), type_expr_hint(&f.ty)))
                                .collect();
                            struct_fields.insert(
                                format!("{}::{}", e.name.name, v.name.name),
                                fmap.clone(),
                            );
                            struct_fields.insert(v.name.name.clone(), fmap);
                        }
                    }
                }
            }
            ItemKind::Struct(s) => {
                struct_fields.insert(
                    s.name.name.clone(),
                    s.fields
                        .iter()
                        .map(|f| (f.name.name.clone(), type_expr_hint(&f.ty)))
                        .collect(),
                );
            }
            ItemKind::Mod(m) => {
                if let Some(inner) = &m.items {
                    collect_items_meta(
                        inner,
                        fn_params,
                        method_params,
                        enum_params,
                        struct_fields,
                    );
                }
            }
            _ => {}
        }
    }
}

fn peel_ref_type(t: &Type) -> &Type {
    let mut cur = t;
    while let Type::Ref { inner, .. } = cur {
        cur = inner;
    }
    cur
}

fn ctor_kind(callee: &Expr) -> Option<&'static str> {
    let p = match &callee.kind {
        ExprKind::Path(p) => p,
        _ => return None,
    };
    match p.full_name().as_str() {
        "有" | "选项::有" => Some("some"),
        "无" | "选项::无" => Some("none"),
        "成功" | "结果::成功" => Some("ok"),
        "失败" | "结果::失败" => Some("err"),
        _ => None,
    }
}

fn is_builtin_method_name(m: &str) -> bool {
    matches!(
        m,
        "长度" | "字节长度" | "字节长" | "按字节取" | "切片" | "推入字节" | "等于"
            | "克隆" | "追加" | "包含" | "为空" | "推入" | "弹出"
            | "获取" | "清空" | "清除" | "移除" | "插入" | "反转" | "排序" | "首"
            | "尾" | "连接" | "是有" | "是无" | "解包" | "解包或" | "解包错"
            | "是成功" | "是失败" | "转大写" | "转小写" | "分割" | "替换"
            | "转为整数" | "解析整数" | "转为浮点数" | "解析浮点数" | "绝对值"
            | "转为字串" | "转字串" | "取整"
    )
}

fn indent_str(n: usize) -> String {
    "    ".repeat(n)
}

fn rust_string_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn rust_char_literal(c: char) -> String {
    match c {
        '\'' => "'\\''".to_string(),
        '\\' => "'\\\\'".to_string(),
        '\n' => "'\\n'".to_string(),
        '\r' => "'\\r'".to_string(),
        '\t' => "'\\t'".to_string(),
        '\0' => "'\\0'".to_string(),
        c if (c as u32) < 0x20 => format!("'\\u{{{:x}}}'", c as u32),
        c => format!("'{}'", c),
    }
}

fn map_type_name(name: &str) -> String {
    match name {
        "整8" => "i8",
        "整16" => "i16",
        "整32" => "i32",
        "整64" | "整数" => "i64",
        "整长" => "isize",
        "无8" => "u8",
        "无16" => "u16",
        "无32" => "u32",
        "无64" => "u64",
        "无长" => "usize",
        "浮32" => "f32",
        "浮64" | "浮点" => "f64",
        "布尔" => "bool",
        "字符" => "char",
        "空" => "()",
        "字串" => "String",
        "串片" => "str",
        "向量" => "Vec",
        "箱" => "Box",
        "选项" => "Option",
        "结果" => "Result",
        "本型" => "Self",
        other => other,
    }
    .to_string()
}

fn map_ident_segment(name: &str) -> String {
    match name {
        "本型" => "Self".to_string(),
        "自身" => "self".to_string(),
        other => other.to_string(),
    }
}

fn map_builtin_variant_path(p: &Path) -> Option<&'static str> {
    let full = p.full_name();
    match full.as_str() {
        "选项::有" | "有" => Some("Some"),
        "选项::无" | "无" => Some("None"),
        "结果::成功" | "成功" => Some("Ok"),
        "结果::失败" | "失败" => Some("Err"),
        _ => None,
    }
}

fn is_block_like_expr(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Block(_)
            | ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Loop { .. }
            | ExprKind::While { .. }
            | ExprKind::For { .. }
            | ExprKind::Unsafe(_)
    )
}

impl<'a> RustGen<'a> {
    fn expr_type(&self, e: &Expr) -> Option<&Type> {
        self.typed.expr_types.get(&(e.span.start, e.span.end))
    }

    fn emit_type_path(&self, p: &Path) -> String {
        let mut parts = Vec::new();
        for seg in &p.segments {
            let mapped = map_type_name(&seg.ident.name);
            if seg.generics.is_empty() {
                parts.push(mapped);
            } else {
                let args = seg
                    .generics
                    .iter()
                    .map(|g| self.emit_type(g))
                    .collect::<Vec<_>>()
                    .join(", ");
                parts.push(format!("{}<{}>", mapped, args));
            }
        }
        parts.join("::")
    }

    fn emit_type(&self, ty: &TypeExpr) -> String {
        match &ty.kind {
            TypeKind::Path(p) => self.emit_type_path(p),
            TypeKind::Ref {
                lifetime,
                is_mut,
                inner,
            } => {
                let lt = lifetime
                    .as_ref()
                    .map(|l| format!("'{} ", l))
                    .unwrap_or_default();
                let m = if *is_mut { "mut " } else { "" };
                format!("&{}{}{}", lt, m, self.emit_type(inner))
            }
            TypeKind::Tuple(tys) => {
                if tys.is_empty() {
                    "()".to_string()
                } else if tys.len() == 1 {
                    format!("({},)", self.emit_type(&tys[0]))
                } else {
                    let parts = tys
                        .iter()
                        .map(|t| self.emit_type(t))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("({})", parts)
                }
            }
            TypeKind::Array { elem, len } => format!("[{}; {}]", self.emit_type(elem), len),
            TypeKind::Slice(elem) => format!("[{}]", self.emit_type(elem)),
            TypeKind::FnPtr { params, ret } => {
                let ps = params
                    .iter()
                    .map(|p| self.emit_type(p))
                    .collect::<Vec<_>>()
                    .join(", ");
                match ret {
                    Some(r) if !matches!(r.kind, TypeKind::Unit) => {
                        format!("fn({}) -> {}", ps, self.emit_type(r))
                    }
                    _ => format!("fn({})", ps),
                }
            }
            TypeKind::Unit => "()".to_string(),
            TypeKind::SelfType => "Self".to_string(),
            TypeKind::Infer => "_".to_string(),
        }
    }

    fn emit_generics(&self, generics: &[GenericParam]) -> String {
        if generics.is_empty() {
            return String::new();
        }
        let parts: Vec<String> = generics
            .iter()
            .map(|g| {
                if g.is_lifetime {
                    format!("'{}", g.name.name)
                } else if g.bounds.is_empty() {
                    g.name.name.clone()
                } else {
                    let bs = g
                        .bounds
                        .iter()
                        .map(|b| self.emit_type_path(b))
                        .collect::<Vec<_>>()
                        .join(" + ");
                    format!("{}: {}", g.name.name, bs)
                }
            })
            .collect();
        format!("<{}>", parts.join(", "))
    }

    fn emit_params(&self, params: &[FnParam]) -> String {
        let parts: Vec<String> = params
            .iter()
            .map(|p| match p {
                FnParam::SelfParam { is_ref, is_mut, .. } => {
                    if *is_ref {
                        if *is_mut {
                            "&mut self".to_string()
                        } else {
                            "&self".to_string()
                        }
                    } else if *is_mut {
                        "mut self".to_string()
                    } else {
                        "self".to_string()
                    }
                }
                FnParam::Typed {
                    name, is_mut, ty, ..
                } => {
                    let m = if *is_mut { "mut " } else { "" };
                    format!("{}{}: {}", m, name.name, self.emit_type(ty))
                }
            })
            .collect();
        parts.join(", ")
    }

    fn emit_fn(
        &self,
        f: &FnItem,
        out: &mut String,
        ind: usize,
        vis: &str,
        is_main: bool,
    ) -> Result<(), String> {
        let pad = indent_str(ind);
        let name = if is_main {
            "main".to_string()
        } else {
            f.name.name.clone()
        };
        let mut prefix = format!("{}{}", pad, vis);
        if f.is_async {
            prefix.push_str("async ");
        }
        if f.is_unsafe {
            prefix.push_str("unsafe ");
        }
        let generics = self.emit_generics(&f.generics);
        let ret = match &f.ret_ty {
            Some(t) => format!(" -> {}", self.emit_type(t)),
            None => String::new(),
        };
        let sig = format!("{}fn {}{}({}){}", prefix, name, generics, self.emit_params(&f.params), ret);
        match &f.body {
            Some(b) => {
                let body = self.emit_block(b, ind);
                writeln!(out, "{} {}", sig, body).unwrap();
            }
            None => {
                writeln!(out, "{};", sig).unwrap();
            }
        }
        Ok(())
    }

    fn emit_item(&self, item: &Item, out: &mut String, ind: usize) -> Result<(), String> {
        let pad = indent_str(ind);
        let is_pub = matches!(item.vis, Visibility::Public);
        match &item.kind {
            ItemKind::Fn(f) => {
                if f.name.name == "主" {
                    self.emit_fn(f, out, ind, "", true)?;
                } else {
                    let vis = if is_pub { "pub " } else { "" };
                    self.emit_fn(f, out, ind, vis, false)?;
                }
            }
            ItemKind::Struct(s) => {
                let derive = format!(
                    "{}#[derive(Debug, Clone, PartialEq)]\n",
                    pad
                );
                out.push_str(&derive);
                let vis = if is_pub { "pub " } else { "" };
                let gen = self.emit_generics(&s.generics);
                if s.fields.is_empty() {
                    writeln!(out, "{}{}struct {}{} {{}}", pad, vis, s.name.name, gen).unwrap();
                } else {
                    writeln!(out, "{}{}struct {}{} {{", pad, vis, s.name.name, gen).unwrap();
                    for f in &s.fields {
                        let fv = if matches!(f.vis, Visibility::Public) {
                            "pub "
                        } else {
                            ""
                        };
                        writeln!(
                            out,
                            "{}{}{}: {},",
                            indent_str(ind + 1),
                            fv,
                            f.name.name,
                            self.emit_type(&f.ty)
                        )
                        .unwrap();
                    }
                    writeln!(out, "{}}}", pad).unwrap();
                }
            }
            ItemKind::Enum(e) => {
                writeln!(out, "{}#[derive(Debug, Clone, PartialEq)]", pad).unwrap();
                let vis = if is_pub { "pub " } else { "" };
                let gen = self.emit_generics(&e.generics);
                writeln!(out, "{}{}enum {}{} {{", pad, vis, e.name.name, gen).unwrap();
                for v in &e.variants {
                    let ip = indent_str(ind + 1);
                    match &v.kind {
                        VariantKind::Unit => {
                            writeln!(out, "{}{},", ip, v.name.name).unwrap();
                        }
                        VariantKind::Tuple(tys) => {
                            let ts = tys
                                .iter()
                                .map(|t| self.emit_type(t))
                                .collect::<Vec<_>>()
                                .join(", ");
                            writeln!(out, "{}{}({}),", ip, v.name.name, ts).unwrap();
                        }
                        VariantKind::Struct(fields) => {
                            writeln!(out, "{}{} {{", ip, v.name.name).unwrap();
                            for f in fields {
                                writeln!(
                                    out,
                                    "{}{}: {},",
                                    indent_str(ind + 2),
                                    f.name.name,
                                    self.emit_type(&f.ty)
                                )
                                .unwrap();
                            }
                            writeln!(out, "{}}},", ip).unwrap();
                        }
                    }
                }
                writeln!(out, "{}}}", pad).unwrap();
            }
            ItemKind::Trait(t) => {
                let vis = if is_pub { "pub " } else { "" };
                let gen = self.emit_generics(&t.generics);
                writeln!(out, "{}{}trait {}{} {{", pad, vis, t.name.name, gen).unwrap();
                for m in &t.methods {
                    self.emit_trait_method(m, out, ind + 1)?;
                }
                writeln!(out, "{}}}", pad).unwrap();
            }
            ItemKind::Impl(im) => {
                let gen = self.emit_generics(&im.generics);
                let target = self.emit_type(&im.target_ty);
                match &im.trait_path {
                    Some(tp) => {
                        writeln!(
                            out,
                            "{}impl{} {} for {} {{",
                            pad,
                            gen,
                            self.emit_type_path(tp),
                            target
                        )
                        .unwrap();
                    }
                    None => {
                        writeln!(out, "{}impl{} {} {{", pad, gen, target).unwrap();
                    }
                }
                for m in &im.methods {
                    self.emit_trait_method(m, out, ind + 1)?;
                }
                writeln!(out, "{}}}", pad).unwrap();
            }
            ItemKind::TypeAlias(t) => {
                let vis = if is_pub { "pub " } else { "" };
                let gen = self.emit_generics(&t.generics);
                writeln!(
                    out,
                    "{}{}type {}{} = {};",
                    pad,
                    vis,
                    t.name.name,
                    gen,
                    self.emit_type(&t.ty)
                )
                .unwrap();
            }
            ItemKind::Const(c) => {
                let vis = if is_pub { "pub " } else { "" };
                let kw = if c.is_static { "static" } else { "const" };
                let m = if c.is_mut && c.is_static { "mut " } else { "" };
                writeln!(
                    out,
                    "{}{}{} {}{}: {} = {};",
                    pad,
                    vis,
                    kw,
                    m,
                    c.name.name,
                    self.emit_type(&c.ty),
                    self.expr_str(&c.value)
                )
                .unwrap();
            }
            ItemKind::Mod(m) => {
                let vis = if is_pub { "pub " } else { "" };
                match &m.items {
                    Some(items) => {
                        writeln!(out, "{}{}mod {} {{", pad, vis, m.name.name).unwrap();
                        for it in items {
                            self.emit_item(it, out, ind + 1)?;
                        }
                        writeln!(out, "{}}}", pad).unwrap();
                    }
                    None => {
                        writeln!(out, "{}{}mod {};", pad, vis, m.name.name).unwrap();
                    }
                }
            }
            ItemKind::Use(u) => {
                let vis = if is_pub { "pub " } else { "" };
                let path = u.path.full_name();
                let mut s = format!("{}{}use {}", pad, vis, path);
                if u.glob {
                    s.push_str("::*");
                }
                if let Some(alias) = &u.alias {
                    s.push_str(&format!(" as {}", alias.name));
                }
                s.push(';');
                writeln!(out, "{}", s).unwrap();
            }
        }
        Ok(())
    }

    fn emit_trait_method(&self, m: &FnItem, out: &mut String, ind: usize) -> Result<(), String> {
        let pad = indent_str(ind);
        let mut prefix = String::from(&pad);
        if m.is_async {
            prefix.push_str("async ");
        }
        if m.is_unsafe {
            prefix.push_str("unsafe ");
        }
        let generics = self.emit_generics(&m.generics);
        let ret = match &m.ret_ty {
            Some(t) => format!(" -> {}", self.emit_type(t)),
            None => String::new(),
        };
        let sig = format!(
            "{}fn {}{}({}){}",
            prefix,
            m.name.name,
            generics,
            self.emit_params(&m.params),
            ret
        );
        match &m.body {
            Some(b) => {
                let body = self.emit_block(b, ind);
                writeln!(out, "{} {}", sig, body).unwrap();
            }
            None => writeln!(out, "{};", sig).unwrap(),
        }
        Ok(())
    }

    fn default_init_annotation(&self, init: &Expr) -> Option<String> {
        let typed_ty = self.expr_type(init);
        match &init.kind {
            ExprKind::Call { callee, .. } => {
                let p = match &callee.kind {
                    ExprKind::Path(p) => p,
                    _ => return None,
                };
                let full = p.full_name();
                match full.as_str() {
                    "成功" | "结果::成功" => {
                        let (ok_s, err_s) = match typed_ty {
                            Some(Type::Result(ok, err)) => (
                                hir_type_to_rust(ok).unwrap_or_else(|| "_".to_string()),
                                hir_type_to_rust(err).unwrap_or_else(|| "String".to_string()),
                            ),
                            _ => ("_".to_string(), "String".to_string()),
                        };
                        Some(format!("Result<{}, {}>", ok_s, err_s))
                    }
                    "失败" | "结果::失败" => {
                        let (ok_s, err_s) = match typed_ty {
                            Some(Type::Result(ok, err)) => (
                                hir_type_to_rust(ok).unwrap_or_else(|| "i64".to_string()),
                                hir_type_to_rust(err).unwrap_or_else(|| "_".to_string()),
                            ),
                            _ => ("i64".to_string(), "_".to_string()),
                        };
                        Some(format!("Result<{}, {}>", ok_s, err_s))
                    }
                    _ => None,
                }
            }
            ExprKind::Path(p) => {
                let full = p.full_name();
                if full == "无" || full == "选项::无" {
                    let inner_s = match typed_ty {
                        Some(Type::Option(t)) => {
                            hir_type_to_rust(t).unwrap_or_else(|| "i64".to_string())
                        }
                        _ => "i64".to_string(),
                    };
                    return Some(format!("Option<{}>", inner_s));
                }
                None
            }
            _ => None,
        }
    }

    fn expr_is_string_like(&self, expr: &Expr) -> bool {
        if matches!(expr.kind, ExprKind::StringLit(_)) {
            return true;
        }
        match self.expr_type(expr) {
            Some(t) => matches!(peel_ref_type(t), Type::String | Type::Str),
            None => false,
        }
    }

    fn coerce_to_ref(&self, expr: &Expr, is_mut: bool, inner: &Type) -> String {
        match inner {
            Type::String => {
                match self.expr_type(expr) {
                    Some(Type::Ref { .. }) => return self.expr_str(expr),
                    Some(Type::String) => {
                        return format!(
                            "&{}{}",
                            if is_mut { "mut " } else { "" },
                            self.expr_str(expr)
                        );
                    }
                    _ => {}
                }
                if self.expr_is_string_like(expr) {
                    let v = if matches!(expr.kind, ExprKind::StringLit(_)) {
                        format!("String::from({})", self.expr_str(expr))
                    } else {
                        format!("({}).to_string()", self.expr_str(expr))
                    };
                    return format!("&{}{}", if is_mut { "mut " } else { "" }, v);
                }
                self.expr_str(expr)
            }
            Type::Str => match self.expr_type(expr) {
                Some(Type::String) => format!("&({})", self.expr_str(expr)),
                Some(Type::Ref { inner: r, .. })
                    if matches!(peel_ref_type(r), Type::String) =>
                {
                    format!("({}).as_str()", self.expr_str(expr))
                }
                _ => self.expr_str(expr),
            },
            _ => self.expr_str(expr),
        }
    }

    fn coerce_expr(&self, expr: &Expr, expected: &Type) -> String {
        match expected {
            Type::String => {
                if matches!(self.expr_type(expr), Some(Type::String)) {
                    return self.expr_str(expr);
                }
                if self.expr_is_string_like(expr) {
                    return if matches!(expr.kind, ExprKind::StringLit(_)) {
                        format!("String::from({})", self.expr_str(expr))
                    } else {
                        format!("({}).to_string()", self.expr_str(expr))
                    };
                }
                self.expr_str(expr)
            }
            Type::Str => {
                if matches!(self.expr_type(expr), Some(Type::String)) {
                    format!("({}).as_str()", self.expr_str(expr))
                } else {
                    self.expr_str(expr)
                }
            }
            Type::Ref { is_mut, inner } => self.coerce_to_ref(expr, *is_mut, inner),
            Type::Option(inner) => match &expr.kind {
                ExprKind::Call { callee, args }
                    if args.len() == 1 && matches!(ctor_kind(callee), Some("some")) =>
                {
                    format!("Some({})", self.coerce_expr(&args[0], inner))
                }
                ExprKind::Path(p)
                    if matches!(p.full_name().as_str(), "无" | "选项::无") =>
                {
                    format!(
                        "None::<{}>",
                        hir_type_to_rust(inner).unwrap_or_else(|| "_".to_string())
                    )
                }
                _ => self.expr_str(expr),
            },
            Type::Result(ok, err) => match &expr.kind {
                ExprKind::Call { callee, args }
                    if args.len() == 1 && matches!(ctor_kind(callee), Some("ok")) =>
                {
                    format!("Ok({})", self.coerce_expr(&args[0], ok))
                }
                ExprKind::Call { callee, args }
                    if args.len() == 1 && matches!(ctor_kind(callee), Some("err")) =>
                {
                    format!("Err({})", self.coerce_expr(&args[0], err))
                }
                _ => self.expr_str(expr),
            },
            Type::Vec(inner) => match &expr.kind {
                ExprKind::MacroCall { name, args } if name.name == "向量" => {
                    if args.is_empty() {
                        format!(
                            "Vec::<{}>::new()",
                            hir_type_to_rust(inner).unwrap_or_else(|| "_".to_string())
                        )
                    } else {
                        let parts: Vec<String> = args
                            .iter()
                            .map(|a| self.coerce_expr(a, inner))
                            .collect();
                        format!("vec![{}]", parts.join(", "))
                    }
                }
                ExprKind::Array(elems) => {
                    let parts: Vec<String> = elems
                        .iter()
                        .map(|a| self.coerce_expr(a, inner))
                        .collect();
                    format!("[{}]", parts.join(", "))
                }
                ExprKind::ArrayRepeat { value, count } => format!(
                    "[{}; {}]",
                    self.coerce_expr(value, inner),
                    self.expr_str(count)
                ),
                _ => self.expr_str(expr),
            },
            _ => self.expr_str(expr),
        }
    }

    fn call_expected_params(&self, p: &Path) -> Option<Vec<Option<Type>>> {
        if p.segments.len() == 1 {
            let n = &p.segments[0].ident.name;
            if let Some(ps) = self.fn_params.get(n) {
                return Some(ps.clone());
            }
            return None;
        }
        let segs: Vec<&str> = p
            .segments
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect();
        let tyn = segs[segs.len() - 2];
        let last = segs[segs.len() - 1];
        if matches!(
            tyn,
            "字串" | "向量" | "选项" | "结果" | "String" | "Vec" | "Option" | "Result"
        ) {
            return None;
        }
        if let Some(ps) = self
            .method_params
            .get(&(tyn.to_string(), last.to_string()))
        {
            return Some(ps.clone());
        }
        if let Some(ps) = self.enum_params.get(&(tyn.to_string(), last.to_string())) {
            return Some(ps.clone());
        }
        if let Some(sig) = self
            .typed
            .hir
            .methods
            .get(&(tyn.to_string(), last.to_string()))
        {
            let skip = usize::from(sig.has_self);
            let ps = sig
                .params
                .iter()
                .skip(skip)
                .map(|(_, t)| Some(t.clone()))
                .collect();
            return Some(ps);
        }
        if let Some(sig) = self.typed.hir.functions.get(last) {
            return Some(sig.params.iter().map(|(_, t)| Some(t.clone())).collect());
        }
        let full = p.full_name();
        if let Some(ps) = self.fn_params.get(&full) {
            return Some(ps.clone());
        }
        None
    }

    fn method_expected_params(&self, receiver: &Expr, method: &str) -> Option<Vec<Option<Type>>> {
        if is_builtin_method_name(method) {
            return None;
        }
        if let Some(t) = self.expr_type(receiver) {
            let key = impl_target_key(peel_ref_type(t));
            if let Some(ps) = self.method_params.get(&(key.clone(), method.to_string())) {
                return Some(ps.clone());
            }
            if let Some(sig) = self.typed.hir.methods.get(&(key, method.to_string())) {
                let skip = usize::from(sig.has_self);
                let ps = sig
                    .params
                    .iter()
                    .skip(skip)
                    .map(|(_, t)| Some(t.clone()))
                    .collect();
                return Some(ps);
            }
        }
        let mut found: Option<&Vec<Option<Type>>> = None;
        for ((_, m), ps) in &self.method_params {
            if m == method {
                if found.is_some() {
                    return None;
                }
                found = Some(ps);
            }
        }
        found.cloned()
    }

    fn struct_expected_fields(&self, path: &Path) -> Option<Vec<(String, Option<Type>)>> {
        let full = path.full_name();
        if let Some(fs) = self.struct_fields.get(&full) {
            return Some(fs.clone());
        }
        let last = path.last_name()?;
        if let Some(fs) = self.struct_fields.get(last) {
            return Some(fs.clone());
        }
        if let Some(info) = self.typed.hir.structs.get(last) {
            return Some(
                info.fields
                    .iter()
                    .map(|(n, t)| (n.clone(), Some(t.clone())))
                    .collect(),
            );
        }
        None
    }

    fn is_simple_literal(e: &Expr) -> bool {
        matches!(
            e.kind,
            ExprKind::IntLit(_)
                | ExprKind::FloatLit(_)
                | ExprKind::BoolLit(_)
                | ExprKind::CharLit(_)
                | ExprKind::StringLit(_)
                | ExprKind::Unit
                | ExprKind::Path(_)
        )
    }

    fn emit_macro_hoisted(
        &self,
        name: &str,
        args: &[Expr],
        pre: &mut String,
        counter: &mut usize,
        ind: usize,
    ) -> String {
        let mapped = match name {
            "打印" => "print",
            "打印行" => "println",
            "格式化" => "format",
            "向量" => "vec",
            "断言" => "assert",
            "断言相等" => "assert_eq",
            "恐慌" => "panic",
            other => other,
        };
        let pad = indent_str(ind);
        let mut next_tmp = || {
            *counter += 1;
            format!("__xy_h{}", *counter)
        };
        match mapped {
            "print" | "println" | "format" => {
                let mut parts = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    if i == 0 || Self::is_simple_literal(a) {
                        parts.push(self.expr_str(a));
                    } else {
                        let t = next_tmp();
                        writeln!(pre, "{}let {} = ({}).clone();", pad, t, self.expr_str(a)).unwrap();
                        parts.push(t);
                    }
                }
                format!("{}!({})", mapped, parts.join(", "))
            }
            "assert" => {
                let mut parts = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    if i > 0 || Self::is_simple_literal(a) {
                        parts.push(self.expr_str(a));
                    } else {
                        let t = next_tmp();
                        writeln!(pre, "{}let {} = ({}).clone();", pad, t, self.expr_str(a)).unwrap();
                        parts.push(t);
                    }
                }
                format!("assert!({})", parts.join(", "))
            }
            "assert_eq" => {
                let mut parts = Vec::new();
                for a in args.iter().take(2) {
                    if Self::is_simple_literal(a) {
                        parts.push(self.expr_str(a));
                    } else {
                        let t = next_tmp();
                        writeln!(pre, "{}let {} = ({}).clone();", pad, t, self.expr_str(a)).unwrap();
                        parts.push(t);
                    }
                }
                for a in args.iter().skip(2) {
                    parts.push(self.expr_str(a));
                }
                format!("assert_eq!({})", parts.join(", "))
            }
            "vec" => {
                let mut parts = Vec::new();
                for a in args {
                    if Self::is_simple_literal(a) {
                        parts.push(self.expr_str(a));
                    } else {
                        let t = next_tmp();
                        writeln!(pre, "{}let {} = {};", pad, t, self.expr_str(a)).unwrap();
                        parts.push(t);
                    }
                }
                format!("vec![{}]", parts.join(", "))
            }
            _ => {
                let parts: Vec<String> = args.iter().map(|a| self.expr_str(a)).collect();
                format!("{}!({})", mapped, parts.join(", "))
            }
        }
    }

    fn emit_block(&self, b: &Block, ind: usize) -> String {
        let pad = indent_str(ind);
        let inner = indent_str(ind + 1);
        let mut s = String::from("{\n");
        let mut hcount = 0usize;
        for stmt in &b.stmts {
            match &stmt.kind {
                StmtKind::Let {
                    pattern,
                    is_mut,
                    ty,
                    init,
                } => {
                    let pat = self.pattern_str_inner(pattern, *is_mut, false);
                    let mut ty_s = match ty {
                        Some(t) => format!(": {}", self.emit_type(t)),
                        None => String::new(),
                    };
                    if ty.is_none() {
                        if let Some(e) = init {
                            if let Some(ann) = self.default_init_annotation(e) {
                                ty_s = format!(": {}", ann);
                            }
                        }
                    }
                    match init {
                        Some(e) => {
                            let mut pre = String::new();
                            let expected = ty.as_ref().and_then(type_expr_hint);
                            let rhs = match (expected.as_ref(), &e.kind) {
                                (Some(Type::String), ExprKind::MacroCall { name, args }) => self
                                    .emit_macro_hoisted(
                                        &name.name,
                                        args,
                                        &mut pre,
                                        &mut hcount,
                                        ind + 1,
                                    ),
                                (Some(exp), _) => self.coerce_expr(e, exp),
                                (None, ExprKind::MacroCall { name, args }) => self
                                    .emit_macro_hoisted(
                                        &name.name,
                                        args,
                                        &mut pre,
                                        &mut hcount,
                                        ind + 1,
                                    ),
                                (None, _) => self.expr_str(e),
                            };
                            s.push_str(&pre);
                            writeln!(s, "{}let {}{} = {};", inner, pat, ty_s, rhs)
                                .unwrap();
                        }
                        None => {
                            if ty_s.is_empty() {
                                writeln!(s, "{}let {} = Default::default();", inner, pat).unwrap();
                            } else {
                                writeln!(s, "{}let {}{};", inner, pat, ty_s).unwrap();
                            }
                        }
                    }
                }
                StmtKind::Expr { expr, has_semi } => {
                    let mut pre = String::new();
                    let e = if let ExprKind::MacroCall { name, args } = &expr.kind {
                        self.emit_macro_hoisted(&name.name, args, &mut pre, &mut hcount, ind + 1)
                    } else {
                        self.expr_str(expr)
                    };
                    s.push_str(&pre);
                    if e.ends_with(';') {
                        writeln!(s, "{}{}", inner, e).unwrap();
                    } else if *has_semi || !is_block_like_expr(expr) {
                        writeln!(s, "{}{};", inner, e).unwrap();
                    } else {
                        writeln!(s, "{}{}", inner, e).unwrap();
                    }
                }
                StmtKind::Item(it) => {
                    let _ = self.emit_item(it, &mut s, ind + 1);
                }
            }
        }
        if let Some(tail) = &b.tail {
            let mut pre = String::new();
            let e = if let ExprKind::MacroCall { name, args } = &tail.kind {
                self.emit_macro_hoisted(&name.name, args, &mut pre, &mut hcount, ind + 1)
            } else {
                self.expr_str(tail)
            };
            s.push_str(&pre);
            writeln!(s, "{}{}", inner, e).unwrap();
        }
        s.push_str(&pad);
        s.push('}');
        s
    }

    fn pattern_str_inner(&self, p: &Pattern, force_mut: bool, force_ref: bool) -> String {
        match &p.kind {
            PatternKind::Wildcard => "_".to_string(),
            PatternKind::Ident {
                is_mut,
                is_ref,
                name,
            } => {
                if name.name == "_" || name.name.is_empty() {
                    return "_".to_string();
                }
                let mut s = String::new();
                if *is_ref || force_ref {
                    s.push_str("ref ");
                }
                if *is_mut || force_mut {
                    s.push_str("mut ");
                }
                s.push_str(&map_ident_segment(&name.name));
                s
            }
            PatternKind::IntLit(v) => format!("{}", v),
            PatternKind::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
            PatternKind::CharLit(c) => rust_char_literal(*c),
            PatternKind::StringLit(s) => rust_string_literal(s),
            PatternKind::Tuple(ps) => {
                if ps.is_empty() {
                    "()".to_string()
                } else if ps.len() == 1 {
                    format!(
                        "({},)",
                        self.pattern_str_inner(&ps[0], force_mut, force_ref)
                    )
                } else {
                    format!(
                        "({})",
                        ps.iter()
                            .map(|x| self.pattern_str_inner(x, force_mut, force_ref))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            }
            PatternKind::Variant { path, fields } => {
                let base = if let Some(v) = map_builtin_variant_path(path) {
                    v.to_string()
                } else {
                    self.map_expr_path(path)
                };
                if fields.is_empty() {
                    base
                } else {
                    format!(
                        "{}({})",
                        base,
                        fields
                            .iter()
                            .map(|x| self.pattern_str_inner(x, force_mut, force_ref))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            }
            PatternKind::Struct { path, fields, rest } => {
                let base = self.map_expr_path(path);
                let mut parts = Vec::new();
                for (fname, fp) in fields {
                    let is_shorthand = matches!(
                        &fp.kind,
                        PatternKind::Ident { is_mut: false, is_ref: false, name } if name.name == fname.name
                    );
                    if is_shorthand && !force_mut && !force_ref {
                        parts.push(fname.name.clone());
                    } else {
                        parts.push(format!(
                            "{}: {}",
                            fname.name,
                            self.pattern_str_inner(fp, force_mut, force_ref)
                        ));
                    }
                }
                if *rest {
                    parts.push("..".to_string());
                }
                if parts.is_empty() {
                    format!("{} {{}}", base)
                } else {
                    format!("{} {{ {} }}", base, parts.join(", "))
                }
            }
            PatternKind::Or(ps) => ps
                .iter()
                .map(|x| self.pattern_str_inner(x, force_mut, force_ref))
                .collect::<Vec<_>>()
                .join(" | "),
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => format!(
                "{}..{}{}",
                self.pattern_str_inner(start, false, false),
                if *inclusive { "=" } else { "" },
                self.pattern_str_inner(end, false, false)
            ),
        }
    }

    fn pattern_str(&self, p: &Pattern) -> String {
        self.pattern_str_inner(p, false, false)
    }

    fn map_expr_path(&self, p: &Path) -> String {
        if let Some(v) = map_builtin_variant_path(p) {
            return v.to_string();
        }
        let full = p.full_name();
        match full.as_str() {
            "字串::从" => return "String::from".to_string(),
            "字串::新建" | "字串::空" => return "String::new".to_string(),
            "向量::新建" | "向量::空" => return "Vec::new".to_string(),
            _ => {}
        }
        p.segments
            .iter()
            .map(|seg| {
                let base = map_ident_segment(&seg.ident.name);
                if seg.generics.is_empty() {
                    base
                } else {
                    format!(
                        "{}<{}>",
                        base,
                        seg.generics
                            .iter()
                            .map(|g| self.emit_type(g))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            })
            .collect::<Vec<_>>()
            .join("::")
    }

    fn emit_builtin_global_call(&self, name: &str, args: &[Expr]) -> Option<String> {
        match (name, args.len()) {
            ("命令行参数", 0) => Some("__xy_args()".to_string()),
            ("读文件", 1) => Some(format!("__xy_read_file(&({}))", self.expr_str(&args[0]))),
            ("写文件", 2) => Some(format!(
                "__xy_write_file(&({}), &({}))",
                self.expr_str(&args[0]),
                self.expr_str(&args[1])
            )),
            ("调用命令", 2) => {
                let program = self.expr_str(&args[0]);
                let vec_ty = Type::Vec(Box::new(Type::String));
                let arg_list = self.coerce_expr(&args[1], &vec_ty);
                Some(format!("__xy_exec(&({}), &({}))", program, arg_list))
            }
            ("退出", 1) => Some(format!(
                "__xy_exit(({}) as i64)",
                self.expr_str(&args[0])
            )),
            ("整64转字串", 1) => Some(format!(
                "__xy_i64_to_string(({}) as i64)",
                self.expr_str(&args[0])
            )),
            ("字串转整64", 1) => Some(format!(
                "__xy_string_to_i64(&({}))",
                self.expr_str(&args[0])
            )),
            _ => None,
        }
    }

    fn atom(&self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::CharLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Unit
            | ExprKind::Path(_)
            | ExprKind::SelfVal
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::TupleIndex { .. }
            | ExprKind::Index { .. }
            | ExprKind::Tuple(_)
            | ExprKind::Array(_)
            | ExprKind::StructLit { .. }
            | ExprKind::MacroCall { .. }
            | ExprKind::Try(_)
            | ExprKind::Await(_) => self.expr_str(e),
            _ => format!("({})", self.expr_str(e)),
        }
    }

    fn expr_str(&self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::IntLit(v) => {
                if *v == i64::MIN as i128 {
                    "i64::MIN".to_string()
                } else {
                    format!("{}", v)
                }
            }
            ExprKind::FloatLit(v) => {
                if v.is_nan() {
                    "f64::NAN".to_string()
                } else if v.is_infinite() {
                    if *v > 0.0 {
                        "f64::INFINITY".to_string()
                    } else {
                        "f64::NEG_INFINITY".to_string()
                    }
                } else {
                    format!("{:?}", v)
                }
            }
            ExprKind::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
            ExprKind::CharLit(c) => rust_char_literal(*c),
            ExprKind::StringLit(s) => rust_string_literal(s),
            ExprKind::Unit => "()".to_string(),
            ExprKind::Path(p) => self.map_expr_path(p),
            ExprKind::SelfVal => "self".to_string(),
            ExprKind::Unary { op, expr } => match op {
                UnaryOp::Neg => format!("(-{})", self.atom(expr)),
                UnaryOp::Not => format!("(!{})", self.atom(expr)),
            },
            ExprKind::Binary { op, left, right } => {
                let op_s = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    BinOp::Rem => "%",
                    BinOp::Eq => "==",
                    BinOp::Ne => "!=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::And => "&&",
                    BinOp::Or => "||",
                    BinOp::BitAnd => "&",
                    BinOp::BitOr => "|",
                    BinOp::BitXor => "^",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                };
                format!(
                    "({} {} {})",
                    self.atom(left),
                    op_s,
                    self.atom(right)
                )
            }
            ExprKind::Assign { op, target, value } => {
                let t = self.expr_str(target);
                let v = self.atom(value);
                match op {
                    None => format!("({} = {})", t, v),
                    Some(o) => {
                        let op_s = match o {
                            BinOp::Add => "+=",
                            BinOp::Sub => "-=",
                            BinOp::Mul => "*=",
                            BinOp::Div => "/=",
                            BinOp::Rem => "%=",
                            BinOp::BitAnd => "&=",
                            BinOp::BitOr => "|=",
                            BinOp::BitXor => "^=",
                            BinOp::Shl => "<<=",
                            BinOp::Shr => ">>=",
                            _ => "=",
                        };
                        format!("({} {} {})", t, op_s, v)
                    }
                }
            }
            ExprKind::Cast { expr, ty } => self.emit_cast(expr, ty),
            ExprKind::Ref { is_mut, expr } => {
                let m = if *is_mut { "mut " } else { "" };
                format!("&{}{}", m, self.atom(expr))
            }
            ExprKind::Deref(inner) => format!("(*{})", self.atom(inner)),
            ExprKind::Call { callee, args } => {
                if let ExprKind::Path(p) = &callee.kind {
                    if p.segments.len() == 1 {
                        if let Some(builtin) = self
                            .emit_builtin_global_call(&p.segments[0].ident.name, args)
                        {
                            return builtin;
                        }
                    }
                }
                let c = match &callee.kind {
                    ExprKind::Path(p) => self.map_expr_path(p),
                    _ => self.atom(callee),
                };
                let expected = match &callee.kind {
                    ExprKind::Path(p) => self.call_expected_params(p),
                    _ => None,
                };
                let a = args
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        match expected
                            .as_ref()
                            .and_then(|v| v.get(i))
                            .and_then(|o| o.as_ref())
                        {
                            Some(t) => self.coerce_expr(x, t),
                            None => self.expr_str(x),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{}({})", c, a)
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => self.emit_method_call(receiver, &method.name, args),
            ExprKind::Field { receiver, field } => {
                format!("{}.{}", self.atom(receiver), field.name)
            }
            ExprKind::TupleIndex { receiver, index } => {
                format!("{}.{}", self.atom(receiver), index)
            }
            ExprKind::Index { receiver, index } => {
                let recv_is_str = match self.expr_type(receiver) {
                    Some(Type::String) | Some(Type::Str) => true,
                    Some(Type::Ref { inner, .. }) => {
                        matches!(inner.as_ref(), Type::Str | Type::String)
                    }
                    _ => false,
                };
                if recv_is_str {
                    format!(
                        "{}.chars().nth(({}) as usize).unwrap()",
                        self.atom(receiver),
                        self.expr_str(index)
                    )
                } else {
                    format!(
                        "{}[({}) as usize]",
                        self.atom(receiver),
                        self.expr_str(index)
                    )
                }
            }
            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    "()".to_string()
                } else if elems.len() == 1 {
                    format!("({},)", self.expr_str(&elems[0]))
                } else {
                    format!(
                        "({})",
                        elems
                            .iter()
                            .map(|x| self.expr_str(x))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            }
            ExprKind::Array(elems) => format!(
                "[{}]",
                elems
                    .iter()
                    .map(|x| self.expr_str(x))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ExprKind::ArrayRepeat { value, count } => {
                format!("[{}; {}]", self.expr_str(value), self.expr_str(count))
            }
            ExprKind::StructLit { path, fields } => {
                let base = if let Some(v) = map_builtin_variant_path(path) {
                    v.to_string()
                } else {
                    self.map_expr_path(path)
                };
                let efields = self.struct_expected_fields(path);
                let fs = fields
                    .iter()
                    .map(|f| {
                        let vs = efields
                            .as_ref()
                            .and_then(|efs| efs.iter().find(|(n, _)| n == &f.name.name))
                            .and_then(|(_, t)| t.as_ref())
                            .map(|t| self.coerce_expr(&f.value, t))
                            .unwrap_or_else(|| self.expr_str(&f.value));
                        format!("{}: {}", f.name.name, vs)
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{} {{ {} }}", base, fs)
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let op = if *inclusive { "..=" } else { ".." };
                let s = match start {
                    Some(x) => self.atom(x),
                    None => String::new(),
                };
                let en = match end {
                    Some(x) => self.atom(x),
                    None => String::new(),
                };
                format!("({}{}{})", s, op, en)
            }
            ExprKind::Block(b) => self.emit_block(b, 0),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let mut s = format!(
                    "if {} {}",
                    self.atom(cond),
                    self.emit_block(then_block, 0)
                );
                if let Some(eb) = else_branch {
                    match &eb.kind {
                        ExprKind::If { .. } => {
                            s.push_str(&format!(" else {}", self.expr_str(eb)));
                        }
                        ExprKind::Block(b) => {
                            s.push_str(&format!(" else {}", self.emit_block(b, 0)));
                        }
                        _ => {
                            s.push_str(&format!(" else {{ {} }}", self.expr_str(eb)));
                        }
                    }
                }
                s
            }
            ExprKind::Match { scrutinee, arms } => {
                let mut s = format!("match {} {{\n", self.atom(scrutinee));
                for arm in arms {
                    let pat = self.pattern_str(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        writeln!(
                            s,
                            "    {} if {} => {},",
                            pat,
                            self.atom(g),
                            self.expr_str(&arm.body)
                        )
                        .unwrap();
                    } else {
                        writeln!(s, "    {} => {},", pat, self.expr_str(&arm.body)).unwrap();
                    }
                }
                s.push('}');
                s
            }
            ExprKind::Loop { body } => format!("loop {}", self.emit_block(body, 0)),
            ExprKind::While { cond, body } => {
                format!("while {} {}", self.atom(cond), self.emit_block(body, 0))
            }
            ExprKind::For {
                pattern,
                iter,
                body,
            } => format!(
                "for {} in {} {}",
                self.pattern_str(pattern),
                self.atom(iter),
                self.emit_block(body, 0)
            ),
            ExprKind::Return(val) => match val {
                Some(v) => format!("return {};", self.atom(v)),
                None => "return;".to_string(),
            },
            ExprKind::Break(val) => match val {
                Some(v) => format!("break {};", self.atom(v)),
                None => "break;".to_string(),
            },
            ExprKind::Continue => "continue;".to_string(),
            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => {
                let mv = if *is_move { "move " } else { "" };
                let ps = params
                    .iter()
                    .map(|(name, ty)| match ty {
                        Some(t) => format!("{}: {}", name.name, self.emit_type(t)),
                        None => name.name.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                match ret_ty {
                    Some(rt) => {
                        let rt_s = self.emit_type(rt);
                        let body_s = match &body.kind {
                            ExprKind::Block(b) => self.emit_block(b, 0),
                            _ => format!("{{ {} }}", self.expr_str(body)),
                        };
                        format!("{}|{}| -> {} {}", mv, ps, rt_s, body_s)
                    }
                    None => match &body.kind {
                        ExprKind::Block(b) => {
                            format!("{}|{}| {}", mv, ps, self.emit_block(b, 0))
                        }
                        _ => format!("{}|{}| {}", mv, ps, self.expr_str(body)),
                    },
                }
            }
            ExprKind::MacroCall { name, args } => {
                let mapped = match name.name.as_str() {
                    "打印" => "print",
                    "打印行" => "println",
                    "格式化" => "format",
                    "向量" => "vec",
                    "断言" => "assert",
                    "断言相等" => "assert_eq",
                    "恐慌" => "panic",
                    other => other,
                };
                let a = args
                    .iter()
                    .map(|x| self.expr_str(x))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{}!({})", mapped, a)
            }
            ExprKind::Try(inner) => format!("({})?", self.atom(inner)),
            ExprKind::Await(inner) => format!("{}.await", self.atom(inner)),
            ExprKind::Unsafe(b) => format!("unsafe {}", self.emit_block(b, 0)),
        }
    }

    fn emit_cast(&self, inner: &Expr, ty: &TypeExpr) -> String {
        let target_name = match &ty.kind {
            TypeKind::Path(p) => p.last_name().unwrap_or("").to_string(),
            _ => String::new(),
        };
        let src_ty = self.expr_type(inner).cloned();
        let is_string_src = matches!(src_ty, Some(Type::String) | Some(Type::Str))
            || matches!(inner.kind, ExprKind::StringLit(_));
        let src_is_float = matches!(src_ty, Some(Type::Float(_)))
            || matches!(inner.kind, ExprKind::FloatLit(_));
        match target_name.as_str() {
            "字串" | "String" => format!("({}).to_string()", self.atom(inner)),
            "串片" | "str" => format!("({}).to_string()", self.atom(inner)),
            "布尔" | "bool" => {
                if matches!(src_ty, Some(Type::Bool)) {
                    self.expr_str(inner)
                } else if src_is_float {
                    format!("(({}) != 0.0)", self.expr_str(inner))
                } else {
                    format!("(({}) != 0)", self.expr_str(inner))
                }
            }
            "字符" | "char" => {
                if matches!(src_ty, Some(Type::Char)) || matches!(inner.kind, ExprKind::CharLit(_))
                {
                    self.expr_str(inner)
                } else {
                    format!(
                        "char::from_u32(({}) as u32).unwrap()",
                        self.expr_str(inner)
                    )
                }
            }
            "整8" | "整16" | "整32" | "整64" | "整长" | "整数" | "i8" | "i16" | "i32"
            | "i64" | "isize" | "无8" | "无16" | "无32" | "无64" | "无长" | "u8" | "u16"
            | "u32" | "u64" | "usize" => {
                let target = map_type_name(&target_name);
                if is_string_src {
                    format!("({}).trim().parse::<{}>().unwrap()", self.atom(inner), target)
                } else {
                    format!("({}) as {}", self.atom(inner), target)
                }
            }
            "浮32" | "浮64" | "浮点" | "f32" | "f64" => {
                let target = map_type_name(&target_name);
                if is_string_src {
                    format!("({}).trim().parse::<{}>().unwrap()", self.atom(inner), target)
                } else {
                    format!("({}) as {}", self.atom(inner), target)
                }
            }
            _ => self.expr_str(inner),
        }
    }

    fn emit_method_call(&self, receiver: &Expr, method: &str, args: &[Expr]) -> String {
        let recv = self.atom(receiver);
        let recv_ty = self.expr_type(receiver);
        let recv_base = recv_ty.map(peel_ref_type);
        let recv_is_str = matches!(recv_base, Some(Type::String) | Some(Type::Str));
        let recv_is_vec = matches!(
            recv_ty,
            Some(Type::Vec(_)) | Some(Type::Array(..)) | Some(Type::Slice(_))
        );
        let eparams = self.method_expected_params(receiver, method);
        let arg_strs: Vec<String> = args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                match eparams
                    .as_ref()
                    .and_then(|v| v.get(i))
                    .and_then(|o| o.as_ref())
                {
                    Some(t) => self.coerce_expr(a, t),
                    None => self.expr_str(a),
                }
            })
            .collect();
        let arg0 = arg_strs.first().cloned();
        let arg1 = arg_strs.get(1).cloned();
        match method {
            "长度" => {
                if recv_is_str {
                    format!("{}.chars().count() as i64", recv)
                } else {
                    format!("{}.len() as i64", recv)
                }
            }
            "字节长度" => format!("{}.len() as i64", recv),
            "字节长" => format!("{}.len() as i64", recv),
            "按字节取" => format!(
                "__xy_str_byte_at(&({}), ({}) as i64)",
                recv,
                arg0.unwrap_or_default()
            ),
            "切片" => {
                let a0 = arg0.unwrap_or_default();
                let a1 = arg1.unwrap_or_default();
                format!(
                    "__xy_str_slice(&({}), ({}) as i64, ({}) as i64)",
                    recv, a0, a1
                )
            }
            "推入字节" => {
                let a0 = arg0.unwrap_or_default();
                let target = match recv_ty {
                    Some(Type::Ref { is_mut: true, .. }) => format!("&mut *({})", recv),
                    _ => format!("&mut {}", recv),
                };
                format!("__xy_str_push_byte({}, ({}) as i64)", target, a0)
            }
            "等于" => format!(
                "__xy_str_eq(&({}), &({}))",
                recv,
                arg0.unwrap_or_default()
            ),
            "克隆" => format!("{}.clone()", recv),
            "追加" => {
                let a = match &arg0 {
                    Some(a) => format!("&({})", a),
                    None => String::new(),
                };
                format!("{}.push_str({})", recv, a)
            }
            "包含" => {
                let a = arg0.unwrap_or_default();
                format!("{}.contains(&({}))", recv, a)
            }
            "为空" => format!("{}.is_empty()", recv),
            "推入" => format!("{}.push({})", recv, arg0.unwrap_or_default()),
            "弹出" => format!("{}.pop()", recv),
            "获取" => {
                if recv_is_vec {
                    format!("{}.get(({}) as usize).cloned()", recv, arg0.unwrap_or_default())
                } else {
                    format!("{}.get(({}) as usize)", recv, arg0.unwrap_or_default())
                }
            }
            "清空" | "清除" => format!("{}.clear()", recv),
            "移除" => format!("{}.remove(({}) as usize)", recv, arg0.unwrap_or_default()),
            "插入" => {
                let a0 = arg_strs.first().cloned().unwrap_or_default();
                let a1 = arg_strs.get(1).cloned().unwrap_or_default();
                format!("{}.insert(({}) as usize, {})", recv, a0, a1)
            }
            "反转" => format!("{}.reverse()", recv),
            "排序" => format!("{}.sort()", recv),
            "首" => format!("{}.first().cloned()", recv),
            "尾" => format!("{}.last().cloned()", recv),
            "连接" => {
                let sep = match arg0 {
                    Some(a) => format!("&({})", a),
                    None => "\"\"".to_string(),
                };
                format!("{}.join({})", recv, sep)
            }
            "是有" => format!("{}.is_some()", recv),
            "是无" => format!("{}.is_none()", recv),
            "解包" => format!("{}.unwrap()", recv),
            "解包或" => format!("{}.unwrap_or({})", recv, arg0.unwrap_or_default()),
            "解包错" => format!("{}.unwrap_err()", recv),
            "是成功" => format!("{}.is_ok()", recv),
            "是失败" => format!("{}.is_err()", recv),
            "转大写" => format!("{}.to_uppercase()", recv),
            "转小写" => format!("{}.to_lowercase()", recv),
            "分割" => format!(
                "{}.split(&({})).map(|s| s.to_string()).collect::<Vec<String>>()",
                recv,
                arg0.unwrap_or_else(|| "\"\"".to_string())
            ),
            "替换" => {
                let a0 = arg_strs.first().cloned().unwrap_or_default();
                let a1 = arg1.unwrap_or_default();
                format!("{}.replace({}, {})", recv, a0, a1)
            }
            "转为字串" | "转字串" => format!("{}.to_string().clone()", recv),
            "绝对值" => format!("{}.abs()", recv),
            "转为整数" | "取整" => format!("({}) as i64", recv),
            _ => {
                let a = arg_strs.join(", ");
                format!("{}.{}({})", recv, method, a)
            }
        }
    }
}

fn hir_type_to_rust(t: &Type) -> Option<String> {
    match t {
        Type::Int(w) => Some(match w {
            IntWidth::I8 => "i8",
            IntWidth::I16 => "i16",
            IntWidth::I32 => "i32",
            IntWidth::I64 => "i64",
            IntWidth::Isize => "isize",
        }
        .to_string()),
        Type::UInt(w) => Some(match w {
            IntWidth::I8 => "u8",
            IntWidth::I16 => "u16",
            IntWidth::I32 => "u32",
            IntWidth::I64 => "u64",
            IntWidth::Isize => "usize",
        }
        .to_string()),
        Type::Float(w) => Some(match w {
            FloatWidth::F32 => "f32",
            FloatWidth::F64 => "f64",
        }
        .to_string()),
        Type::Bool => Some("bool".to_string()),
        Type::Char => Some("char".to_string()),
        Type::Unit => Some("()".to_string()),
        Type::String => Some("String".to_string()),
        Type::Str => Some("str".to_string()),
        Type::Never => Some("!".to_string()),
        Type::Ref { is_mut, inner } => Some(format!(
            "&{}{}",
            if *is_mut { "mut " } else { "" },
            hir_type_to_rust(inner)?
        )),
        Type::Tuple(ts) => {
            if ts.is_empty() {
                Some("()".to_string())
            } else if ts.len() == 1 {
                Some(format!("({},)", hir_type_to_rust(&ts[0])?))
            } else {
                let parts: Option<Vec<String>> = ts.iter().map(hir_type_to_rust).collect();
                Some(format!("({})", parts?.join(", ")))
            }
        }
        Type::Array(elem, len) => Some(format!("[{}; {}]", hir_type_to_rust(elem)?, len)),
        Type::Slice(elem) => Some(format!("[{}]", hir_type_to_rust(elem)?)),
        Type::Vec(elem) => Some(format!("Vec<{}>", hir_type_to_rust(elem)?)),
        Type::Box(elem) => Some(format!("Box<{}>", hir_type_to_rust(elem)?)),
        Type::Option(elem) => Some(format!("Option<{}>", hir_type_to_rust(elem)?)),
        Type::Result(ok, err) => Some(format!(
            "Result<{}, {}>",
            hir_type_to_rust(ok)?,
            hir_type_to_rust(err)?
        )),
        Type::Struct { name, args } | Type::Enum { name, args } => {
            if args.is_empty() {
                Some(name.clone())
            } else {
                let parts: Option<Vec<String>> = args.iter().map(hir_type_to_rust).collect();
                Some(format!("{}<{}>", name, parts?.join(", ")))
            }
        }
        Type::Fn { params, ret } => {
            let ps: Option<Vec<String>> = params.iter().map(hir_type_to_rust).collect();
            Some(format!("fn({}) -> {}", ps?.join(", "), hir_type_to_rust(ret)?))
        }
        Type::TypeParam(n) => Some(n.clone()),
        Type::Unknown | Type::Error => None,
    }
}

fn find_rustc() -> String {
    if Command::new("rustc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return "rustc".to_string();
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        let p = format!("{}\\.cargo\\bin\\rustc.exe", home);
        if StdPath::new(&p).exists() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = format!("{}/.cargo/bin/rustc", home);
        if StdPath::new(&p).exists() {
            return p;
        }
    }
    "rustc".to_string()
}

/// 调用 rustc 将 Rust 源码编译为原生可执行文件。
pub fn compile_rust_to_binary(rs_source: &str, out_exe: &StdPath) -> Result<(), String> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let id = COUNTER.fetch_add(1, Ordering::SeqCst);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path =
        std::env::temp_dir().join(format!("xiuyu_rs_{}_{}_{}.rs", pid, id, nanos));
    std::fs::write(&tmp_path, rs_source).map_err(|e| {
        format!(
            "无法写入临时 Rust 源文件 `{}`：{}",
            tmp_path.display(),
            e
        )
    })?;
    if let Some(parent) = out_exe.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let rustc = find_rustc();
    let output = Command::new(&rustc)
        .arg("-O")
        .arg("--edition")
        .arg("2021")
        .arg(&tmp_path)
        .arg("-o")
        .arg(out_exe)
        .output();
    let _ = std::fs::remove_file(&tmp_path);
    match output {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            Err(format!(
                "Rust 后端编译失败（编译器：{}）：\n{}",
                rustc,
                stderr.trim()
            ))
        }
        Err(e) => Err(format!(
            "无法调用 Rust 编译器 `{}`：{}。请确认已安装 rustc 并已加入 PATH（或位于 `%USERPROFILE%\\.cargo\\bin`）。",
            rustc, e
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn unique_path(ext: &str) -> StdPathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        std::env::temp_dir().join(format!("xiuyu_rust_test_{}_{}.{}", pid, id, ext))
    }

    use std::path::PathBuf as StdPathBuf;

    fn compile_and_run(prog: &Program) -> (String, String, i32) {
        let rs = emit_rust(prog, &TypeckOutput::default()).expect("Rust 转译失败");
        let exe = unique_path("exe");
        compile_rust_to_binary(&rs, &exe).unwrap_or_else(|e| {
            panic!("rustc 编译失败: {}\n--- Rust 源码 ---\n{}", e, rs);
        });
        let out = Command::new(&exe).output().expect("运行生成的 Rust 程序失败");
        let _ = std::fs::remove_file(&exe);
        (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
            out.status.code().unwrap_or(-1),
        )
    }

    fn run_ok(prog: &Program) -> String {
        let (stdout, stderr, code) = compile_and_run(prog);
        assert_eq!(code, 0, "程序退出码非 0，stderr: {}", stderr);
        stdout
    }

    #[test]
    fn test_emit_header_and_builtin_mappings() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("s", true, Some(call("字串::从", vec![str_lit("abc", 1)], 2)), 3),
                stmt_expr(method(path_expr("s", 4), "追加", vec![str_lit("def", 5)], 6), 7),
                println_call(
                    vec![str_lit("{}", 8), method(path_expr("s", 9), "长度", vec![], 10)],
                    11,
                ),
                stmt_let("x", false, Some(call("选项::有", vec![int(1, 12)], 13)), 14),
                stmt_let("y", false, Some(path_expr("选项::无", 15)), 16),
                println_call(
                    vec![
                        str_lit("{} {}", 17),
                        method(path_expr("x", 18), "是有", vec![], 19),
                        method(path_expr("y", 20), "是无", vec![], 21),
                    ],
                    22,
                ),
                stmt_let("v", true, Some(call("向量::新建", vec![], 23)), 24),
                stmt_expr(method(path_expr("v", 25), "推入", vec![int(9, 26)], 27), 28),
                stmt_let("t", false, Some(macro_call("格式化", vec![str_lit("v={}", 29), method(path_expr("v", 30), "长度", vec![], 31)], 32)), 33),
            ],
            None,
            34,
        ))]);
        let rs = emit_rust(&prog, &TypeckOutput::default()).unwrap();
        assert!(rs.contains("#![allow(non_snake_case"));
        assert!(rs.contains("fn main()"));
        assert!(rs.contains("String::from(\"abc\")"));
        assert!(rs.contains(".push_str(&(\"def\"))"));
        assert!(rs.contains(".len() as i64"));
        assert!(rs.contains("Some(1)"));
        assert!(rs.contains("None"));
        assert!(rs.contains(".is_some()"));
        assert!(rs.contains(".is_none()"));
        assert!(rs.contains("Vec::new()"));
        assert!(rs.contains(".push(9)"));
        assert!(rs.contains("format!(\"v={}\""));
        assert!(rs.contains("println!(\"{} {}\""));
    }

    #[test]
    fn test_rust_hello_world_e2e() {
        let prog = program(vec![main_item(block(
            vec![println_call(
                vec![str_lit("你好，锈语！{}", 1), int(2026, 2)],
                3,
            )],
            None,
            4,
        ))]);
        assert_eq!(run_ok(&prog), "你好，锈语！2026\n");
    }

    #[test]
    fn test_rust_struct_impl_enum_match_e2e() {
        let new_m = fn_decl(
            "新建",
            vec![param_typed("名字", false, "字串", 1)],
            Some("问候者"),
            block(
                vec![stmt_expr(
                    ret(
                        Some(struct_lit(
                            "问候者",
                            vec![("问候次数", int(0, 2)), ("名字", path_expr("名字", 3))],
                            4,
                        )),
                        5,
                    ),
                    6,
                )],
                None,
                7,
            ),
            8,
        );
        let greet = fn_decl(
            "问候",
            vec![param_self(true, true, 1)],
            Some("字串"),
            block(
                vec![
                    stmt_expr(
                        assign(
                            Some(BinOp::Add),
                            field(self_expr(10), "问候次数", 11),
                            int(1, 12),
                            13,
                        ),
                        14,
                    ),
                    stmt_expr(
                        ret(
                            Some(macro_call(
                                "格式化",
                                vec![
                                    str_lit("你好，{}（第 {} 次）", 20),
                                    field(self_expr(14), "名字", 15),
                                    field(self_expr(16), "问候次数", 17),
                                ],
                                18,
                            )),
                            19,
                        ),
                        20,
                    ),
                ],
                None,
                21,
            ),
            22,
        );
        let count = fn_decl(
            "次数",
            vec![param_self(true, false, 1)],
            Some("整64"),
            block(
                vec![stmt_expr(
                    ret(Some(field(self_expr(10), "问候次数", 11)), 12),
                    13,
                )],
                None,
                14,
            ),
            15,
        );
        let area = fn_item(
            "面积",
            vec![param_typed("s", false, "形状", 1)],
            Some("整64"),
            block(
                vec![],
                Some(match_expr(
                    path_expr("s", 10),
                    vec![
                        arm(
                            pat_variant("形状::圆", vec![pat_ident("半径", false, 11)], 12),
                            None,
                            binary(
                                BinOp::Mul,
                                binary(BinOp::Mul, path_expr("半径", 13), path_expr("半径", 14), 15),
                                int(3, 16),
                                17,
                            ),
                            18,
                        ),
                        arm(
                            pat_variant(
                                "形状::矩形",
                                vec![pat_ident("宽", false, 19), pat_ident("高", false, 20)],
                                21,
                            ),
                            None,
                            binary(BinOp::Mul, path_expr("宽", 22), path_expr("高", 23), 24),
                            25,
                        ),
                        arm(pat_variant("形状::空", vec![], 26), None, int(0, 27), 28),
                        arm(pat_wild(29), None, int(-1, 30), 31),
                    ],
                    32,
                )),
                34,
            ),
            0,
        );
        let prog = program(vec![
            struct_item("问候者", vec![("问候次数", "整64"), ("名字", "字串")], 1),
            impl_item("问候者", vec![new_m, greet, count], 2),
            enum_item(
                "形状",
                vec![
                    ("圆", vec!["整64"]),
                    ("矩形", vec!["整64", "整64"]),
                    ("空", vec![]),
                ],
                3,
            ),
            area,
            main_item(block(
                vec![
                    stmt_let(
                        "g",
                        true,
                        Some(call(
                            "问候者::新建",
                            vec![call("字串::从", vec![str_lit("锈语", 30)], 31)],
                            32,
                        )),
                        33,
                    ),
                    stmt_let("a", false, Some(method(path_expr("g", 40), "问候", vec![], 41)), 42),
                    stmt_let("b", false, Some(method(path_expr("g", 43), "问候", vec![], 44)), 45),
                    println_call(vec![str_lit("{}", 50), path_expr("a", 51)], 52),
                    println_call(vec![str_lit("{}", 53), path_expr("b", 54)], 55),
                    println_call(
                        vec![str_lit("{}", 56), method(path_expr("g", 57), "次数", vec![], 58)],
                        59,
                    ),
                    stmt_let("c", false, Some(call("形状::圆", vec![int(2, 60)], 61)), 62),
                    stmt_let("d", false, Some(call("形状::矩形", vec![int(3, 63), int(4, 64)], 65)), 66),
                    println_call(
                        vec![
                            str_lit("{} {}", 67),
                            call("面积", vec![path_expr("c", 68)], 69),
                            call("面积", vec![path_expr("d", 70)], 71),
                        ],
                        72,
                    ),
                ],
                None,
                73,
            )),
        ]);
        assert_eq!(
            run_ok(&prog),
            "你好，锈语（第 1 次）\n你好，锈语（第 2 次）\n2\n12 12\n"
        );
    }

    #[test]
    fn test_rust_option_result_vec_loop_match_e2e() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("x", false, Some(call("有", vec![int(41, 10)], 11)), 12),
                println_call(vec![str_lit("{}", 13), method(path_expr("x", 14), "是有", vec![], 15)], 16),
                println_call(
                    vec![str_lit("{}", 17), binary(BinOp::Add, method(path_expr("x", 18), "解包", vec![], 19), int(1, 20), 21)],
                    22,
                ),
                stmt_let("y", false, Some(path_expr("选项::无", 23)), 24),
                println_call(
                    vec![
                        str_lit("{} {}", 25),
                        method(path_expr("y", 26), "是无", vec![], 27),
                        method(path_expr("y", 28), "解包或", vec![int(99, 29)], 30),
                    ],
                    31,
                ),
                stmt_let("r", false, Some(call("结果::成功", vec![int(7, 32)], 33)), 34),
                stmt_expr(
                    match_expr(
                        path_expr("r", 35),
                        vec![
                            arm(pat_variant("结果::成功", vec![pat_ident("v", false, 36)], 37), None, macro_call("打印行", vec![str_lit("成功 {}", 38), path_expr("v", 39)], 40), 41),
                            arm(pat_variant("结果::失败", vec![pat_ident("e", false, 42)], 43), None, macro_call("打印行", vec![str_lit("失败 {}", 44), path_expr("e", 45)], 46), 47),
                        ],
                        48,
                    ),
                    49,
                ),
                stmt_let("r2", false, Some(call("失败", vec![call("字串::从", vec![str_lit("坏了", 50)], 51)], 52)), 53),
                stmt_expr(
                    match_expr(
                        path_expr("r2", 54),
                        vec![
                            arm(pat_variant("结果::成功", vec![pat_wild(55)], 56), None, macro_call("打印行", vec![str_lit("ok", 57)], 58), 59),
                            arm(pat_variant("结果::失败", vec![pat_ident("msg", false, 60)], 61), None, macro_call("打印行", vec![str_lit("失败: {}", 62), path_expr("msg", 63)], 64), 65),
                        ],
                        66,
                    ),
                    67,
                ),
                stmt_let("v", true, Some(call("向量::新建", vec![], 68)), 69),
                stmt_expr(method(path_expr("v", 70), "推入", vec![int(10, 71)], 72), 73),
                stmt_expr(method(path_expr("v", 74), "推入", vec![int(20, 75)], 76), 77),
                stmt_expr(method(path_expr("v", 78), "推入", vec![int(30, 79)], 80), 81),
                stmt_let("i", false, Some(int(1, 82)), 83),
                stmt_expr(assign(None, index(path_expr("v", 84), path_expr("i", 85), 86), int(25, 87), 88), 89),
                println_call(
                    vec![
                        str_lit("{} {} {}", 90),
                        method(path_expr("v", 91), "长度", vec![], 92),
                        index(path_expr("v", 93), path_expr("i", 94), 95),
                        method(method(path_expr("v", 96), "弹出", vec![], 97), "解包", vec![], 98),
                    ],
                    99,
                ),
                stmt_let("sum", true, Some(int(0, 100)), 101),
                stmt_expr(
                    for_expr(
                        pat_ident("k", false, 102),
                        range(Some(int(0, 103)), Some(int(5, 104)), true, 105),
                        block(
                            vec![stmt_expr(assign(Some(BinOp::Add), path_expr("sum", 106), path_expr("k", 107), 108), 109)],
                            None,
                            110,
                        ),
                        111,
                    ),
                    112,
                ),
                println_call(vec![str_lit("{}", 113), path_expr("sum", 114)], 115),
            ],
            None,
            116,
        ))]);
        assert_eq!(
            run_ok(&prog),
            "true\n42\ntrue 99\n成功 7\n失败: 坏了\n3 25 30\n15\n"
        );
    }

    #[test]
    fn test_rust_string_vec_methods_and_index_e2e() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("s", true, Some(call("字串::从", vec![str_lit("abc", 10)], 11)), 12),
                println_call(vec![str_lit("{}", 13), method(path_expr("s", 14), "长度", vec![], 15)], 16),
                stmt_expr(method(path_expr("s", 17), "追加", vec![str_lit("def", 18)], 19), 20),
                println_call(vec![str_lit("{}", 21), path_expr("s", 22)], 23),
                println_call(vec![str_lit("{}", 24), method(path_expr("s", 25), "包含", vec![str_lit("cd", 26)], 27)], 28),
                stmt_let("t", false, Some(method(path_expr("s", 29), "克隆", vec![], 30)), 31),
                stmt_expr(method(path_expr("s", 32), "追加", vec![str_lit("!", 33)], 34), 35),
                println_call(vec![str_lit("{} {}", 36), path_expr("s", 37), path_expr("t", 38)], 39),
                println_call(vec![str_lit("{}", 40), method(method(call("字串::新建", vec![], 41), "为空", vec![], 42), "克隆", vec![], 43)], 44),
                stmt_let("arr", true, Some(array(vec![int(4, 50), int(5, 51), int(6, 52)], 53)), 54),
                stmt_let("idx", false, Some(int(2, 55)), 56),
                println_call(
                    vec![str_lit("{} {}", 57), index(path_expr("arr", 58), path_expr("idx", 59), 60), method(path_expr("arr", 61), "长度", vec![], 62)],
                    63,
                ),
            ],
            None,
            64,
        ))]);
        assert_eq!(run_ok(&prog), "3\nabcdef\ntrue\nabcdef! abcdef\ntrue\n6 3\n");
    }

    #[test]
    fn test_rust_generics_traits_lifetimes_closures_e2e() {
        // 泛型函数 恒等<T>(x: T) -> T
        let ident_fn = Item {
            vis: Visibility::Private,
            kind: ItemKind::Fn(FnItem {
                name: ident("恒等", 1),
                is_async: false,
                is_unsafe: false,
                generics: vec![GenericParam {
                    name: ident("T", 1),
                    bounds: Vec::new(),
                    is_lifetime: false,
                    span: sp(1, 2),
                }],
                params: vec![param_typed("x", false, "T", 2)],
                ret_ty: Some(ty_path("T", 3)),
                body: Some(block(vec![stmt_expr(ret(Some(path_expr("x", 4)), 5), 6)], None, 7)),
                span: sp(0, 8),
            }),
            span: sp(0, 8),
        };
        // 结构 包装<T> { 值: T }
        let mut tmp_path = path("包装", 10);
        tmp_path.segments[0].generics = vec![ty_path("T", 10)];
        let wrap_struct = Item {
            vis: Visibility::Private,
            kind: ItemKind::Struct(StructItem {
                name: ident("包装", 10),
                generics: vec![GenericParam {
                    name: ident("T", 10),
                    bounds: Vec::new(),
                    is_lifetime: false,
                    span: sp(10, 11),
                }],
                fields: vec![StructField {
                    vis: Visibility::Private,
                    name: ident("值", 11),
                    ty: ty_path("T", 12),
                    span: sp(11, 12),
                }],
                span: sp(9, 13),
            }),
            span: sp(9, 13),
        };
        // 特质 问候 { 函数 问候(自身: &本型) -> 字串; }
        let trait_method = FnItem {
            name: ident("问候", 20),
            is_async: false,
            is_unsafe: false,
            generics: Vec::new(),
            params: vec![param_self(true, false, 21)],
            ret_ty: Some(ty_path("字串", 22)),
            body: None,
            span: sp(20, 23),
        };
        let trait_item = Item {
            vis: Visibility::Private,
            kind: ItemKind::Trait(TraitItem {
                name: ident("问候", 19),
                generics: Vec::new(),
                methods: vec![trait_method],
                span: sp(18, 24),
            }),
            span: sp(18, 24),
        };
        // 结构 人 { 名字: 字串 }
        let person = struct_item("人", vec![("名字", "字串")], 30);
        // 实现 问候 为 人 { 函数 问候(自身: &本型) -> 字串 {...} }
        let impl_greet = fn_decl(
            "问候",
            vec![param_self(true, false, 31)],
            Some("字串"),
            block(
                vec![stmt_expr(
                    ret(
                        Some(macro_call(
                            "格式化",
                            vec![str_lit("你好，{}", 32), field(self_expr(33), "名字", 34)],
                            35,
                        )),
                        36,
                    ),
                    37,
                )],
                None,
                38,
            ),
            39,
        );
        let trait_impl = Item {
            vis: Visibility::Private,
            kind: ItemKind::Impl(ImplItem {
                generics: Vec::new(),
                trait_path: Some(path("问候", 40)),
                target_ty: ty_path("人", 41),
                methods: vec![impl_greet],
                span: sp(40, 42),
            }),
            span: sp(40, 42),
        };
        // 函数 首字符<'甲>(s: &'甲 串片) -> &'甲 串片 { 返回 s; }
        let lifetime_ref = |is_mut: bool, inner: &str| TypeExpr {
            kind: TypeKind::Ref {
                lifetime: Some("甲".to_string()),
                is_mut,
                inner: Box::new(ty_path(inner, 50)),
            },
            span: sp(50, 51),
        };
        let first_char = Item {
            vis: Visibility::Private,
            kind: ItemKind::Fn(FnItem {
                name: ident("首字符", 49),
                is_async: false,
                is_unsafe: false,
                generics: vec![GenericParam {
                    name: ident("甲", 49),
                    bounds: Vec::new(),
                    is_lifetime: true,
                    span: sp(49, 50),
                }],
                params: vec![FnParam::Typed {
                    name: ident("s", 50),
                    is_mut: false,
                    ty: lifetime_ref(false, "串片"),
                    span: sp(50, 51),
                }],
                ret_ty: Some(lifetime_ref(false, "串片")),
                body: Some(block(
                    vec![stmt_expr(ret(Some(path_expr("s", 52)), 53), 54)],
                    None,
                    55,
                )),
                span: sp(48, 56),
            }),
            span: sp(48, 56),
        };
        let type_alias = Item {
            vis: Visibility::Private,
            kind: ItemKind::TypeAlias(TypeAliasItem {
                name: ident("整数别名", 60),
                generics: Vec::new(),
                ty: ty_path("整64", 61),
                span: sp(60, 62),
            }),
            span: sp(60, 62),
        };
        let prog = program(vec![
            ident_fn,
            wrap_struct,
            trait_item,
            person,
            trait_impl,
            first_char,
            type_alias,
            const_item("基准", "整64", int(100, 70), 71),
            main_item(block(
                vec![
                    stmt_let("a", false, Some(call("恒等", vec![int(5, 80)], 81)), 82),
                    stmt_let(
                        "w",
                        false,
                        Some(struct_lit("包装", vec![("值", int(9, 83))], 84)),
                        85,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {}", 86),
                            path_expr("a", 87),
                            field(path_expr("w", 88), "值", 89),
                        ],
                        90,
                    ),
                    stmt_let(
                        "p",
                        false,
                        Some(struct_lit("人", vec![("名字", call("字串::从", vec![str_lit("锈语", 91)], 92))], 93)),
                        94,
                    ),
                    println_call(
                        vec![str_lit("{}", 95), method(path_expr("p", 96), "问候", vec![], 97)],
                        98,
                    ),
                    println_call(
                        vec![str_lit("{}", 99), call("首字符", vec![str_lit("abc", 100)], 101)],
                        102,
                    ),
                    stmt_let(
                        "加一",
                        false,
                        Some(closure(
                            false,
                            vec![("x", Some(ty_path("整64", 103)))],
                            binary(BinOp::Add, path_expr("x", 104), int(1, 105), 106),
                            107,
                        )),
                        108,
                    ),
                    println_call(
                        vec![str_lit("{} {}", 109), call("加一", vec![int(41, 110)], 111), path_expr("基准", 112)],
                        113,
                    ),
                    println_call(
                        vec![str_lit("{}", 114), binary(BinOp::Add, int(1, 115), int(2, 116), 117)],
                        118,
                    ),
                ],
                None,
                119,
            )),
        ]);
        assert_eq!(run_ok(&prog), "5 9\n你好，锈语\nabc\n42 100\n3\n");
    }

    #[test]
    fn test_rust_builtin_helpers_and_mappings() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("argv", false, Some(call("命令行参数", vec![], 1)), 2),
                stmt_let(
                    "r",
                    false,
                    Some(call("读文件", vec![str_lit("不存在.txt", 3)], 4)),
                    5,
                ),
                stmt_expr(
                    call(
                        "写文件",
                        vec![str_lit("x.txt", 6), str_lit("hi", 7)],
                        8,
                    ),
                    9,
                ),
                stmt_expr(
                    call(
                        "调用命令",
                        vec![str_lit("gcc", 10), macro_call("向量", vec![], 11)],
                        12,
                    ),
                    13,
                ),
                stmt_expr(call("整64转字串", vec![int(5, 14)], 15), 16),
                stmt_expr(call("字串转整64", vec![str_lit("5", 17)], 18), 19),
                stmt_expr(call("退出", vec![int(0, 20)], 21), 22),
            ],
            None,
            23,
        ))]);
        let rs = emit_rust(&prog, &TypeckOutput::default()).unwrap();
        assert!(rs.contains("fn __xy_args() -> Vec<String>"));
        assert!(rs.contains("fn __xy_read_file("));
        assert!(rs.contains("fn __xy_write_file("));
        assert!(rs.contains("fn __xy_exec("));
        assert!(rs.contains("fn __xy_exit("));
        assert!(rs.contains("__xy_args()"));
        assert!(rs.contains("__xy_read_file(&(\"不存在.txt\"))"));
        assert!(rs.contains("__xy_write_file(&(\"x.txt\"), &(\"hi\"))"));
        assert!(rs.contains("__xy_exec(&(\"gcc\"), &(Vec::<String>::new()))"));
        assert!(rs.contains("__xy_i64_to_string((5) as i64)"));
        assert!(rs.contains("__xy_string_to_i64(&(\"5\"))"));
        assert!(rs.contains("__xy_exit((0) as i64)"));

        let prog2 = program(vec![main_item(block(
            vec![
                stmt_let(
                    "s",
                    true,
                    Some(call("字串::从", vec![str_lit("abc", 30)], 31)),
                    32,
                ),
                stmt_expr(
                    method(path_expr("s", 33), "推入字节", vec![int(65, 34)], 35),
                    36,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {} {}", 37),
                        method(path_expr("s", 38), "字节长", vec![], 39),
                        method(path_expr("s", 40), "按字节取", vec![int(0, 41)], 42),
                        method(
                            path_expr("s", 43),
                            "切片",
                            vec![int(0, 44), int(1, 45)],
                            46,
                        ),
                        method(path_expr("s", 47), "等于", vec![str_lit("Abc", 48)], 49),
                    ],
                    50,
                ),
            ],
            None,
            51,
        ))]);
        let rs2 = emit_rust(&prog2, &TypeckOutput::default()).unwrap();
        assert!(rs2.contains("__xy_str_push_byte(&mut s, (65) as i64)"));
        assert!(rs2.contains("s.len() as i64"));
        assert!(rs2.contains("__xy_str_byte_at(&(s), (0) as i64)"));
        assert!(rs2.contains("__xy_str_slice(&(s), (0) as i64, (1) as i64)"));
        assert!(rs2.contains("__xy_str_eq(&(s), &(\"Abc\"))"));
    }

    #[test]
    fn test_rust_string_byte_and_conversion_builtins_e2e() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let(
                    "s",
                    true,
                    Some(call("字串::从", vec![str_lit("a你", 1)], 2)),
                    3,
                ),
                println_call(
                    vec![
                        str_lit("{}", 4),
                        method(path_expr("s", 5), "字节长", vec![], 6),
                    ],
                    7,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {}", 8),
                        method(path_expr("s", 9), "按字节取", vec![int(0, 10)], 11),
                        method(path_expr("s", 12), "按字节取", vec![int(1, 13)], 14),
                        method(path_expr("s", 15), "按字节取", vec![int(4, 16)], 17),
                        method(path_expr("s", 18), "按字节取", vec![int(-1, 19)], 20),
                    ],
                    21,
                ),
                println_call(
                    vec![
                        str_lit("[{}][{}][{}][{}][{}]", 22),
                        method(path_expr("s", 23), "切片", vec![int(0, 24), int(1, 25)], 26),
                        method(path_expr("s", 27), "切片", vec![int(0, 28), int(4, 29)], 30),
                        method(path_expr("s", 31), "切片", vec![int(1, 32), int(2, 33)], 34),
                        method(path_expr("s", 35), "切片", vec![int(2, 36), int(1, 37)], 38),
                        method(path_expr("s", 39), "切片", vec![int(0, 40), int(5, 41)], 42),
                    ],
                    43,
                ),
                stmt_expr(
                    method(path_expr("s", 44), "推入字节", vec![int(66, 45)], 46),
                    47,
                ),
                stmt_expr(
                    method(path_expr("s", 48), "推入字节", vec![int(200, 49)], 50),
                    51,
                ),
                stmt_expr(
                    method(path_expr("s", 52), "推入字节", vec![int(-3, 53)], 54),
                    55,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {}", 56),
                        path_expr("s", 57),
                        method(path_expr("s", 58), "等于", vec![str_lit("a你B", 59)], 60),
                        method(path_expr("s", 61), "等于", vec![str_lit("a你", 62)], 63),
                    ],
                    64,
                ),
                stmt_expr(
                    method(path_expr("s", 65), "追加", vec![str_lit("!", 66)], 67),
                    68,
                ),
                println_call(
                    vec![
                        str_lit("{} {}", 69),
                        method(path_expr("s", 70), "包含", vec![str_lit("B!", 71)], 72),
                        method(path_expr("s", 73), "字节长", vec![], 74),
                    ],
                    75,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {}", 76),
                        call("整64转字串", vec![int(-123, 77)], 78),
                        call("整64转字串", vec![int(0, 79)], 80),
                        call("整64转字串", vec![int(9223372036854775807i128, 81)], 82),
                    ],
                    83,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {} {}", 84),
                        call("字串转整64", vec![str_lit("42", 85)], 86),
                        call("字串转整64", vec![str_lit("-17", 87)], 88),
                        call("字串转整64", vec![str_lit("abc", 89)], 90),
                        call(
                            "字串转整64",
                            vec![str_lit("999999999999999999999999", 91)],
                            92,
                        ),
                        call("字串转整64", vec![str_lit("", 93)], 94),
                    ],
                    95,
                ),
            ],
            None,
            96,
        ))]);
        assert_eq!(
            run_ok(&prog),
            "4\n97 228 -1 -1\n[a][a你][][][]\na你B true false\ntrue 6\n-123 0 9223372036854775807\n42 -17 0 0 0\n"
        );
    }

    #[test]
    fn test_rust_file_and_command_builtins_e2e() {
        let path = unique_path("txt");
        let missing = unique_path("missing");
        let bad_parent = unique_path("baddir");
        let bad = bad_parent.join("x.txt");
        let path_s = path.to_string_lossy().to_string();
        let missing_s = missing.to_string_lossy().to_string();
        let bad_s = bad.to_string_lossy().to_string();
        let shell_prog = if cfg!(windows) { "cmd" } else { "sh" };
        let shell_args: Vec<Expr> = if cfg!(windows) {
            vec![str_lit("/C", 200), str_lit("exit", 201), str_lit("3", 202)]
        } else {
            vec![str_lit("-c", 200), str_lit("exit 3", 201)]
        };
        let prog = program(vec![main_item(block(
            vec![
                stmt_let(
                    "w",
                    false,
                    Some(call(
                        "写文件",
                        vec![str_lit(&path_s, 1), str_lit("你好\n锈语", 2)],
                        3,
                    )),
                    4,
                ),
                println_call(
                    vec![
                        str_lit("{}", 5),
                        method(path_expr("w", 6), "是成功", vec![], 7),
                    ],
                    8,
                ),
                stmt_let(
                    "r",
                    false,
                    Some(call("读文件", vec![str_lit(&path_s, 9)], 10)),
                    11,
                ),
                println_call(
                    vec![
                        str_lit("{}", 12),
                        method(path_expr("r", 13), "解包", vec![], 14),
                    ],
                    15,
                ),
                stmt_let(
                    "r2",
                    false,
                    Some(call("读文件", vec![str_lit(&missing_s, 16)], 17)),
                    18,
                ),
                println_call(
                    vec![
                        str_lit("{}", 19),
                        method(path_expr("r2", 20), "是失败", vec![], 21),
                    ],
                    22,
                ),
                stmt_let(
                    "w2",
                    false,
                    Some(call(
                        "写文件",
                        vec![str_lit(&bad_s, 23), str_lit("x", 24)],
                        25,
                    )),
                    26,
                ),
                println_call(
                    vec![
                        str_lit("{}", 27),
                        method(path_expr("w2", 28), "是失败", vec![], 29),
                    ],
                    30,
                ),
                stmt_let(
                    "c1",
                    false,
                    Some(call(
                        "调用命令",
                        vec![
                            str_lit("xiuyu_missing_program_xyz_12345", 31),
                            macro_call("向量", vec![], 32),
                        ],
                        33,
                    )),
                    34,
                ),
                println_call(vec![str_lit("{}", 35), path_expr("c1", 36)], 37),
                stmt_let(
                    "c2",
                    false,
                    Some(call(
                        "调用命令",
                        vec![
                            str_lit(shell_prog, 38),
                            macro_call("向量", shell_args, 39),
                        ],
                        40,
                    )),
                    41,
                ),
                println_call(vec![str_lit("{}", 42), path_expr("c2", 43)], 44),
            ],
            None,
            45,
        ))]);
        let (stdout, stderr, code) = compile_and_run(&prog);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&bad_parent);
        assert_eq!(code, 0, "stderr: {}\n{}", stderr, stdout);
        assert_eq!(stdout, "true\n你好\n锈语\ntrue\ntrue\n-1\n3\n");
        assert!(!missing.exists());
        assert!(!bad.exists());
    }

    #[test]
    fn test_rust_exit_builtin_preserves_code_without_killing_host() {
        let prog = program(vec![main_item(block(
            vec![
                println_call(vec![str_lit("before", 1)], 2),
                stmt_expr(call("退出", vec![int(7, 3)], 4), 5),
                println_call(vec![str_lit("after", 6)], 7),
            ],
            None,
            8,
        ))]);
        let (stdout, stderr, code) = compile_and_run(&prog);
        assert_eq!(code, 7, "stderr: {}", stderr);
        assert_eq!(stdout, "before\n");
    }

    #[test]
    fn test_rust_command_line_args_builtin_e2e() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("argv", false, Some(call("命令行参数", vec![], 1)), 2),
                println_call(
                    vec![
                        str_lit("{}", 3),
                        method(path_expr("argv", 4), "长度", vec![], 5),
                    ],
                    6,
                ),
                println_call(
                    vec![
                        str_lit("{}|{}", 7),
                        index(path_expr("argv", 8), int(1, 9), 10),
                        index(path_expr("argv", 11), int(2, 12), 13),
                    ],
                    14,
                ),
            ],
            None,
            15,
        ))]);
        let rs = emit_rust(&prog, &TypeckOutput::default()).expect("Rust 转译失败");
        let exe = unique_path("exe");
        compile_rust_to_binary(&rs, &exe)
            .unwrap_or_else(|e| panic!("rustc 编译失败: {}\n--- Rust 源码 ---\n{}", e, rs));
        let out = Command::new(&exe)
            .args(["甲", "b c"])
            .output()
            .expect("运行生成的 Rust 程序失败");
        let _ = std::fs::remove_file(&exe);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "3\n甲|b c\n");
    }

    #[test]
    fn test_rust_compile_error_message_is_chinese() {
        let exe = unique_path("exe");
        let err = compile_rust_to_binary("fn main() { let x: i32 = \"错误\"; }", &exe).unwrap_err();
        assert!(err.contains("Rust 后端编译失败"), "错误信息: {}", err);
        assert!(err.contains("mismatched types") || err.contains("expected"), "错误信息: {}", err);
    }
}
