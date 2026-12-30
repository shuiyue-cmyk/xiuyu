//! 类型兼容、泛型推导与 AST 辅助工具。

use std::collections::{HashMap, HashSet};

use xiuyu_ast::{BinOp, GenericParam, Item, ItemKind, UnaryOp};
use xiuyu_hir::resolve::impl_target_key;
use xiuyu_hir::{HirProgram, Type};

/// 提取泛型参数名称（忽略生命周期参数）。
pub(crate) fn generic_names(params: &[GenericParam]) -> Vec<String> {
    params
        .iter()
        .filter(|g| !g.is_lifetime)
        .map(|g| g.name.name.clone())
        .collect()
}

/// 展平顶层项（递归展开内联模块 `模块 xxx { ... }`）。
pub(crate) fn flatten_items<'a>(items: &'a [Item]) -> Vec<&'a Item> {
    let mut out = Vec::new();
    for item in items {
        out.push(item);
        if let ItemKind::Mod(m) = &item.kind {
            if let Some(inner) = &m.items {
                out.extend(flatten_items(inner));
            }
        }
    }
    out
}

/// 剥去所有引用层 `&T` / `&可变 T`。
pub(crate) fn peel_refs(ty: &Type) -> &Type {
    let mut t = ty;
    while let Type::Ref { inner, .. } = t {
        t = inner.as_ref();
    }
    t
}

/// 剥去引用与 `箱<T>` 层（用于自动解引用字段访问与方法查找）。
pub(crate) fn peel_autoderef(ty: &Type) -> &Type {
    let mut t = ty;
    loop {
        match t {
            Type::Ref { inner, .. } => t = inner.as_ref(),
            Type::Box(inner) => t = inner.as_ref(),
            _ => return t,
        }
    }
}

/// 判断是否为字符串/字符串切片类型（用于拼接与比较）。
pub(crate) fn is_string_like(ty: &Type) -> bool {
    match ty {
        Type::String | Type::Str => true,
        Type::Ref { inner, .. } => matches!(inner.as_ref(), Type::String | Type::Str),
        _ => false,
    }
}

/// 判断 `actual` 是否可以兼容地用于期望类型 `expected` 的位置。
pub(crate) fn is_compatible(expected: &Type, actual: &Type) -> bool {
    if expected == actual {
        return true;
    }
    if matches!(expected, Type::Error | Type::Unknown) {
        return true;
    }
    if matches!(actual, Type::Error | Type::Unknown | Type::Never) {
        return true;
    }
    match (expected, actual) {
        (
            Type::Ref {
                is_mut: em,
                inner: ei,
            },
            Type::Ref {
                is_mut: am,
                inner: ai,
            },
        ) => {
            if *am && !*em {
                return false;
            }
            // &字串 可以作为 &串片 使用
            if !*em && matches!(ei.as_ref(), Type::Str) && matches!(ai.as_ref(), Type::String) {
                return true;
            }
            is_compatible(ei, ai)
        }
        // 字符串字面量 / &串片 可以直接用于需要 字串 的位置
        (Type::String, Type::Ref { is_mut: false, inner }) if matches!(inner.as_ref(), Type::Str) => {
            true
        }
        (Type::Tuple(ee), Type::Tuple(ae)) => {
            ee.len() == ae.len() && ee.iter().zip(ae.iter()).all(|(e, a)| is_compatible(e, a))
        }
        (Type::Array(ee, el), Type::Array(ae, al)) => el == al && is_compatible(ee, ae),
        (Type::Slice(ee), Type::Array(ae, _)) => is_compatible(ee, ae),
        (Type::Slice(ee), Type::Slice(ae))
        | (Type::Vec(ee), Type::Vec(ae))
        | (Type::Box(ee), Type::Box(ae))
        | (Type::Option(ee), Type::Option(ae)) => is_compatible(ee, ae),
        (Type::Result(ok1, err1), Type::Result(ok2, err2)) => {
            is_compatible(ok1, ok2) && is_compatible(err1, err2)
        }
        (
            Type::Struct {
                name: n1,
                args: a1,
            },
            Type::Struct {
                name: n2,
                args: a2,
            },
        )
        | (
            Type::Enum {
                name: n1,
                args: a1,
            },
            Type::Enum {
                name: n2,
                args: a2,
            },
        ) => {
            n1 == n2
                && a1.len() == a2.len()
                && a1.iter().zip(a2.iter()).all(|(x, y)| is_compatible(x, y))
        }
        (
            Type::Fn {
                params: p1,
                ret: r1,
            },
            Type::Fn {
                params: p2,
                ret: r2,
            },
        ) => {
            p1.len() == p2.len()
                && p1
                    .iter()
                    .zip(p2.iter())
                    .all(|(x, y)| is_compatible(x, y) && is_compatible(y, x))
                && is_compatible(r1, r2)
        }
        _ => false,
    }
}

/// 合并两个分支类型，返回共同的合并结果；完全不兼容时返回 `None`。
pub(crate) fn merge_types(a: &Type, b: &Type) -> Option<Type> {
    if a == b {
        return Some(a.clone());
    }
    if matches!(a, Type::Unknown) {
        return Some(b.clone());
    }
    if matches!(b, Type::Unknown) {
        return Some(a.clone());
    }
    if matches!(a, Type::Never) {
        return Some(b.clone());
    }
    if matches!(b, Type::Never) {
        return Some(a.clone());
    }
    if matches!(a, Type::Error) || matches!(b, Type::Error) {
        return Some(Type::Error);
    }
    if is_compatible(a, b) {
        return Some(a.clone());
    }
    if is_compatible(b, a) {
        return Some(b.clone());
    }
    None
}

/// 用上下文的期望类型细化推导结果中的 `Unknown` 占位符（如 `向量<Unknown>` + 期望 `向量<整64>`）。
pub(crate) fn refine_with_expected(result: &Type, expected: &Type) -> Type {
    match (result, expected) {
        (Type::Vec(r), Type::Vec(e)) => {
            Type::Vec(Box::new(refine_elem(r.as_ref(), e.as_ref())))
        }
        (Type::Option(r), Type::Option(e)) => {
            Type::Option(Box::new(refine_elem(r.as_ref(), e.as_ref())))
        }
        (Type::Result(r1, r2), Type::Result(e1, e2)) => Type::Result(
            Box::new(refine_elem(r1.as_ref(), e1.as_ref())),
            Box::new(refine_elem(r2.as_ref(), e2.as_ref())),
        ),
        (
            Type::Struct {
                name: n1,
                args: a1,
            },
            Type::Struct {
                name: n2,
                args: a2,
            },
        )
        | (
            Type::Enum {
                name: n1,
                args: a1,
            },
            Type::Enum {
                name: n2,
                args: a2,
            },
        ) if n1 == n2 && a1.len() == a2.len() => {
            let args = a1
                .iter()
                .zip(a2.iter())
                .map(|(r, e)| refine_elem(r, e))
                .collect();
            if let Type::Struct { name, .. } = result {
                Type::Struct {
                    name: name.clone(),
                    args,
                }
            } else if let Type::Enum { name, .. } = result {
                Type::Enum {
                    name: name.clone(),
                    args,
                }
            } else {
                result.clone()
            }
        }
        (Type::Tuple(rs), Type::Tuple(es)) if rs.len() == es.len() => Type::Tuple(
            rs.iter()
                .zip(es.iter())
                .map(|(r, e)| refine_elem(r, e))
                .collect(),
        ),
        _ => result.clone(),
    }
}

fn refine_elem(result: &Type, expected: &Type) -> Type {
    if matches!(result, Type::Unknown) {
        expected.clone()
    } else {
        refine_with_expected(result, expected)
    }
}

/// 从实参类型反推形参中的泛型占位符（仅填充尚未确定的泛型）。
pub(crate) fn infer_type_params(param: &Type, actual: &Type, map: &mut HashMap<String, Type>) {
    match (param, actual) {
        (Type::TypeParam(name), _) => {
            if matches!(actual, Type::Unknown | Type::Error) {
                return;
            }
            match map.get(name) {
                None => {
                    map.insert(name.clone(), actual.clone());
                }
                Some(Type::Unknown) => {
                    map.insert(name.clone(), actual.clone());
                }
                Some(_) => {}
            }
        }
        (
            Type::Ref { inner: p, .. },
            Type::Ref { inner: a, .. },
        ) => infer_type_params(p, a, map),
        (Type::Tuple(ps), Type::Tuple(as_)) if ps.len() == as_.len() => {
            for (p, a) in ps.iter().zip(as_.iter()) {
                infer_type_params(p, a, map);
            }
        }
        (Type::Array(p, _), Type::Array(a, _)) => infer_type_params(p, a, map),
        (Type::Slice(p), Type::Slice(a))
        | (Type::Vec(p), Type::Vec(a))
        | (Type::Box(p), Type::Box(a))
        | (Type::Option(p), Type::Option(a)) => infer_type_params(p, a, map),
        (Type::Result(p1, p2), Type::Result(a1, a2)) => {
            infer_type_params(p1, a1, map);
            infer_type_params(p2, a2, map);
        }
        (
            Type::Struct {
                name: n1,
                args: p,
            },
            Type::Struct {
                name: n2,
                args: a,
            },
        )
        | (
            Type::Enum {
                name: n1,
                args: p,
            },
            Type::Enum {
                name: n2,
                args: a,
            },
        ) if n1 == n2 && p.len() == a.len() => {
            for (pt, at) in p.iter().zip(a.iter()) {
                infer_type_params(pt, at, map);
            }
        }
        (
            Type::Fn {
                params: pp,
                ret: pr,
            },
            Type::Fn {
                params: ap,
                ret: ar,
            },
        ) if pp.len() == ap.len() => {
            for (pt, at) in pp.iter().zip(ap.iter()) {
                infer_type_params(pt, at, map);
            }
            infer_type_params(pr, ar, map);
        }
        _ => {}
    }
}

/// 收集类型中出现的所有泛型占位符名称。
pub(crate) fn collect_type_params(ty: &Type, out: &mut HashSet<String>) {
    match ty {
        Type::TypeParam(name) => {
            out.insert(name.clone());
        }
        Type::Ref { inner, .. }
        | Type::Slice(inner)
        | Type::Vec(inner)
        | Type::Box(inner)
        | Type::Option(inner)
        | Type::Array(inner, _) => collect_type_params(inner, out),
        Type::Tuple(elems) => {
            for e in elems {
                collect_type_params(e, out);
            }
        }
        Type::Result(ok, err) => {
            collect_type_params(ok, out);
            collect_type_params(err, out);
        }
        Type::Struct { args, .. } | Type::Enum { args, .. } => {
            for a in args {
                collect_type_params(a, out);
            }
        }
        Type::Fn { params, ret } => {
            for p in params {
                collect_type_params(p, out);
            }
            collect_type_params(ret, out);
        }
        _ => {}
    }
}

/// 判断类型中是否仍包含未确定的泛型占位符。
pub(crate) fn has_type_param(ty: &Type) -> bool {
    let mut set = HashSet::new();
    collect_type_params(ty, &mut set);
    !set.is_empty()
}

/// 根据接收者/目标类型构建泛型参数映射（用于方法签名实例化）。
pub(crate) fn type_param_map_for(ty: &Type, hir: &HirProgram) -> HashMap<String, Type> {
    let mut map = HashMap::new();
    match peel_autoderef(ty) {
        Type::Vec(e) | Type::Option(e) | Type::Box(e) => {
            map.insert("T".to_string(), e.as_ref().clone());
        }
        Type::Result(ok, err) => {
            map.insert("T".to_string(), ok.as_ref().clone());
            map.insert("E".to_string(), err.as_ref().clone());
        }
        Type::Struct { name, args } => {
            if let Some(info) = hir.structs.get(name) {
                for (g, a) in info.generics.iter().zip(args.iter()) {
                    map.insert(g.clone(), a.clone());
                }
            }
        }
        Type::Enum { name, args } => {
            if let Some(info) = hir.enums.get(name) {
                for (g, a) in info.generics.iter().zip(args.iter()) {
                    map.insert(g.clone(), a.clone());
                }
            }
        }
        _ => {}
    }
    map
}

/// 类型对应的方法注册键（字符串类型 `串片` 复用 `字串` 的方法）。
pub(crate) fn method_key_for_type(ty: &Type) -> String {
    match ty {
        Type::Str => "字串".to_string(),
        other => impl_target_key(other),
    }
}

pub(crate) fn binary_symbol(op: BinOp) -> &'static str {
    match op {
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
    }
}

pub(crate) fn unary_symbol(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Neg => "-",
        UnaryOp::Not => "!",
    }
}

/// 用于描述参数列表签名的中文可读形式。
pub(crate) fn format_param_list(params: &[(String, Type)]) -> String {
    if params.is_empty() {
        return "无参数".to_string();
    }
    params
        .iter()
        .map(|(n, t)| format!("{n}: {t}"))
        .collect::<Vec<_>>()
        .join(", ")
}
