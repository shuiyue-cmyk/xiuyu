//! C99 原生代码生成后端。
//!
//! 将锈语 AST 翻译为独立、纯 ASCII 标识符（中文标识符经过 `xy_uXXXX_` 编码）、
//! 零外部依赖的 C99 源码，并内联极简运行时（XiuyuStr / 动态容器 / 格式化 / 断言等）。
//! 由 `compile_c99_to_binary` 调用 GCC 编译为原生可执行文件。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path as StdPath;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use xiuyu_ast::*;
use xiuyu_hir::TypeckOutput;

const RUNTIME_C: &str = include_str!("c_runtime.c");

/// 自举使用的内建全局函数（统一采用全局中文名；同时兼容 `标准::` 前缀写法）。
const BOOTSTRAP_GLOBAL_FNS: &[&str] = &[
    "命令行参数",
    "读文件",
    "写文件",
    "调用命令",
    "退出",
    "整64转字串",
    "字串转整64",
];

fn bootstrap_builtin_name(path: &Path) -> Option<&'static str> {
    let segs = &path.segments;
    let last = segs.last()?.ident.name.as_str();
    let cand = BOOTSTRAP_GLOBAL_FNS.iter().copied().find(|&n| n == last)?;
    if segs.len() == 1 || (segs.len() == 2 && segs[0].ident.name == "标准") {
        Some(cand)
    } else {
        None
    }
}

/// 将锈语标识符编码为合法且纯 ASCII 的 C99 标识符。
pub fn mangle_ident(name: &str) -> String {
    if name == "主" {
        return "xy_main".to_string();
    }
    let mut s = String::from("xy_");
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            s.push(ch);
        } else {
            let _ = write!(s, "u{:04X}_", ch as u32);
        }
    }
    if s == "xy_" {
        s.push_str("empty");
    }
    s
}

/// 将 Rust 字符串编码为 C99 字符串字面量（非 ASCII 字节使用三位八进制转义，保证生成源码纯 ASCII）。
fn c_str_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for &b in s.as_bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{:03o}", b);
            }
        }
    }
    out.push('"');
    out
}

fn int_literal_c(v: i64) -> String {
    if v == i64::MIN {
        "INT64_MIN".to_string()
    } else {
        format!("((int64_t){}LL)", v)
    }
}

fn float_literal_c(v: f64) -> String {
    if v.is_nan() {
        return "(0.0 / 0.0)".to_string();
    }
    if v.is_infinite() {
        return if v > 0.0 {
            "(1.0 / 0.0)".to_string()
        } else {
            "(-1.0 / 0.0)".to_string()
        };
    }
    format!("{:?}", v)
}

fn type_name_of(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeKind::Path(p) => p.last_name().unwrap_or("").to_string(),
        TypeKind::Ref { inner, .. } => type_name_of(inner),
        _ => String::new(),
    }
}

#[derive(Clone)]
struct EnumVariantDef {
    name: String,
    arity: usize,
    field_names: Option<Vec<String>>,
}

#[derive(Clone)]
struct EnumDef {
    variants: Vec<EnumVariantDef>,
}

#[derive(Clone)]
struct MethodInfo {
    type_name: String,
    method_name: String,
    has_self: bool,
    item: FnItem,
}

#[derive(Clone)]
struct FnInfo {
    name: String,
    c_name: String,
    item: FnItem,
}

#[derive(Clone)]
struct GlobalInfo {
    c_name: String,
    item: ConstItem,
}

#[derive(Clone)]
struct VarBinding {
    lvalue: String,
    ptr_expr: String,
}

struct CGen {
    enums: HashMap<String, EnumDef>,
    structs: Vec<StructItem>,
    functions: Vec<FnInfo>,
    fn_names: HashMap<String, String>,
    methods: Vec<MethodInfo>,
    method_map: HashMap<(String, String), usize>,
    globals: Vec<GlobalInfo>,
    global_map: HashMap<String, String>,
    scope_stack: Vec<HashMap<String, VarBinding>>,
    loop_stack: Vec<Option<String>>,
    deferred_closures: Vec<String>,
    closure_names: Vec<String>,
    counter: usize,
}

pub fn emit_c99(program: &Program, _typed: &TypeckOutput) -> Result<String, String> {
    let mut g = CGen {
        enums: HashMap::new(),
        structs: Vec::new(),
        functions: Vec::new(),
        fn_names: HashMap::new(),
        methods: Vec::new(),
        method_map: HashMap::new(),
        globals: Vec::new(),
        global_map: HashMap::new(),
        scope_stack: Vec::new(),
        loop_stack: Vec::new(),
        deferred_closures: Vec::new(),
        closure_names: Vec::new(),
        counter: 0,
    };
    g.collect_items(&program.items, "");
    g.generate()
}

impl CGen {
    fn fresh(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("xy_{}{}", prefix, self.counter)
    }

    fn collect_items(&mut self, items: &[Item], prefix: &str) {
        for it in items {
            match &it.kind {
                ItemKind::Fn(f) => {
                    let simple = f.name.name.clone();
                    let qual = if prefix.is_empty() {
                        simple.clone()
                    } else {
                        format!("{}::{}", prefix, simple)
                    };
                    let c_name = if simple == "主" && prefix.is_empty() {
                        "xy_main".to_string()
                    } else {
                        format!("xy_fn_{}", mangle_ident(&qual))
                    };
                    self.fn_names.entry(qual.clone()).or_insert_with(|| c_name.clone());
                    self.fn_names.entry(simple.clone()).or_insert_with(|| c_name.clone());
                    self.functions.push(FnInfo {
                        name: simple,
                        c_name,
                        item: f.clone(),
                    });
                }
                ItemKind::Struct(s) => {
                    if !self.structs.iter().any(|x| x.name.name == s.name.name) {
                        self.structs.push(s.clone());
                    }
                }
                ItemKind::Enum(e) => {
                    let variants = e
                        .variants
                        .iter()
                        .map(|v| match &v.kind {
                            VariantKind::Unit => EnumVariantDef {
                                name: v.name.name.clone(),
                                arity: 0,
                                field_names: None,
                            },
                            VariantKind::Tuple(tys) => EnumVariantDef {
                                name: v.name.name.clone(),
                                arity: tys.len(),
                                field_names: None,
                            },
                            VariantKind::Struct(fields) => EnumVariantDef {
                                name: v.name.name.clone(),
                                arity: fields.len(),
                                field_names: Some(
                                    fields.iter().map(|f| f.name.name.clone()).collect(),
                                ),
                            },
                        })
                        .collect();
                    self.enums.insert(e.name.name.clone(), EnumDef { variants });
                }
                ItemKind::Impl(im) => {
                    let tname = type_name_of(&im.target_ty);
                    for m in &im.methods {
                        let has_self = m
                            .params
                            .iter()
                            .any(|p| matches!(p, FnParam::SelfParam { .. }));
                        let idx = self.methods.len();
                        self.methods.push(MethodInfo {
                            type_name: tname.clone(),
                            method_name: m.name.name.clone(),
                            has_self,
                            item: m.clone(),
                        });
                        self.method_map.insert((tname.clone(), m.name.name.clone()), idx);
                    }
                }
                ItemKind::Const(c) => {
                    let simple = c.name.name.clone();
                    let qual = if prefix.is_empty() {
                        simple.clone()
                    } else {
                        format!("{}::{}", prefix, simple)
                    };
                    let c_name = format!("xy_g_{}", mangle_ident(&qual));
                    self.global_map.entry(simple).or_insert_with(|| c_name.clone());
                    self.global_map.entry(qual).or_insert_with(|| c_name.clone());
                    self.globals.push(GlobalInfo {
                        c_name,
                        item: c.clone(),
                    });
                }
                ItemKind::Mod(m) => {
                    if let Some(inner) = &m.items {
                        let np = if prefix.is_empty() {
                            m.name.name.clone()
                        } else {
                            format!("{}::{}", prefix, m.name.name)
                        };
                        self.collect_items(inner, &np);
                    }
                }
                _ => {}
            }
        }
    }

    fn lookup_var(&self, name: &str) -> Option<VarBinding> {
        for scope in self.scope_stack.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(b.clone());
            }
        }
        None
    }

    fn find_unit_variant(&self, name: &str) -> Option<(String, String)> {
        let mut keys: Vec<&String> = self.enums.keys().collect();
        keys.sort();
        for k in keys {
            if let Some(v) = self
                .enums
                .get(k)
                .and_then(|e| e.variants.iter().find(|v| v.arity == 0 && v.name == name))
            {
                return Some((k.clone(), v.name.clone()));
            }
        }
        None
    }

    fn enum_field_index_for_struct_pattern(&self, path: &Path, field: &str) -> i64 {
        let segs: Vec<&str> = path
            .segments
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect();
        if segs.len() >= 2 {
            let tyn = segs[segs.len() - 2];
            let vname = segs[segs.len() - 1];
            if let Some(vd) = self
                .enums
                .get(tyn)
                .and_then(|e| e.variants.iter().find(|v| v.name == vname))
            {
                if let Some(names) = &vd.field_names {
                    if let Some(pos) = names.iter().position(|n| n == field) {
                        return pos as i64;
                    }
                }
            }
        }
        let vname = path.last_name().unwrap_or("");
        let mut keys: Vec<&String> = self.enums.keys().collect();
        keys.sort();
        for k in keys {
            if let Some(vd) = self
                .enums
                .get(k)
                .and_then(|e| e.variants.iter().find(|v| v.name == vname))
            {
                if let Some(names) = &vd.field_names {
                    if let Some(pos) = names.iter().position(|n| n == field) {
                        return pos as i64;
                    }
                }
            }
        }
        -1
    }

    fn emit_pat_test(
        &mut self,
        pat: &Pattern,
        val: &str,
        ok: &str,
        binds: &HashMap<String, String>,
        out: &mut String,
    ) -> Result<(), String> {
        match &pat.kind {
            PatternKind::Wildcard => {}
            PatternKind::Ident { name, .. } => {
                if let Some(local) = binds.get(&name.name) {
                    writeln!(
                        out,
                        "if ({ok}) {{ if (!xy_pat_ident({val}, {name}, &{local})) {ok} = 0; }}",
                        ok = ok,
                        val = val,
                        name = c_str_literal(&name.name),
                        local = local
                    )
                    .unwrap();
                }
            }
            PatternKind::IntLit(n) => {
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_int({}, {})) {} = 0; }}",
                    ok,
                    val,
                    int_literal_c(*n as i64),
                    ok
                )
                .unwrap();
            }
            PatternKind::BoolLit(b) => {
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_bool({}, {})) {} = 0; }}",
                    ok,
                    val,
                    if *b { 1 } else { 0 },
                    ok
                )
                .unwrap();
            }
            PatternKind::CharLit(c) => {
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_char({}, {}u)) {} = 0; }}",
                    ok,
                    val,
                    *c as u32,
                    ok
                )
                .unwrap();
            }
            PatternKind::StringLit(s) => {
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_str({}, {})) {} = 0; }}",
                    ok,
                    val,
                    c_str_literal(s),
                    ok
                )
                .unwrap();
            }
            PatternKind::Tuple(ps) => {
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_tuple({}, {})) {} = 0; }}",
                    ok,
                    val,
                    ps.len(),
                    ok
                )
                .unwrap();
                for (i, p) in ps.iter().enumerate() {
                    let sub = self.fresh("pv");
                    writeln!(out, "XyVal {} = xy_unit();", sub).unwrap();
                    writeln!(
                        out,
                        "if ({}) {{ {} = xy_tuple_get({}, {}); }}",
                        ok, sub, val, i
                    )
                    .unwrap();
                    self.emit_pat_test(p, &sub, ok, binds, out)?;
                }
            }
            PatternKind::Variant { path, fields } => {
                let vname = path.last_name().unwrap_or("");
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_variant({}, {}, {})) {} = 0; }}",
                    ok,
                    val,
                    c_str_literal(vname),
                    fields.len(),
                    ok
                )
                .unwrap();
                for (i, p) in fields.iter().enumerate() {
                    let sub = self.fresh("pv");
                    writeln!(out, "XyVal {} = xy_unit();", sub).unwrap();
                    writeln!(
                        out,
                        "if ({}) {{ {} = xy_enum_field({}, {}); }}",
                        ok, sub, val, i
                    )
                    .unwrap();
                    self.emit_pat_test(p, &sub, ok, binds, out)?;
                }
            }
            PatternKind::Struct { path, fields, .. } => {
                let head = path.last_name().unwrap_or("");
                writeln!(
                    out,
                    "if ({}) {{ if (!xy_pat_struct_head({}, {})) {} = 0; }}",
                    ok,
                    val,
                    c_str_literal(head),
                    ok
                )
                .unwrap();
                for (fname, subpat) in fields {
                    let sub = self.fresh("pv");
                    writeln!(out, "XyVal {} = xy_unit();", sub).unwrap();
                    let idx = self.enum_field_index_for_struct_pattern(path, &fname.name);
                    writeln!(
                        out,
                        "if ({}) {{ if (!xy_pattern_struct_field({}, {}, {}, {}, &{})) {} = 0; }}",
                        ok,
                        val,
                        c_str_literal(head),
                        c_str_literal(&fname.name),
                        idx,
                        sub,
                        ok
                    )
                    .unwrap();
                    self.emit_pat_test(subpat, &sub, ok, binds, out)?;
                }
            }
            PatternKind::Or(pats) => {
                let or_ok = self.fresh("or");
                writeln!(out, "if ({}) {{", ok).unwrap();
                writeln!(out, "int {} = 0;", or_ok).unwrap();
                for p in pats {
                    writeln!(out, "if (!{}) {{", or_ok).unwrap();
                    let sub_ok = self.fresh("pk");
                    writeln!(out, "int {} = 1;", sub_ok).unwrap();
                    self.emit_pat_test(p, val, &sub_ok, binds, out)?;
                    writeln!(out, "if ({}) {} = 1;", sub_ok, or_ok).unwrap();
                    writeln!(out, "}}").unwrap();
                }
                writeln!(out, "{} = {};", ok, or_ok).unwrap();
                writeln!(out, "}}").unwrap();
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let lo = pattern_const_val(start);
                let hi = pattern_const_val(end);
                match (lo, hi) {
                    (Some(l), Some(h)) => {
                        writeln!(
                            out,
                            "if ({}) {{ if (!xy_pat_range({}, {}, {}, {})) {} = 0; }}",
                            ok,
                            val,
                            l,
                            h,
                            if *inclusive { 1 } else { 0 },
                            ok
                        )
                        .unwrap();
                    }
                    _ => {
                        writeln!(out, "{} = 0;", ok).unwrap();
                    }
                }
            }
        }
        Ok(())
    }

    // ── 表达式代码生成 ──────────────────────────────────────────────

    fn args_ptr(temps: &[String]) -> String {
        if temps.is_empty() {
            "(XyVal*)0".to_string()
        } else {
            format!("(XyVal[]){{{}}}", temps.join(", "))
        }
    }

    fn emit_to_temp(&mut self, expr: &Expr, out: &mut String) -> Result<String, String> {
        let c = self.emit_expr(expr, out)?;
        let t = self.fresh("t");
        writeln!(out, "XyVal {} = {};", t, c).unwrap();
        Ok(t)
    }

    fn emit_lvalue_ptr(&mut self, expr: &Expr, out: &mut String) -> Result<String, String> {
        match &expr.kind {
            ExprKind::Path(p) => {
                if p.segments.len() == 1 {
                    let name = &p.segments[0].ident.name;
                    if let Some(b) = self.lookup_var(name) {
                        return Ok(b.ptr_expr);
                    }
                    if let Some(c) = self.global_map.get(name) {
                        return Ok(format!("&{}", c));
                    }
                    let c = self.emit_path_expr(p, out)?;
                    let t = self.fresh("tmp");
                    writeln!(out, "XyVal {} = {};", t, c).unwrap();
                    return Ok(format!("&{}", t));
                }
                let full = p.full_name();
                if let Some(c) = self.global_map.get(&full) {
                    return Ok(format!("&{}", c));
                }
                let c = self.emit_path_expr(p, out)?;
                let t = self.fresh("tmp");
                writeln!(out, "XyVal {} = {};", t, c).unwrap();
                Ok(format!("&{}", t))
            }
            ExprKind::SelfVal => {
                if let Some(b) = self.lookup_var("自身") {
                    return Ok(b.ptr_expr);
                }
                let t = self.fresh("tmp");
                writeln!(out, "XyVal {} = xy_panic_val({});", t, c_str_literal("`自身` 只能在方法内部使用")).unwrap();
                Ok(format!("&{}", t))
            }
            ExprKind::Deref(inner) => {
                let t = self.emit_to_temp(inner, out)?;
                let p = self.fresh("rp");
                writeln!(out, "XyVal* {} = xy_ref_target({});", p, t).unwrap();
                Ok(p)
            }
            ExprKind::Field { receiver, field } => {
                let base = self.emit_lvalue_ptr(receiver, out)?;
                let p = self.fresh("fp");
                writeln!(
                    out,
                    "XyVal* {} = xy_field_ptr({}, {});",
                    p,
                    base,
                    c_str_literal(&field.name)
                )
                .unwrap();
                Ok(p)
            }
            ExprKind::TupleIndex { receiver, index } => {
                let base = self.emit_lvalue_ptr(receiver, out)?;
                let p = self.fresh("tp");
                writeln!(out, "XyVal* {} = xy_tuple_ptr({}, {});", p, base, index).unwrap();
                Ok(p)
            }
            ExprKind::Index { receiver, index } => {
                let base = self.emit_lvalue_ptr(receiver, out)?;
                let bp = self.fresh("bp");
                writeln!(out, "XyVal* {} = {};", bp, base).unwrap();
                let idx = self.emit_to_temp(index, out)?;
                let p = self.fresh("ip");
                writeln!(
                    out,
                    "XyVal* {} = xy_index_ptr({}, xy_as_int({}));",
                    p, bp, idx
                )
                .unwrap();
                Ok(p)
            }
            _ => {
                let c = self.emit_expr(expr, out)?;
                let t = self.fresh("tmp");
                writeln!(out, "XyVal {} = {};", t, c).unwrap();
                Ok(format!("&{}", t))
            }
        }
    }

    fn emit_receiver_ptr(&mut self, expr: &Expr, out: &mut String) -> Result<String, String> {
        match &expr.kind {
            ExprKind::Path(p) => {
                if p.segments.len() == 1 {
                    let name = &p.segments[0].ident.name;
                    if self.lookup_var(name).is_some() || self.global_map.contains_key(name) {
                        return self.emit_lvalue_ptr(expr, out);
                    }
                } else if self.global_map.contains_key(&p.full_name()) {
                    return self.emit_lvalue_ptr(expr, out);
                }
                let c = self.emit_expr(expr, out)?;
                let t = self.fresh("rcv");
                writeln!(out, "XyVal {} = {};", t, c).unwrap();
                Ok(format!("&{}", t))
            }
            ExprKind::SelfVal
            | ExprKind::Field { .. }
            | ExprKind::TupleIndex { .. }
            | ExprKind::Index { .. }
            | ExprKind::Deref(..) => self.emit_lvalue_ptr(expr, out),
            _ => {
                let c = self.emit_expr(expr, out)?;
                let t = self.fresh("rcv");
                writeln!(out, "XyVal {} = {};", t, c).unwrap();
                Ok(format!("&{}", t))
            }
        }
    }

    fn emit_path_expr(&mut self, p: &Path, out: &mut String) -> Result<String, String> {
        if p.segments.is_empty() {
            return Ok("xy_unit()".to_string());
        }
        if p.segments.len() == 1 {
            let name = &p.segments[0].ident.name;
            if let Some(b) = self.lookup_var(name) {
                return Ok(format!("({})", b.lvalue));
            }
            if let Some(c) = self.global_map.get(name) {
                return Ok(format!("({})", c));
            }
            if name == "无" {
                return Ok("xy_none()".to_string());
            }
            if let Some((ename, _)) = self.find_unit_variant(name) {
                return Ok(format!(
                    "xy_enum_new({}, {}, 0, (const XyVal*)0)",
                    c_str_literal(&ename),
                    c_str_literal(name)
                ));
            }
            let msg = format!("未定义的变量、常量或路径 `{}`", name);
            let _ = out;
            return Ok(format!("xy_panic_val({})", c_str_literal(&msg)));
        }
        let full = p.full_name();
        let segs: Vec<&str> = p
            .segments
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect();
        let tyn = segs[segs.len() - 2];
        let last = segs[segs.len() - 1];
        if tyn == "选项" && last == "无" {
            return Ok("xy_none()".to_string());
        }
        if tyn == "选项" && last == "有" {
            return Ok(format!(
                "xy_panic_val({})",
                c_str_literal("枚举变体 `选项::有` 需要 1 个参数")
            ));
        }
        if tyn == "结果" && (last == "成功" || last == "失败") {
            let msg = format!("枚举变体 `{}` 需要 1 个参数", full);
            return Ok(format!("xy_panic_val({})", c_str_literal(&msg)));
        }
        if let Some(ed) = self.enums.get(tyn) {
            if let Some(v) = ed.variants.iter().find(|v| v.name == last) {
                if v.arity == 0 {
                    return Ok(format!(
                        "xy_enum_new({}, {}, 0, (const XyVal*)0)",
                        c_str_literal(tyn),
                        c_str_literal(last)
                    ));
                }
                let msg = format!("枚举变体 `{}::{}` 需要 {} 个参数", tyn, last, v.arity);
                return Ok(format!("xy_panic_val({})", c_str_literal(&msg)));
            }
        }
        if let Some(c) = self.global_map.get(&full) {
            return Ok(format!("({})", c));
        }
        let msg = format!("未定义的路径 `{}`", full);
        let _ = out;
        Ok(format!("xy_panic_val({})", c_str_literal(&msg)))
    }

    fn emit_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        out: &mut String,
    ) -> Result<String, String> {
        let mut arg_temps = Vec::new();
        for a in args {
            arg_temps.push(self.emit_to_temp(a, out)?);
        }
        let nargs = arg_temps.len();
        let aptr = Self::args_ptr(&arg_temps);
        if let ExprKind::Path(p) = &callee.kind {
            if p.segments.len() == 1 {
                let name = p.segments[0].ident.name.clone();
                if let Some(fn_c) = self.fn_names.get(&name).cloned() {
                    return Ok(format!("{}({})", fn_c, arg_temps.join(", ")));
                }
                if let Some(b) = self.lookup_var(&name) {
                    return Ok(format!(
                        "xy_call_closure(({}), {}, {})",
                        b.lvalue, nargs, aptr
                    ));
                }
                if let Some(bname) = bootstrap_builtin_name(p) {
                    return Ok(format!(
                        "xy_builtin_fn({}, {}, {})",
                        c_str_literal(bname),
                        nargs,
                        aptr
                    ));
                }
                match name.as_str() {
                    "有" | "成功" | "失败" => {
                        if nargs != 1 {
                            let msg = format!(
                                "枚举变体构造 `{}` 需要恰好 1 个参数",
                                name
                            );
                            writeln!(out, "xy_panic_str({});", c_str_literal(&msg)).unwrap();
                            return Ok("xy_unit()".to_string());
                        }
                        let f = match name.as_str() {
                            "有" => "xy_some",
                            "成功" => "xy_ok",
                            _ => "xy_err",
                        };
                        return Ok(format!("{}({})", f, arg_temps[0]));
                    }
                    "无" => {
                        if nargs != 0 {
                            let msg = "枚举变体 `无` 不接受参数".to_string();
                            writeln!(out, "xy_panic_str({});", c_str_literal(&msg)).unwrap();
                            return Ok("xy_unit()".to_string());
                        }
                        return Ok("xy_none()".to_string());
                    }
                    _ => {}
                }
                let msg = format!("未定义的函数 `{}`", name);
                return Ok(format!("xy_panic_val({})", c_str_literal(&msg)));
            } else if p.segments.len() >= 2 {
                let full = p.full_name();
                if let Some(fn_c) = self.fn_names.get(&full).cloned() {
                    return Ok(format!("{}({})", fn_c, arg_temps.join(", ")));
                }
                if let Some(bname) = bootstrap_builtin_name(p) {
                    return Ok(format!(
                        "xy_builtin_fn({}, {}, {})",
                        c_str_literal(bname),
                        nargs,
                        aptr
                    ));
                }
                let segs: Vec<&str> = p
                    .segments
                    .iter()
                    .map(|s| s.ident.name.as_str())
                    .collect();
                let tyn = segs[segs.len() - 2];
                let last = segs[segs.len() - 1];
                match (tyn, last) {
                    ("字串", "从") => {
                        if nargs != 1 {
                            return Err("`字串::从` 需要恰好 1 个参数".to_string());
                        }
                        return Ok(format!("xy_string_from_value({})", arg_temps[0]));
                    }
                    ("字串", "新建") | ("字串", "空") => {
                        return Ok("xy_str_val_owned(xy_str_new())".to_string());
                    }
                    ("字串", "重复") => {
                        if nargs != 2 {
                            return Err("`字串::重复` 需要 2 个参数".to_string());
                        }
                        return Ok(format!(
                            "xy_string_repeat({}, xy_as_int({}))",
                            arg_temps[0], arg_temps[1]
                        ));
                    }
                    ("向量", "新建") | ("向量", "空") => {
                        return Ok("xy_vec_empty()".to_string());
                    }
                    ("向量", "从") => {
                        if nargs != 1 {
                            return Err("`向量::从` 需要 1 个参数".to_string());
                        }
                        return Ok(format!("xy_vec_from_val({})", arg_temps[0]));
                    }
                    ("向量", "重复") => {
                        if nargs != 2 {
                            return Err("`向量::重复` 需要 2 个参数".to_string());
                        }
                        return Ok(format!(
                            "xy_vec_repeat({}, xy_as_int({}))",
                            arg_temps[0], arg_temps[1]
                        ));
                    }
                    ("选项", "有") => {
                        if nargs != 1 {
                            return Err("`选项::有` 需要恰好 1 个参数".to_string());
                        }
                        return Ok(format!("xy_some({})", arg_temps[0]));
                    }
                    ("选项", "无") => {
                        if nargs != 0 {
                            return Err("`选项::无` 不接受参数".to_string());
                        }
                        return Ok("xy_none()".to_string());
                    }
                    ("结果", "成功") => {
                        if nargs != 1 {
                            return Err("`结果::成功` 需要恰好 1 个参数".to_string());
                        }
                        return Ok(format!("xy_ok({})", arg_temps[0]));
                    }
                    ("结果", "失败") => {
                        if nargs != 1 {
                            return Err("`结果::失败` 需要恰好 1 个参数".to_string());
                        }
                        return Ok(format!("xy_err({})", arg_temps[0]));
                    }
                    _ => {}
                }
                if let Some(ed) = self.enums.get(tyn) {
                    if let Some(v) = ed.variants.iter().find(|v| v.name == last) {
                        if v.arity == nargs {
                            return Ok(format!(
                                "xy_enum_new({}, {}, {}, {})",
                                c_str_literal(tyn),
                                c_str_literal(last),
                                nargs,
                                aptr
                            ));
                        }
                        let msg = format!(
                            "枚举变体 `{}::{}` 期望 {} 个参数，但传入了 {} 个",
                            tyn, last, v.arity, nargs
                        );
                        writeln!(out, "xy_panic_str({});", c_str_literal(&msg)).unwrap();
                        return Ok("xy_unit()".to_string());
                    }
                }
                if let Some(idx) = self.method_map.get(&(tyn.to_string(), last.to_string())).copied() {
                    let m = &self.methods[idx];
                    let c_name = format!(
                        "xy_method_{}_{}",
                        mangle_ident(&m.type_name),
                        mangle_ident(&m.method_name)
                    );
                    return Ok(format!(
                        "{}(xy_unit(), {}, {})",
                        c_name, nargs, aptr
                    ));
                }
                let msg = format!("未定义的函数 `{}`", full);
                return Ok(format!("xy_panic_val({})", c_str_literal(&msg)));
            }
        }
        let callee_val = self.emit_to_temp(callee, out)?;
        Ok(format!(
            "xy_call_closure({}, {}, {})",
            callee_val, nargs, aptr
        ))
    }

    fn emit_macro(
        &mut self,
        name: &str,
        args: &[Expr],
        out: &mut String,
    ) -> Result<String, String> {
        match name {
            "打印" | "打印行" | "格式化" => {
                if args.is_empty() {
                    let msg = format!("宏 `{}!` 至少需要 1 个格式化字符串参数", name);
                    writeln!(out, "xy_panic_str({});", c_str_literal(&msg)).unwrap();
                    return Ok("xy_unit()".to_string());
                }
                let mut temps = Vec::new();
                for a in args {
                    temps.push(self.emit_to_temp(a, out)?);
                }
                let fmt = temps[0].clone();
                let rest = &temps[1..];
                let ptr = Self::args_ptr(rest);
                match name {
                    "格式化" => Ok(format!(
                        "xy_format_val({}, {}, {})",
                        fmt,
                        rest.len(),
                        ptr
                    )),
                    "打印" => Ok(format!(
                        "xy_print_val(0, {}, {}, {})",
                        fmt,
                        rest.len(),
                        ptr
                    )),
                    _ => Ok(format!(
                        "xy_print_val(1, {}, {}, {})",
                        fmt,
                        rest.len(),
                        ptr
                    )),
                }
            }
            "向量" => {
                let mut temps = Vec::new();
                for a in args {
                    temps.push(self.emit_to_temp(a, out)?);
                }
                Ok(format!(
                    "xy_vec_new({}, {})",
                    temps.len(),
                    Self::args_ptr(&temps)
                ))
            }
            "断言" => {
                if args.is_empty() {
                    writeln!(
                        out,
                        "xy_panic_str({});",
                        c_str_literal("宏 `断言!` 至少需要 1 个条件参数")
                    )
                    .unwrap();
                    return Ok("xy_unit()".to_string());
                }
                let mut temps = Vec::new();
                for a in args {
                    temps.push(self.emit_to_temp(a, out)?);
                }
                let cond = temps[0].clone();
                if temps.len() >= 2 {
                    Ok(format!("xy_assert_val({}, 1, {})", cond, temps[1]))
                } else {
                    Ok(format!("xy_assert_val({}, 0, xy_unit())", cond))
                }
            }
            "断言相等" => {
                if args.len() < 2 {
                    writeln!(
                        out,
                        "xy_panic_str({});",
                        c_str_literal("宏 `断言相等!` 需要 2 个参数")
                    )
                    .unwrap();
                    return Ok("xy_unit()".to_string());
                }
                let mut temps = Vec::new();
                for a in args {
                    temps.push(self.emit_to_temp(a, out)?);
                }
                Ok(format!("xy_assert_eq_val({}, {})", temps[0], temps[1]))
            }
            "恐慌" => {
                let mut temps = Vec::new();
                for a in args {
                    temps.push(self.emit_to_temp(a, out)?);
                }
                if temps.is_empty() {
                    Ok("xy_panic_macro(0, xy_unit())".to_string())
                } else {
                    Ok(format!("xy_panic_macro(1, {})", temps[0]))
                }
            }
            _ => Err(format!("未知内置宏 `{}!`", name)),
        }
    }

    fn emit_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        out: &mut String,
    ) -> Result<String, String> {
        match op {
            BinOp::And => {
                let l = self.emit_to_temp(left, out)?;
                let res = self.fresh("and");
                writeln!(
                    out,
                    "XyVal {} = xy_bool(xy_truthy({}));",
                    res, l
                )
                .unwrap();
                writeln!(out, "if ({}.u.b) {{", res).unwrap();
                let r = self.emit_to_temp(right, out)?;
                writeln!(out, "{}.u.b = xy_truthy({});", res, r).unwrap();
                writeln!(out, "}}").unwrap();
                Ok(res)
            }
            BinOp::Or => {
                let l = self.emit_to_temp(left, out)?;
                let res = self.fresh("or");
                writeln!(
                    out,
                    "XyVal {} = xy_bool(xy_truthy({}));",
                    res, l
                )
                .unwrap();
                writeln!(out, "if (!{}.u.b) {{", res).unwrap();
                let r = self.emit_to_temp(right, out)?;
                writeln!(out, "{}.u.b = xy_truthy({});", res, r).unwrap();
                writeln!(out, "}}").unwrap();
                Ok(res)
            }
            _ => {
                let l = self.emit_to_temp(left, out)?;
                let r = self.emit_to_temp(right, out)?;
                let expr = match op {
                    BinOp::Add => format!("xy_add({}, {})", l, r),
                    BinOp::Sub => format!("xy_sub({}, {})", l, r),
                    BinOp::Mul => format!("xy_mul({}, {})", l, r),
                    BinOp::Div => format!("xy_div({}, {})", l, r),
                    BinOp::Rem => format!("xy_rem({}, {})", l, r),
                    BinOp::Eq => format!("xy_bool(xy_values_equal({}, {}))", l, r),
                    BinOp::Ne => format!("xy_bool(!xy_values_equal({}, {}))", l, r),
                    BinOp::Lt => format!("xy_bool(xy_compare({}, {}) < 0)", l, r),
                    BinOp::Le => format!("xy_bool(xy_compare({}, {}) <= 0)", l, r),
                    BinOp::Gt => format!("xy_bool(xy_compare({}, {}) > 0)", l, r),
                    BinOp::Ge => format!("xy_bool(xy_compare({}, {}) >= 0)", l, r),
                    BinOp::BitAnd => format!("xy_bit_op({}, {}, 0)", l, r),
                    BinOp::BitOr => format!("xy_bit_op({}, {}, 1)", l, r),
                    BinOp::BitXor => format!("xy_bit_op({}, {}, 2)", l, r),
                    BinOp::Shl => format!("xy_bit_op({}, {}, 3)", l, r),
                    BinOp::Shr => format!("xy_bit_op({}, {}, 4)", l, r),
                    BinOp::And | BinOp::Or => unreachable!(),
                };
                Ok(expr)
            }
        }
    }

    fn emit_block_stmts(
        &mut self,
        block: &Block,
        out: &mut String,
    ) -> Result<String, String> {
        self.scope_stack.push(HashMap::new());
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let {
                    pattern, init, ..
                } => {
                    let val = match init {
                        Some(e) => self.emit_to_temp(e, out)?,
                        None => "xy_unit()".to_string(),
                    };
                    self.bind_pattern_let(pattern, &val, out)?;
                }
                StmtKind::Expr { expr, .. } => {
                    let c = self.emit_expr(expr, out)?;
                    writeln!(out, "(void)({});", c).unwrap();
                }
                StmtKind::Item(_) => {}
            }
        }
        let tail = match &block.tail {
            Some(e) => self.emit_expr(e, out)?,
            None => "xy_unit()".to_string(),
        };
        self.scope_stack.pop();
        Ok(tail)
    }

    fn bind_pattern_let(
        &mut self,
        pat: &Pattern,
        val: &str,
        out: &mut String,
    ) -> Result<(), String> {
        match &pat.kind {
            PatternKind::Wildcard => Ok(()),
            PatternKind::Ident { name, .. } => {
                if name.name.is_empty() || name.name == "_" {
                    return Ok(());
                }
                let c = self.fresh("l");
                writeln!(out, "XyVal {} = {};", c, val).unwrap();
                if let Some(scope) = self.scope_stack.last_mut() {
                    scope.insert(
                        name.name.clone(),
                        VarBinding {
                            lvalue: c.clone(),
                            ptr_expr: format!("&{}", c),
                        },
                    );
                }
                Ok(())
            }
            _ => {
                let pv = self.fresh("pv");
                writeln!(out, "XyVal {} = {};", pv, val).unwrap();
                let mut names = Vec::new();
                collect_pattern_names(pat, &mut names);
                let mut binds = HashMap::new();
                for n in names {
                    let c = self.fresh("l");
                    writeln!(out, "XyVal {} = xy_unit();", c).unwrap();
                    if let Some(scope) = self.scope_stack.last_mut() {
                        scope.insert(
                            n.clone(),
                            VarBinding {
                                lvalue: c.clone(),
                                ptr_expr: format!("&{}", c),
                            },
                        );
                    }
                    binds.insert(n, c);
                }
                let ok = self.fresh("ok");
                writeln!(out, "int {} = 1;", ok).unwrap();
                self.emit_pat_test(pat, &pv, &ok, &binds, out)?;
                writeln!(out, "if (!{}) xy_panic_bind({});", ok, pv).unwrap();
                Ok(())
            }
        }
    }

    fn emit_expr(&mut self, expr: &Expr, out: &mut String) -> Result<String, String> {
        match &expr.kind {
            ExprKind::IntLit(v) => Ok(format!("xy_int({})", int_literal_c(*v as i64))),
            ExprKind::FloatLit(v) => Ok(format!("xy_float({})", float_literal_c(*v))),
            ExprKind::BoolLit(b) => Ok(format!("xy_bool({})", if *b { 1 } else { 0 })),
            ExprKind::CharLit(c) => Ok(format!("xy_char({}u)", *c as u32)),
            ExprKind::StringLit(s) => Ok(format!("xy_str_val_static({})", c_str_literal(s))),
            ExprKind::Unit => Ok("xy_unit()".to_string()),
            ExprKind::Path(p) => self.emit_path_expr(p, out),
            ExprKind::SelfVal => {
                if let Some(b) = self.lookup_var("自身") {
                    Ok(format!("({})", b.lvalue))
                } else {
                    Ok(format!(
                        "xy_panic_val({})",
                        c_str_literal("`自身` 只能在方法内部使用")
                    ))
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let v = self.emit_to_temp(inner, out)?;
                match op {
                    UnaryOp::Neg => Ok(format!("xy_neg({})", v)),
                    UnaryOp::Not => Ok(format!("xy_not({})", v)),
                }
            }
            ExprKind::Binary { op, left, right } => self.emit_binary(*op, left, right, out),
            ExprKind::Assign { op, target, value } => {
                let ptr = self.emit_lvalue_ptr(target, out)?;
                let pv = self.fresh("ap");
                writeln!(out, "XyVal* {} = {};", pv, ptr).unwrap();
                let val = self.emit_to_temp(value, out)?;
                match op {
                    None => {
                        writeln!(out, "*{} = {};", pv, val).unwrap();
                    }
                    Some(o) => {
                        let f = match o {
                            BinOp::Add => "xy_add",
                            BinOp::Sub => "xy_sub",
                            BinOp::Mul => "xy_mul",
                            BinOp::Div => "xy_div",
                            BinOp::Rem => "xy_rem",
                            _ => {
                                return Err(format!(
                                    "不支持的复合赋值运算符：{:?}",
                                    o
                                ));
                            }
                        };
                        writeln!(out, "*{} = {}(*{}, {});", pv, f, pv, val).unwrap();
                    }
                }
                Ok("xy_unit()".to_string())
            }
            ExprKind::Cast { expr: inner, ty } => {
                let v = self.emit_to_temp(inner, out)?;
                let name = type_name_of(ty);
                let f = match name.as_str() {
                    "整8" | "整16" | "整32" | "整64" | "整长" | "整数" | "i8" | "i16"
                    | "i32" | "i64" | "isize" | "无8" | "无16" | "无32" | "无64" | "无长"
                    | "u8" | "u16" | "u32" | "u64" | "usize" => Some("xy_cast_int"),
                    "浮32" | "浮64" | "浮点" | "f32" | "f64" => Some("xy_cast_float"),
                    "布尔" | "bool" => Some("xy_cast_bool"),
                    "字符" | "char" => Some("xy_cast_char"),
                    "字串" | "String" | "串片" | "str" => Some("xy_cast_str"),
                    _ => None,
                };
                match f {
                    Some(fname) => Ok(format!("{}({})", fname, v)),
                    None => Ok(v),
                }
            }
            ExprKind::Ref { expr: inner, .. } => {
                let ptr = self.emit_lvalue_ptr(inner, out)?;
                let pv = self.fresh("rf");
                writeln!(out, "XyVal* {} = {};", pv, ptr).unwrap();
                Ok(format!("xy_ref({})", pv))
            }
            ExprKind::Deref(inner) => {
                let v = self.emit_to_temp(inner, out)?;
                Ok(format!("xy_deref_once({})", v))
            }
            ExprKind::Call { callee, args } => self.emit_call(callee, args, out),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => {
                let recv_ptr = self.emit_receiver_ptr(receiver, out)?;
                let mut arg_temps = Vec::new();
                for a in args {
                    arg_temps.push(self.emit_to_temp(a, out)?);
                }
                let aptr = Self::args_ptr(&arg_temps);
                Ok(format!(
                    "xy_call_method({}, {}, {}, {})",
                    recv_ptr,
                    c_str_literal(&method.name),
                    arg_temps.len(),
                    aptr
                ))
            }
            ExprKind::Field { receiver, field } => {
                let base = self.emit_lvalue_ptr(receiver, out)?;
                Ok(format!(
                    "(*xy_field_ptr({}, {}))",
                    base,
                    c_str_literal(&field.name)
                ))
            }
            ExprKind::TupleIndex { receiver, index } => {
                let base = self.emit_lvalue_ptr(receiver, out)?;
                Ok(format!("(*xy_tuple_ptr({}, {}))", base, index))
            }
            ExprKind::Index { receiver, index } => {
                let rv = self.emit_to_temp(receiver, out)?;
                let iv = self.emit_to_temp(index, out)?;
                Ok(format!("xy_index_read({}, xy_as_int({}))", rv, iv))
            }
            ExprKind::Tuple(elems) => {
                let mut temps = Vec::new();
                for e in elems {
                    temps.push(self.emit_to_temp(e, out)?);
                }
                Ok(format!(
                    "xy_tuple_new({}, {})",
                    temps.len(),
                    Self::args_ptr(&temps)
                ))
            }
            ExprKind::Array(elems) => {
                let mut temps = Vec::new();
                for e in elems {
                    temps.push(self.emit_to_temp(e, out)?);
                }
                Ok(format!(
                    "xy_vec_new({}, {})",
                    temps.len(),
                    Self::args_ptr(&temps)
                ))
            }
            ExprKind::ArrayRepeat { value, count } => {
                let v = self.emit_to_temp(value, out)?;
                let c = self.emit_to_temp(count, out)?;
                Ok(format!("xy_vec_repeat({}, xy_as_int({}))", v, c))
            }
            ExprKind::StructLit { path, fields } => {
                let mut temps = Vec::new();
                let mut fnames = Vec::new();
                for f in fields {
                    temps.push(self.emit_to_temp(&f.value, out)?);
                    fnames.push(f.name.name.clone());
                }
                if path.segments.len() >= 2 {
                    let segs: Vec<&str> = path
                        .segments
                        .iter()
                        .map(|s| s.ident.name.as_str())
                        .collect();
                    let tyn = segs[segs.len() - 2];
                    let variant = segs[segs.len() - 1];
                    if let Some(vd) = self
                        .enums
                        .get(tyn)
                        .and_then(|e| e.variants.iter().find(|v| v.name == variant))
                        .cloned()
                    {
                        let ordered: Option<Vec<String>> = if let Some(req) = &vd.field_names {
                            let mut vals = Vec::new();
                            let mut missing: Option<String> = None;
                            for req_name in req {
                                if let Some(pos) = fnames.iter().position(|n| n == req_name) {
                                    vals.push(temps[pos].clone());
                                } else {
                                    missing = Some(req_name.clone());
                                    break;
                                }
                            }
                            if let Some(m) = missing {
                                let msg = format!(
                                    "构造 `{}::{}` 时缺少字段 `{}`",
                                    tyn, variant, m
                                );
                                writeln!(out, "xy_panic_str({});", c_str_literal(&msg))
                                    .unwrap();
                                return Ok("xy_unit()".to_string());
                            }
                            Some(vals)
                        } else {
                            None
                        };
                        let vals = ordered.unwrap_or_else(|| temps.clone());
                        return Ok(format!(
                            "xy_enum_new({}, {}, {}, {})",
                            c_str_literal(tyn),
                            c_str_literal(variant),
                            vals.len(),
                            Self::args_ptr(&vals)
                        ));
                    }
                }
                let name = path.last_name().unwrap_or("").to_string();
                if fields.is_empty() {
                    Ok(format!(
                        "xy_struct_new({}, 0, (const XyField*)0)",
                        c_str_literal(&name)
                    ))
                } else {
                    let items: Vec<String> = fnames
                        .iter()
                        .zip(temps.iter())
                        .map(|(n, t)| format!("{{{}, {}}}", c_str_literal(n), t))
                        .collect();
                    Ok(format!(
                        "xy_struct_new({}, {}, (XyField[]){{{}}})",
                        c_str_literal(&name),
                        items.len(),
                        items.join(", ")
                    ))
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = match start {
                    Some(e) => {
                        let t = self.emit_to_temp(e, out)?;
                        format!("xy_as_int({})", t)
                    }
                    None => "0".to_string(),
                };
                let e = match end {
                    Some(e) => {
                        let t = self.emit_to_temp(e, out)?;
                        format!("xy_as_int({})", t)
                    }
                    None => {
                        writeln!(
                            out,
                            "xy_panic_str({});",
                            c_str_literal("范围表达式缺少结束值，无法求值")
                        )
                        .unwrap();
                        return Ok("xy_unit()".to_string());
                    }
                };
                Ok(format!(
                    "xy_range_val({}, {}, {})",
                    s,
                    e,
                    if *inclusive { 1 } else { 0 }
                ))
            }
            ExprKind::Block(b) => self.emit_block_stmts(b, out),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let c = self.emit_to_temp(cond, out)?;
                let res = self.fresh("ifr");
                writeln!(out, "XyVal {} = xy_unit();", res).unwrap();
                writeln!(out, "if (xy_truthy({})) {{", c).unwrap();
                let tv = self.emit_block_stmts(then_block, out)?;
                writeln!(out, "{} = {};", res, tv).unwrap();
                writeln!(out, "}}").unwrap();
                if let Some(eb) = else_branch {
                    writeln!(out, "else {{").unwrap();
                    let ev = self.emit_expr(eb, out)?;
                    writeln!(out, "{} = {};", res, ev).unwrap();
                    writeln!(out, "}}").unwrap();
                }
                Ok(res)
            }
            ExprKind::Match { scrutinee, arms } => {
                let scr = self.emit_to_temp(scrutinee, out)?;
                let res = self.fresh("mr");
                writeln!(out, "XyVal {} = xy_unit();", res).unwrap();
                let matched = self.fresh("matched");
                writeln!(out, "int {} = 0;", matched).unwrap();
                for arm in arms {
                    writeln!(out, "if (!{}) {{", matched).unwrap();
                    self.scope_stack.push(HashMap::new());
                    let mut names = Vec::new();
                    collect_pattern_names(&arm.pattern, &mut names);
                    let mut binds = HashMap::new();
                    for n in names {
                        let c = self.fresh("b");
                        writeln!(out, "XyVal {} = xy_unit();", c).unwrap();
                        if let Some(scope) = self.scope_stack.last_mut() {
                            scope.insert(
                                n.clone(),
                                VarBinding {
                                    lvalue: c.clone(),
                                    ptr_expr: format!("&{}", c),
                                },
                            );
                        }
                        binds.insert(n, c);
                    }
                    let ok = self.fresh("ok");
                    writeln!(out, "int {} = 1;", ok).unwrap();
                    self.emit_pat_test(&arm.pattern, &scr, &ok, &binds, out)?;
                    if let Some(g) = &arm.guard {
                        writeln!(out, "if ({}) {{", ok).unwrap();
                        let gv = self.emit_to_temp(g, out)?;
                        writeln!(out, "if (!xy_truthy({})) {} = 0;", gv, ok).unwrap();
                        writeln!(out, "}}").unwrap();
                    }
                    writeln!(out, "if ({}) {{", ok).unwrap();
                    let body = self.emit_expr(&arm.body, out)?;
                    writeln!(out, "{} = {};", res, body).unwrap();
                    writeln!(out, "{} = 1;", matched).unwrap();
                    writeln!(out, "}}").unwrap();
                    self.scope_stack.pop();
                    writeln!(out, "}}").unwrap();
                }
                writeln!(out, "if (!{}) xy_panic_match({});", matched, scr).unwrap();
                Ok(res)
            }
            ExprKind::Loop { body } => {
                let res = self.fresh("lp");
                writeln!(out, "XyVal {} = xy_unit();", res).unwrap();
                self.loop_stack.push(Some(res.clone()));
                writeln!(out, "for (;;) {{").unwrap();
                let _ = self.emit_block_stmts(body, out)?;
                writeln!(out, "}}").unwrap();
                self.loop_stack.pop();
                Ok(res)
            }
            ExprKind::While { cond, body } => {
                let res = self.fresh("lp");
                writeln!(out, "XyVal {} = xy_unit();", res).unwrap();
                self.loop_stack.push(Some(res.clone()));
                writeln!(out, "for (;;) {{").unwrap();
                let c = self.emit_to_temp(cond, out)?;
                writeln!(out, "if (!xy_truthy({})) break;", c).unwrap();
                let _ = self.emit_block_stmts(body, out)?;
                writeln!(out, "}}").unwrap();
                self.loop_stack.pop();
                Ok(res)
            }
            ExprKind::For {
                pattern,
                iter,
                body,
            } => {
                let res = self.fresh("lp");
                writeln!(out, "XyVal {} = xy_unit();", res).unwrap();
                let it = self.emit_to_temp(iter, out)?;
                let len = self.fresh("len");
                writeln!(out, "int64_t {} = xy_iter_len({});", len, it).unwrap();
                let idx = self.fresh("idx");
                writeln!(
                    out,
                    "for (int64_t {} = 0; {} < {}; ++{}) {{",
                    idx, idx, len, idx
                )
                .unwrap();
                let el = self.fresh("el");
                writeln!(out, "XyVal {} = xy_iter_get({}, {});", el, it, idx).unwrap();
                self.scope_stack.push(HashMap::new());
                self.bind_pattern_let(pattern, &el, out)?;
                self.loop_stack.push(Some(res.clone()));
                let _ = self.emit_block_stmts(body, out)?;
                self.loop_stack.pop();
                self.scope_stack.pop();
                writeln!(out, "}}").unwrap();
                Ok(res)
            }
            ExprKind::Return(val) => {
                let v = match val {
                    Some(e) => self.emit_to_temp(e, out)?,
                    None => "xy_unit()".to_string(),
                };
                writeln!(out, "return {};", v).unwrap();
                Ok("xy_unit()".to_string())
            }
            ExprKind::Break(val) => {
                let cur = self.loop_stack.last().cloned();
                match cur {
                    Some(res) => {
                        if let Some(v) = val {
                            let tv = self.emit_to_temp(v, out)?;
                            if let Some(r) = res {
                                writeln!(out, "{} = {};", r, tv).unwrap();
                            }
                        }
                        writeln!(out, "break;").unwrap();
                        Ok("xy_unit()".to_string())
                    }
                    None => Err("`跳出` 只能出现在循环内部".to_string()),
                }
            }
            ExprKind::Continue => {
                if self.loop_stack.is_empty() {
                    return Err("`继续` 只能出现在循环内部".to_string());
                }
                writeln!(out, "continue;").unwrap();
                Ok("xy_unit()".to_string())
            }
            ExprKind::Closure {
                is_move,
                params,
                body,
                ..
            } => {
                let fn_name = self.fresh("closure");
                self.closure_names.push(fn_name.clone());
                let captures = self.collect_visible_bindings();
                let env_var = self.fresh("env");
                if !captures.is_empty() {
                    writeln!(
                        out,
                        "XyVal** {} = xy_env_new({});",
                        env_var,
                        captures.len()
                    )
                    .unwrap();
                    for (i, (_, b)) in captures.iter().enumerate() {
                        if *is_move {
                            writeln!(
                                out,
                                "{}[{}] = xy_box_copy({});",
                                env_var, i, b.lvalue
                            )
                            .unwrap();
                        } else {
                            writeln!(
                                out,
                                "{}[{}] = {};",
                                env_var, i, b.ptr_expr
                            )
                            .unwrap();
                        }
                    }
                }
                let saved_scopes = std::mem::take(&mut self.scope_stack);
                let saved_loops = std::mem::take(&mut self.loop_stack);
                let mut cscope = HashMap::new();
                for (i, (name, _)) in captures.iter().enumerate() {
                    cscope.insert(
                        name.clone(),
                        VarBinding {
                            lvalue: format!("(*xy_env[{}])", i),
                            ptr_expr: format!("xy_env[{}]", i),
                        },
                    );
                }
                self.scope_stack.push(cscope);
                let mut bout = String::new();
                bout.push_str("(void)xy_env; (void)xy_nargs; (void)xy_args;\n");
                for (i, (pname, _ty)) in params.iter().enumerate() {
                    let pc = self.fresh("pa");
                    writeln!(
                        bout,
                        "XyVal {} = xy_arg_at(xy_args, xy_nargs, {});",
                        pc, i
                    )
                    .unwrap();
                    if let Some(scope) = self.scope_stack.last_mut() {
                        if !pname.name.is_empty() {
                            scope.insert(
                                pname.name.clone(),
                                VarBinding {
                                    lvalue: pc.clone(),
                                    ptr_expr: format!("&{}", pc),
                                },
                            );
                        }
                    }
                }
                let tail = self.emit_expr(body, &mut bout)?;
                writeln!(bout, "return {};", tail).unwrap();
                self.scope_stack = saved_scopes;
                self.loop_stack = saved_loops;
                let fn_src = format!(
                    "XyVal {}(XyVal** xy_env, int64_t xy_nargs, XyVal* xy_args) {{\n{}}}\n",
                    fn_name, bout
                );
                self.deferred_closures.push(fn_src);
                if captures.is_empty() {
                    Ok(format!("xy_closure_new({}, 0, 0)", fn_name))
                } else {
                    Ok(format!(
                        "xy_closure_new({}, {}, {})",
                        fn_name,
                        captures.len(),
                        env_var
                    ))
                }
            }
            ExprKind::MacroCall { name, args } => self.emit_macro(&name.name, args, out),
            ExprKind::Try(inner) => {
                let t = self.emit_to_temp(inner, out)?;
                let res = self.fresh("tryr");
                writeln!(out, "XyVal {} = xy_unit();", res).unwrap();
                let k = self.fresh("tryk");
                writeln!(out, "int {} = xy_try_kind({});", k, t).unwrap();
                writeln!(
                    out,
                    "if ({} == 1) {} = xy_enum_first({});",
                    k, res, t
                )
                .unwrap();
                writeln!(out, "else if ({} == -1) return {};", k, t).unwrap();
                writeln!(
                    out,
                    "else xy_panic_str({});",
                    c_str_literal("`?` 运算符不能用于该值")
                )
                .unwrap();
                Ok(res)
            }
            ExprKind::Await(inner) => self.emit_expr(inner, out),
            ExprKind::Unsafe(b) => self.emit_block_stmts(b, out),
        }
    }

    fn collect_visible_bindings(&self) -> Vec<(String, VarBinding)> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for scope in self.scope_stack.iter().rev() {
            let mut keys: Vec<&String> = scope.keys().collect();
            keys.sort();
            for k in keys {
                if seen.insert(k.clone()) {
                    out.push((k.clone(), scope[k].clone()));
                }
            }
        }
        out
    }

    // ── 顶层生成 ────────────────────────────────────────────────────

    fn fn_param_c_names(item: &FnItem) -> Vec<String> {
        item.params
            .iter()
            .enumerate()
            .map(|(i, p)| match p {
                FnParam::SelfParam { .. } => format!("xy_selfp{}", i),
                FnParam::Typed { .. } => format!("xy_p{}", i),
            })
            .collect()
    }

    fn emit_metadata_types(&mut self, out: &mut String) {
        let mut types: Vec<(String, String)> = Vec::new();
        for s in &self.structs {
            let tname = format!("XyStruct_{}", mangle_ident(&s.name.name));
            let mut fields = String::new();
            for f in &s.fields {
                let cty = meta_type_of(&f.ty);
                writeln!(fields, "    {} {};", cty, mangle_ident(&f.name.name)).unwrap();
            }
            if s.fields.is_empty() {
                fields.push_str("    XyVal _dummy;\n");
            }
            types.push((
                tname.clone(),
                format!("typedef struct {} {{\n{}}} {};\n", tname, fields, tname),
            ));
        }
        let enums: Vec<(String, EnumDef)> = {
            let mut v: Vec<(String, EnumDef)> = self
                .enums
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        for (ename, ed) in enums {
            let tname = format!("XyEnum_{}", mangle_ident(&ename));
            let mut union_body = String::new();
            for vd in &ed.variants {
                if vd.arity == 0 {
                    continue;
                }
                let mut vfields = String::new();
                if let Some(names) = &vd.field_names {
                    for fname in names {
                        writeln!(vfields, "            XyVal {};", mangle_ident(fname)).unwrap();
                    }
                } else {
                    for i in 0..vd.arity {
                        writeln!(vfields, "            XyVal _{};", i).unwrap();
                    }
                }
                writeln!(
                    union_body,
                    "        struct {{\n{}        }} {};",
                    vfields,
                    mangle_ident(&vd.name)
                )
                .unwrap();
            }
            if union_body.is_empty() {
                union_body.push_str("        int _dummy;\n");
            }
            types.push((
                tname.clone(),
                format!(
                    "typedef struct {} {{\n    int tag;\n    union {{\n{}    }} u;\n}} {};\n",
                    tname, union_body, tname
                ),
            ));
        }
        if !types.is_empty() {
            out.push_str("/* 用户类型静态布局镜像 */\n");
            for (_, code) in types {
                out.push_str(&code);
            }
            out.push('\n');
        }
    }

    fn emit_function(&mut self, f: &FnInfo) -> Result<String, String> {
        let saved_scopes = std::mem::take(&mut self.scope_stack);
        let saved_loops = std::mem::take(&mut self.loop_stack);
        let mut body = String::new();
        let param_names = Self::fn_param_c_names(&f.item);
        let mut scope = HashMap::new();
        for (i, p) in f.item.params.iter().enumerate() {
            if let FnParam::Typed { name, .. } = p {
                let cn = param_names[i].clone();
                writeln!(body, "(void){};", cn).unwrap();
                if !name.name.is_empty() {
                    scope.insert(
                        name.name.clone(),
                        VarBinding {
                            lvalue: cn.clone(),
                            ptr_expr: format!("&{}", cn),
                        },
                    );
                }
            }
        }
        self.scope_stack.push(scope);
        let tail = match &f.item.body {
            Some(b) => self.emit_block_stmts(b, &mut body)?,
            None => "xy_unit()".to_string(),
        };
        self.scope_stack = saved_scopes;
        self.loop_stack = saved_loops;
        let sig_params = if param_names.is_empty() {
            "void".to_string()
        } else {
            param_names
                .iter()
                .map(|n| format!("XyVal {}", n))
                .collect::<Vec<_>>()
                .join(", ")
        };
        Ok(format!(
            "XyVal {}({}) {{\n{}    return {};\n}}\n",
            f.c_name, sig_params, body, tail
        ))
    }

    fn emit_method(&mut self, m: &MethodInfo) -> Result<String, String> {
        let saved_scopes = std::mem::take(&mut self.scope_stack);
        let saved_loops = std::mem::take(&mut self.loop_stack);
        let mut body = String::from("(void)xy_self; (void)xy_nargs; (void)xy_args;\n");
        let mut scope = HashMap::new();
        if m.has_self {
            scope.insert(
                "自身".to_string(),
                VarBinding {
                    lvalue: "xy_self".to_string(),
                    ptr_expr: "&xy_self".to_string(),
                },
            );
        }
        let mut arg_idx = 0usize;
        for p in &m.item.params {
            if let FnParam::Typed { name, .. } = p {
                let cn = self.fresh("pa");
                writeln!(
                    body,
                    "XyVal {} = xy_arg_at(xy_args, xy_nargs, {});",
                    cn, arg_idx
                )
                .unwrap();
                arg_idx += 1;
                if !name.name.is_empty() {
                    scope.insert(
                        name.name.clone(),
                        VarBinding {
                            lvalue: cn.clone(),
                            ptr_expr: format!("&{}", cn),
                        },
                    );
                }
            }
        }
        self.scope_stack.push(scope);
        let tail = match &m.item.body {
            Some(b) => self.emit_block_stmts(b, &mut body)?,
            None => "xy_unit()".to_string(),
        };
        self.scope_stack = saved_scopes;
        self.loop_stack = saved_loops;
        let c_name = format!(
            "xy_method_{}_{}",
            mangle_ident(&m.type_name),
            mangle_ident(&m.method_name)
        );
        Ok(format!(
            "XyVal {}(XyVal xy_self, int64_t xy_nargs, XyVal* xy_args) {{\n{}    return {};\n}}\n",
            c_name, body, tail
        ))
    }

    fn generate(&mut self) -> Result<String, String> {
        let mut out = String::new();
        out.push_str(RUNTIME_C);
        out.push_str("\n/* ===== 锈语生成代码 ===== */\n");
        self.emit_metadata_types(&mut out);

        for g in &self.globals {
            writeln!(out, "XyVal {};", g.c_name).unwrap();
        }
        out.push('\n');

        let funcs = self.functions.clone();
        let methods = self.methods.clone();
        let globals = self.globals.clone();

        for f in &funcs {
            let pnames = Self::fn_param_c_names(&f.item);
            let sig = if pnames.is_empty() {
                "void".to_string()
            } else {
                pnames
                    .iter()
                    .map(|n| format!("XyVal {}", n))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            writeln!(out, "XyVal {}({});", f.c_name, sig).unwrap();
        }
        for m in &methods {
            writeln!(
                out,
                "XyVal xy_method_{}_{}(XyVal xy_self, int64_t xy_nargs, XyVal* xy_args);",
                mangle_ident(&m.type_name),
                mangle_ident(&m.method_name)
            )
            .unwrap();
        }

        let mut fn_bodies = String::new();
        for f in &funcs {
            fn_bodies.push_str(&self.emit_function(f)?);
            fn_bodies.push('\n');
        }
        let mut method_bodies = String::new();
        for m in &methods {
            method_bodies.push_str(&self.emit_method(m)?);
            method_bodies.push('\n');
        }

        let mut globals_body = String::new();
        for g in &globals {
            let saved_scopes = std::mem::take(&mut self.scope_stack);
            let saved_loops = std::mem::take(&mut self.loop_stack);
            let mut buf = String::new();
            let e = self.emit_expr(&g.item.value, &mut buf)?;
            self.scope_stack = saved_scopes;
            self.loop_stack = saved_loops;
            globals_body.push_str(&buf);
            writeln!(globals_body, "    {} = {};", g.c_name, e).unwrap();
        }

        let mut closure_sources = Vec::new();
        let mut ci = 0usize;
        while ci < self.deferred_closures.len() {
            closure_sources.push(self.deferred_closures[ci].clone());
            ci += 1;
        }
        for name in &self.closure_names {
            writeln!(
                out,
                "XyVal {}(XyVal** xy_env, int64_t xy_nargs, XyVal* xy_args);",
                name
            )
            .unwrap();
        }
        out.push('\n');
        out.push_str(&fn_bodies);
        out.push_str(&method_bodies);
        for cs in &closure_sources {
            out.push_str(cs);
            out.push('\n');
        }

        if methods.is_empty() {
            out.push_str("static void xy_register_user_methods(void) {\n    xy_set_method_table(0, 0);\n}\n\n");
        } else {
            out.push_str("static const XyMethodEntry xy_user_method_table[] = {\n");
            for m in &methods {
                writeln!(
                    out,
                    "    {{{}, {}, xy_method_{}_{}}},",
                    c_str_literal(&m.type_name),
                    c_str_literal(&m.method_name),
                    mangle_ident(&m.type_name),
                    mangle_ident(&m.method_name)
                )
                .unwrap();
            }
            out.push_str("};\n");
            writeln!(
                out,
                "static void xy_register_user_methods(void) {{ xy_set_method_table(xy_user_method_table, {}); }}\n",
                methods.len()
            )
            .unwrap();
        }

        out.push_str("static void xy_init_globals(void) {\n");
        out.push_str(&globals_body);
        out.push_str("}\n\n");

        let main_fn = self
            .functions
            .iter()
            .find(|f| f.name == "主")
            .map(|f| f.c_name.clone());
        out.push_str("int main(int argc, char** argv) {\n");
        out.push_str("    xy_init_console();\n");
        out.push_str("    xy_init_args(argc, argv);\n");
        out.push_str("    xy_init_globals();\n");
        out.push_str("    xy_register_user_methods();\n");
        if let Some(m) = main_fn {
            writeln!(out, "    XyVal xy_entry_result = {}();", m).unwrap();
            out.push_str("    if (xy_entry_result.tag == XY_INT) return (int)xy_entry_result.u.i;\n");
        }
        out.push_str("    return 0;\n}\n");
        Ok(out)
    }
}

fn meta_type_of(ty: &TypeExpr) -> String {
    if let TypeKind::Path(p) = &ty.kind {
        let name = p.last_name().unwrap_or("");
        match name {
            "整8" | "i8" => "int8_t",
            "整16" | "i16" => "int16_t",
            "整32" | "i32" => "int32_t",
            "整64" | "整数" | "i64" => "int64_t",
            "整长" | "isize" => "intptr_t",
            "无8" | "u8" => "uint8_t",
            "无16" | "u16" => "uint16_t",
            "无32" | "u32" => "uint32_t",
            "无64" | "u64" => "uint64_t",
            "无长" | "usize" => "uintptr_t",
            "浮32" | "f32" => "float",
            "浮64" | "浮点" | "f64" => "double",
            "布尔" | "bool" => "bool",
            "字符" | "char" => "uint32_t",
            "字串" | "String" | "串片" | "str" => "XiuyuStr",
            _ => "XyVal",
        }
        .to_string()
    } else {
        "XyVal".to_string()
    }
}

fn pattern_const_val(pat: &Pattern) -> Option<String> {
    match &pat.kind {
        PatternKind::IntLit(v) => Some(format!("xy_int({})", int_literal_c(*v as i64))),
        PatternKind::CharLit(c) => Some(format!("xy_char({}u)", *c as u32)),
        _ => None,
    }
}

fn collect_pattern_names(pat: &Pattern, out: &mut Vec<String>) {
    match &pat.kind {
        PatternKind::Ident { name, .. } => {
            if !out.contains(&name.name) {
                out.push(name.name.clone());
            }
        }
        PatternKind::Tuple(ps) => {
            for p in ps {
                collect_pattern_names(p, out);
            }
        }
        PatternKind::Variant { fields, .. } => {
            for p in fields {
                collect_pattern_names(p, out);
            }
        }
        PatternKind::Struct { fields, .. } => {
            for (_, p) in fields {
                collect_pattern_names(p, out);
            }
        }
        PatternKind::Or(ps) => {
            for p in ps {
                collect_pattern_names(p, out);
            }
        }
        _ => {}
    }
}

fn find_gcc() -> String {
    if Command::new("gcc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return "gcc".to_string();
    }
    let fallback = r"C:\msys64\ucrt64\bin\gcc.exe";
    if StdPath::new(fallback).exists() {
        return fallback.to_string();
    }
    "gcc".to_string()
}

/// 调用 GCC 将 C99 源码编译为原生可执行文件。
pub fn compile_c99_to_binary(c_source: &str, out_exe: &StdPath) -> Result<(), String> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let id = COUNTER.fetch_add(1, Ordering::SeqCst);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path =
        std::env::temp_dir().join(format!("xiuyu_c_{}_{}_{}.c", pid, id, nanos));
    std::fs::write(&tmp_path, c_source).map_err(|e| {
        format!(
            "无法写入临时 C 源文件 `{}`：{}",
            tmp_path.display(),
            e
        )
    })?;
    if let Some(parent) = out_exe.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let gcc = find_gcc();
    let output = Command::new(&gcc)
        .arg("-std=c99")
        .arg("-O2")
        .arg("-ffunction-sections")
        .arg("-fdata-sections")
        .arg("-Wl,--gc-sections")
        .arg("-s")
        .arg("-w")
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
                "C99 后端编译失败（编译器：{}）：\n{}",
                gcc,
                stderr.trim()
            ))
        }
        Err(e) => Err(format!(
            "无法调用 C 编译器 `{}`：{}。请确认已安装 GCC 并已加入 PATH（例如 `C:\\msys64\\ucrt64\\bin`）。",
            gcc, e
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn unique_path(ext: &str) -> std::path::PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        std::env::temp_dir().join(format!("xiuyu_codegen_test_{}_{}.{}", pid, id, ext))
    }

    fn compile_and_run_args(prog: &Program, args: &[&str]) -> (String, String, i32) {
        let c_src = emit_c99(prog, &TypeckOutput::default()).expect("C99 生成失败");
        let exe = unique_path("exe");
        compile_c99_to_binary(&c_src, &exe).unwrap_or_else(|e| {
            panic!("C99 编译失败: {}\n--- 源码 ---\n{}", e, c_src);
        });
        let out = Command::new(&exe).args(args).output().expect("运行生成的程序失败");
        let _ = std::fs::remove_file(&exe);
        (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
            out.status.code().unwrap_or(-1),
        )
    }

    fn compile_and_run(prog: &Program) -> (String, String, i32) {
        compile_and_run_args(prog, &[])
    }

    fn run_ok(prog: &Program) -> String {
        let (stdout, stderr, code) = compile_and_run(prog);
        assert_eq!(code, 0, "程序退出码非 0，stderr: {}", stderr);
        stdout
    }

    #[test]
    fn test_emit_contains_runtime_and_ascii_identifiers() {
        let prog = program(vec![main_item(block(
            vec![println_call(vec![str_lit("你好，锈语", 1)], 2)],
            None,
            3,
        ))]);
        let c = emit_c99(&prog, &TypeckOutput::default()).unwrap();
        assert!(c.contains("XiuyuStr"));
        assert!(c.contains("SetConsoleOutputCP(65001)"));
        assert!(c.contains("XiuyuVecI64"));
        assert!(c.contains("int main(int argc, char** argv)"));
        assert!(c.contains("xy_init_args(argc, argv);"));
        assert!(c.contains("xy_main"));
        assert!(!c.contains("主("));
    }

    #[test]
    fn test_hello_world_utf8_output() {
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
    fn test_recursion_and_arithmetic() {
        let fib = fn_item(
            "斐波那契",
            vec![param_typed("n", false, "整64", 1)],
            Some("整64"),
            block(
                vec![stmt_expr(
                    if_expr(
                        binary(BinOp::Le, path_expr("n", 10), int(1, 11), 12),
                        block(vec![stmt_expr(ret(Some(path_expr("n", 13)), 14), 15)], None, 16),
                        None,
                        17,
                    ),
                    18,
                )],
                Some(binary(
                    BinOp::Add,
                    call("斐波那契", vec![binary(BinOp::Sub, path_expr("n", 20), int(1, 21), 22)], 23),
                    call("斐波那契", vec![binary(BinOp::Sub, path_expr("n", 24), int(2, 25), 26)], 27),
                    28,
                )),
                5,
            ),
            0,
        );
        let prog = program(vec![
            fib,
            main_item(block(
                vec![println_call(
                    vec![str_lit("{} {}", 40), call("斐波那契", vec![int(10, 41)], 42), int(3, 43)],
                    44,
                )],
                None,
                45,
            )),
        ]);
        assert_eq!(run_ok(&prog), "55 3\n");
    }

    #[test]
    fn test_struct_impl_methods_and_field_mutation() {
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
        let prog = program(vec![
            struct_item("问候者", vec![("问候次数", "整64"), ("名字", "字串")], 1),
            impl_item("问候者", vec![new_m, greet, count], 2),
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
                ],
                None,
                60,
            )),
        ]);
        assert_eq!(run_ok(&prog), "你好，锈语（第 1 次）\n你好，锈语（第 2 次）\n2\n");
    }

    #[test]
    fn test_enum_construction_and_match() {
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
                        arm(
                            pat_variant("形状::空", vec![], 26),
                            None,
                            int(0, 27),
                            28,
                        ),
                        arm(pat_wild(29), None, int(-1, 30), 31),
                    ],
                    32,
                )),
                34,
            ),
            0,
        );
        let prog = program(vec![
            enum_item(
                "形状",
                vec![
                    ("圆", vec!["整64"]),
                    ("矩形", vec!["整64", "整64"]),
                    ("空", vec![]),
                ],
                2,
            ),
            area,
            main_item(block(
                vec![
                    stmt_let("a", false, Some(call("形状::圆", vec![int(2, 40)], 41)), 42),
                    stmt_let("b", false, Some(call("形状::矩形", vec![int(3, 43), int(4, 44)], 45)), 46),
                    stmt_let("c", false, Some(path_expr("形状::空", 47)), 48),
                    println_call(
                        vec![
                            str_lit("{} {} {}", 50),
                            call("面积", vec![path_expr("a", 51)], 52),
                            call("面积", vec![path_expr("b", 53)], 54),
                            call("面积", vec![path_expr("c", 55)], 56),
                        ],
                        57,
                    ),
                ],
                None,
                58,
            )),
        ]);
        assert_eq!(run_ok(&prog), "12 12 0\n");
    }

    #[test]
    fn test_option_result_methods_and_matching() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("x", false, Some(call("选项::有", vec![int(41, 10)], 11)), 12),
                println_call(
                    vec![str_lit("{}", 13), method(path_expr("x", 14), "是有", vec![], 15)],
                    16,
                ),
                println_call(
                    vec![
                        str_lit("{}", 17),
                        binary(
                            BinOp::Add,
                            method(path_expr("x", 18), "解包", vec![], 19),
                            int(1, 20),
                            21,
                        ),
                    ],
                    22,
                ),
                stmt_let("y", false, Some(path_expr("选项::无", 23)), 24),
                println_call(
                    vec![str_lit("{}", 25), method(path_expr("y", 26), "是无", vec![], 27)],
                    28,
                ),
                println_call(
                    vec![
                        str_lit("{}", 29),
                        method(path_expr("y", 30), "解包或", vec![int(99, 31)], 32),
                    ],
                    33,
                ),
                stmt_let("r", false, Some(call("结果::成功", vec![int(7, 34)], 35)), 36),
                println_call(
                    vec![str_lit("{}", 37), method(path_expr("r", 38), "是成功", vec![], 39)],
                    40,
                ),
                stmt_expr(
                    match_expr(
                        path_expr("r", 41),
                        vec![
                            arm(
                                pat_variant("结果::成功", vec![pat_ident("v", false, 42)], 43),
                                None,
                                macro_call("打印行", vec![str_lit("成功 {}", 44), path_expr("v", 45)], 46),
                                47,
                            ),
                            arm(
                                pat_variant("结果::失败", vec![pat_ident("e", false, 48)], 49),
                                None,
                                macro_call("打印行", vec![str_lit("失败 {}", 50), path_expr("e", 51)], 52),
                                53,
                            ),
                        ],
                        54,
                    ),
                    55,
                ),
                stmt_let("r2", false, Some(call("结果::失败", vec![call("字串::从", vec![str_lit("坏了", 78)], 79)], 80)), 81),
                stmt_expr(
                    match_expr(
                        path_expr("r2", 82),
                        vec![
                            arm(pat_variant("结果::成功", vec![pat_wild(83)], 84), None, macro_call("打印行", vec![str_lit("ok", 85)], 86), 87),
                            arm(pat_variant("结果::失败", vec![pat_ident("msg", false, 88)], 89), None, macro_call("打印行", vec![str_lit("失败: {}", 90), path_expr("msg", 91)], 92), 93),
                        ],
                        94,
                    ),
                    95,
                ),
            ],
            None,
            96,
        ))]);
        assert_eq!(run_ok(&prog), "真\n42\n真\n99\n真\n成功 7\n失败: 坏了\n");
    }

    #[test]
    fn test_vectors_arrays_and_loops() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("v", true, Some(call("向量::新建", vec![], 10)), 11),
                stmt_expr(method(path_expr("v", 12), "推入", vec![int(10, 13)], 14), 14),
                stmt_expr(method(path_expr("v", 15), "推入", vec![int(20, 16)], 17), 17),
                stmt_expr(method(path_expr("v", 18), "推入", vec![int(30, 19)], 20), 20),
                stmt_expr(assign(Some(BinOp::Add), index(path_expr("v", 30), int(1, 31), 32), int(5, 33), 34), 35),
                println_call(
                    vec![
                        str_lit("{} {} {}", 36),
                        method(path_expr("v", 37), "长度", vec![], 38),
                        index(path_expr("v", 39), int(1, 40), 41),
                        method(method(path_expr("v", 42), "弹出", vec![], 43), "解包", vec![], 44),
                    ],
                    45,
                ),
                stmt_let("arr", false, Some(array(vec![int(4, 50), int(5, 51), int(6, 52)], 53)), 54),
                stmt_let("rep", false, Some(array_repeat(int(0, 55), int(4, 56), 57)), 58),
                stmt_let("sum", true, Some(int(0, 59)), 60),
                stmt_expr(
                    for_expr(
                        pat_ident("i", false, 61),
                        range(Some(int(0, 62)), Some(int(4, 63)), true, 64),
                        block(
                            vec![stmt_expr(
                                assign(Some(BinOp::Add), path_expr("sum", 65), path_expr("i", 66), 67),
                                68,
                            )],
                            None,
                            69,
                        ),
                        70,
                    ),
                    71,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {}", 72),
                        index(path_expr("arr", 73), int(2, 74), 75),
                        method(path_expr("rep", 76), "长度", vec![], 77),
                        path_expr("sum", 78),
                        method(path_expr("v", 79), "为空", vec![], 80),
                    ],
                    81,
                ),
            ],
            None,
            82,
        ))]);
        assert_eq!(run_ok(&prog), "3 25 30\n6 4 10 假\n");
    }
    #[test]
    fn test_loops_ranges_break_continue() {
        let even_cond = binary(
            BinOp::Eq,
            binary(BinOp::Rem, path_expr("i", 20), int(2, 21), 22),
            int(0, 23),
            24,
        );
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("和", true, Some(int(0, 10)), 11),
                stmt_expr(
                    for_expr(
                        pat_ident("i", false, 12),
                        range(Some(int(0, 13)), Some(int(10, 14)), true, 15),
                        block(
                            vec![
                                stmt_expr(
                                    if_expr(
                                        even_cond,
                                        block(vec![stmt_expr(cont(26), 27)], None, 28),
                                        None,
                                        29,
                                    ),
                                    30,
                                ),
                                stmt_expr(
                                    assign(Some(BinOp::Add), path_expr("和", 31), path_expr("i", 32), 33),
                                    34,
                                ),
                            ],
                            None,
                            16,
                        ),
                        17,
                    ),
                    18,
                ),
                println_call(vec![str_lit("{}", 35), path_expr("和", 36)], 37),
                stmt_let("n", true, Some(int(0, 38)), 39),
                stmt_expr(
                    while_expr(
                        binary(BinOp::Lt, path_expr("n", 40), int(3, 41), 42),
                        block(
                            vec![stmt_expr(
                                assign(Some(BinOp::Add), path_expr("n", 43), int(1, 44), 45),
                                46,
                            )],
                            None,
                            47,
                        ),
                        48,
                    ),
                    49,
                ),
                println_call(vec![str_lit("{}", 50), path_expr("n", 51)], 52),
                stmt_let("k", true, Some(int(0, 53)), 54),
                stmt_let(
                    "结果值",
                    false,
                    Some(loop_expr(
                        block(
                            vec![
                                stmt_expr(
                                    assign(Some(BinOp::Add), path_expr("k", 55), int(1, 56), 57),
                                    58,
                                ),
                                stmt_expr(
                                    if_expr(
                                        binary(BinOp::Eq, path_expr("k", 59), int(5, 60), 61),
                                        block(
                                            vec![stmt_expr(
                                                brk(
                                                    Some(binary(
                                                        BinOp::Mul,
                                                        path_expr("k", 62),
                                                        int(10, 63),
                                                        64,
                                                    )),
                                                    65,
                                                ),
                                                66,
                                            )],
                                            None,
                                            67,
                                        ),
                                        None,
                                        68,
                                    ),
                                    69,
                                ),
                            ],
                            None,
                            70,
                        ),
                        71,
                    )),
                    72,
                ),
                println_call(
                    vec![str_lit("{} {}", 73), path_expr("结果值", 74), path_expr("k", 75)],
                    76,
                ),
                stmt_let("total", true, Some(int(0, 77)), 78),
                stmt_expr(
                    for_expr(
                        pat_ident("x", false, 79),
                        macro_call("向量", vec![int(1, 80), int(2, 81), int(3, 82), int(4, 83)], 84),
                        block(
                            vec![stmt_expr(
                                assign(Some(BinOp::Add), path_expr("total", 85), path_expr("x", 86), 87),
                                88,
                            )],
                            None,
                            89,
                        ),
                        90,
                    ),
                    91,
                ),
                println_call(vec![str_lit("{}", 92), path_expr("total", 93)], 94),
            ],
            None,
            95,
        ))]);
        assert_eq!(run_ok(&prog), "25\n3\n50 5\n10\n");
    }

    #[test]
    fn test_references_deref_and_mut_functions() {
        let inc = fn_item(
            "加一",
            vec![param_typed("x", false, "&可变 整64", 1)],
            None,
            block(
                vec![stmt_expr(
                    assign(Some(BinOp::Add), deref(path_expr("x", 10), 11), int(1, 12), 13),
                    14,
                )],
                None,
                2,
            ),
            0,
        );
        let read = fn_item(
            "读",
            vec![param_typed("x", false, "&整64", 1)],
            Some("整64"),
            block(
                vec![stmt_expr(ret(Some(deref(path_expr("x", 10), 11)), 12), 13)],
                None,
                2,
            ),
            0,
        );
        let prog = program(vec![
            inc,
            read,
            main_item(block(
                vec![
                    stmt_let("a", true, Some(int(10, 20)), 21),
                    stmt_let("r", false, Some(ref_expr(true, path_expr("a", 22), 23)), 24),
                    stmt_expr(
                        assign(Some(BinOp::Add), deref(path_expr("r", 25), 26), int(5, 27), 28),
                        29,
                    ),
                    stmt_expr(call("加一", vec![ref_expr(true, path_expr("a", 30), 31)], 32), 33),
                    println_call(vec![str_lit("{}", 34), path_expr("a", 35)], 36),
                    println_call(
                        vec![str_lit("{}", 37), call("读", vec![ref_expr(false, path_expr("a", 38), 39)], 40)],
                        41,
                    ),
                    stmt_let("p", false, Some(ref_expr(false, path_expr("a", 42), 43)), 44),
                    println_call(vec![str_lit("{}", 45), deref(path_expr("p", 46), 47)], 48),
                ],
                None,
                49,
            )),
        ]);
        assert_eq!(run_ok(&prog), "16\n16\n16\n");
    }

    #[test]
    fn test_multiline_ref_struct_field_mutation() {
        let translate = fn_item(
            "平移",
            vec![param_typed("p", false, "&可变 点", 1)],
            None,
            block(
                vec![stmt_expr(
                    assign(Some(BinOp::Add), field(path_expr("p", 10), "x", 11), int(10, 12), 13),
                    14,
                )],
                None,
                2,
            ),
            0,
        );
        let prog = program(vec![
            struct_item("点", vec![("x", "整64"), ("y", "整64")], 1),
            translate,
            main_item(block(
                vec![
                    stmt_let("p", true, Some(struct_lit("点", vec![("x", int(5, 20)), ("y", int(2, 21))], 22)), 23),
                    stmt_expr(call("平移", vec![ref_expr(true, path_expr("p", 24), 25)], 26), 27),
                    println_call(
                        vec![str_lit("{} {}", 28), field(path_expr("p", 29), "x", 30), field(path_expr("p", 31), "y", 32)],
                        33,
                    ),
                ],
                None,
                34,
            )),
        ]);
        assert_eq!(run_ok(&prog), "15 2\n");
    }

    #[test]
    fn test_print_macros_asserts_and_panic() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_expr(macro_call("打印", vec![str_lit("你好，", 10)], 11), 11),
                println_call(
                    vec![
                        str_lit("{} 加 {} 等于 {}", 12),
                        binary(BinOp::Add, int(1, 13), int(1, 14), 15),
                        int(2, 16),
                        int(4, 17),
                    ],
                    18,
                ),
                stmt_let(
                    "s",
                    false,
                    Some(macro_call(
                        "格式化",
                        vec![
                            str_lit("[{}] {:?}", 19),
                            call("字串::从", vec![str_lit("锈语", 20)], 21),
                            char_lit('x', 22),
                        ],
                        23,
                    )),
                    24,
                ),
                println_call(vec![str_lit("{}", 25), path_expr("s", 26)], 27),
                println_call(vec![str_lit("{{}}", 28)], 29),
                stmt_expr(macro_call("断言", vec![boolean(true, 30)], 31), 31),
                stmt_expr(
                    macro_call("断言相等", vec![binary(BinOp::Add, int(1, 32), int(2, 33), 34), int(3, 35)], 36),
                    36,
                ),
            ],
            None,
            40,
        ))]);
        assert_eq!(run_ok(&prog), "你好，2 加 2 等于 4\n[锈语] 'x'\n{}\n");

        let panic_prog = program(vec![main_item(block(
            vec![stmt_expr(macro_call("恐慌", vec![str_lit("炸了", 10)], 11), 11)],
            None,
            12,
        ))]);
        let (_, stderr, code) = compile_and_run(&panic_prog);
        assert_ne!(code, 0);
        assert!(stderr.contains("恐慌") && stderr.contains("炸了"), "stderr: {}", stderr);

        let fail_eq = program(vec![main_item(block(
            vec![stmt_expr(macro_call("断言相等", vec![int(1, 10), int(2, 11)], 12), 12)],
            None,
            13,
        ))]);
        let (_, stderr, code) = compile_and_run(&fail_eq);
        assert_ne!(code, 0);
        assert!(stderr.contains("断言相等失败"), "stderr: {}", stderr);
    }

    #[test]
    fn test_closures_capture_and_move() {
        let counter_closure = closure(
            false,
            vec![("x", None)],
            block_expr(
                block(
                    vec![stmt_expr(
                        assign(Some(BinOp::Add), path_expr("计数", 20), int(1, 21), 22),
                        23,
                    )],
                    Some(binary(
                        BinOp::Add,
                        path_expr("x", 24),
                        path_expr("计数", 25),
                        26,
                    )),
                    27,
                ),
                28,
            ),
            29,
        );
        let double_closure = closure(
            true,
            vec![("x", None)],
            binary(BinOp::Mul, path_expr("x", 40), int(2, 41), 42),
            43,
        );
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("计数", true, Some(int(0, 10)), 11),
                stmt_let("加", false, Some(counter_closure), 12),
                stmt_let("a", false, Some(call("加", vec![int(10, 13)], 14)), 15),
                stmt_let("b", false, Some(call("加", vec![int(20, 16)], 17)), 18),
                println_call(
                    vec![
                        str_lit("{} {} {}", 30),
                        path_expr("a", 31),
                        path_expr("b", 32),
                        path_expr("计数", 33),
                    ],
                    34,
                ),
                stmt_let("双倍", false, Some(double_closure), 44),
                println_call(
                    vec![str_lit("{}", 45), call("双倍", vec![int(21, 46)], 47)],
                    48,
                ),
            ],
            None,
            50,
        ))]);
        assert_eq!(run_ok(&prog), "11 22 2\n42\n");
    }

    #[test]
    fn test_string_methods_and_utf8_len() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("s", true, Some(call("字串::从", vec![str_lit("abc", 10)], 11)), 12),
                println_call(vec![str_lit("{}", 13), method(path_expr("s", 14), "长度", vec![], 15)], 16),
                stmt_expr(method(path_expr("s", 17), "追加", vec![str_lit("def", 18)], 19), 20),
                println_call(vec![str_lit("{}", 21), path_expr("s", 22)], 23),
                println_call(vec![str_lit("{}", 24), method(path_expr("s", 25), "包含", vec![str_lit("cd", 26)], 27)], 28),
                println_call(vec![str_lit("{}", 29), method(path_expr("s", 30), "转大写", vec![], 31)], 32),
                stmt_let("t", false, Some(method(path_expr("s", 37), "克隆", vec![], 38)), 39),
                stmt_expr(method(path_expr("s", 40), "追加", vec![str_lit("!", 41)], 42), 43),
                println_call(vec![str_lit("{} {}", 44), path_expr("s", 45), path_expr("t", 46)], 47),
                println_call(vec![str_lit("{}", 48), method(call("字串::新建", vec![], 49), "为空", vec![], 50)], 51),
                println_call(
                    vec![str_lit("{}", 52), method(call("字串::从", vec![str_lit("你好", 53)], 54), "长度", vec![], 55)],
                    56,
                ),
            ],
            None,
            57,
        ))]);
        assert_eq!(run_ok(&prog), "3\nabcdef\n真\nABCDEF\nabcdef! abcdef\n真\n2\n");
    }

    #[test]
    fn test_tuples_nested_structs_arrays_and_patterns() {
        let prog = program(vec![
            struct_item("点", vec![("x", "整64"), ("y", "整64")], 1),
            struct_item("线段", vec![("起", "点"), ("终", "点")], 2),
            main_item(block(
                vec![
                    stmt_let(
                        "线",
                        true,
                        Some(struct_lit(
                            "线段",
                            vec![
                                ("起", struct_lit("点", vec![("x", int(0, 10)), ("y", int(0, 11))], 12)),
                                ("终", struct_lit("点", vec![("x", int(3, 13)), ("y", int(4, 14))], 15)),
                            ],
                            16,
                        )),
                        17,
                    ),
                    stmt_expr(assign(None, field(field(path_expr("线", 20), "终", 21), "x", 22), int(10, 23), 24), 25),
                    println_call(
                        vec![
                            str_lit("{} {}", 26),
                            field(field(path_expr("线", 27), "终", 28), "x", 29),
                            field(field(path_expr("线", 30), "终", 31), "y", 32),
                        ],
                        33,
                    ),
                    stmt_let(
                        "t",
                        false,
                        Some(tuple(
                            vec![int(1, 34), call("字串::从", vec![str_lit("hi", 35)], 36), boolean(true, 37)],
                            38,
                        )),
                        39,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {} {}", 40),
                            tuple_index(path_expr("t", 41), 0, 42),
                            tuple_index(path_expr("t", 43), 1, 44),
                            tuple_index(path_expr("t", 45), 2, 46),
                        ],
                        47,
                    ),
                    stmt_let("arr", true, Some(array(vec![int(1, 48), int(2, 49), int(3, 50)], 51)), 52),
                    stmt_expr(assign(None, index(path_expr("arr", 53), int(0, 54), 55), int(9, 56), 57), 58),
                    println_call(
                        vec![str_lit("{} {}", 59), index(path_expr("arr", 60), int(0, 61), 62), method(path_expr("arr", 63), "长度", vec![], 64)],
                        65,
                    ),
                    // 结构体模式匹配与元组解构绑定
                    stmt_expr(
                        match_expr(
                            struct_lit("点", vec![("x", int(7, 70)), ("y", int(8, 71))], 72),
                            vec![
                                arm(
                                    pat_struct("点", vec![("x", pat_ident("px", false, 73)), ("y", pat_wild(74))], true, 75),
                                    None,
                                    macro_call("打印行", vec![str_lit("px={}", 76), path_expr("px", 77)], 78),
                                    79,
                                ),
                                arm(pat_wild(80), None, macro_call("打印行", vec![str_lit("无", 81)], 82), 83),
                            ],
                            84,
                        ),
                        85,
                    ),
                    stmt_let_pat(
                        pat_tuple(vec![pat_ident("a", false, 86), pat_ident("b", false, 87)], 88),
                        false,
                        None,
                        Some(tuple(vec![int(11, 89), int(22, 90)], 91)),
                        92,
                    ),
                    println_call(
                        vec![str_lit("{} {}", 94), binary(BinOp::Add, path_expr("a", 95), int(1, 96), 97), path_expr("b", 98)],
                        99,
                    ),
                ],
                None,
                100,
            )),
        ]);
        assert_eq!(run_ok(&prog), "10 4\n1 hi 真\n9 3\npx=7\n12 22\n");
    }

    #[test]
    fn test_constants_statics_casts_and_short_circuit() {
        let never_called = fn_item(
            "不应该调用",
            Vec::new(),
            Some("布尔"),
            block(
                vec![stmt_expr(macro_call("恐慌", vec![str_lit("短路失败", 10)], 11), 11)],
                None,
                12,
            ),
            0,
        );
        let prog = program(vec![
            const_item("基准", "整64", int(100, 10), 11),
            static_item("计数", "整64", int(1, 12), 13),
            never_called,
            main_item(block(
                vec![
                    println_call(
                        vec![str_lit("{}", 20), binary(BinOp::Add, path_expr("基准", 21), path_expr("计数", 22), 23)],
                        24,
                    ),
                    stmt_let("a", false, Some(binary(BinOp::And, boolean(false, 25), call("不应该调用", vec![], 26), 27)), 28),
                    stmt_let("b", false, Some(binary(BinOp::Or, boolean(true, 29), call("不应该调用", vec![], 30), 31)), 32),
                    println_call(vec![str_lit("{} {}", 33), path_expr("a", 34), path_expr("b", 35)], 36),
                    stmt_let("x", false, Some(binary(BinOp::Div, int(7, 37), int(2, 38), 39)), 40),
                    stmt_let("y", false, Some(binary(BinOp::Rem, int(7, 41), int(3, 42), 43)), 44),
                    stmt_let("f", true, Some(int(1, 45)), 46),
                    stmt_expr(assign(Some(BinOp::Add), path_expr("f", 47), int(2, 48), 49), 50),
                    stmt_expr(assign(Some(BinOp::Mul), path_expr("f", 51), int(5, 52), 53), 54),
                    stmt_expr(assign(Some(BinOp::Div), path_expr("f", 55), int(2, 56), 57), 58),
                    stmt_expr(assign(Some(BinOp::Rem), path_expr("f", 59), int(6, 60), 61), 62),
                    println_call(vec![str_lit("{} {} {}", 63), path_expr("x", 64), path_expr("y", 65), path_expr("f", 66)], 67),
                    stmt_let("转换", false, Some(cast(float(3.9, 68), "整64", 69)), 70),
                    stmt_let("反向", false, Some(cast(int(42, 71), "浮64", 72)), 73),
                    stmt_let("串", false, Some(cast(int(42, 74), "字串", 75)), 76),
                    println_call(vec![str_lit("{} {} {}", 77), path_expr("转换", 78), path_expr("反向", 79), path_expr("串", 80)], 81),
                    stmt_let(
                        "位",
                        false,
                        Some(binary(BinOp::BitOr, binary(BinOp::BitAnd, int(5, 82), int(3, 83), 84), binary(BinOp::Shl, int(1, 85), int(4, 86), 87), 88)),
                        89,
                    ),
                    println_call(vec![str_lit("{}", 90), path_expr("位", 91)], 92),
                ],
                None,
                93,
            )),
        ]);
        assert_eq!(run_ok(&prog), "101\n假 真\n3 1 1\n3 42 42\n17\n");
    }

    #[test]
    fn test_enum_struct_variant_and_struct_pattern() {
        let prog = program(vec![
            enum_item("消息", vec![("文本", vec!["字串"]), ("坐标", vec![])], 1),
            main_item(block(
                vec![
                    stmt_let(
                        "m",
                        false,
                        Some(struct_lit("消息::坐标", vec![("x", int(3, 10)), ("y", int(4, 11))], 12)),
                        13,
                    ),
                    println_call(vec![str_lit("{}", 14), path_expr("m", 15)], 16),
                ],
                None,
                17,
            )),
        ]);
        let _ = prog;
        // 构造一个带有命名字段的枚举变体，并覆盖结构体模式；
        let mut enum_with_struct = enum_item("消息", vec![("文本", vec!["字串"])], 1);
        if let ItemKind::Enum(e) = &mut enum_with_struct.kind {
            e.variants.push(EnumVariant {
                name: ident("坐标", 5),
                kind: VariantKind::Struct(vec![
                    StructField { vis: Visibility::Private, name: ident("x", 6), ty: ty_from_str("整64"), span: sp(6, 7) },
                    StructField { vis: Visibility::Private, name: ident("y", 7), ty: ty_from_str("整64"), span: sp(7, 8) },
                ]),
                span: sp(5, 6),
            });
        }
        let prog = program(vec![
            enum_with_struct,
            main_item(block(
                vec![
                    stmt_let(
                        "m",
                        false,
                        Some(struct_lit("消息::坐标", vec![("x", int(3, 10)), ("y", int(4, 11))], 12)),
                        13,
                    ),
                    stmt_expr(
                        match_expr(
                            path_expr("m", 20),
                            vec![
                                arm(
                                    pat_struct("消息::坐标", vec![("x", pat_ident("vx", false, 21)), ("y", pat_wild(22))], true, 23),
                                    None,
                                    macro_call("打印行", vec![str_lit("x={}", 24), path_expr("vx", 25)], 26),
                                    27,
                                ),
                                arm(pat_wild(28), None, int(0, 29), 30),
                            ],
                            31,
                        ),
                        32,
                    ),
                ],
                None,
                33,
            )),
        ]);
        assert_eq!(run_ok(&prog), "x=3\n");
    }

    #[test]
    fn test_compile_error_message_is_chinese() {
        let exe = unique_path("exe");
        let err = compile_c99_to_binary("int main(void) { 这不是合法的 C 语法 }", &exe).unwrap_err();
        assert!(err.contains("C99"), "错误信息: {}", err);
        assert!(err.contains("编译失败"), "错误信息: {}", err);
        assert!(!err.trim().is_empty());
    }
    #[test]
    fn test_generics_traits_type_alias_and_modules_c() {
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
        let trait_item = Item {
            vis: Visibility::Private,
            kind: ItemKind::Trait(TraitItem {
                name: ident("问候", 14),
                generics: Vec::new(),
                methods: vec![FnItem {
                    name: ident("问候", 15),
                    is_async: false,
                    is_unsafe: false,
                    generics: Vec::new(),
                    params: vec![param_self(true, false, 16)],
                    ret_ty: Some(ty_path("字串", 17)),
                    body: None,
                    span: sp(15, 18),
                }],
                span: sp(14, 19),
            }),
            span: sp(14, 19),
        };
        let alias = Item {
            vis: Visibility::Private,
            kind: ItemKind::TypeAlias(TypeAliasItem {
                name: ident("整数别名", 20),
                generics: Vec::new(),
                ty: ty_path("整64", 21),
                span: sp(20, 22),
            }),
            span: sp(20, 22),
        };
        let inline_mod = Item {
            vis: Visibility::Private,
            kind: ItemKind::Mod(ModItem {
                name: ident("工具", 23),
                items: Some(vec![fn_item(
                    "二倍",
                    vec![param_typed("n", false, "整64", 24)],
                    Some("整64"),
                    block(
                        vec![stmt_expr(ret(Some(binary(BinOp::Mul, path_expr("n", 25), int(2, 26), 27)), 28), 29)],
                        None,
                        30,
                    ),
                    31,
                )]),
                span: sp(23, 32),
            }),
            span: sp(23, 32),
        };
        let prog = program(vec![
            ident_fn,
            wrap_struct,
            trait_item,
            alias,
            inline_mod,
            main_item(block(
                vec![
                    stmt_let(
                        "w",
                        false,
                        Some(struct_lit("包装", vec![("值", call("恒等", vec![int(7, 40)], 41))], 42)),
                        43,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {}", 44),
                            field(path_expr("w", 45), "值", 46),
                            call("工具::二倍", vec![int(21, 47)], 48),
                        ],
                        49,
                    ),
                ],
                None,
                50,
            )),
        ]);
        assert_eq!(run_ok(&prog), "7 42\n");
    }

    #[test]
    fn test_generated_c_has_zero_default_warnings() {
        let prog = program(vec![
            struct_item("点", vec![("x", "整64"), ("y", "整64")], 1),
            fn_item(
                "距离",
                vec![param_typed("p", false, "点", 2)],
                Some("整64"),
                block(
                    vec![stmt_expr(
                        ret(
                            Some(binary(
                                BinOp::Add,
                                field(path_expr("p", 10), "x", 11),
                                field(path_expr("p", 12), "y", 13),
                                14,
                            )),
                            15,
                        ),
                        16,
                    )],
                    None,
                    17,
                ),
                18,
            ),
            main_item(block(
                vec![
                    stmt_let("p", false, Some(struct_lit("点", vec![("x", int(3, 20)), ("y", int(4, 21))], 22)), 23),
                    stmt_let(
                        "加",
                        false,
                        Some(closure(
                            false,
                            vec![("a", None)],
                            binary(BinOp::Add, path_expr("a", 24), int(1, 25), 26),
                            27,
                        )),
                        28,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {}", 30),
                            call("距离", vec![path_expr("p", 31)], 32),
                            call("加", vec![call("距离", vec![path_expr("p", 33)], 34)], 35),
                        ],
                        36,
                    ),
                ],
                None,
                37,
            )),
        ]);
        let c_src = emit_c99(&prog, &TypeckOutput::default()).unwrap();
        let tmp_c = unique_path("c");
        let tmp_o = unique_path("o");
        std::fs::write(&tmp_c, &c_src).unwrap();
        let gcc = find_gcc();
        let out = Command::new(&gcc)
            .arg("-std=c99")
            .arg("-O2")
            .arg("-c")
            .arg(&tmp_c)
            .arg("-o")
            .arg(&tmp_o)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&tmp_c);
        let _ = std::fs::remove_file(&tmp_o);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "gcc 编译失败: {}", stderr);
        assert!(stderr.trim().is_empty(), "存在编译警告:\n{}", stderr);
    }

    #[test]
    fn test_bootstrap_builtin_global_calls_emit_xy_builtin_fn() {
        let prog = program(vec![main_item(block(
            vec![
                stmt_let("参数", false, Some(call("命令行参数", vec![], 10)), 11),
                stmt_let(
                    "读取",
                    false,
                    Some(call("读文件", vec![str_lit("a.txt", 12)], 13)),
                    14,
                ),
                stmt_let(
                    "写入",
                    false,
                    Some(call(
                        "写文件",
                        vec![str_lit("a.txt", 15), str_lit("内容", 16)],
                        17,
                    )),
                    18,
                ),
                stmt_let(
                    "状态",
                    false,
                    Some(call(
                        "调用命令",
                        vec![
                            str_lit("gcc", 19),
                            macro_call("向量", vec![str_lit("--version", 20)], 21),
                        ],
                        22,
                    )),
                    23,
                ),
                stmt_let(
                    "转串",
                    false,
                    Some(call("整64转字串", vec![int(42, 24)], 25)),
                    26,
                ),
                stmt_let(
                    "转数",
                    false,
                    Some(call("字串转整64", vec![str_lit("42", 27)], 28)),
                    29,
                ),
                stmt_expr(call("退出", vec![int(0, 30)], 31), 32),
            ],
            None,
            33,
        ))]);
        let c = emit_c99(&prog, &TypeckOutput::default()).unwrap();
        let user_part = c
            .split("/* ===== 锈语生成代码 ===== */")
            .nth(1)
            .expect("缺少生成代码分隔标记");
        assert!(
            user_part.is_ascii(),
            "生成的用户代码与标识符应保持纯 ASCII"
        );
        assert!(c.contains("int main(int argc, char** argv)"));
        let init_pos = c
            .find("xy_init_args(argc, argv);")
            .expect("缺少 xy_init_args 调用");
        let globals_pos = c
            .find("xy_init_globals();")
            .expect("缺少 xy_init_globals 调用");
        assert!(init_pos < globals_pos, "xy_init_args 应在全局变量初始化前调用");
        assert!(c.contains(&format!(
            "xy_builtin_fn({}, 0, (XyVal*)0)",
            c_str_literal("命令行参数")
        )));
        for name in [
            "读文件",
            "写文件",
            "调用命令",
            "整64转字串",
            "字串转整64",
            "退出",
        ] {
            assert!(
                c.contains(&format!("xy_builtin_fn({}, ", c_str_literal(name))),
                "缺少内建全局调用 `{}`",
                name
            );
        }
        assert!(c.contains(&format!(
            "xy_builtin_fn({}, 1, (XyVal[]){{",
            c_str_literal("读文件")
        )));
        assert!(c.contains(&format!(
            "xy_builtin_fn({}, 2, (XyVal[]){{",
            c_str_literal("写文件")
        )));
    }

    #[test]
    fn test_bootstrap_string_methods_dispatch_and_in_place_field_receiver() {
        let prog = program(vec![
            struct_item("缓冲", vec![("内容", "字串")], 1),
            main_item(block(
                vec![
                    stmt_let(
                        "s",
                        true,
                        Some(call("字串::从", vec![str_lit("abc", 10)], 11)),
                        12,
                    ),
                    stmt_let(
                        "n",
                        false,
                        Some(method(path_expr("s", 13), "字节长", vec![], 14)),
                        15,
                    ),
                    stmt_let(
                        "b",
                        false,
                        Some(method(path_expr("s", 16), "按字节取", vec![int(1, 17)], 18)),
                        19,
                    ),
                    stmt_let(
                        "sub",
                        false,
                        Some(method(
                            path_expr("s", 20),
                            "切片",
                            vec![int(0, 21), int(2, 22)],
                            23,
                        )),
                        24,
                    ),
                    stmt_expr(
                        method(path_expr("s", 25), "推入字节", vec![int(65, 26)], 27),
                        28,
                    ),
                    stmt_let(
                        "eq",
                        false,
                        Some(method(
                            path_expr("s", 29),
                            "等于",
                            vec![str_lit("abcA", 30)],
                            31,
                        )),
                        32,
                    ),
                    stmt_let(
                        "buf",
                        true,
                        Some(struct_lit(
                            "缓冲",
                            vec![("内容", path_expr("s", 33))],
                            34,
                        )),
                        35,
                    ),
                    stmt_expr(
                        method(
                            field(path_expr("buf", 36), "内容", 37),
                            "推入字节",
                            vec![int(66, 38)],
                            39,
                        ),
                        40,
                    ),
                    stmt_let(
                        "副本",
                        false,
                        Some(field(path_expr("buf", 42), "内容", 43)),
                        44,
                    ),
                ],
                None,
                41,
            )),
        ]);
        let c = emit_c99(&prog, &TypeckOutput::default()).unwrap();
        let user_part = c
            .split("/* ===== 锈语生成代码 ===== */")
            .nth(1)
            .expect("缺少生成代码分隔标记");
        for m in ["字节长", "按字节取", "切片", "推入字节", "等于"] {
            assert!(
                user_part.contains(&format!("{}, ", c_str_literal(m))),
                "缺少运行时方法分派 `{}`",
                m
            );
        }
        assert!(
            user_part.contains("xy_field_ptr("),
            "结构体字段上的方法接收者必须获取原地字段指针"
        );
        assert!(
            user_part.contains("xy_call_method(xy_fp"),
            "字段方法调用应传入原地字段指针变量，而非临时拷贝:\n{}",
            user_part
        );
        assert!(
            user_part.contains(&format!("{}, 1, ", c_str_literal("推入字节"))),
            "缺少 `推入字节` 单参数分派"
        );
        assert!(
            user_part.contains("(*xy_field_ptr("),
            "字段读取应基于指针解引用，避免多余的值拷贝"
        );
    }

    #[test]
    fn test_struct_vec_field_in_place_mutation_index_and_refs() {
        let add = fn_decl(
            "添加",
            vec![param_self(true, true, 1), param_typed("值", false, "整64", 2)],
            None,
            block(
                vec![
                    stmt_expr(
                        assign(
                            Some(BinOp::Add),
                            field(self_expr(10), "编号", 11),
                            int(1, 12),
                            13,
                        ),
                        14,
                    ),
                    stmt_expr(
                        method(
                            field(self_expr(15), "子", 16),
                            "推入",
                            vec![path_expr("值", 17)],
                            18,
                        ),
                        19,
                    ),
                ],
                None,
                20,
            ),
            21,
        );
        let read_child = fn_decl(
            "取子",
            vec![param_self(true, false, 1), param_typed("索引", false, "整64", 2)],
            Some("整64"),
            block(
                vec![stmt_expr(
                    ret(
                        Some(index(
                            field(self_expr(10), "子", 11),
                            path_expr("索引", 12),
                            13,
                        )),
                        14,
                    ),
                    15,
                )],
                None,
                16,
            ),
            17,
        );
        let inc_node = fn_item(
            "增节点",
            vec![param_typed("节点", false, "&可变 节点", 1)],
            None,
            block(
                vec![
                    stmt_expr(
                        assign(
                            Some(BinOp::Add),
                            field(path_expr("节点", 10), "编号", 11),
                            int(100, 12),
                            13,
                        ),
                        14,
                    ),
                    stmt_expr(
                        method(
                            field(path_expr("节点", 15), "子", 16),
                            "推入",
                            vec![int(9, 17)],
                            18,
                        ),
                        19,
                    ),
                ],
                None,
                20,
            ),
            21,
        );
        let add_num = fn_item(
            "加数",
            vec![
                param_typed("目标", false, "&可变 整64", 1),
                param_typed("增量", false, "整64", 2),
            ],
            None,
            block(
                vec![stmt_expr(
                    assign(
                        Some(BinOp::Add),
                        deref(path_expr("目标", 10), 11),
                        path_expr("增量", 12),
                        13,
                    ),
                    14,
                )],
                None,
                15,
            ),
            16,
        );
        let prog = program(vec![
            struct_item("节点", vec![("编号", "整64"), ("子", "向量<整64>")], 1),
            impl_item("节点", vec![add, read_child], 2),
            inc_node,
            add_num,
            main_item(block(
                vec![
                    stmt_let("列表", true, Some(call("向量::新建", vec![], 10)), 11),
                    stmt_expr(
                        method(
                            path_expr("列表", 12),
                            "推入",
                            vec![struct_lit(
                                "节点",
                                vec![
                                    ("编号", int(0, 13)),
                                    ("子", macro_call("向量", vec![], 14)),
                                ],
                                15,
                            )],
                            16,
                        ),
                        17,
                    ),
                    stmt_expr(
                        method(
                            index(path_expr("列表", 20), int(0, 21), 22),
                            "添加",
                            vec![int(7, 23)],
                            24,
                        ),
                        25,
                    ),
                    stmt_expr(
                        method(
                            field(index(path_expr("列表", 26), int(0, 27), 28), "子", 29),
                            "推入",
                            vec![int(8, 30)],
                            31,
                        ),
                        32,
                    ),
                    stmt_expr(
                        assign(
                            None,
                            field(index(path_expr("列表", 33), int(0, 34), 35), "编号", 36),
                            int(20, 37),
                            38,
                        ),
                        39,
                    ),
                    stmt_expr(
                        call(
                            "增节点",
                            vec![ref_expr(
                                true,
                                index(path_expr("列表", 40), int(0, 41), 42),
                                43,
                            )],
                            44,
                        ),
                        45,
                    ),
                    stmt_expr(
                        call(
                            "加数",
                            vec![
                                ref_expr(
                                    true,
                                    field(
                                        index(path_expr("列表", 46), int(0, 47), 48),
                                        "编号",
                                        49,
                                    ),
                                    50,
                                ),
                                int(5, 51),
                            ],
                            52,
                        ),
                        53,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {} {} {}", 60),
                            method(
                                index(path_expr("列表", 61), int(0, 62), 63),
                                "取子",
                                vec![int(0, 64)],
                                65,
                            ),
                            method(
                                index(path_expr("列表", 66), int(0, 67), 68),
                                "取子",
                                vec![int(1, 69)],
                                70,
                            ),
                            method(
                                index(path_expr("列表", 71), int(0, 72), 73),
                                "取子",
                                vec![int(2, 74)],
                                75,
                            ),
                            field(index(path_expr("列表", 76), int(0, 77), 78), "编号", 79),
                        ],
                        80,
                    ),
                    println_call(
                        vec![
                            str_lit("{}", 81),
                            index(
                                field(index(path_expr("列表", 82), int(0, 83), 84), "子", 85),
                                int(2, 86),
                                87,
                            ),
                        ],
                        88,
                    ),
                ],
                None,
                90,
            )),
        ]);
        assert_eq!(run_ok(&prog), "7 8 9 125\n9\n");
    }

    #[test]
    fn test_large_program_compiles() {
        let mut items = Vec::new();
        for i in 0..150usize {
            let name = format!("函数{}", i);
            let body = block(
                vec![stmt_expr(
                    ret(
                        Some(binary(
                            BinOp::Add,
                            path_expr("x", 10),
                            int(i as i128, 11),
                            12,
                        )),
                        13,
                    ),
                    14,
                )],
                None,
                15,
            );
            items.push(fn_item(
                &name,
                vec![param_typed("x", false, "整64", 1)],
                Some("整64"),
                body,
                0,
            ));
        }
        let mut stmts = vec![stmt_let("汇总", true, Some(int(0, 10)), 11)];
        for i in 0..1000usize {
            let fname = format!("函数{}", i % 150);
            stmts.push(stmt_expr(
                assign(
                    Some(BinOp::Add),
                    path_expr("汇总", 20),
                    call(&fname, vec![int(i as i128, 21)], 22),
                    23,
                ),
                24,
            ));
        }
        stmts.push(println_call(
            vec![str_lit("{}", 30), path_expr("汇总", 31)],
            32,
        ));
        items.push(main_item(block(stmts, None, 40)));
        let prog = program(items);
        let c_src = emit_c99(&prog, &TypeckOutput::default()).expect("大程序 C99 生成失败");
        let exe = unique_path("exe");
        compile_c99_to_binary(&c_src, &exe).unwrap_or_else(|e| {
            panic!("大程序 C99 编译失败: {}", e);
        });
        let out = Command::new(&exe).output().expect("运行大程序失败");
        let _ = std::fs::remove_file(&exe);
        assert_eq!(out.status.code().unwrap_or(-1), 0);
        let expected: i128 = (0..1000usize).map(|i| i as i128 + (i % 150) as i128).sum();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            expected.to_string()
        );
    }

    #[test]
    fn test_bootstrap_builtins_and_string_methods_runtime() {
        let path = unique_path("txt");
        let path_str = path.to_string_lossy().to_string();
        let (cmd_prog, cmd_args, cmd_pos) = if cfg!(windows) {
            (
                "cmd",
                vec![
                    str_lit("/C", 170),
                    str_lit("exit", 171),
                    str_lit("7", 172),
                ],
                173,
            )
        } else {
            (
                "sh",
                vec![str_lit("-c", 170), str_lit("exit 7", 171)],
                172,
            )
        };
        let prog = program(vec![main_item(block(
            vec![
                stmt_let(
                    "写结果",
                    false,
                    Some(call(
                        "写文件",
                        vec![str_lit(&path_str, 1), str_lit("你好世界", 2)],
                        3,
                    )),
                    4,
                ),
                stmt_let(
                    "读结果",
                    false,
                    Some(call("读文件", vec![str_lit(&path_str, 5)], 6)),
                    7,
                ),
                stmt_let(
                    "内容",
                    false,
                    Some(method(path_expr("读结果", 8), "解包", vec![], 9)),
                    10,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {}", 11),
                        method(path_expr("内容", 12), "字节长", vec![], 13),
                        method(path_expr("内容", 14), "按字节取", vec![int(0, 15)], 16),
                        method(path_expr("内容", 17), "按字节取", vec![int(99, 18)], 19),
                        method(
                            path_expr("内容", 20),
                            "切片",
                            vec![int(0, 21), int(6, 22)],
                            23,
                        ),
                    ],
                    24,
                ),
                println_call(
                    vec![
                        str_lit("切片=[{}] 等于={} {}", 25),
                        method(
                            path_expr("内容", 26),
                            "切片",
                            vec![int(0, 27), int(1, 28)],
                            29,
                        ),
                        method(
                            path_expr("内容", 30),
                            "等于",
                            vec![str_lit("你好世界", 31)],
                            32,
                        ),
                        method(
                            path_expr("内容", 33),
                            "等于",
                            vec![str_lit("你好", 34)],
                            35,
                        ),
                    ],
                    36,
                ),
                stmt_let(
                    "可变串",
                    true,
                    Some(call("字串::从", vec![str_lit("abc", 37)], 38)),
                    39,
                ),
                stmt_expr(
                    method(path_expr("可变串", 40), "推入字节", vec![int(65, 41)], 42),
                    43,
                ),
                stmt_expr(
                    method(path_expr("可变串", 44), "推入字节", vec![int(300, 45)], 46),
                    47,
                ),
                stmt_expr(
                    method(path_expr("可变串", 48), "推入字节", vec![int(-1, 49)], 50),
                    51,
                ),
                println_call(
                    vec![
                        str_lit("{} {}", 52),
                        path_expr("可变串", 53),
                        method(
                            path_expr("可变串", 54),
                            "等于",
                            vec![str_lit("abcA", 55)],
                            56,
                        ),
                    ],
                    57,
                ),
                stmt_let(
                    "数字串",
                    false,
                    Some(call("整64转字串", vec![int(-12345, 58)], 59)),
                    60,
                ),
                stmt_let(
                    "解析值",
                    false,
                    Some(call("字串转整64", vec![str_lit("-12345", 61)], 62)),
                    63,
                ),
                stmt_let(
                    "坏值",
                    false,
                    Some(call("字串转整64", vec![str_lit("12x", 64)], 65)),
                    66,
                ),
                stmt_let(
                    "溢值",
                    false,
                    Some(call(
                        "字串转整64",
                        vec![str_lit("999999999999999999999999999", 67)],
                        68,
                    )),
                    69,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {}", 70),
                        path_expr("数字串", 71),
                        path_expr("解析值", 72),
                        path_expr("坏值", 73),
                        path_expr("溢值", 74),
                    ],
                    75,
                ),
                stmt_let(
                    "参数",
                    false,
                    Some(call("命令行参数", vec![], 76)),
                    77,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {}", 78),
                        method(path_expr("参数", 79), "长度", vec![], 80),
                        index(path_expr("参数", 81), int(1, 82), 83),
                        index(path_expr("参数", 84), int(2, 85), 86),
                    ],
                    87,
                ),
                stmt_let(
                    "命令状态",
                    false,
                    Some(call(
                        "调用命令",
                        vec![str_lit(cmd_prog, 160), macro_call("向量", cmd_args, cmd_pos)],
                        161,
                    )),
                    162,
                ),
                stmt_let(
                    "缺失状态",
                    false,
                    Some(call(
                        "调用命令",
                        vec![
                            str_lit("xiuyu_no_such_program_xyz", 163),
                            macro_call("向量", vec![], 164),
                        ],
                        165,
                    )),
                    166,
                ),
                println_call(
                    vec![
                        str_lit("{} {}", 167),
                        path_expr("命令状态", 168),
                        path_expr("缺失状态", 169),
                    ],
                    174,
                ),
            ],
            None,
            180,
        ))]);
        let (stdout, stderr, code) = compile_and_run_args(&prog, &["甲", "乙"]);
        let _ = std::fs::remove_file(&path);
        assert_eq!(code, 0, "stderr: {}", stderr);
        assert_eq!(
            stdout,
            "12 228 -1 你好\n切片=[] 等于=真 假\nabcA 真\n-12345 -12345 0 0\n3 甲 乙\n7 -1\n"
        );
    }

    #[test]
    fn test_bootstrap_exit_builtin_runtime() {
        let prog = program(vec![main_item(block(
            vec![stmt_expr(call("退出", vec![int(7, 10)], 11), 12)],
            None,
            13,
        ))]);
        let (_, _, code) = compile_and_run(&prog);
        assert_eq!(code, 7);
    }
}
