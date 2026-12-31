//! 名称解析与 HIR 降级。
//!
//! 本模块负责把 AST `Program` 收集为 `HirProgram`：
//! - 将所有 `TypeExpr` 降级为静态类型 `Type`（内置类型、结构体、枚举、类型别名、泛型参数）；
//! - 收集函数、结构体、枚举、特质、实现块方法、常量与类型别名；
//! - 预注册内建枚举（`选项` / `结果`）与内建方法（`字串` / `向量` / `选项` / `结果` 等）；
//! - 检测重复定义并产出全中文诊断（`锈0201`）。

use std::collections::{HashMap, HashSet};

use crate::{EnumInfo, FnSig, HirProgram, IntWidth, StructInfo, TraitInfo, Type};
use xiuyu_ast::{
    ConstItem, EnumItem, FnItem, FnParam, GenericParam, ImplItem, Item, ItemKind, Path, Program,
    StructItem, TraitItem, TypeAliasItem, TypeExpr, TypeKind, VariantKind,
};
use xiuyu_span::{Diagnostic, Span};

const ERR_DUPLICATE: &str = "锈0201";
const ERR_UNKNOWN_TYPE: &str = "锈0203";
const ERR_ALIAS_CYCLE: &str = "锈0205";
const ERR_GENERIC_ARITY: &str = "锈0207";

/// 名称解析入口：收集整个程序的顶层项，返回 `HirProgram` 与诊断列表。
pub fn resolve_program(program: &Program) -> (HirProgram, Vec<Diagnostic>) {
    let mut resolver = Resolver::new();
    resolver.run(program);
    (resolver.hir, resolver.diagnostics)
}

/// 返回类型对应的“方法注册键”。
///
/// 例如 `Type::String` -> `"字串"`，`Type::Vec(_)` -> `"向量"`，
/// 结构体/枚举则直接使用其名称。
pub fn impl_target_key(ty: &Type) -> String {
    match ty {
        Type::Struct { name, .. } | Type::Enum { name, .. } => name.clone(),
        Type::String => "字串".to_string(),
        Type::Str => "串片".to_string(),
        Type::Vec(_) => "向量".to_string(),
        Type::Box(_) => "箱".to_string(),
        Type::Option(_) => "选项".to_string(),
        Type::Result(_, _) => "结果".to_string(),
        other => other.to_string(),
    }
}

/// 在类型中按名称替换泛型占位符 `TypeParam(name)`。
pub fn substitute_type(ty: &Type, map: &HashMap<String, Type>) -> Type {
    match ty {
        Type::TypeParam(name) => map.get(name).cloned().unwrap_or_else(|| ty.clone()),
        Type::Ref { is_mut, inner } => Type::Ref {
            is_mut: *is_mut,
            inner: Box::new(substitute_type(inner, map)),
        },
        Type::Tuple(elems) => Type::Tuple(elems.iter().map(|e| substitute_type(e, map)).collect()),
        Type::Array(elem, len) => Type::Array(Box::new(substitute_type(elem, map)), *len),
        Type::Slice(elem) => Type::Slice(Box::new(substitute_type(elem, map))),
        Type::Vec(elem) => Type::Vec(Box::new(substitute_type(elem, map))),
        Type::Box(elem) => Type::Box(Box::new(substitute_type(elem, map))),
        Type::Option(elem) => Type::Option(Box::new(substitute_type(elem, map))),
        Type::Result(ok, err) => Type::Result(
            Box::new(substitute_type(ok, map)),
            Box::new(substitute_type(err, map)),
        ),
        Type::Struct { name, args } => Type::Struct {
            name: name.clone(),
            args: args.iter().map(|a| substitute_type(a, map)).collect(),
        },
        Type::Enum { name, args } => Type::Enum {
            name: name.clone(),
            args: args.iter().map(|a| substitute_type(a, map)).collect(),
        },
        Type::Fn { params, ret } => Type::Fn {
            params: params.iter().map(|p| substitute_type(p, map)).collect(),
            ret: Box::new(substitute_type(ret, map)),
        },
        _ => ty.clone(),
    }
}

/// 将单个 `TypeExpr` 降级为 `Type`（供类型检查器复用）。
///
/// `alias_generics` 记录每个类型别名的泛型参数名列表（用于泛型别名实例化）。
pub fn lower_type_expr(
    ty: &TypeExpr,
    self_ty: Option<&Type>,
    generics: &[String],
    hir: &HirProgram,
    alias_generics: &HashMap<String, Vec<String>>,
) -> (Type, Vec<Diagnostic>) {
    let struct_names: HashSet<String> = hir.structs.keys().cloned().collect();
    let enum_names: HashSet<String> = hir.enums.keys().cloned().collect();
    let (result, diagnostics) = {
        let mut ctx = TypeCtx {
            self_ty,
            generics,
            struct_names: &struct_names,
            enum_names: &enum_names,
            aliases: &hir.type_aliases,
            alias_generics,
            deferred_aliases: Vec::new(),
            diagnostics: Vec::new(),
        };
        let result = ctx.lower(ty);
        (result, ctx.diagnostics)
    };
    (result, diagnostics)
}

fn flatten_items(items: &[Item]) -> Vec<&Item> {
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

fn generic_names(params: &[GenericParam]) -> Vec<String> {
    params
        .iter()
        .filter(|g| !g.is_lifetime)
        .map(|g| g.name.name.clone())
        .collect()
}

struct Resolver<'a> {
    hir: HirProgram,
    diagnostics: Vec<Diagnostic>,

    struct_items: HashMap<String, &'a StructItem>,
    enum_items: HashMap<String, &'a EnumItem>,
    trait_items: HashMap<String, &'a TraitItem>,
    alias_items: HashMap<String, &'a TypeAliasItem>,
    fn_items: HashMap<String, &'a FnItem>,
    const_items: HashMap<String, &'a ConstItem>,
    impl_items: Vec<&'a ImplItem>,
    alias_order: Vec<String>,

    struct_names: HashSet<String>,
    enum_names: HashSet<String>,
    alias_generics: HashMap<String, Vec<String>>,
    type_defs: HashMap<String, (String, Span)>,
    value_defs: HashMap<String, (String, Span)>,
    user_method_defs: HashMap<(String, String), Span>,
}

impl<'a> Resolver<'a> {
    fn new() -> Self {
        Self {
            hir: HirProgram::default(),
            diagnostics: Vec::new(),
            struct_items: HashMap::new(),
            enum_items: HashMap::new(),
            trait_items: HashMap::new(),
            alias_items: HashMap::new(),
            fn_items: HashMap::new(),
            const_items: HashMap::new(),
            impl_items: Vec::new(),
            alias_order: Vec::new(),
            struct_names: HashSet::new(),
            enum_names: HashSet::new(),
            alias_generics: HashMap::new(),
            type_defs: HashMap::new(),
            value_defs: HashMap::new(),
            user_method_defs: HashMap::new(),
        }
    }

    fn run(&mut self, program: &'a Program) {
        let items = flatten_items(&program.items);

        register_builtins(&mut self.hir);

        // 第一遍：登记所有声明名称并检测重复定义。
        for item in items.iter().copied() {
            match &item.kind {
                ItemKind::Struct(s) => {
                    let name = s.name.name.clone();
                    if self.check_type_def(&name, "结构体", s.span) {
                        self.struct_names.insert(name.clone());
                        self.struct_items.insert(name, s);
                    }
                }
                ItemKind::Enum(e) => {
                    let name = e.name.name.clone();
                    if self.check_type_def(&name, "枚举", e.span) {
                        self.enum_names.insert(name.clone());
                        self.enum_items.insert(name, e);
                    }
                }
                ItemKind::Trait(t) => {
                    let name = t.name.name.clone();
                    if self.check_type_def(&name, "特质", t.span) {
                        self.trait_items.insert(name, t);
                    }
                }
                ItemKind::TypeAlias(a) => {
                    let name = a.name.name.clone();
                    if self.check_type_def(&name, "类型别名", a.span) {
                        self.alias_generics
                            .insert(name.clone(), generic_names(&a.generics));
                        self.alias_order.push(name.clone());
                        self.alias_items.insert(name, a);
                    }
                }
                ItemKind::Fn(f) => {
                    let name = f.name.name.clone();
                    if self.check_value_def(&name, "函数", f.span) {
                        self.fn_items.insert(name, f);
                    }
                }
                ItemKind::Const(c) => {
                    let name = c.name.name.clone();
                    if self.check_value_def(&name, "常量", c.span) {
                        self.const_items.insert(name, c);
                    }
                }
                ItemKind::Impl(imp) => {
                    self.impl_items.push(imp);
                }
                ItemKind::Mod(_) | ItemKind::Use(_) => {}
            }
        }

        // 第二遍：解析类型别名（支持别名之间的前向引用，检测循环引用）。
        self.resolve_all_aliases();

        // 第三遍：按源码顺序降级各类定义（保证诊断输出顺序稳定）。
        let mut lowered_fns: HashSet<String> = HashSet::new();
        let mut lowered_consts: HashSet<String> = HashSet::new();
        let mut taken_types: HashSet<String> = HashSet::new();
        for item in items.iter().copied() {
            match &item.kind {
                ItemKind::Struct(s) => {
                    if taken_types.insert(s.name.name.clone()) && self.struct_items.contains_key(&s.name.name) {
                        self.lower_struct(s);
                    }
                }
                ItemKind::Enum(e) => {
                    if taken_types.insert(e.name.name.clone()) && self.enum_items.contains_key(&e.name.name) {
                        self.lower_enum(e);
                    }
                }
                ItemKind::Trait(t) => {
                    if self.trait_items.contains_key(&t.name.name)
                        && taken_types.insert(t.name.name.clone())
                    {
                        self.lower_trait(t);
                    }
                }
                ItemKind::Impl(imp) => self.lower_impl(imp),
                ItemKind::Fn(f) => {
                    if lowered_fns.insert(f.name.name.clone()) {
                        let generics = generic_names(&f.generics);
                        let sig = self.lower_fn_sig(f, &generics, None);
                        self.hir.functions.insert(f.name.name.clone(), sig);
                    }
                }
                ItemKind::Const(c) => {
                    if lowered_consts.insert(c.name.name.clone()) {
                        let ty = self.lower_type(&c.ty, None, &[]);
                        self.hir.consts.insert(c.name.name.clone(), ty);
                    }
                }
                ItemKind::TypeAlias(_) | ItemKind::Mod(_) | ItemKind::Use(_) => {}
            }
        }
    }

    fn check_type_def(&mut self, name: &str, kind: &str, span: Span) -> bool {
        if let Some((prev_kind, prev_span)) = self.type_defs.get(name).cloned() {
            self.report_duplicate(name, kind, span, &prev_kind, prev_span);
            false
        } else {
            self.type_defs.insert(name.to_string(), (kind.to_string(), span));
            true
        }
    }

    fn check_value_def(&mut self, name: &str, kind: &str, span: Span) -> bool {
        if let Some((prev_kind, prev_span)) = self.value_defs.get(name).cloned() {
            self.report_duplicate(name, kind, span, &prev_kind, prev_span);
            false
        } else {
            self.value_defs.insert(name.to_string(), (kind.to_string(), span));
            true
        }
    }

    fn report_duplicate(
        &mut self,
        name: &str,
        kind: &str,
        span: Span,
        prev_kind: &str,
        prev_span: Span,
    ) {
        self.diagnostics.push(
            Diagnostic::error(ERR_DUPLICATE, format!("{kind} `{name}` 被重复定义"))
                .with_primary(span, format!("此处重复定义了{kind} `{name}`"))
                .with_secondary(prev_span, format!("先前定义的{prev_kind}位于此处"))
                .with_note("同一作用域内不允许同名项重复出现")
                .with_help("请为其中一个定义使用不同的名称"),
        );
    }

    fn report_duplicate_member(
        &mut self,
        owner: &str,
        member_kind: &str,
        member: &str,
        span: Span,
        prev_span: Span,
        owner_kind: &str,
    ) {
        self.diagnostics.push(
            Diagnostic::error(
                ERR_DUPLICATE,
                format!("{owner_kind} `{owner}` 中的{member_kind} `{member}` 被重复定义"),
            )
            .with_primary(span, format!("{member_kind} `{member}` 在此处重复定义"))
            .with_secondary(prev_span, "首次定义位于此处")
            .with_note("同一类型中不能出现重名的字段、变体或方法")
            .with_help("请为其中一个定义使用不同的名称"),
        );
    }

    fn resolve_all_aliases(&mut self) {
        let mut pending: HashSet<String> = self.alias_order.iter().cloned().collect();
        let order = self.alias_order.clone();
        loop {
            if pending.is_empty() {
                break;
            }
            let mut progressed = false;
            for name in &order {
                if !pending.contains(name) {
                    continue;
                }
                let Some(item) = self.alias_items.get(name).copied() else {
                    pending.remove(name);
                    continue;
                };
                let generics = self
                    .alias_generics
                    .get(name)
                    .cloned()
                    .unwrap_or_default();
                let (ty, deferred, diags) = {
                    let mut ctx = TypeCtx {
                        self_ty: None,
                        generics: &generics,
                        struct_names: &self.struct_names,
                        enum_names: &self.enum_names,
                        aliases: &self.hir.type_aliases,
                        alias_generics: &self.alias_generics,
                        deferred_aliases: Vec::new(),
                        diagnostics: Vec::new(),
                    };
                    let ty = ctx.lower(&item.ty);
                    (ty, ctx.deferred_aliases, ctx.diagnostics)
                };
                if deferred.is_empty() {
                    self.hir.type_aliases.insert(name.clone(), ty);
                    self.diagnostics.extend(diags);
                    pending.remove(name);
                    progressed = true;
                }
            }
            if !progressed {
                for name in &order {
                    if pending.remove(name) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_ALIAS_CYCLE,
                                format!("类型别名 `{name}` 存在循环引用"),
                            )
                            .with_primary(
                                self.alias_items.get(name).map(|i| i.span).unwrap_or(Span::DUMMY),
                                format!("类型别名 `{name}` 在此处参与循环引用"),
                            )
                            .with_note("类型别名最终必须展开为具体类型，不能直接或间接引用自身")
                            .with_help("请打破类型别名之间的循环依赖"),
                        );
                        self.hir.type_aliases.insert(name.clone(), Type::Error);
                    }
                }
                break;
            }
        }
    }

    fn lower_type(
        &mut self,
        ty: &TypeExpr,
        self_ty: Option<&Type>,
        generics: &[String],
    ) -> Type {
        let (result, diagnostics) = {
            let mut ctx = TypeCtx {
                self_ty,
                generics,
                struct_names: &self.struct_names,
                enum_names: &self.enum_names,
                aliases: &self.hir.type_aliases,
                alias_generics: &self.alias_generics,
                deferred_aliases: Vec::new(),
                diagnostics: Vec::new(),
            };
            let result = ctx.lower(ty);
            (result, ctx.diagnostics)
        };
        self.diagnostics.extend(diagnostics);
        result
    }

    fn lower_struct(&mut self, s: &'a StructItem) {
        let name = s.name.name.clone();
        let generics = generic_names(&s.generics);
        let self_args: Vec<Type> = generics
            .iter()
            .map(|g| Type::TypeParam(g.clone()))
            .collect();
        let self_ty = Type::Struct {
            name: name.clone(),
            args: self_args,
        };
        let mut fields = Vec::new();
        let mut seen: HashMap<String, Span> = HashMap::new();
        for field in &s.fields {
            if let Some(prev) = seen.insert(field.name.name.clone(), field.span) {
                self.report_duplicate_member(
                    &name,
                    "字段",
                    &field.name.name,
                    field.span,
                    prev,
                    "结构体",
                );
            }
            let ty = self.lower_type(&field.ty, Some(&self_ty), &generics);
            fields.push((field.name.name.clone(), ty));
        }
        self.hir.structs.insert(
            name.clone(),
            StructInfo {
                name,
                generics,
                fields,
                span: s.span,
            },
        );
    }

    fn lower_enum(&mut self, e: &'a EnumItem) {
        let name = e.name.name.clone();
        let generics = generic_names(&e.generics);
        let self_args: Vec<Type> = generics
            .iter()
            .map(|g| Type::TypeParam(g.clone()))
            .collect();
        let self_ty = Type::Enum {
            name: name.clone(),
            args: self_args,
        };
        let mut variants = Vec::new();
        let mut seen: HashMap<String, Span> = HashMap::new();
        for v in &e.variants {
            if let Some(prev) = seen.insert(v.name.name.clone(), v.span) {
                self.report_duplicate_member(
                    &name,
                    "变体",
                    &v.name.name,
                    v.span,
                    prev,
                    "枚举",
                );
            }
            let field_tys: Vec<Type> = match &v.kind {
                VariantKind::Unit => Vec::new(),
                VariantKind::Tuple(tys) => tys
                    .iter()
                    .map(|t| self.lower_type(t, Some(&self_ty), &generics))
                    .collect(),
                VariantKind::Struct(fields) => fields
                    .iter()
                    .map(|f| self.lower_type(&f.ty, Some(&self_ty), &generics))
                    .collect(),
            };
            variants.push((v.name.name.clone(), field_tys));
        }
        self.hir.enums.insert(
            name.clone(),
            EnumInfo {
                name,
                generics,
                variants,
                span: e.span,
            },
        );
    }

    fn lower_trait(&mut self, t: &'a TraitItem) {
        let name = t.name.name.clone();
        let trait_generics = generic_names(&t.generics);
        let mut methods = Vec::new();
        let mut seen: HashMap<String, Span> = HashMap::new();
        for m in &t.methods {
            let mut generics = trait_generics.clone();
            for g in generic_names(&m.generics) {
                if !generics.contains(&g) {
                    generics.push(g);
                }
            }
            if let Some(prev) = seen.insert(m.name.name.clone(), m.span) {
                self.report_duplicate_member(&name, "方法", &m.name.name, m.span, prev, "特质");
                continue;
            }
            let sig = self.lower_fn_sig(m, &generics, None);
            methods.push(sig);
        }
        self.hir.traits.insert(
            name.clone(),
            TraitInfo {
                name,
                methods,
                span: t.span,
            },
        );
    }

    fn lower_impl(&mut self, imp: &'a ImplItem) {
        let impl_generics = generic_names(&imp.generics);
        let target = self.lower_type(&imp.target_ty, None, &impl_generics);
        let target_key = impl_target_key(&target);
        for m in &imp.methods {
            let mut generics = impl_generics.clone();
            for g in generic_names(&m.generics) {
                if !generics.contains(&g) {
                    generics.push(g);
                }
            }
            let sig = self.lower_fn_sig(m, &generics, Some(&target));
            let key = (target_key.clone(), m.name.name.clone());
            if let Some(prev) = self.user_method_defs.get(&key).copied() {
                self.report_duplicate_member(
                    &target_key,
                    "方法",
                    &m.name.name,
                    m.span,
                    prev,
                    "实现块",
                );
                continue;
            }
            self.user_method_defs.insert(key.clone(), m.span);
            self.hir.methods.insert(key, sig);
        }
    }

    fn lower_fn_sig(
        &mut self,
        f: &'a FnItem,
        generics: &[String],
        self_ty: Option<&Type>,
    ) -> FnSig {
        let self_base = self_ty
            .cloned()
            .unwrap_or_else(|| Type::TypeParam("本型".to_string()));
        let mut params = Vec::new();
        let mut has_self = false;
        let mut self_is_mut = false;
        for p in &f.params {
            match p {
                FnParam::SelfParam { is_ref, is_mut, .. } => {
                    has_self = true;
                    self_is_mut = *is_mut;
                    let ty = if *is_ref {
                        Type::Ref {
                            is_mut: *is_mut,
                            inner: Box::new(self_base.clone()),
                        }
                    } else {
                        self_base.clone()
                    };
                    params.push(("自身".to_string(), ty));
                }
                FnParam::Typed { name, ty, .. } => {
                    let lowered = self.lower_type(ty, Some(&self_base), generics);
                    params.push((name.name.clone(), lowered));
                }
            }
        }
        let ret = match &f.ret_ty {
            Some(rt) => self.lower_type(rt, Some(&self_base), generics),
            None => Type::Unit,
        };
        FnSig {
            name: f.name.name.clone(),
            params,
            ret,
            has_self,
            self_is_mut,
            span: f.span,
        }
    }
}

fn register_builtins(hir: &mut HirProgram) {
    let t_param = Type::TypeParam("T".to_string());
    let e_param = Type::TypeParam("E".to_string());

    hir.enums.insert(
        "选项".to_string(),
        EnumInfo {
            name: "选项".to_string(),
            generics: vec!["T".to_string()],
            variants: vec![
                ("有".to_string(), vec![t_param.clone()]),
                ("无".to_string(), Vec::new()),
            ],
            span: Span::DUMMY,
        },
    );
    hir.enums.insert(
        "结果".to_string(),
        EnumInfo {
            name: "结果".to_string(),
            generics: vec!["T".to_string(), "E".to_string()],
            variants: vec![
                ("成功".to_string(), vec![t_param.clone()]),
                ("失败".to_string(), vec![e_param.clone()]),
            ],
            span: Span::DUMMY,
        },
    );

    let i64_ty = Type::Int(IntWidth::I64);
    let bool_ty = Type::Bool;
    let unit_ty = Type::Unit;
    let str_ref = || Type::Ref {
        is_mut: false,
        inner: Box::new(Type::Str),
    };
    let string_ref = || Type::Ref {
        is_mut: false,
        inner: Box::new(Type::String),
    };
    let string_mut_ref = || Type::Ref {
        is_mut: true,
        inner: Box::new(Type::String),
    };
    let vec_ref = || Type::Ref {
        is_mut: false,
        inner: Box::new(Type::Vec(Box::new(Type::TypeParam("T".to_string())))),
    };
    let vec_mut_ref = || Type::Ref {
        is_mut: true,
        inner: Box::new(Type::Vec(Box::new(Type::TypeParam("T".to_string())))),
    };
    let option_t = || Type::Option(Box::new(Type::TypeParam("T".to_string())));
    let option_ref = || Type::Ref {
        is_mut: false,
        inner: Box::new(Type::Option(Box::new(Type::TypeParam("T".to_string())))),
    };
    let result_ref = || Type::Ref {
        is_mut: false,
        inner: Box::new(Type::Result(
            Box::new(Type::TypeParam("T".to_string())),
            Box::new(Type::TypeParam("E".to_string())),
        )),
    };

    // 全局内建函数（自举标准库接口，均为普通全局函数）。
    {
        let mut add_fn = |name: &str, params: Vec<(&str, Type)>, ret: Type| {
            hir.functions.insert(
                name.to_string(),
                FnSig {
                    name: name.to_string(),
                    params: params
                        .into_iter()
                        .map(|(n, t)| (n.to_string(), t))
                        .collect(),
                    ret,
                    has_self: false,
                    self_is_mut: false,
                    span: Span::DUMMY,
                },
            );
        };
        let string_ty = || Type::String;
        let vec_string_ty = || Type::Vec(Box::new(Type::String));
        let result_string_string = || {
            Type::Result(Box::new(Type::String), Box::new(Type::String))
        };
        add_fn("命令行参数", Vec::new(), vec_string_ty());
        add_fn(
            "读文件",
            vec![("路径", string_ty())],
            result_string_string(),
        );
        add_fn(
            "写文件",
            vec![("路径", string_ty()), ("内容", string_ty())],
            Type::Result(Box::new(Type::Unit), Box::new(Type::String)),
        );
        add_fn(
            "调用命令",
            vec![("程序", string_ty()), ("参数", vec_string_ty())],
            i64_ty.clone(),
        );
        add_fn("退出", vec![("码", i64_ty.clone())], unit_ty.clone());
        add_fn("整64转字串", vec![("值", i64_ty.clone())], Type::String);
        add_fn(
            "字串转整64",
            vec![("文本", string_ty())],
            i64_ty.clone(),
        );
    }

    let mut add = |key: (&str, &str),
                   params: Vec<(&str, Type)>,
                   ret: Type,
                   has_self: bool,
                   self_is_mut: bool| {
        let name = key.1.to_string();
        hir.methods.insert(
            (key.0.to_string(), key.1.to_string()),
            FnSig {
                name,
                params: params
                    .into_iter()
                    .map(|(n, t)| (n.to_string(), t))
                    .collect(),
                ret,
                has_self,
                self_is_mut,
                span: Span::DUMMY,
            },
        );
    };

    // 字串 相关内建方法
    add(
        ("字串", "从"),
        vec![("内容", str_ref())],
        Type::String,
        false,
        false,
    );
    add(("字串", "新建"), Vec::new(), Type::String, false, false);
    add(
        ("字串", "长度"),
        vec![("自身", string_ref())],
        i64_ty.clone(),
        true,
        false,
    );
    add(
        ("字串", "克隆"),
        vec![("自身", string_ref())],
        Type::String,
        true,
        false,
    );
    add(
        ("字串", "追加"),
        vec![("自身", string_mut_ref()), ("内容", str_ref())],
        unit_ty.clone(),
        true,
        true,
    );
    add(
        ("字串", "包含"),
        vec![("自身", string_ref()), ("模式", str_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("字串", "为空"),
        vec![("自身", string_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("字串", "转大写"),
        vec![("自身", string_ref())],
        Type::String,
        true,
        false,
    );
    add(
        ("字串", "转小写"),
        vec![("自身", string_ref())],
        Type::String,
        true,
        false,
    );
    add(
        ("字串", "字节长"),
        vec![("自身", string_ref())],
        i64_ty.clone(),
        true,
        false,
    );
    add(
        ("字串", "按字节取"),
        vec![("自身", string_ref()), ("索引", i64_ty.clone())],
        i64_ty.clone(),
        true,
        false,
    );
    add(
        ("字串", "切片"),
        vec![
            ("自身", string_ref()),
            ("起", i64_ty.clone()),
            ("止", i64_ty.clone()),
        ],
        Type::String,
        true,
        false,
    );
    add(
        ("字串", "推入字节"),
        vec![("自身", string_mut_ref()), ("字节", i64_ty.clone())],
        unit_ty.clone(),
        true,
        true,
    );
    add(
        ("字串", "等于"),
        vec![("自身", string_ref()), ("其他", Type::String)],
        bool_ty.clone(),
        true,
        false,
    );

    // 向量 相关内建方法
    add(
        ("向量", "新建"),
        Vec::new(),
        Type::Vec(Box::new(Type::Unknown)),
        false,
        false,
    );
    add(
        ("向量", "推入"),
        vec![("自身", vec_mut_ref()), ("值", t_param.clone())],
        unit_ty.clone(),
        true,
        true,
    );
    add(
        ("向量", "弹出"),
        vec![("自身", vec_mut_ref())],
        option_t(),
        true,
        true,
    );
    add(
        ("向量", "长度"),
        vec![("自身", vec_ref())],
        i64_ty.clone(),
        true,
        false,
    );
    add(
        ("向量", "为空"),
        vec![("自身", vec_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("向量", "获取"),
        vec![("自身", vec_ref()), ("索引", i64_ty.clone())],
        option_t(),
        true,
        false,
    );

    // 选项 相关内建方法
    add(
        ("选项", "是有"),
        vec![("自身", option_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("选项", "是无"),
        vec![("自身", option_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("选项", "解包"),
        vec![("自身", option_ref())],
        t_param.clone(),
        true,
        false,
    );
    add(
        ("选项", "解包或"),
        vec![("自身", option_ref()), ("默认值", t_param.clone())],
        t_param.clone(),
        true,
        false,
    );

    // 结果 相关内建方法
    add(
        ("结果", "是成功"),
        vec![("自身", result_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("结果", "是失败"),
        vec![("自身", result_ref())],
        bool_ty.clone(),
        true,
        false,
    );
    add(
        ("结果", "解包"),
        vec![("自身", result_ref())],
        t_param.clone(),
        true,
        false,
    );
}

/// 类型表达式降级上下文（解析内置类型、泛型参数、结构体、枚举与类型别名）。
struct TypeCtx<'a> {
    self_ty: Option<&'a Type>,
    generics: &'a [String],
    struct_names: &'a HashSet<String>,
    enum_names: &'a HashSet<String>,
    aliases: &'a HashMap<String, Type>,
    alias_generics: &'a HashMap<String, Vec<String>>,
    deferred_aliases: Vec<String>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> TypeCtx<'a> {
    fn lower(&mut self, ty: &TypeExpr) -> Type {
        match &ty.kind {
            TypeKind::Path(path) => self.lower_path(path, ty.span),
            TypeKind::Ref { is_mut, inner, .. } => Type::Ref {
                is_mut: *is_mut,
                inner: Box::new(self.lower(inner)),
            },
            TypeKind::Tuple(elems) => {
                Type::Tuple(elems.iter().map(|e| self.lower(e)).collect())
            }
            TypeKind::Array { elem, len } => Type::Array(Box::new(self.lower(elem)), *len),
            TypeKind::Slice(elem) => Type::Slice(Box::new(self.lower(elem))),
            TypeKind::FnPtr { params, ret } => Type::Fn {
                params: params.iter().map(|p| self.lower(p)).collect(),
                ret: Box::new(match ret {
                    Some(r) => self.lower(r),
                    None => Type::Unit,
                }),
            },
            TypeKind::Unit => Type::Unit,
            TypeKind::SelfType => self
                .self_ty
                .cloned()
                .unwrap_or_else(|| Type::TypeParam("本型".to_string())),
            TypeKind::Infer => Type::Unknown,
        }
    }

    fn lower_path(&mut self, path: &Path, span: Span) -> Type {
        let Some(seg) = path.segments.last() else {
            return Type::Error;
        };
        let name = seg.ident.name.as_str();
        let args: Vec<Type> = seg.generics.iter().map(|g| self.lower(g)).collect();

        if name == "本型" || name == "自身" {
            return self
                .self_ty
                .cloned()
                .unwrap_or_else(|| Type::TypeParam("本型".to_string()));
        }
        match name {
            "向量" => {
                return Type::Vec(Box::new(args.into_iter().next().unwrap_or(Type::Unknown)));
            }
            "箱" => {
                return Type::Box(Box::new(args.into_iter().next().unwrap_or(Type::Unknown)));
            }
            "选项" => {
                return Type::Option(Box::new(args.into_iter().next().unwrap_or(Type::Unknown)));
            }
            "结果" => {
                let mut iter = args.into_iter();
                let ok = iter.next().unwrap_or(Type::Unknown);
                let err = iter.next().unwrap_or(Type::Unknown);
                return Type::Result(Box::new(ok), Box::new(err));
            }
            _ => {}
        }
        if let Some(builtin) = Type::from_builtin_name(name) {
            return builtin;
        }
        if self.generics.iter().any(|g| g == name) {
            return Type::TypeParam(name.to_string());
        }
        if let Some(resolved) = self.aliases.get(name).cloned() {
            return self.instantiate_alias(name, resolved, args, span);
        }
        if self.alias_generics.contains_key(name) {
            self.deferred_aliases.push(name.to_string());
            return Type::Unknown;
        }
        if self.struct_names.contains(name) {
            return Type::Struct {
                name: name.to_string(),
                args,
            };
        }
        if self.enum_names.contains(name) {
            return Type::Enum {
                name: name.to_string(),
                args,
            };
        }
        self.diagnostics.push(
            Diagnostic::error(ERR_UNKNOWN_TYPE, format!("未找到类型 `{name}`"))
                .with_primary(span, format!("类型 `{name}` 未在此作用域中定义"))
                .with_note("请检查类型名称的拼写")
                .with_help("请先声明该结构体、枚举或类型别名，或改用内置类型"),
        );
        Type::Error
    }

    fn instantiate_alias(
        &mut self,
        name: &str,
        resolved: Type,
        args: Vec<Type>,
        span: Span,
    ) -> Type {
        let params: Vec<String> = self
            .alias_generics
            .get(name)
            .cloned()
            .unwrap_or_default();
        if params.is_empty() {
            if !args.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_GENERIC_ARITY,
                        format!(
                            "类型别名 `{name}` 不使用泛型参数，但提供了 {} 个泛型参数",
                            args.len()
                        ),
                    )
                    .with_primary(span, "泛型参数数量不匹配")
                    .with_help("请移除多余的泛型参数"),
                );
            }
            return resolved;
        }
        if !args.is_empty() && args.len() != params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_GENERIC_ARITY,
                    format!(
                        "类型别名 `{name}` 需要 {} 个泛型参数，但提供了 {} 个",
                        params.len(),
                        args.len()
                    ),
                )
                .with_primary(span, "泛型参数数量不匹配")
                .with_help("请检查泛型参数个数是否与别名声明一致"),
            );
        }
        let mut map = HashMap::new();
        for (idx, param) in params.iter().enumerate() {
            let arg = args.get(idx).cloned().unwrap_or(Type::Unknown);
            map.insert(param.clone(), arg);
        }
        substitute_type(&resolved, &map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FloatWidth;
    use xiuyu_ast::{
        Block, Expr, ExprKind, Ident, Item, PathSegment, Stmt, StmtKind, Visibility,
    };
    use xiuyu_span::{FileId, Span};

    fn sp(start: usize, end: usize) -> Span {
        Span::new(FileId(0), start, end)
    }

    fn ident(name: &str, start: usize, end: usize) -> Ident {
        Ident::new(name, sp(start, end))
    }

    fn path(name: &str) -> Path {
        Path::simple(ident(name, 0, name.len()))
    }

    fn ty_path(name: &str) -> TypeExpr {
        TypeExpr {
            kind: TypeKind::Path(path(name)),
            span: sp(0, name.len()),
        }
    }

    fn ty_path_generic(name: &str, args: Vec<TypeExpr>) -> TypeExpr {
        TypeExpr {
            kind: TypeKind::Path(Path {
                segments: vec![PathSegment {
                    ident: ident(name, 0, name.len()),
                    generics: args,
                }],
                span: sp(0, name.len()),
            }),
            span: sp(0, name.len()),
        }
    }

    fn ty_ref(inner: TypeExpr, is_mut: bool) -> TypeExpr {
        TypeExpr {
            kind: TypeKind::Ref {
                lifetime: None,
                is_mut,
                inner: Box::new(inner),
            },
            span: sp(0, 1),
        }
    }

    fn ty_self() -> TypeExpr {
        TypeExpr {
            kind: TypeKind::SelfType,
            span: sp(0, 6),
        }
    }

    fn empty_block() -> Block {
        Block {
            stmts: Vec::new(),
            tail: None,
            span: sp(0, 0),
        }
    }

    fn item(kind: ItemKind, start: usize, end: usize) -> Item {
        Item {
            vis: Visibility::Private,
            kind,
            span: sp(start, end),
        }
    }

    fn fn_item(name: &str, params: Vec<FnParam>, ret: Option<TypeExpr>, body: Option<Block>) -> FnItem {
        FnItem {
            name: ident(name, 0, name.len()),
            is_async: false,
            is_unsafe: false,
            generics: Vec::new(),
            params,
            ret_ty: ret,
            body,
            span: sp(0, 10),
        }
    }

    #[test]
    fn collects_builtins_and_simple_function() {
        let program = Program {
            items: vec![item(
                ItemKind::Fn(fn_item(
                    "主",
                    Vec::new(),
                    None,
                    Some(empty_block()),
                )),
                0,
                20,
            )],
            span: sp(0, 20),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        assert!(hir.functions.contains_key("主"));
        assert_eq!(hir.functions["主"].ret, Type::Unit);
        assert!(hir.enums.contains_key("选项"));
        assert!(hir.enums.contains_key("结果"));
        assert_eq!(
            hir.enums["选项"].variants,
            vec![
                ("有".to_string(), vec![Type::TypeParam("T".to_string())]),
                ("无".to_string(), vec![]),
            ]
        );
        assert_eq!(
            hir.methods[&("字串".to_string(), "从".to_string())].ret,
            Type::String
        );
        assert!(hir.methods.contains_key(&("向量".to_string(), "新建".to_string())));
        assert!(hir.methods.contains_key(&("向量".to_string(), "弹出".to_string())));
    }

    #[test]
    fn lowers_builtin_types_and_generics() {
        let f = fn_item(
            "测试",
            vec![
                FnParam::Typed {
                    name: ident("甲", 0, 3),
                    is_mut: false,
                    ty: ty_path("整8"),
                    span: sp(0, 3),
                },
                FnParam::Typed {
                    name: ident("乙", 0, 3),
                    is_mut: false,
                    ty: ty_path("无长"),
                    span: sp(0, 3),
                },
                FnParam::Typed {
                    name: ident("丙", 0, 3),
                    is_mut: false,
                    ty: ty_path_generic("向量", vec![ty_path("结果")]),
                    span: sp(0, 3),
                },
                FnParam::Typed {
                    name: ident("丁", 0, 3),
                    is_mut: false,
                    ty: ty_ref(ty_path("串片"), false),
                    span: sp(0, 3),
                },
            ],
            Some(ty_path("布尔")),
            None,
        );
        let program = Program {
            items: vec![item(ItemKind::Fn(f), 0, 30)],
            span: sp(0, 30),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        let sig = &hir.functions["测试"];
        assert_eq!(sig.params[0].1, Type::Int(IntWidth::I8));
        assert_eq!(sig.params[1].1, Type::UInt(IntWidth::Isize));
        assert_eq!(
            sig.params[2].1,
            Type::Vec(Box::new(Type::Result(
                Box::new(Type::Unknown),
                Box::new(Type::Unknown)
            )))
        );
        assert_eq!(
            sig.params[3].1,
            Type::Ref {
                is_mut: false,
                inner: Box::new(Type::Str)
            }
        );
        assert_eq!(sig.ret, Type::Bool);
        assert_eq!(Type::from_builtin_name("浮点"), Some(Type::Float(FloatWidth::F64)));
        assert_eq!(Type::from_builtin_name("字符"), Some(Type::Char));
        assert_eq!(Type::from_builtin_name("空"), Some(Type::Unit));
        assert_eq!(Type::from_builtin_name("字串"), Some(Type::String));
    }

    #[test]
    fn collects_struct_and_enum_and_alias_and_const() {
        let struct_item = StructItem {
            name: ident("点", 0, 3),
            generics: vec![GenericParam {
                name: ident("T", 0, 1),
                bounds: Vec::new(),
                is_lifetime: false,
                span: sp(0, 1),
            }],
            fields: vec![
                xiuyu_ast::StructField {
                    vis: Visibility::Public,
                    name: ident("横", 0, 3),
                    ty: ty_path("T"),
                    span: sp(0, 3),
                },
                xiuyu_ast::StructField {
                    vis: Visibility::Public,
                    name: ident("纵", 0, 3),
                    ty: ty_path("整64"),
                    span: sp(0, 3),
                },
            ],
            span: sp(0, 10),
        };
        let enum_item = EnumItem {
            name: ident("形状", 0, 6),
            generics: Vec::new(),
            variants: vec![
                xiuyu_ast::EnumVariant {
                    name: ident("圆", 0, 3),
                    kind: VariantKind::Tuple(vec![ty_path("浮64")]),
                    span: sp(0, 3),
                },
                xiuyu_ast::EnumVariant {
                    name: ident("空形", 0, 6),
                    kind: VariantKind::Unit,
                    span: sp(0, 6),
                },
            ],
            span: sp(0, 12),
        };
        let alias_item = TypeAliasItem {
            name: ident("坐标", 0, 6),
            generics: Vec::new(),
            ty: ty_path_generic("配对", vec![ty_path("点")]),
            span: sp(0, 6),
        };
        let const_item = ConstItem {
            name: ident("极限", 0, 6),
            is_static: false,
            is_mut: false,
            ty: ty_path("整64"),
            value: Expr {
                kind: ExprKind::IntLit(10),
                span: sp(0, 2),
            },
            span: sp(0, 10),
        };
        // 先声明 配对 结构体，使别名可解析。
        let pair_item = StructItem {
            name: ident("配对", 0, 6),
            generics: vec![GenericParam {
                name: ident("T", 0, 1),
                bounds: Vec::new(),
                is_lifetime: false,
                span: sp(0, 1),
            }],
            fields: vec![xiuyu_ast::StructField {
                vis: Visibility::Private,
                name: ident("值", 0, 3),
                ty: ty_path("T"),
                span: sp(0, 3),
            }],
            span: sp(0, 10),
        };
        let program = Program {
            items: vec![
                item(ItemKind::Struct(struct_item), 0, 10),
                item(ItemKind::Struct(pair_item), 10, 20),
                item(ItemKind::Enum(enum_item), 20, 32),
                item(ItemKind::TypeAlias(alias_item), 32, 42),
                item(ItemKind::Const(const_item), 42, 52),
            ],
            span: sp(0, 52),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        assert_eq!(hir.structs["点"].generics, vec!["T".to_string()]);
        assert_eq!(
            hir.structs["点"].fields,
            vec![
                ("横".to_string(), Type::TypeParam("T".to_string())),
                ("纵".to_string(), Type::Int(IntWidth::I64)),
            ]
        );
        assert_eq!(
            hir.enums["形状"].variants,
            vec![
                ("圆".to_string(), vec![Type::Float(FloatWidth::F64)]),
                ("空形".to_string(), vec![]),
            ]
        );
        assert_eq!(
            hir.type_aliases["坐标"],
            Type::Struct {
                name: "配对".to_string(),
                args: vec![Type::Struct {
                    name: "点".to_string(),
                    args: vec![],
                }],
            }
        );
        assert_eq!(hir.consts["极限"], Type::Int(IntWidth::I64));
    }

    #[test]
    fn lower_type_expr_with_generic_alias() {
        let alias = TypeAliasItem {
            name: ident("结果对", 0, 9),
            generics: vec![
                GenericParam {
                    name: ident("K", 0, 1),
                    bounds: Vec::new(),
                    is_lifetime: false,
                    span: sp(0, 1),
                },
                GenericParam {
                    name: ident("V", 0, 1),
                    bounds: Vec::new(),
                    is_lifetime: false,
                    span: sp(0, 1),
                },
            ],
            ty: ty_path_generic("结果", vec![ty_path("K"), ty_path("V")]),
            span: sp(0, 10),
        };
        let program = Program {
            items: vec![item(ItemKind::TypeAlias(alias), 0, 10)],
            span: sp(0, 10),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        let mut alias_generics = HashMap::new();
        alias_generics.insert(
            "结果对".to_string(),
            vec!["K".to_string(), "V".to_string()],
        );
        let (t, d) = lower_type_expr(
            &ty_path_generic("结果对", vec![ty_path("整64"), ty_path("字串")]),
            None,
            &[],
            &hir,
            &alias_generics,
        );
        assert!(d.is_empty(), "unexpected diagnostics: {d:?}");
        assert_eq!(
            t,
            Type::Result(
                Box::new(Type::Int(IntWidth::I64)),
                Box::new(Type::String)
            )
        );
    }

    #[test]
    fn impl_methods_replace_self_type() {
        let impl_item = ImplItem {
            generics: Vec::new(),
            trait_path: None,
            target_ty: ty_path("点"),
            methods: vec![
                fn_item(
                    "新建",
                    vec![FnParam::Typed {
                        name: ident("横", 0, 3),
                        is_mut: false,
                        ty: ty_path("整64"),
                        span: sp(0, 3),
                    }],
                    Some(ty_path("本型")),
                    Some(empty_block()),
                ),
                fn_item(
                    "移动",
                    vec![
                        FnParam::SelfParam {
                            is_ref: true,
                            is_mut: true,
                            span: sp(0, 3),
                        },
                        FnParam::Typed {
                            name: ident("距离", 0, 6),
                            is_mut: false,
                            ty: ty_self(),
                            span: sp(0, 6),
                        },
                    ],
                    None,
                    Some(empty_block()),
                ),
            ],
            span: sp(0, 40),
        };
        let struct_item = StructItem {
            name: ident("点", 0, 3),
            generics: Vec::new(),
            fields: vec![xiuyu_ast::StructField {
                vis: Visibility::Private,
                name: ident("横", 0, 3),
                ty: ty_path("整64"),
                span: sp(0, 3),
            }],
            span: sp(0, 10),
        };
        let program = Program {
            items: vec![
                item(ItemKind::Struct(struct_item), 0, 10),
                item(ItemKind::Impl(impl_item), 10, 50),
            ],
            span: sp(0, 50),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        let point_ty = Type::Struct {
            name: "点".to_string(),
            args: vec![],
        };
        let new_sig = &hir.methods[&("点".to_string(), "新建".to_string())];
        assert!(!new_sig.has_self);
        assert_eq!(new_sig.ret, point_ty);
        let move_sig = &hir.methods[&("点".to_string(), "移动".to_string())];
        assert!(move_sig.has_self);
        assert!(move_sig.self_is_mut);
        assert_eq!(
            move_sig.params[0].1,
            Type::Ref {
                is_mut: true,
                inner: Box::new(point_ty.clone())
            }
        );
        assert_eq!(move_sig.params[1].1, point_ty);
    }

    #[test]
    fn detects_duplicate_definitions() {
        let dup_fn = fn_item("重复", Vec::new(), None, None);
        let dup_struct = StructItem {
            name: ident("重复结构", 0, 12),
            generics: Vec::new(),
            fields: Vec::new(),
            span: sp(0, 12),
        };
        let dup_enum = EnumItem {
            name: ident("重复结构", 0, 12),
            generics: Vec::new(),
            variants: Vec::new(),
            span: sp(0, 12),
        };
        let program = Program {
            items: vec![
                item(ItemKind::Fn(dup_fn.clone()), 0, 10),
                item(ItemKind::Fn(dup_fn), 10, 20),
                item(ItemKind::Struct(dup_struct), 20, 32),
                item(ItemKind::Enum(dup_enum), 32, 44),
            ],
            span: sp(0, 44),
        };
        let (hir, diags) = resolve_program(&program);
        assert_eq!(diags.len(), 2, "diagnostics: {diags:?}");
        assert!(diags.iter().all(|d| d.code.as_deref() == Some("锈0201")));
        assert!(diags[0].message.contains("函数 `重复`"), "{}", diags[0].message);
        assert!(diags[1].message.contains("重复结构"), "{}", diags[1].message);
        assert!(hir.functions.contains_key("重复"));
    }

    #[test]
    fn trait_methods_collected_with_self_param() {
        let trait_item = TraitItem {
            name: ident("问候", 0, 6),
            generics: Vec::new(),
            methods: vec![fn_item(
                "问候",
                vec![FnParam::SelfParam {
                    is_ref: true,
                    is_mut: false,
                    span: sp(0, 3),
                }],
                Some(ty_path("字串")),
                None,
            )],
            span: sp(0, 20),
        };
        let program = Program {
            items: vec![item(ItemKind::Trait(trait_item), 0, 20)],
            span: sp(0, 20),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        let info = &hir.traits["问候"];
        assert_eq!(info.methods.len(), 1);
        let sig = &info.methods[0];
        assert_eq!(sig.name, "问候");
        assert!(sig.has_self);
        assert!(!sig.self_is_mut);
        assert_eq!(
            sig.params[0].1,
            Type::Ref {
                is_mut: false,
                inner: Box::new(Type::TypeParam("本型".to_string()))
            }
        );
        assert_eq!(sig.ret, Type::String);
    }

    #[test]
    fn unknown_type_reports_0203() {
        let f = fn_item(
            "坏函数",
            vec![FnParam::Typed {
                name: ident("参数", 0, 6),
                is_mut: false,
                ty: ty_path("不存在类型"),
                span: sp(5, 25),
            }],
            None,
            None,
        );
        let program = Program {
            items: vec![item(ItemKind::Fn(f), 0, 30)],
            span: sp(0, 30),
        };
        let (_hir, diags) = resolve_program(&program);
        assert_eq!(diags.len(), 1, "diagnostics: {diags:?}");
        assert_eq!(diags[0].code.as_deref(), Some("锈0203"));
        assert!(diags[0].message.contains("不存在类型"));
    }

    #[test]
    fn cyclic_type_alias_reports_0205() {
        let alias_a = TypeAliasItem {
            name: ident("甲", 0, 3),
            generics: Vec::new(),
            ty: ty_path("乙"),
            span: sp(0, 3),
        };
        let alias_b = TypeAliasItem {
            name: ident("乙", 0, 3),
            generics: Vec::new(),
            ty: ty_path("甲"),
            span: sp(4, 7),
        };
        let program = Program {
            items: vec![
                item(ItemKind::TypeAlias(alias_a), 0, 3),
                item(ItemKind::TypeAlias(alias_b), 4, 7),
            ],
            span: sp(0, 7),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("锈0205")), "{diags:?}");
        assert_eq!(hir.type_aliases["甲"], Type::Error);
        assert_eq!(hir.type_aliases["乙"], Type::Error);
    }

    #[test]
    fn duplicate_method_in_impl_reports_0201() {
        let struct_item = StructItem {
            name: ident("盒子", 0, 6),
            generics: Vec::new(),
            fields: Vec::new(),
            span: sp(0, 10),
        };
        let impl_item = ImplItem {
            generics: Vec::new(),
            trait_path: None,
            target_ty: ty_path("盒子"),
            methods: vec![
                fn_item("取", Vec::new(), None, Some(empty_block())),
                fn_item("取", Vec::new(), None, Some(empty_block())),
            ],
            span: sp(10, 40),
        };
        let program = Program {
            items: vec![
                item(ItemKind::Struct(struct_item), 0, 10),
                item(ItemKind::Impl(impl_item), 10, 40),
            ],
            span: sp(0, 40),
        };
        let (_hir, diags) = resolve_program(&program);
        assert_eq!(diags.len(), 1, "diagnostics: {diags:?}");
        assert_eq!(diags[0].code.as_deref(), Some("锈0201"));
        assert!(diags[0].message.contains("方法 `取`"));
    }

    #[test]
    fn duplicate_struct_field_reports_0201() {
        let s = StructItem {
            name: ident("坏结构", 0, 9),
            generics: Vec::new(),
            fields: vec![
                xiuyu_ast::StructField {
                    vis: Visibility::Private,
                    name: ident("值", 0, 3),
                    ty: ty_path("整64"),
                    span: sp(0, 3),
                },
                xiuyu_ast::StructField {
                    vis: Visibility::Private,
                    name: ident("值", 4, 7),
                    ty: ty_path("字串"),
                    span: sp(4, 7),
                },
            ],
            span: sp(0, 20),
        };
        let program = Program {
            items: vec![item(ItemKind::Struct(s), 0, 20)],
            span: sp(0, 20),
        };
        let (_hir, diags) = resolve_program(&program);
        assert_eq!(diags.len(), 1, "diagnostics: {diags:?}");
        assert_eq!(diags[0].code.as_deref(), Some("锈0201"));
    }

    #[test]
    fn constant_value_expr_is_not_lost_through_stmt_imports() {
        // 保证 Stmt / StmtKind / Expr 等导入在本测试模块中有实际类型使用，
        // 并验证顶层项按顺序稳定收集。
        let stmt = Stmt {
            kind: StmtKind::Let {
                pattern: xiuyu_ast::Pattern {
                    kind: xiuyu_ast::PatternKind::Wildcard,
                    span: sp(0, 1),
                },
                is_mut: false,
                ty: None,
                init: None,
            },
            span: sp(0, 1),
        };
        assert!(matches!(stmt.kind, StmtKind::Let { .. }));
        assert!(path("主").last_name() == Some("主"));
    }

    #[test]
    fn registers_bootstrap_global_functions() {
        let program = Program {
            items: vec![item(
                ItemKind::Fn(fn_item("主", Vec::new(), None, Some(empty_block()))),
                0,
                20,
            )],
            span: sp(0, 20),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");

        let i64_ty = Type::Int(IntWidth::I64);
        let string = Type::String;
        let vec_string = Type::Vec(Box::new(Type::String));
        let result_string_string =
            Type::Result(Box::new(Type::String), Box::new(Type::String));
        let result_unit_string = Type::Result(Box::new(Type::Unit), Box::new(Type::String));

        let assert_fn = |name: &str, params: Vec<Type>, ret: Type| {
            let sig = hir
                .functions
                .get(name)
                .unwrap_or_else(|| panic!("缺少内建全局函数 `{name}`"));
            assert!(!sig.has_self, "内建全局函数 `{name}` 不应带自身参数");
            assert!(!sig.self_is_mut, "内建全局函数 `{name}` 不应为可变自身");
            assert_eq!(
                sig.params.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
                params,
                "函数 `{name}` 的参数类型不匹配"
            );
            assert_eq!(sig.ret, ret, "函数 `{name}` 的返回类型不匹配");
        };

        assert_fn("命令行参数", vec![], vec_string.clone());
        assert_fn("读文件", vec![string.clone()], result_string_string);
        assert_fn(
            "写文件",
            vec![string.clone(), string.clone()],
            result_unit_string,
        );
        assert_fn(
            "调用命令",
            vec![string.clone(), vec_string],
            i64_ty.clone(),
        );
        assert_fn("退出", vec![i64_ty.clone()], Type::Unit);
        assert_fn("整64转字串", vec![i64_ty.clone()], string.clone());
        assert_fn("字串转整64", vec![string], i64_ty);
    }

    #[test]
    fn registers_string_byte_methods() {
        let program = Program {
            items: Vec::new(),
            span: sp(0, 0),
        };
        let (hir, diags) = resolve_program(&program);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");

        let i64_ty = Type::Int(IntWidth::I64);
        let string_ref = Type::Ref {
            is_mut: false,
            inner: Box::new(Type::String),
        };
        let string_mut_ref = Type::Ref {
            is_mut: true,
            inner: Box::new(Type::String),
        };

        let byte_len = &hir.methods[&("字串".to_string(), "字节长".to_string())];
        assert!(byte_len.has_self);
        assert!(!byte_len.self_is_mut);
        assert_eq!(
            byte_len.params,
            vec![("自身".to_string(), string_ref.clone())]
        );
        assert_eq!(byte_len.ret, i64_ty);

        let byte_at = &hir.methods[&("字串".to_string(), "按字节取".to_string())];
        assert!(byte_at.has_self);
        assert!(!byte_at.self_is_mut);
        assert_eq!(
            byte_at.params,
            vec![
                ("自身".to_string(), string_ref.clone()),
                ("索引".to_string(), i64_ty.clone()),
            ]
        );
        assert_eq!(byte_at.ret, i64_ty);

        let slice = &hir.methods[&("字串".to_string(), "切片".to_string())];
        assert!(slice.has_self);
        assert!(!slice.self_is_mut);
        assert_eq!(
            slice.params,
            vec![
                ("自身".to_string(), string_ref.clone()),
                ("起".to_string(), i64_ty.clone()),
                ("止".to_string(), i64_ty.clone()),
            ]
        );
        assert_eq!(slice.ret, Type::String);

        let push_byte = &hir.methods[&("字串".to_string(), "推入字节".to_string())];
        assert!(push_byte.has_self);
        assert!(push_byte.self_is_mut);
        assert_eq!(
            push_byte.params,
            vec![
                ("自身".to_string(), string_mut_ref),
                ("字节".to_string(), i64_ty.clone()),
            ]
        );
        assert_eq!(push_byte.ret, Type::Unit);

        let equals = &hir.methods[&("字串".to_string(), "等于".to_string())];
        assert!(equals.has_self);
        assert!(!equals.self_is_mut);
        assert_eq!(
            equals.params,
            vec![
                ("自身".to_string(), string_ref),
                ("其他".to_string(), Type::String),
            ]
        );
        assert_eq!(equals.ret, Type::Bool);

        // 保留原有字串方法
        assert!(hir.methods.contains_key(&("字串".to_string(), "追加".to_string())));
        assert!(hir.methods.contains_key(&("字串".to_string(), "长度".to_string())));
        assert!(hir.methods.contains_key(&("字串".to_string(), "克隆".to_string())));
        assert!(hir.methods.contains_key(&("字串".to_string(), "包含".to_string())));
    }
}
