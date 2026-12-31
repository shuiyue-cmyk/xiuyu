//! 锈语类型检查核心实现：作用域、表达式/语句/模式检查与类型推导。

use std::collections::{HashMap, HashSet};

use xiuyu_ast::{
    BinOp, Block, ConstItem, Expr, ExprKind, FnItem, FnParam, Ident, ImplItem, Item, ItemKind,
    MatchArm, Path, Pattern, PatternKind, Program, Stmt, StmtKind, TraitItem, TypeExpr, UnaryOp,
};
use xiuyu_hir::resolve::{impl_target_key, lower_type_expr, substitute_type};
use xiuyu_hir::{FnSig, HirProgram, IntWidth, Type};
use xiuyu_span::{Diagnostic, Span};

use crate::scope::{ScopeStack, VarInfo};
use crate::type_utils::{
    binary_symbol, collect_type_params, flatten_items, format_param_list, generic_names,
    has_type_param, infer_type_params, is_compatible, is_string_like, merge_types,
    method_key_for_type, peel_autoderef, peel_refs, refine_with_expected, type_param_map_for,
    unary_symbol,
};

const ERR_DUPLICATE: &str = "锈0201";
const ERR_NOT_FOUND: &str = "锈0202";
const ERR_UNKNOWN_ENUM: &str = "锈0203";
const ERR_UNKNOWN_TRAIT: &str = "锈0204";
const ERR_MISSING_TRAIT_METHOD: &str = "锈0206";
const ERR_UNKNOWN_VARIANT: &str = "锈0208";
const ERR_UNKNOWN_FIELD: &str = "锈0209";
const ERR_UNKNOWN_MACRO: &str = "锈0210";
const ERR_ARG_COUNT: &str = "锈0061";
const ERR_NOT_CALLABLE: &str = "锈0303";
const ERR_NON_EXHAUSTIVE: &str = "锈0304";
const ERR_INVALID_ASSIGN_TARGET: &str = "锈0305";
const ERR_CONTROL_FLOW: &str = "锈0306";
const ERR_MISSING_TYPE: &str = "锈0307";
const ERR_TYPE_MISMATCH: &str = "锈0308";
const ERR_CANNOT_DEREF: &str = "锈0311";
const ERR_FIELD_ACCESS: &str = "锈0312";
const ERR_TUPLE_INDEX: &str = "锈0313";
const ERR_INDEX: &str = "锈0314";
const ERR_MISSING_FIELD: &str = "锈0315";
const ERR_NOT_ITERABLE: &str = "锈0316";
const ERR_BAD_CAST: &str = "锈0317";
const ERR_UNSUPPORTED_OP: &str = "锈0369";
const ERR_NO_METHOD: &str = "锈0599";

struct LoopCtx {
    is_loop_expr: bool,
    has_break: bool,
    break_ty: Option<Type>,
}

/// 锈语类型检查器。
pub struct TypeChecker<'a> {
    pub hir: &'a HirProgram,
    pub alias_generics: HashMap<String, Vec<String>>,
    pub diagnostics: Vec<Diagnostic>,
    pub expr_types: HashMap<(usize, usize), Type>,
    pub var_types: HashMap<(String, String), (Type, bool)>,

    scopes: ScopeStack,
    fn_name: String,
    current_generics: Vec<String>,
    current_self_ty: Option<Type>,
    ret_ty: Type,
    in_function: bool,
    loop_stack: Vec<LoopCtx>,
}

impl<'a> TypeChecker<'a> {
    pub fn new(
        hir: &'a HirProgram,
        diagnostics: Vec<Diagnostic>,
        alias_generics: HashMap<String, Vec<String>>,
    ) -> Self {
        Self {
            hir,
            alias_generics,
            diagnostics,
            expr_types: HashMap::new(),
            var_types: HashMap::new(),
            scopes: ScopeStack::new(),
            fn_name: String::new(),
            current_generics: Vec::new(),
            current_self_ty: None,
            ret_ty: Type::Unit,
            in_function: false,
            loop_stack: Vec::new(),
        }
    }

    /// 检查整个程序（在名称解析完成之后调用）。
    pub fn run(&mut self, program: &'a Program) {
        let items = flatten_items(&program.items);
        self.check_trait_impls(&items);
        for item in &items {
            match &item.kind {
                ItemKind::Fn(f) => self.check_top_fn(f),
                ItemKind::Impl(imp) => self.check_impl_ast(imp),
                ItemKind::Const(c) => self.check_const(c),
                ItemKind::Trait(t) => self.check_trait_defaults(t),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------
    // 顶层项检查
    // ------------------------------------------------------------------

    fn check_trait_impls(&mut self, items: &[&Item]) {
        let mut default_methods: HashMap<String, HashSet<String>> = HashMap::new();
        for item in items {
            if let ItemKind::Trait(t) = &item.kind {
                let entry = default_methods.entry(t.name.name.clone()).or_default();
                for m in &t.methods {
                    if m.body.is_some() {
                        entry.insert(m.name.name.clone());
                    }
                }
            }
        }
        for item in items {
            let ItemKind::Impl(imp) = &item.kind else {
                continue;
            };
            let Some(trait_path) = &imp.trait_path else {
                continue;
            };
            let trait_name = trait_path.last_name().unwrap_or("").to_string();
            let Some(trait_info) = self.hir.traits.get(&trait_name).cloned() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_UNKNOWN_TRAIT,
                        format!("未找到特质 `{trait_name}`"),
                    )
                    .with_primary(trait_path.span, format!("特质 `{trait_name}` 未定义"))
                    .with_note("特质必须先定义，才能在 `实现 特质 为 类型` 中使用")
                    .with_help("请检查特质名称拼写，或先声明该特质"),
                );
                continue;
            };
            let impl_generics = generic_names(&imp.generics);
            let (target, diags) = lower_type_expr(
                &imp.target_ty,
                None,
                &impl_generics,
                self.hir,
                &self.alias_generics,
            );
            self.diagnostics.extend(diags);
            let target_key = impl_target_key(&target);
            let defaults = default_methods.get(&trait_name);
            for sig in &trait_info.methods {
                if defaults.is_some_and(|set| set.contains(&sig.name)) {
                    continue;
                }
                if !imp.methods.iter().any(|m| m.name.name == sig.name) {
                    let params_desc = format_param_list(&sig.params);
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_MISSING_TRAIT_METHOD,
                            format!(
                                "类型 `{target_key}` 没有实现特质 `{trait_name}` 的必需方法 `{}`",
                                sig.name
                            ),
                        )
                        .with_primary(
                            imp.span,
                            format!(
                                "`实现 {trait_name} 为 {target_key}` 缺少方法 `{}`",
                                sig.name
                            ),
                        )
                        .with_note(format!(
                            "特质 `{trait_name}` 要求方法 `{}` 的签名为：({params_desc}) -> {}",
                            sig.name, sig.ret
                        ))
                        .with_help(format!(
                            "请在`实现`块中添加方法 `函数 {}(...)` 的实现",
                            sig.name
                        )),
                    );
                }
            }
        }
    }

    fn check_top_fn(&mut self, f: &FnItem) {
        let Some(body) = &f.body else {
            return;
        };
        let generics = generic_names(&f.generics);
        self.reset_fn_context(f.name.name.clone(), generics, None, true);
        let sig = self.hir.functions.get(&f.name.name).cloned();
        let sig = match sig {
            Some(s) => s,
            None => self.lower_sig_from_ast(f),
        };
        self.ret_ty = sig.ret.clone();
        self.scopes = ScopeStack::new();
        self.bind_params(f, &sig);
        let ret_ty = self.ret_ty.clone();
        let body_ty = self.check_block(body, Some(&ret_ty));
        if !is_compatible(&ret_ty, &body_ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_TYPE_MISMATCH,
                    format!("函数 `{}` 的返回类型不匹配：期望 `{ret_ty}`，实际找到 `{body_ty}`", f.name.name),
                )
                .with_primary(
                    body.span,
                    format!("函数体返回 `{body_ty}`，但函数声明返回 `{ret_ty}`"),
                )
                .with_note(format!("函数 `{}` 声明的返回类型为 `{ret_ty}`", f.name.name))
                .with_help("请添加 `返回 ...;` 返回正确类型的值，或调整函数的返回类型"),
            );
        }
        self.scopes.pop();
    }

    fn check_impl_ast(&mut self, imp: &ImplItem) {
        let impl_generics = generic_names(&imp.generics);
        let (target, diags) = lower_type_expr(
            &imp.target_ty,
            None,
            &impl_generics,
            self.hir,
            &self.alias_generics,
        );
        self.diagnostics.extend(diags);
        let target_key = impl_target_key(&target);
        for m in &imp.methods {
            let Some(body) = &m.body else {
                continue;
            };
            let mut generics = impl_generics.clone();
            for g in generic_names(&m.generics) {
                if !generics.contains(&g) {
                    generics.push(g);
                }
            }
            self.reset_fn_context(m.name.name.clone(), generics, Some(target.clone()), true);
            let sig = self
                .hir
                .methods
                .get(&(target_key.clone(), m.name.name.clone()))
                .cloned()
                .unwrap_or_else(|| self.lower_sig_from_ast(m));
            self.ret_ty = sig.ret.clone();
            self.scopes = ScopeStack::new();
            self.bind_params(m, &sig);
            let ret_ty = self.ret_ty.clone();
            let body_ty = self.check_block(body, Some(&ret_ty));
            if !is_compatible(&ret_ty, &body_ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_TYPE_MISMATCH,
                        format!(
                            "方法 `{}` 的返回类型不匹配：期望 `{ret_ty}`，实际找到 `{body_ty}`",
                            m.name.name
                        ),
                    )
                    .with_primary(
                        body.span,
                        format!("方法体返回 `{body_ty}`，但方法声明返回 `{ret_ty}`"),
                    )
                    .with_note(format!("方法 `{}` 声明的返回类型为 `{ret_ty}`", m.name.name))
                    .with_help("请添加 `返回 ...;` 返回正确类型的值，或调整方法签名"),
                );
            }
            self.scopes.pop();
        }
    }

    fn check_trait_defaults(&mut self, t: &TraitItem) {
        let trait_generics = generic_names(&t.generics);
        for m in &t.methods {
            let Some(body) = &m.body else {
                continue;
            };
            let mut generics = trait_generics.clone();
            for g in generic_names(&m.generics) {
                if !generics.contains(&g) {
                    generics.push(g);
                }
            }
            self.reset_fn_context(m.name.name.clone(), generics, None, true);
            let sig = self.lower_sig_from_ast(m);
            self.ret_ty = sig.ret.clone();
            self.scopes = ScopeStack::new();
            self.bind_params(m, &sig);
            let ret_ty = self.ret_ty.clone();
            let body_ty = self.check_block(body, Some(&ret_ty));
            if !is_compatible(&ret_ty, &body_ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_TYPE_MISMATCH,
                        format!(
                            "特质方法 `{}` 的返回类型不匹配：期望 `{ret_ty}`，实际找到 `{body_ty}`",
                            m.name.name
                        ),
                    )
                    .with_primary(body.span, format!("方法体返回 `{body_ty}`，但声明返回 `{ret_ty}`"))
                    .with_help("请调整返回表达式，或修改特质方法的返回类型"),
                );
            }
            self.scopes.pop();
        }
    }

    fn check_const(&mut self, c: &ConstItem) {
        self.reset_fn_context(c.name.name.clone(), Vec::new(), None, false);
        let declared = match self.hir.consts.get(&c.name.name).cloned() {
            Some(t) if !matches!(t, Type::Error) => t,
            _ => self.lower_ty_ast(&c.ty),
        };
        let val_ty = self.check_expr(&c.value, Some(&declared));
        if !is_compatible(&declared, &val_ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_TYPE_MISMATCH,
                    format!(
                        "常量 `{}` 的类型不匹配：期望 `{declared}`，实际找到 `{val_ty}`",
                        c.name.name
                    ),
                )
                .with_primary(
                    c.value.span,
                    format!("常量初始化的类型为 `{val_ty}`，但声明类型为 `{declared}`"),
                )
                .with_note(format!("常量 `{}` 声明为 `{declared}`", c.name.name))
                .with_help("请将初始化表达式改为声明类型，或修正常量的类型标注"),
            );
        }
    }

    fn reset_fn_context(
        &mut self,
        fn_name: String,
        generics: Vec<String>,
        self_ty: Option<Type>,
        in_function: bool,
    ) {
        self.fn_name = fn_name;
        self.current_generics = generics;
        self.current_self_ty = self_ty;
        self.ret_ty = Type::Unit;
        self.in_function = in_function;
        self.loop_stack.clear();
        self.scopes = ScopeStack::new();
    }

    fn bind_params(&mut self, f: &FnItem, sig: &FnSig) {
        for (idx, p) in f.params.iter().enumerate() {
            let (name, is_mut, span) = match p {
                FnParam::SelfParam { is_mut, span, .. } => {
                    ("自身".to_string(), *is_mut, *span)
                }
                FnParam::Typed {
                    name,
                    is_mut,
                    span,
                    ..
                } => (name.name.clone(), *is_mut, *span),
            };
            let ty = match sig.params.get(idx) {
                Some((_, t)) => t.clone(),
                None => match p {
                    FnParam::Typed { ty, .. } => self.lower_ty_ast(ty),
                    FnParam::SelfParam { .. } => self
                        .current_self_ty
                        .clone()
                        .unwrap_or_else(|| Type::TypeParam("本型".to_string())),
                },
            };
            self.define_var(&name, ty, is_mut, span);
        }
    }

    fn lower_sig_from_ast(&mut self, f: &FnItem) -> FnSig {
        let self_base = self
            .current_self_ty
            .clone()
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
                    let lowered = self.lower_ty_ast(ty);
                    params.push((name.name.clone(), lowered));
                }
            }
        }
        let ret = match &f.ret_ty {
            Some(t) => self.lower_ty_ast(t),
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

    // ------------------------------------------------------------------
    // 基础辅助
    // ------------------------------------------------------------------

    fn lower_ty_ast(&mut self, te: &TypeExpr) -> Type {
        let self_ty = self.current_self_ty.clone();
        let generics = self.current_generics.clone();
        let (ty, diags) = lower_type_expr(
            te,
            self_ty.as_ref(),
            &generics,
            self.hir,
            &self.alias_generics,
        );
        self.diagnostics.extend(diags);
        ty
    }

    fn define_var(&mut self, name: &str, ty: Type, is_mut: bool, span: Span) {
        self.scopes.insert(
            name.to_string(),
            VarInfo {
                ty: ty.clone(),
                is_mut,
                span,
            },
        );
        self.var_types
            .entry((self.fn_name.clone(), name.to_string()))
            .or_insert((ty, is_mut));
    }

    fn record_callee_type(&mut self, span: Span, ty: &Type) {
        self.expr_types.insert((span.start, span.end), ty.clone());
    }

    fn push_mismatch(
        &mut self,
        span: Span,
        expected: &Type,
        actual: &Type,
        primary: impl Into<String>,
        help: &str,
    ) {
        self.diagnostics.push(
            Diagnostic::error(
                ERR_TYPE_MISMATCH,
                format!("类型不匹配：期望 `{expected}`，实际找到 `{actual}`"),
            )
            .with_primary(span, primary)
            .with_help(help),
        );
    }

    // ------------------------------------------------------------------
    // 语句与代码块
    // ------------------------------------------------------------------

    fn check_block(&mut self, block: &Block, expected: Option<&Type>) -> Type {
        self.scopes.push();
        let mut diverged = false;
        for stmt in &block.stmts {
            if self.check_stmt(stmt) {
                diverged = true;
            }
        }
        let ty = match &block.tail {
            Some(tail) => self.check_expr(tail, expected),
            None => {
                if diverged {
                    Type::Never
                } else {
                    Type::Unit
                }
            }
        };
        self.scopes.pop();
        ty
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> bool {
        match &stmt.kind {
            StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            } => {
                let annotated = ty.as_ref().map(|t| self.lower_ty_ast(t));
                let init_ty = match init {
                    Some(e) => self.check_expr(e, annotated.as_ref()),
                    None => Type::Unknown,
                };
                let var_ty = match (&annotated, init) {
                    (Some(a), Some(e)) => {
                        if !is_compatible(a, &init_ty) {
                            self.push_mismatch(
                                e.span,
                                a,
                                &init_ty,
                                format!("变量初始化表达式类型为 `{init_ty}`，与声明的类型 `{a}` 不匹配"),
                                "请修改初始化表达式，或修改变量的类型标注",
                            );
                        }
                        if matches!(a, Type::Unknown) {
                            init_ty.clone()
                        } else {
                            a.clone()
                        }
                    }
                    (Some(a), None) => a.clone(),
                    (None, Some(_)) => init_ty.clone(),
                    (None, None) => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_MISSING_TYPE,
                                "变量绑定既缺少类型标注，也缺少初始化表达式",
                            )
                            .with_primary(stmt.span, "无法推导该变量的类型")
                            .with_help("请添加类型标注（例如 `: 整64`）或初始化表达式（例如 `= 0`）"),
                        );
                        Type::Unknown
                    }
                };
                self.check_pattern(pattern, &var_ty, *is_mut);
                matches!(init_ty, Type::Never)
            }
            StmtKind::Expr { expr, has_semi: _ } => {
                let ty = self.check_expr(expr, None);
                matches!(ty, Type::Never)
            }
            StmtKind::Item(_) => false,
        }
    }

    // ------------------------------------------------------------------
    // 表达式检查
    // ------------------------------------------------------------------

    fn check_expr(&mut self, expr: &Expr, expected: Option<&Type>) -> Type {
        let ty = self.check_expr_inner(expr, expected);
        self.expr_types
            .insert((expr.span.start, expr.span.end), ty.clone());
        ty
    }

    fn check_expr_inner(&mut self, expr: &Expr, expected: Option<&Type>) -> Type {
        match &expr.kind {
            ExprKind::IntLit(_) => match expected {
                Some(Type::Int(_)) | Some(Type::UInt(_)) => expected.cloned().unwrap_or(Type::Unknown),
                _ => Type::Int(IntWidth::I64),
            },
            ExprKind::FloatLit(_) => match expected {
                Some(Type::Float(w)) => Type::Float(*w),
                _ => Type::Float(xiuyu_hir::FloatWidth::F64),
            },
            ExprKind::BoolLit(_) => Type::Bool,
            ExprKind::CharLit(_) => Type::Char,
            ExprKind::StringLit(_) => Type::Ref {
                is_mut: false,
                inner: Box::new(Type::Str),
            },
            ExprKind::Unit => Type::Unit,
            ExprKind::Path(path) => self.check_path_expr(path, expr.span, expected),
            ExprKind::SelfVal => match self.scopes.lookup("自身") {
                Some(info) => info.ty.clone(),
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(ERR_NOT_FOUND, "未找到标识符 `自身`")
                            .with_primary(expr.span, "`自身` 只能用于方法或关联函数的内部")
                            .with_help("请确认当前代码位于带 `自身` 参数的方法中"),
                    );
                    Type::Error
                }
            },
            ExprKind::Unary { op, expr: inner } => {
                self.check_unary(*op, inner, expr.span, expected)
            }
            ExprKind::Binary { op, left, right } => {
                self.check_binop(*op, left, right, expected, expr.span)
            }
            ExprKind::Assign { op, target, value } => {
                self.check_assign(op, target, value, expr.span)
            }
            ExprKind::Cast { expr: inner, ty } => {
                let src = self.check_expr(inner, None);
                let target = self.lower_ty_ast(ty);
                if !is_cast_allowed(&src, &target) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_BAD_CAST,
                            format!("无法使用 `作为` 将类型 `{src}` 转换为类型 `{target}`"),
                        )
                        .with_primary(
                            expr.span,
                            format!("不支持从 `{src}` 到 `{target}` 的类型转换"),
                        )
                        .with_note(
                            "`作为` 仅支持数值类型之间、字符与整数之间以及布尔与整数之间的转换",
                        )
                        .with_help("请检查类型转换的目标类型是否合理"),
                    );
                }
                target
            }
            ExprKind::Ref {
                is_mut,
                expr: inner,
            } => {
                let inner_expected = match expected {
                    Some(Type::Ref { inner: ei, .. }) => Some(ei.as_ref()),
                    _ => None,
                };
                let inner_ty = self.check_expr(inner, inner_expected);
                Type::Ref {
                    is_mut: *is_mut,
                    inner: Box::new(inner_ty),
                }
            }
            ExprKind::Deref(inner) => {
                let inner_ty = self.check_expr(inner, None);
                match &inner_ty {
                    Type::Ref { inner, .. } => inner.as_ref().clone(),
                    Type::Box(inner) => inner.as_ref().clone(),
                    Type::Unknown | Type::TypeParam(_) => Type::Unknown,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_CANNOT_DEREF,
                                format!("无法解引用类型 `{other}`"),
                            )
                            .with_primary(
                                expr.span,
                                format!("类型 `{other}` 不是引用或箱，不能使用 `*` 解引用"),
                            )
                            .with_note("`*` 只能用于 `&T`、`&可变 T` 或 `箱<T>` 类型")
                            .with_help("请确认被解引用的表达式是否为引用类型"),
                        );
                        Type::Error
                    }
                }
            }
            ExprKind::Call { callee, args } => self.check_call(callee, args, expr.span, expected),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => self.check_method_call(receiver, method, args, expected),
            ExprKind::Field { receiver, field } => self.check_field_access(receiver, field),
            ExprKind::TupleIndex { receiver, index } => {
                self.check_tuple_index(receiver, *index, expr.span)
            }
            ExprKind::Index { receiver, index } => {
                self.check_index(receiver, index, expr.span)
            }
            ExprKind::Tuple(elems) => self.check_tuple_lit(elems, expected, expr.span),
            ExprKind::Array(elems) => self.check_array_lit(elems, expected, expr.span),
            ExprKind::ArrayRepeat { value, count } => {
                self.check_array_repeat(value, count, expected, expr.span)
            }
            ExprKind::StructLit { path, fields } => {
                self.check_struct_lit(path, fields, expected, expr.span)
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let _ = self.check_range_elem(start, end, *inclusive);
                Type::Unknown
            }
            ExprKind::Block(block) => self.check_block(block, expected),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => self.check_if(cond, then_block, else_branch.as_deref(), expected),
            ExprKind::Match { scrutinee, arms } => self.check_match(scrutinee, arms, expected, expr.span),
            ExprKind::Loop { body } => self.check_loop(body),
            ExprKind::While { cond, body } => self.check_while(cond, body),
            ExprKind::For { pattern, iter, body } => {
                self.check_for(pattern, iter, body)
            }
            ExprKind::Return(value) => self.check_return(value.as_deref(), expr.span),
            ExprKind::Break(value) => self.check_break(value.as_deref(), expr.span),
            ExprKind::Continue => {
                if self.loop_stack.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(ERR_CONTROL_FLOW, "`继续` 只能用于循环内部")
                            .with_primary(expr.span, "此处不在任何循环体内")
                            .with_help("请确保 `继续` 位于 `循环`、`当` 或 `对于` 循环体内"),
                    );
                }
                Type::Never
            }
            ExprKind::Closure {
                is_move: _,
                params,
                ret_ty,
                body,
            } => self.check_closure(params, ret_ty.as_ref(), body, expected),
            ExprKind::MacroCall { name, args } => {
                self.check_macro_call(name, args, expected)
            }
            ExprKind::Try(inner) => {
                let inner_ty = self.check_expr(inner, None);
                match &inner_ty {
                    Type::Result(ok, _) => ok.as_ref().clone(),
                    Type::Option(elem) => elem.as_ref().clone(),
                    Type::Unknown | Type::TypeParam(_) => Type::Unknown,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_TYPE_MISMATCH,
                                format!("`?` 运算符不能用于类型 `{other}`"),
                            )
                            .with_primary(
                                expr.span,
                                format!("`?` 运算符要求操作数为 `结果` 或 `选项` 类型，实际找到 `{other}`"),
                            )
                            .with_help("请确认被 `?` 处理的值是 `结果<T, E>` 或 `选项<T>` 类型"),
                        );
                        Type::Error
                    }
                }
            }
            ExprKind::Await(inner) => self.check_expr(inner, expected),
            ExprKind::Unsafe(block) => self.check_block(block, expected),
        }
    }

    fn check_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        expr_span: Span,
        expected: Option<&Type>,
    ) -> Type {
        match op {
            UnaryOp::Neg => {
                let inner_expected = match expected {
                    Some(t) if t.is_numeric() => Some(t.clone()),
                    _ => None,
                };
                let ty = self.check_expr(inner, inner_expected.as_ref());
                match &ty {
                    Type::Int(_) | Type::Float(_) => ty,
                    Type::Unknown | Type::TypeParam(_) => Type::Unknown,
                    Type::Error => Type::Error,
                    Type::UInt(_) => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_UNSUPPORTED_OP,
                                format!("不支持对无符号整数类型 `{ty}` 执行取负运算 `{}`", unary_symbol(op)),
                            )
                            .with_primary(expr_span, format!("类型 `{ty}` 不能取负"))
                            .with_note("无符号整数无法表示负数")
                            .with_help("请改用有符号整数类型（如 `整64`）或浮点类型"),
                        );
                        Type::Error
                    }
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_UNSUPPORTED_OP,
                                format!("不支持对类型 `{other}` 执行一元运算 `{}`", unary_symbol(op)),
                            )
                            .with_primary(expr_span, format!("类型 `{other}` 不支持取负运算 `-`"))
                            .with_note("取负运算 `-` 仅支持有符号整数与浮点数类型")
                            .with_help("请检查操作数类型"),
                        );
                        Type::Error
                    }
                }
            }
            UnaryOp::Not => {
                let ty = self.check_expr(inner, None);
                match &ty {
                    Type::Bool => Type::Bool,
                    Type::Int(_) | Type::UInt(_) => ty,
                    Type::Unknown | Type::TypeParam(_) => Type::Unknown,
                    Type::Error => Type::Error,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_UNSUPPORTED_OP,
                                format!("不支持对类型 `{other}` 执行一元运算 `{}`", unary_symbol(op)),
                            )
                            .with_primary(
                                expr_span,
                                format!("`!` 不能用于 `{other}` 类型（仅支持 `布尔` 与整数类型）"),
                            )
                            .with_note("对 `布尔` 使用 `!` 表示逻辑非，对整数使用 `!` 表示按位取反")
                            .with_help("请检查操作数类型"),
                        );
                        Type::Error
                    }
                }
            }
        }
    }

    fn check_binop(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Type {
        let left_is_int_lit = matches!(left.kind, ExprKind::IntLit(_));
        let left_is_float_lit = matches!(left.kind, ExprKind::FloatLit(_));
        let right_is_int_lit = matches!(right.kind, ExprKind::IntLit(_));
        let right_is_float_lit = matches!(right.kind, ExprKind::FloatLit(_));
        let left_is_lit = left_is_int_lit || left_is_float_lit;
        let right_is_lit = right_is_int_lit || right_is_float_lit;

        let (lt, rt) = if let Some(exp) = expected {
            if exp.is_numeric() && left_is_lit && right_is_lit {
                let lt = self.check_expr(left, Some(exp));
                let rt = self.check_expr(right, Some(exp));
                (lt, rt)
            } else if left_is_lit && !right_is_lit {
                let rt = self.check_expr(right, None);
                let exp_left = if (left_is_int_lit && rt.is_integer())
                    || (left_is_float_lit && matches!(rt, Type::Float(_)))
                {
                    Some(rt.clone())
                } else {
                    None
                };
                let lt = self.check_expr(left, exp_left.as_ref());
                (lt, rt)
            } else {
                let lt = self.check_expr(left, None);
                let exp_right = if lt.is_integer() || matches!(lt, Type::Float(_)) {
                    Some(lt.clone())
                } else {
                    None
                };
                let rt = self.check_expr(right, exp_right.as_ref());
                (lt, rt)
            }
        } else if left_is_lit && !right_is_lit {
            let rt = self.check_expr(right, None);
            let exp_left = if (left_is_int_lit && rt.is_integer())
                || (left_is_float_lit && matches!(rt, Type::Float(_)))
            {
                Some(rt.clone())
            } else {
                None
            };
            let lt = self.check_expr(left, exp_left.as_ref());
            (lt, rt)
        } else {
            let lt = self.check_expr(left, None);
            let exp_right = if lt.is_integer() || matches!(lt, Type::Float(_)) {
                Some(lt.clone())
            } else {
                None
            };
            let rt = self.check_expr(right, exp_right.as_ref());
            (lt, rt)
        };
        self.check_binop_types(op, &lt, &rt, left.span, right.span, span)
    }

    fn check_binop_types(
        &mut self,
        op: BinOp,
        lt: &Type,
        rt: &Type,
        left_span: Span,
        right_span: Span,
        span: Span,
    ) -> Type {
        let sym = binary_symbol(op);
        let is_cmp = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );

        if matches!(op, BinOp::And | BinOp::Or) {
            if !is_compatible(&Type::Bool, lt) {
                self.push_mismatch(
                    left_span,
                    &Type::Bool,
                    lt,
                    format!("逻辑运算 `{sym}` 的左侧操作数必须为 `布尔` 类型，实际为 `{lt}`"),
                    "请使用布尔表达式（如比较结果、`真`/`假` 或逻辑运算）",
                );
            }
            if !is_compatible(&Type::Bool, rt) {
                self.push_mismatch(
                    right_span,
                    &Type::Bool,
                    rt,
                    format!("逻辑运算 `{sym}` 的右侧操作数必须为 `布尔` 类型，实际为 `{rt}`"),
                    "请使用布尔表达式（如比较结果、`真`/`假` 或逻辑运算）",
                );
            }
            return Type::Bool;
        }

        if matches!(op, BinOp::Add) && (is_string_like(lt) || is_string_like(rt)) {
            let lt_ok = is_string_like(lt)
                || matches!(lt, Type::Unknown | Type::TypeParam(_) | Type::Error);
            let rt_ok = is_string_like(rt)
                || matches!(rt, Type::Unknown | Type::TypeParam(_) | Type::Error);
            if lt_ok && rt_ok {
                return Type::String;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_TYPE_MISMATCH,
                    format!("类型不匹配：无法使用 `+` 拼接 `{lt}` 与 `{rt}`"),
                )
                .with_primary(
                    right_span,
                    format!("`{rt}` 不能与 `{lt}` 进行字符串拼接"),
                )
                .with_secondary(left_span, format!("左侧类型为 `{lt}`"))
                .with_note("字符串拼接运算 `+` 要求两侧均为 `字串` 或 `&串片` 类型")
                .with_help("请使用 `格式化!` 或 `.追加(...)` 将其他类型转换为字符串"),
            );
            return Type::String;
        }

        if matches!(lt, Type::Error) || matches!(rt, Type::Error) {
            return if is_cmp { Type::Bool } else { Type::Error };
        }
        if matches!(lt, Type::Unknown | Type::TypeParam(_))
            || matches!(rt, Type::Unknown | Type::TypeParam(_))
        {
            if is_cmp {
                return Type::Bool;
            }
            let other = if matches!(lt, Type::Unknown | Type::TypeParam(_)) {
                rt
            } else {
                lt
            };
            if matches!(other, Type::Unknown | Type::TypeParam(_)) {
                return Type::Unknown;
            }
            return match op {
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor if matches!(other, Type::Bool) => {
                    Type::Bool
                }
                _ if other.is_numeric() => other.clone(),
                _ => Type::Unknown,
            };
        }

        match op {
            BinOp::Eq | BinOp::Ne => {
                let ok = if lt.is_numeric() && rt.is_numeric() {
                    lt == rt
                } else if is_string_like(lt) && is_string_like(rt) {
                    true
                } else {
                    lt == rt
                };
                if !ok {
                    self.report_binop_unsupported(op, lt, rt, left_span, right_span, span);
                }
                Type::Bool
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let ok = if lt.is_numeric() && rt.is_numeric() {
                    lt == rt
                } else if is_string_like(lt) && is_string_like(rt) {
                    true
                } else {
                    matches!((lt, rt), (Type::Char, Type::Char))
                };
                if !ok {
                    self.report_binop_unsupported(op, lt, rt, left_span, right_span, span);
                }
                Type::Bool
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                if lt.is_numeric() && rt.is_numeric() && lt == rt {
                    lt.clone()
                } else {
                    self.report_binop_unsupported(op, lt, rt, left_span, right_span, span);
                    Type::Error
                }
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                if matches!(lt, Type::Bool) && matches!(rt, Type::Bool) {
                    Type::Bool
                } else if lt.is_integer() && rt.is_integer() && lt == rt {
                    lt.clone()
                } else {
                    self.report_binop_unsupported(op, lt, rt, left_span, right_span, span);
                    Type::Error
                }
            }
            BinOp::Shl | BinOp::Shr => {
                if lt.is_integer() && rt.is_integer() {
                    lt.clone()
                } else {
                    self.report_binop_unsupported(op, lt, rt, left_span, right_span, span);
                    Type::Error
                }
            }
            BinOp::And | BinOp::Or => Type::Bool,
        }
    }

    fn report_binop_unsupported(
        &mut self,
        op: BinOp,
        lt: &Type,
        rt: &Type,
        left_span: Span,
        right_span: Span,
        span: Span,
    ) {
        let sym = binary_symbol(op);
        let primary_span = if right_span.is_empty() { span } else { right_span };
        self.diagnostics.push(
            Diagnostic::error(
                ERR_UNSUPPORTED_OP,
                format!("不支持对类型 `{lt}` 和类型 `{rt}` 执行二元运算 `{sym}`"),
            )
            .with_primary(primary_span, format!("`{sym}` 无法作用于 `{lt}` 与 `{rt}`"))
            .with_secondary(left_span, format!("左侧操作数类型为 `{lt}`"))
            .with_note("二元运算要求两侧操作数类型匹配；算术与位运算要求两侧为相同的数值类型")
            .with_help("请检查操作数类型，或使用 `作为` 将两侧转换为相同的类型"),
        );
    }

    fn check_assign(
        &mut self,
        op: &Option<BinOp>,
        target: &Expr,
        value: &Expr,
        span: Span,
    ) -> Type {
        let target_ty = self.check_expr(target, None);
        let valid_place = matches!(
            target.kind,
            ExprKind::Path(_) | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Deref(_)
        );
        if !valid_place {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_INVALID_ASSIGN_TARGET,
                    "无效的赋值目标：只能对变量、字段、索引或解引用位置赋值",
                )
                .with_primary(target.span, "该表达式不能作为赋值目标")
                .with_help("请将赋值号左侧改为变量、结构体字段 `a.b`、索引 `v[i]` 或解引用 `*r`"),
            );
        } else if let ExprKind::Path(path) = &target.kind {
            let name = path.last_name().unwrap_or("");
            if path.segments.len() == 1
                && self.scopes.lookup(name).is_none()
                && self.hir.consts.contains_key(name)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_INVALID_ASSIGN_TARGET,
                        format!("不能给常量 `{name}` 赋值"),
                    )
                    .with_primary(target.span, "常量不可修改")
                    .with_help("请使用 `让 可变` 声明的变量来保存可变状态"),
                );
            }
        }
        match op {
            None => {
                let val_ty = self.check_expr(value, Some(&target_ty));
                if !is_compatible(&target_ty, &val_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!("类型不匹配：期望 `{target_ty}`，实际找到 `{val_ty}`"),
                        )
                        .with_primary(
                            value.span,
                            format!("赋值给 `{target_ty}` 类型的左侧，但右侧实际为 `{val_ty}`"),
                        )
                        .with_secondary(target.span, format!("赋值目标类型为 `{target_ty}`"))
                        .with_note("赋值表达式的右侧类型必须与左侧目标的类型一致")
                        .with_help("请修改右侧表达式，或调整目标变量的声明类型"),
                    );
                }
            }
            Some(binop) => {
                let val_ty = self.check_expr(value, Some(&target_ty));
                let result = self.check_binop_types(
                    *binop,
                    &target_ty,
                    &val_ty,
                    target.span,
                    value.span,
                    span,
                );
                if !matches!(result, Type::Error) && !is_compatible(&target_ty, &result) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!(
                                "复合赋值 `{}` 的结果类型不匹配：期望 `{target_ty}`，实际得到 `{result}`",
                                binary_symbol(*binop)
                            ),
                        )
                        .with_primary(span, "复合赋值结果的类型与左侧目标类型不一致")
                        .with_help("请检查复合赋值运算符两侧的操作数类型"),
                    );
                }
            }
        }
        Type::Unit
    }

    // ------------------------------------------------------------------
    // 路径、函数调用与枚举构造
    // ------------------------------------------------------------------

    fn check_path_expr(&mut self, path: &Path, span: Span, expected: Option<&Type>) -> Type {
        if path.segments.len() == 1 {
            let name = path.last_name().unwrap_or("").to_string();
            if let Some(info) = self.scopes.lookup(&name).cloned() {
                return info.ty;
            }
            if let Some(t) = self.hir.consts.get(&name).cloned() {
                return t;
            }
            if let Some(sig) = self.hir.functions.get(&name).cloned() {
                return fn_value_type(&sig, false);
            }
            if let Some((enum_name, variant_name)) = self.find_unqualified_variant(&name) {
                return self.check_variant_value(&enum_name, &variant_name, expected, span);
            }
            self.diagnostics.push(
                Diagnostic::error(ERR_NOT_FOUND, format!("未找到变量或标识符 `{name}`"))
                    .with_primary(span, format!("标识符 `{name}` 未在此作用域中定义"))
                    .with_note("请检查标识符名称拼写是否正确")
                    .with_help("请先使用 `让` 声明该变量，或确认该名称在当前作用域内可见"),
            );
            return Type::Error;
        }

        let full = path.full_name();
        let last = path.last_name().unwrap_or("").to_string();
        let qualifier = path.segments[..path.segments.len() - 1]
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if self.hir.enums.contains_key(&qualifier) {
            return self.check_variant_value(&qualifier, &last, expected, span);
        }
        if let Some(sig) = self.hir.methods.get(&(qualifier.clone(), last.clone())).cloned() {
            return fn_value_type(&sig, false);
        }
        if let Some(sig) = self.hir.functions.get(&last).cloned() {
            return fn_value_type(&sig, false);
        }
        if let Some(t) = self.hir.consts.get(&last).cloned() {
            return t;
        }
        self.diagnostics.push(
            Diagnostic::error(ERR_NOT_FOUND, format!("未找到标识符或路径 `{full}`"))
                .with_primary(span, format!("路径 `{full}` 无法解析"))
                .with_note("请检查路径拼写是否正确，以及相关项是否已在当前作用域中定义")
                .with_help("若是关联函数或变体，请确认类型名与其成员名称是否正确"),
        );
        Type::Error
    }

    fn find_unqualified_variant(&self, name: &str) -> Option<(String, String)> {
        if name == "有" || name == "无" {
            return Some(("选项".to_string(), name.to_string()));
        }
        if name == "成功" || name == "失败" {
            return Some(("结果".to_string(), name.to_string()));
        }
        let mut names: Vec<&String> = self
            .hir
            .enums
            .keys()
            .filter(|k| k.as_str() != "选项" && k.as_str() != "结果")
            .collect();
        names.sort();
        for ename in names {
            if let Some(info) = self.hir.enums.get(ename) {
                if info.variants.iter().any(|(v, _)| v == name) {
                    return Some((ename.clone(), name.to_string()));
                }
            }
        }
        None
    }

    fn expected_enum_instance(&self, enum_name: &str, expected: Option<&Type>) -> Option<Type> {
        match (enum_name, expected) {
            ("选项", Some(t @ Type::Option(_))) => Some(t.clone()),
            ("结果", Some(t @ Type::Result(_, _))) => Some(t.clone()),
            (name, Some(t @ Type::Enum { name: n, .. })) if n == name => Some(t.clone()),
            _ => None,
        }
    }

    fn check_variant_value(
        &mut self,
        enum_name: &str,
        variant_name: &str,
        expected: Option<&Type>,
        span: Span,
    ) -> Type {
        let Some(info) = self.hir.enums.get(enum_name).cloned() else {
            self.diagnostics.push(
                Diagnostic::error(ERR_UNKNOWN_ENUM, format!("未找到枚举 `{enum_name}`"))
                    .with_primary(span, format!("枚举 `{enum_name}` 未定义"))
                    .with_help("请检查枚举名称拼写是否正确"),
            );
            return Type::Error;
        };
        let Some((_, ftys)) = info
            .variants
            .iter()
            .find(|(v, _)| v == variant_name)
            .cloned()
        else {
            self.unknown_variant_error(enum_name, variant_name, span);
            return Type::Error;
        };
        if ftys.is_empty() {
            if let Some(exp) = self.expected_enum_instance(enum_name, expected) {
                exp
            } else {
                let count = info.generics.len();
                enum_instance_type(enum_name, vec![Type::Unknown; count])
            }
        } else {
            self.variant_ctor_type(enum_name, variant_name)
        }
    }

    fn variant_ctor_type(&self, enum_name: &str, variant_name: &str) -> Type {
        if let Some(info) = self.hir.enums.get(enum_name) {
            if let Some((_, ftys)) = info.variants.iter().find(|(v, _)| v == variant_name) {
                let map: HashMap<String, Type> = info
                    .generics
                    .iter()
                    .map(|g| (g.clone(), Type::Unknown))
                    .collect();
                let params: Vec<Type> = ftys.iter().map(|t| substitute_type(t, &map)).collect();
                let args: Vec<Type> = info.generics.iter().map(|_| Type::Unknown).collect();
                let ret = enum_instance_type(enum_name, args);
                return Type::Fn {
                    params,
                    ret: Box::new(ret),
                };
            }
        }
        Type::Unknown
    }

    fn unknown_variant_error(&mut self, enum_name: &str, variant_name: &str, span: Span) {
        let avail = self
            .hir
            .enums
            .get(enum_name)
            .map(|info| {
                info.variants
                    .iter()
                    .map(|(v, _)| format!("`{v}`"))
                    .collect::<Vec<_>>()
                    .join("、")
            })
            .unwrap_or_default();
        let mut diag = Diagnostic::error(
            ERR_UNKNOWN_VARIANT,
            format!("枚举 `{enum_name}` 中不存在变体 `{variant_name}`"),
        )
        .with_primary(span, format!("未找到枚举变体 `{variant_name}`"))
        .with_help("请检查变体名称拼写是否正确");
        if !avail.is_empty() {
            diag = diag.with_note(format!("枚举 `{enum_name}` 可用的变体：{avail}"));
        }
        self.diagnostics.push(diag);
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        expected: Option<&Type>,
    ) -> Type {
        if let ExprKind::Path(path) = &callee.kind {
            return self.check_path_call(path, callee.span, args, expected, span);
        }
        let callee_ty = self.check_expr(callee, None);
        match &callee_ty {
            Type::Fn { params, ret } => {
                let named: Vec<(String, Type)> = params
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (format!("参数{}", i + 1), t.clone()))
                    .collect();
                self.check_call_args_generic(
                    "函数值",
                    callee.span,
                    &named,
                    ret,
                    args,
                    HashMap::new(),
                    expected,
                )
            }
            Type::Unknown | Type::TypeParam(_) => {
                for a in args {
                    self.check_expr(a, None);
                }
                Type::Unknown
            }
            Type::Error => {
                for a in args {
                    self.check_expr(a, None);
                }
                Type::Error
            }
            other => {
                for a in args {
                    self.check_expr(a, None);
                }
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_NOT_CALLABLE,
                        format!("类型 `{other}` 不可调用"),
                    )
                    .with_primary(callee.span, format!("类型 `{other}` 不能作为函数调用"))
                    .with_help("只有函数、闭包以及函数指针类型可以像函数一样被调用"),
                );
                Type::Error
            }
        }
    }

    fn check_path_call(
        &mut self,
        path: &Path,
        callee_span: Span,
        args: &[Expr],
        expected: Option<&Type>,
        _span: Span,
    ) -> Type {
        if path.segments.len() == 1 {
            let name = path.last_name().unwrap_or("").to_string();
            if let Some(info) = self.scopes.lookup(&name).cloned() {
                return match &info.ty {
                    Type::Fn { params, ret } => {
                        let named: Vec<(String, Type)> = params
                            .iter()
                            .enumerate()
                            .map(|(i, t)| (format!("参数{}", i + 1), t.clone()))
                            .collect();
                        self.check_call_args_generic(
                            &name,
                            callee_span,
                            &named,
                            ret,
                            args,
                            HashMap::new(),
                            expected,
                        )
                    }
                    Type::Unknown | Type::TypeParam(_) => {
                        for a in args {
                            self.check_expr(a, None);
                        }
                        Type::Unknown
                    }
                    Type::Error => {
                        for a in args {
                            self.check_expr(a, None);
                        }
                        Type::Error
                    }
                    other => {
                        for a in args {
                            self.check_expr(a, None);
                        }
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_NOT_CALLABLE,
                                format!("`{name}` 的类型为 `{other}`，不可调用"),
                            )
                            .with_primary(callee_span, format!("类型 `{other}` 不能作为函数调用"))
                            .with_help("只有函数、闭包以及函数指针类型可以像函数一样被调用"),
                        );
                        Type::Error
                    }
                };
            }
            if let Some(sig) = self.hir.functions.get(&name).cloned() {
                self.record_callee_type(callee_span, &fn_value_type(&sig, false));
                return self.check_call_args_generic(
                    &name,
                    callee_span,
                    &sig.params,
                    &sig.ret,
                    args,
                    HashMap::new(),
                    expected,
                );
            }
            if let Some((enum_name, variant_name)) = self.find_unqualified_variant(&name) {
                let display = format!("{enum_name}::{variant_name}");
                self.record_callee_type(
                    callee_span,
                    &self.variant_ctor_type(&enum_name, &variant_name),
                );
                return self.construct_enum_variant(
                    &enum_name,
                    &variant_name,
                    &display,
                    callee_span,
                    args,
                    expected,
                );
            }
            if let Some(t) = self.hir.consts.get(&name).cloned() {
                if let Type::Fn { params, ret } = &t {
                    let named: Vec<(String, Type)> = params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| (format!("参数{}", i + 1), p.clone()))
                        .collect();
                    return self.check_call_args_generic(
                        &name,
                        callee_span,
                        &named,
                        ret,
                        args,
                        HashMap::new(),
                        expected,
                    );
                }
                for a in args {
                    self.check_expr(a, None);
                }
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_NOT_CALLABLE,
                        format!("常量 `{name}` 的类型为 `{t}`，不可调用"),
                    )
                    .with_primary(callee_span, format!("类型 `{t}` 不能作为函数调用"))
                    .with_help("只有函数、闭包以及函数指针类型可以像函数一样被调用"),
                );
                return Type::Error;
            }
            for a in args {
                self.check_expr(a, None);
            }
            self.diagnostics.push(
                Diagnostic::error(ERR_NOT_FOUND, format!("未找到函数 `{name}`"))
                    .with_primary(path.span, format!("函数 `{name}` 未定义"))
                    .with_note("请检查函数名称拼写是否正确")
                    .with_help("请先定义该函数，或确认是否需要在名称前加上类型名（如 `类型::方法`）"),
            );
            return Type::Error;
        }

        let full = path.full_name();
        let last = path.last_name().unwrap_or("").to_string();
        let qualifier = path.segments[..path.segments.len() - 1]
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if self.hir.enums.contains_key(&qualifier) {
            let display = format!("{qualifier}::{last}");
            self.record_callee_type(
                callee_span,
                &self.variant_ctor_type(&qualifier, &last),
            );
            return self.construct_enum_variant(
                &qualifier,
                &last,
                &display,
                callee_span,
                args,
                expected,
            );
        }
        if let Some(sig) = self.hir.methods.get(&(qualifier.clone(), last.clone())).cloned() {
            let display = format!("{qualifier}::{last}");
            self.record_callee_type(callee_span, &fn_value_type(&sig, false));
            if sig.has_self {
                return self.check_ufcs_call(&display, callee_span, &sig, args, expected);
            }
            return self.check_call_args_generic(
                &display,
                callee_span,
                &sig.params,
                &sig.ret,
                args,
                HashMap::new(),
                expected,
            );
        }
        if let Some(sig) = self.hir.functions.get(&last).cloned() {
            self.record_callee_type(callee_span, &fn_value_type(&sig, false));
            return self.check_call_args_generic(
                &last,
                callee_span,
                &sig.params,
                &sig.ret,
                args,
                HashMap::new(),
                expected,
            );
        }
        for a in args {
            self.check_expr(a, None);
        }
        self.diagnostics.push(
            Diagnostic::error(
                ERR_NOT_FOUND,
                format!("未找到函数或关联方法 `{full}`"),
            )
            .with_primary(path.span, format!("路径 `{full}` 未定义"))
            .with_note("请检查路径拼写是否正确")
            .with_help("若是关联函数，请确认类型名与方法名是否正确；若是普通函数，请确认函数已定义"),
        );
        Type::Error
    }

    fn check_ufcs_call(
        &mut self,
        display: &str,
        callee_span: Span,
        sig: &FnSig,
        args: &[Expr],
        expected: Option<&Type>,
    ) -> Type {
        if args.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_ARG_COUNT,
                    format!(
                        "调用 `{display}` 时参数数量不匹配：期望 {} 个参数，实际提供了 0 个",
                        sig.params.len()
                    ),
                )
                .with_primary(callee_span, format!("`{display}` 需要 {} 个参数", sig.params.len()))
                .with_note(format!("`{display}` 的参数列表：({})", format_param_list(&sig.params)))
                .with_help("以关联函数形式调用方法时，第一个参数必须是接收者（`自身`）"),
            );
            return Type::Error;
        }
        let recv_ty = self.check_expr(&args[0], None);
        let mut subst = type_param_map_for(peel_autoderef(&recv_ty), self.hir);
        infer_type_params(&sig.params[0].1, &recv_ty, &mut subst);
        let expected_self = substitute_type(&sig.params[0].1, &subst);
        let expected_self = if has_type_param(&expected_self) {
            sig.params[0].1.clone()
        } else {
            expected_self
        };
        if !is_compatible(&expected_self, &recv_ty) {
            self.push_mismatch(
                args[0].span,
                &expected_self,
                &recv_ty,
                format!("关联函数 `{display}` 的接收者类型不匹配"),
                "请传入正确类型的接收者作为第一个参数",
            );
        }
        let rest_params: Vec<(String, Type)> = sig.params.iter().skip(1).cloned().collect();
        let rest_args = &args[1..];
        self.check_call_args_generic(
            display,
            callee_span,
            &rest_params,
            &sig.ret,
            rest_args,
            subst,
            expected,
        )
    }

    fn expect_variant_arg_count(
        &mut self,
        display: &str,
        span: Span,
        expected_count: usize,
        actual: usize,
    ) {
        if expected_count == actual {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                ERR_ARG_COUNT,
                format!(
                    "枚举变体 `{display}` 的参数数量不匹配：期望 {expected_count} 个参数，实际提供了 {actual} 个"
                ),
            )
            .with_primary(span, format!("`{display}` 需要 {expected_count} 个参数"))
            .with_note("枚举元组变体构造器需要为每个字段提供一个值")
            .with_help("请调整传入的参数个数，使其与变体声明的字段个数一致"),
        );
    }

    fn construct_enum_variant(
        &mut self,
        enum_name: &str,
        variant_name: &str,
        display: &str,
        callee_span: Span,
        args: &[Expr],
        expected: Option<&Type>,
    ) -> Type {
        match enum_name {
            "选项" => match variant_name {
                "有" => {
                    self.expect_variant_arg_count(display, callee_span, 1, args.len());
                    let expected_elem = match expected {
                        Some(Type::Option(e)) => Some(e.as_ref().clone()),
                        _ => None,
                    };
                    let result_elem = if let Some(arg) = args.first() {
                        self.check_expr(arg, expected_elem.as_ref())
                    } else {
                        expected_elem.unwrap_or(Type::Unknown)
                    };
                    for extra in args.iter().skip(1) {
                        self.check_expr(extra, None);
                    }
                    Type::Option(Box::new(result_elem))
                }
                "无" => {
                    self.expect_variant_arg_count(display, callee_span, 0, args.len());
                    for a in args {
                        self.check_expr(a, None);
                    }
                    self.expected_enum_instance("选项", expected)
                        .unwrap_or_else(|| Type::Option(Box::new(Type::Unknown)))
                }
                _ => {
                    self.unknown_variant_error(enum_name, variant_name, callee_span);
                    for a in args {
                        self.check_expr(a, None);
                    }
                    Type::Error
                }
            },
            "结果" => match variant_name {
                "成功" | "失败" => {
                    self.expect_variant_arg_count(display, callee_span, 1, args.len());
                    let (exp_ok, exp_err) = match expected {
                        Some(Type::Result(ok, err)) => {
                            (Some(ok.as_ref().clone()), Some(err.as_ref().clone()))
                        }
                        _ => (None, None),
                    };
                    let expected_arg = if variant_name == "成功" {
                        exp_ok.clone()
                    } else {
                        exp_err.clone()
                    };
                    let arg_ty = if let Some(arg) = args.first() {
                        self.check_expr(arg, expected_arg.as_ref())
                    } else {
                        Type::Unknown
                    };
                    for extra in args.iter().skip(1) {
                        self.check_expr(extra, None);
                    }
                    if variant_name == "成功" {
                        Type::Result(
                            Box::new(arg_ty),
                            Box::new(exp_err.unwrap_or(Type::Unknown)),
                        )
                    } else {
                        Type::Result(
                            Box::new(exp_ok.unwrap_or(Type::Unknown)),
                            Box::new(arg_ty),
                        )
                    }
                }
                _ => {
                    self.unknown_variant_error(enum_name, variant_name, callee_span);
                    for a in args {
                        self.check_expr(a, None);
                    }
                    Type::Error
                }
            },
            _ => {
                let Some(info) = self.hir.enums.get(enum_name).cloned() else {
                    self.diagnostics.push(
                        Diagnostic::error(ERR_UNKNOWN_ENUM, format!("未找到枚举 `{enum_name}`"))
                            .with_primary(callee_span, format!("枚举 `{enum_name}` 未定义"))
                            .with_help("请检查枚举名称拼写是否正确"),
                    );
                    for a in args {
                        self.check_expr(a, None);
                    }
                    return Type::Error;
                };
                let Some((_, ftys)) = info
                    .variants
                    .iter()
                    .find(|(v, _)| v == variant_name)
                    .cloned()
                else {
                    self.unknown_variant_error(enum_name, variant_name, callee_span);
                    for a in args {
                        self.check_expr(a, None);
                    }
                    return Type::Error;
                };
                self.expect_variant_arg_count(display, callee_span, ftys.len(), args.len());
                let mut subst: HashMap<String, Type> = HashMap::new();
                if let Some(Type::Enum { name: n, args: eargs }) = expected {
                    if n == enum_name && eargs.len() == info.generics.len() {
                        for (g, a) in info.generics.iter().zip(eargs.iter()) {
                            subst.insert(g.clone(), a.clone());
                        }
                    }
                }
                let checked = args.len().min(ftys.len());
                for i in 0..checked {
                    let expected_field = substitute_type(&ftys[i], &subst);
                    let arg_expected = if has_type_param(&expected_field) {
                        None
                    } else {
                        Some(expected_field.clone())
                    };
                    let arg_ty = self.check_expr(&args[i], arg_expected.as_ref());
                    infer_type_params(&ftys[i], &arg_ty, &mut subst);
                    let expected_after = substitute_type(&ftys[i], &subst);
                    if !is_compatible(&expected_after, &arg_ty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_TYPE_MISMATCH,
                                format!(
                                    "类型不匹配：期望 `{expected_after}`，实际找到 `{arg_ty}`"
                                ),
                            )
                            .with_primary(
                                args[i].span,
                                format!(
                                    "此处需要 `{expected_after}` 类型的值，但实际为 `{arg_ty}`"
                                ),
                            )
                            .with_secondary(callee_span, format!("构造 `{display}` 在此处"))
                            .with_note(format!(
                                "枚举变体 `{display}` 的第 {} 个字段期望类型为 `{expected_after}`",
                                i + 1
                            ))
                            .with_help("请检查构造枚举变体时传入的参数类型"),
                        );
                    }
                }
                for extra in args.iter().skip(ftys.len()) {
                    self.check_expr(extra, None);
                }
                let result_args: Vec<Type> = info
                    .generics
                    .iter()
                    .map(|g| subst.get(g).cloned().unwrap_or(Type::Unknown))
                    .collect();
                enum_instance_type(enum_name, result_args)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_call_args_generic(
        &mut self,
        display: &str,
        callee_span: Span,
        params: &[(String, Type)],
        ret: &Type,
        args: &[Expr],
        mut subst: HashMap<String, Type>,
        expected_ret: Option<&Type>,
    ) -> Type {
        if let Some(exp) = expected_ret {
            infer_type_params(ret, exp, &mut subst);
        }
        if args.len() != params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_ARG_COUNT,
                    format!(
                        "调用 `{display}` 时参数数量不匹配：期望 {} 个参数，实际提供了 {} 个",
                        params.len(),
                        args.len()
                    ),
                )
                .with_primary(
                    callee_span,
                    format!(
                        "`{display}` 需要 {} 个参数，但此处提供了 {} 个",
                        params.len(),
                        args.len()
                    ),
                )
                .with_note(format!(
                    "`{display}` 的参数列表：({})",
                    format_param_list(params)
                ))
                .with_help("请调整传入的参数个数，使其与函数/方法签名一致"),
            );
        }
        let checked = args.len().min(params.len());
        for i in 0..checked {
            let (pname, pty) = &params[i];
            let expected_p = substitute_type(pty, &subst);
            let arg = &args[i];
            let arg_expected = if has_type_param(&expected_p) {
                None
            } else {
                Some(expected_p.clone())
            };
            let arg_ty = self.check_expr(arg, arg_expected.as_ref());
            infer_type_params(pty, &arg_ty, &mut subst);
            let expected_after = substitute_type(pty, &subst);
            // 只读内建接口也可借用字串，不把普通 &字串 隐式转换为拥有所有权的字串。
            let borrowed_text = matches!(
                display,
                "字串.等于" | "读文件" | "写文件" | "调用命令" | "字串转整64"
            ) && expected_after == Type::String
                && matches!(&arg_ty, Type::Ref { inner, .. } if **inner == Type::String);
            if !borrowed_text && !is_compatible(&expected_after, &arg_ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_TYPE_MISMATCH,
                        format!("类型不匹配：期望 `{expected_after}`，实际找到 `{arg_ty}`"),
                    )
                    .with_primary(
                        arg.span,
                        format!("此处需要 `{expected_after}` 类型的参数，但实际为 `{arg_ty}`"),
                    )
                    .with_secondary(callee_span, format!("调用的 `{display}` 在此处"))
                    .with_note(format!(
                        "参数 `{pname}`（第 {} 个参数）期望类型为 `{expected_after}`",
                        i + 1
                    ))
                    .with_help("请检查参数类型，或改用与形参类型一致的表达式"),
                );
            }
        }
        for extra in args.iter().skip(params.len()) {
            self.check_expr(extra, None);
        }
        let mut names = HashSet::new();
        for (_, t) in params {
            collect_type_params(t, &mut names);
        }
        collect_type_params(ret, &mut names);
        for n in names {
            subst.entry(n).or_insert(Type::Unknown);
        }
        let result = substitute_type(ret, &subst);
        match expected_ret {
            Some(exp) => refine_with_expected(&result, exp),
            None => result,
        }
    }

    // ------------------------------------------------------------------
    // 方法调用、字段/索引访问与复合字面量
    // ------------------------------------------------------------------

    fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &Ident,
        args: &[Expr],
        expected: Option<&Type>,
    ) -> Type {
        let recv_ty = self.check_expr(receiver, None);
        let base = peel_autoderef(&recv_ty).clone();
        if matches!(base, Type::Error) {
            for a in args {
                self.check_expr(a, None);
            }
            return Type::Error;
        }
        if matches!(base, Type::Unknown | Type::TypeParam(_)) {
            for a in args {
                self.check_expr(a, None);
            }
            return Type::Unknown;
        }
        let key = method_key_for_type(&base);
        if let Some(sig) = self
            .hir
            .methods
            .get(&(key.clone(), method.name.clone()))
            .cloned()
        {
            let subst = type_param_map_for(&base, self.hir);
            let params: Vec<(String, Type)> = if sig.has_self {
                sig.params.iter().skip(1).cloned().collect()
            } else {
                sig.params.clone()
            };
            let display = format!("{key}.{}", method.name);
            return self.check_call_args_generic(
                &display,
                method.span,
                &params,
                &sig.ret,
                args,
                subst,
                expected,
            );
        }
        for a in args {
            self.check_expr(a, None);
        }
        let mut available: Vec<String> = self
            .hir
            .methods
            .keys()
            .filter(|(k, _)| k == &key)
            .map(|(_, m)| m.clone())
            .collect();
        available.sort();
        let mut diag = Diagnostic::error(
            ERR_NO_METHOD,
            format!("类型 `{base}` 上不存在方法 `{}`", method.name),
        )
        .with_primary(method.span, format!("未找到方法 `{}`", method.name))
        .with_secondary(receiver.span, format!("方法调用的接收者类型为 `{base}`"))
        .with_help(format!(
            "请检查方法名拼写，或在 `实现 {key}` 块中为该类型定义方法 `{}`",
            method.name
        ));
        if !available.is_empty() {
            diag = diag.with_note(format!(
                "类型 `{base}` 上可用的方法：{}",
                available
                    .iter()
                    .map(|m| format!("`{m}`"))
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }
        self.diagnostics.push(diag);
        Type::Error
    }

    fn check_field_access(&mut self, receiver: &Expr, field: &Ident) -> Type {
        let recv_ty = self.check_expr(receiver, None);
        let base = peel_autoderef(&recv_ty).clone();
        match &base {
            Type::Struct { name, args } => {
                let Some(info) = self.hir.structs.get(name).cloned() else {
                    self.diagnostics.push(
                        Diagnostic::error(ERR_UNKNOWN_ENUM, format!("未找到结构体 `{name}`"))
                            .with_primary(field.span, format!("结构体 `{name}` 未定义"))
                            .with_help("请检查结构体名称拼写是否正确"),
                    );
                    return Type::Error;
                };
                if let Some((_, fty)) = info.fields.iter().find(|(f, _)| f == &field.name).cloned()
                {
                    let mut map = HashMap::new();
                    for (g, a) in info.generics.iter().zip(args.iter()) {
                        map.insert(g.clone(), a.clone());
                    }
                    substitute_type(&fty, &map)
                } else {
                    let avail = info
                        .fields
                        .iter()
                        .map(|(f, _)| format!("`{f}`"))
                        .collect::<Vec<_>>()
                        .join("、");
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_UNKNOWN_FIELD,
                            format!("结构体 `{name}` 中不存在字段 `{}`", field.name),
                        )
                        .with_primary(field.span, format!("未找到字段 `{}`", field.name))
                        .with_secondary(receiver.span, format!("字段访问的接收者类型为 `{base}`"))
                        .with_note(format!("结构体 `{name}` 可用的字段：{avail}"))
                        .with_help("请检查字段名称拼写是否正确"),
                    );
                    Type::Error
                }
            }
            Type::Unknown | Type::TypeParam(_) => Type::Unknown,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_FIELD_ACCESS,
                        format!("类型 `{other}` 不支持字段访问 `{}`", field.name),
                    )
                    .with_primary(field.span, format!("类型 `{other}` 没有字段 `{}`", field.name))
                    .with_secondary(receiver.span, format!("接收者类型为 `{other}`"))
                    .with_help("只有结构体类型支持使用 `.字段名` 访问字段"),
                );
                Type::Error
            }
        }
    }

    fn check_tuple_index(&mut self, receiver: &Expr, index: usize, span: Span) -> Type {
        let recv_ty = self.check_expr(receiver, None);
        let base = peel_autoderef(&recv_ty).clone();
        match &base {
            Type::Tuple(elems) => {
                if let Some(t) = elems.get(index) {
                    t.clone()
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TUPLE_INDEX,
                            format!(
                                "元组索引 `{index}` 越界：元组只有 {} 个元素",
                                elems.len()
                            ),
                        )
                        .with_primary(span, format!("无法访问索引 {index}"))
                        .with_help(format!("有效的元组索引范围为 `0..{}`", elems.len())),
                    );
                    Type::Error
                }
            }
            Type::Unknown | Type::TypeParam(_) => Type::Unknown,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_TUPLE_INDEX,
                        format!("类型 `{other}` 不支持元组索引 `.{index}`"),
                    )
                    .with_primary(span, format!("类型 `{other}` 不是元组"))
                    .with_help("只有元组类型支持使用 `.0`、`.1` 等数字索引访问元素"),
                );
                Type::Error
            }
        }
    }

    fn check_index(&mut self, receiver: &Expr, index: &Expr, span: Span) -> Type {
        let recv_ty = self.check_expr(receiver, None);
        let index_ty = self.check_expr(index, None);
        if !(index_ty.is_integer()
            || matches!(index_ty, Type::Unknown | Type::TypeParam(_) | Type::Error))
        {
            self.push_mismatch(
                index.span,
                &Type::Int(IntWidth::I64),
                &index_ty,
                format!("索引表达式的类型必须为整数，实际为 `{index_ty}`"),
                "请使用整数类型的表达式作为索引",
            );
        }
        let base = peel_autoderef(&recv_ty).clone();
        match &base {
            Type::Vec(e) | Type::Slice(e) | Type::Array(e, _) => e.as_ref().clone(),
            Type::Str => Type::Char,
            Type::Unknown | Type::TypeParam(_) => Type::Unknown,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_INDEX,
                        format!("类型 `{other}` 不支持索引访问"),
                    )
                    .with_primary(span, format!("类型 `{other}` 不能使用 `[]` 进行索引"))
                    .with_note("仅 `向量<T>`、数组、切片与 `串片` 支持索引访问")
                    .with_help("请确认被索引的表达式类型是否正确"),
                );
                Type::Error
            }
        }
    }

    fn check_tuple_lit(
        &mut self,
        elems: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Type {
        let expected_elems: Option<Vec<Type>> = match expected {
            Some(Type::Tuple(tys)) => Some(tys.clone()),
            _ => None,
        };
        if let Some(exp) = &expected_elems {
            if exp.len() != elems.len() {
                self.push_mismatch(
                    span,
                    expected.unwrap_or(&Type::Unknown),
                    &Type::Tuple(vec![Type::Unknown; elems.len()]),
                    format!(
                        "元组长度不匹配：期望 {} 个元素，实际提供了 {} 个元素",
                        exp.len(),
                        elems.len()
                    ),
                    "请调整元组中元素的数量",
                );
            }
        }
        let mut tys = Vec::new();
        for (i, elem) in elems.iter().enumerate() {
            let exp = expected_elems
                .as_ref()
                .and_then(|v| v.get(i))
                .filter(|t| !has_type_param(t));
            let ty = self.check_expr(elem, exp);
            tys.push(ty);
        }
        Type::Tuple(tys)
    }

    fn check_array_lit(&mut self, elems: &[Expr], expected: Option<&Type>, span: Span) -> Type {
        let expected_elem: Option<Type> = match expected {
            Some(Type::Array(e, _)) | Some(Type::Slice(e)) => Some(e.as_ref().clone()),
            _ => None,
        };
        if elems.is_empty() {
            match expected {
                Some(Type::Slice(e)) => return Type::Slice(e.clone()),
                Some(Type::Array(e, _)) => return Type::Array(e.clone(), 0),
                _ => {}
            }
            self.diagnostics.push(
                Diagnostic::error(ERR_MISSING_TYPE, "无法推导空数组字面量的元素类型")
                    .with_primary(span, "空数组 `[]` 缺少元素类型信息")
                    .with_help("请为变量添加类型标注，例如 `让 x: [整64; 0] = [];`"),
            );
            return Type::Array(Box::new(Type::Unknown), 0);
        }
        let mut elem_ty: Option<Type> = expected_elem.clone();
        for elem in elems {
            let exp = elem_ty.clone().filter(|t| !has_type_param(t));
            let ty = self.check_expr(elem, exp.as_ref());
            let current = elem_ty.clone();
            match current {
                None => {
                    elem_ty = Some(ty);
                }
                Some(Type::Unknown) => {
                    if !matches!(ty, Type::Unknown) {
                        elem_ty = Some(ty);
                    }
                }
                Some(et) => {
                    if !is_compatible(&et, &ty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_TYPE_MISMATCH,
                                format!("类型不匹配：期望 `{et}`，实际找到 `{ty}`"),
                            )
                            .with_primary(
                                elem.span,
                                format!("数组元素类型不一致：期望 `{et}`，实际为 `{ty}`"),
                            )
                            .with_note("数组字面量中的所有元素必须具有相同的类型")
                            .with_help("请统一数组元素的类型，或使用元组来存储不同类型的数据"),
                        );
                    }
                }
            }
        }
        let final_elem = elem_ty.unwrap_or(Type::Unknown);
        match expected {
            Some(Type::Slice(_)) => Type::Slice(Box::new(final_elem)),
            _ => Type::Array(Box::new(final_elem), elems.len()),
        }
    }

    fn check_array_repeat(
        &mut self,
        value: &Expr,
        count: &Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Type {
        let expected_elem = match expected {
            Some(Type::Array(e, _)) | Some(Type::Slice(e)) => Some(e.as_ref().clone()),
            _ => None,
        };
        let val_ty = self.check_expr(
            value,
            expected_elem.as_ref().filter(|t| !has_type_param(t)),
        );
        let count_ty = self.check_expr(count, None);
        if !(count_ty.is_integer()
            || matches!(count_ty, Type::Unknown | Type::TypeParam(_) | Type::Error))
        {
            self.push_mismatch(
                count.span,
                &Type::UInt(IntWidth::Isize),
                &count_ty,
                format!("数组重复长度必须为整数类型，实际为 `{count_ty}`"),
                "请使用非负整数字面量作为数组重复长度",
            );
        }
        let len = match &count.kind {
            ExprKind::IntLit(v) if *v >= 0 => *v as usize,
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(ERR_MISSING_TYPE, "数组重复长度必须为编译期整数字面量")
                        .with_primary(count.span, "无法在编译期确定该重复次数")
                        .with_help("请使用非负整数字面量作为 `[值; 长度]` 中的长度"),
                );
                0
            }
        };
        let _ = span;
        Type::Array(Box::new(val_ty), len)
    }

    fn check_struct_lit(
        &mut self,
        path: &Path,
        fields: &[xiuyu_ast::StructLitField],
        expected: Option<&Type>,
        span: Span,
    ) -> Type {
        let name = path.last_name().unwrap_or("").to_string();
        let Some(info) = self.hir.structs.get(&name).cloned() else {
            self.diagnostics.push(
                Diagnostic::error(ERR_UNKNOWN_ENUM, format!("未找到结构体 `{name}`"))
                    .with_primary(path.span, format!("结构体 `{name}` 未定义"))
                    .with_note("结构体字面量只能用于已定义的结构体类型")
                    .with_help("请检查结构体名称拼写是否正确，或先定义该结构体"),
            );
            for f in fields {
                self.check_expr(&f.value, None);
            }
            return Type::Error;
        };
        let explicit = path
            .segments
            .last()
            .map(|s| s.generics.clone())
            .unwrap_or_default();
        let mut generic_args: Vec<Type> = Vec::new();
        for g in &explicit {
            generic_args.push(self.lower_ty_ast(g));
        }
        if generic_args.is_empty() {
            if let Some(Type::Struct {
                name: ename,
                args: eargs,
            }) = expected
            {
                if ename == &name && eargs.len() == info.generics.len() {
                    generic_args = eargs.clone();
                }
            }
        }
        while generic_args.len() < info.generics.len() {
            generic_args.push(Type::Unknown);
        }
        generic_args.truncate(info.generics.len());
        let mut map = HashMap::new();
        for (g, a) in info.generics.iter().zip(generic_args.iter()) {
            map.insert(g.clone(), a.clone());
        }
        let mut seen: HashMap<String, Span> = HashMap::new();
        for field in fields {
            if let Some(prev) = seen.insert(field.name.name.clone(), field.span) {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_DUPLICATE,
                        format!(
                            "结构体字面量 `{name}` 中字段 `{}` 被重复初始化",
                            field.name.name
                        ),
                    )
                    .with_primary(field.span, "该字段在此处被重复指定")
                    .with_secondary(prev, "首次初始化位于此处")
                    .with_help("请删除重复的字段初始化"),
                );
            }
            if let Some((_, fty)) = info
                .fields
                .iter()
                .find(|(f, _)| f == &field.name.name)
                .cloned()
            {
                let expected_field = substitute_type(&fty, &map);
                let val_expected = if has_type_param(&expected_field) {
                    None
                } else {
                    Some(expected_field.clone())
                };
                let val_ty = self.check_expr(&field.value, val_expected.as_ref());
                infer_type_params(&fty, &val_ty, &mut map);
                let expected_after = substitute_type(&fty, &map);
                if !is_compatible(&expected_after, &val_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!("类型不匹配：期望 `{expected_after}`，实际找到 `{val_ty}`"),
                        )
                        .with_primary(
                            field.value.span,
                            format!(
                                "字段 `{}` 期望类型 `{expected_after}`，但实际初始化为 `{val_ty}`",
                                field.name.name
                            ),
                        )
                        .with_secondary(
                            field.name.span,
                            format!("结构体 `{name}` 的字段 `{}` 在此处初始化", field.name.name),
                        )
                        .with_note(format!(
                            "结构体 `{name}` 的字段 `{}` 声明类型为 `{expected_after}`",
                            field.name.name
                        ))
                        .with_help("请提供与字段声明类型一致的初始化表达式"),
                    );
                }
            } else {
                let avail = info
                    .fields
                    .iter()
                    .map(|(f, _)| format!("`{f}`"))
                    .collect::<Vec<_>>()
                    .join("、");
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_UNKNOWN_FIELD,
                        format!("结构体 `{name}` 中不存在字段 `{}`", field.name.name),
                    )
                    .with_primary(field.name.span, format!("未找到字段 `{}`", field.name.name))
                    .with_note(format!("结构体 `{name}` 可用的字段：{avail}"))
                    .with_help("请检查字段名称拼写是否正确"),
                );
                self.check_expr(&field.value, None);
            }
        }
        let missing: Vec<String> = info
            .fields
            .iter()
            .filter(|(f, _)| !seen.contains_key(f))
            .map(|(f, _)| format!("`{f}`"))
            .collect();
        if !missing.is_empty() {
            let first = missing[0].trim_matches('`').to_string();
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_MISSING_FIELD,
                    format!(
                        "结构体字面量 `{name}` 缺少字段：{}",
                        missing.join("、")
                    ),
                )
                .with_primary(span, format!("缺少 {} 个必填字段", missing.len()))
                .with_note(format!("结构体 `{name}` 的所有字段都必须在字面量中初始化"))
                .with_help(format!("请补充缺失字段的初始化，例如 `{first}: ...`")),
            );
        }
        let final_args: Vec<Type> = info
            .generics
            .iter()
            .map(|g| map.get(g).cloned().unwrap_or(Type::Unknown))
            .collect();
        Type::Struct {
            name,
            args: final_args,
        }
    }

    fn check_range_elem(
        &mut self,
        start: &Option<Box<Expr>>,
        end: &Option<Box<Expr>>,
        _inclusive: bool,
    ) -> Type {
        let mut elem = Type::Int(IntWidth::I64);
        match (start, end) {
            (Some(s), Some(e)) => {
                let s_lit = matches!(s.kind, ExprKind::IntLit(_) | ExprKind::FloatLit(_));
                let e_lit = matches!(e.kind, ExprKind::IntLit(_) | ExprKind::FloatLit(_));
                let (st, et) = if s_lit && !e_lit {
                    let et = self.check_expr(e, None);
                    let exp_s = if matches!(s.kind, ExprKind::IntLit(_)) && et.is_integer() {
                        Some(et.clone())
                    } else {
                        None
                    };
                    let st = self.check_expr(s, exp_s.as_ref());
                    (st, et)
                } else {
                    let st = self.check_expr(s, None);
                    let exp_e = if st.is_integer() {
                        Some(st.clone())
                    } else {
                        None
                    };
                    let et = self.check_expr(e, exp_e.as_ref());
                    (st, et)
                };
                if !is_compatible(&st, &et) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!("范围表达式两端类型不一致：期望 `{st}`，实际找到 `{et}`"),
                        )
                        .with_primary(
                            e.span,
                            format!("范围右端类型 `{et}` 与左端类型 `{st}` 不一致"),
                        )
                        .with_secondary(s.span, format!("左端类型为 `{st}`"))
                        .with_help("范围表达式两端必须为相同的整数或字符类型"),
                    );
                }
                elem = if matches!(st, Type::Unknown | Type::Error) {
                    et
                } else {
                    st
                };
            }
            (Some(s), None) => {
                elem = self.check_expr(s, None);
            }
            (None, Some(e)) => {
                elem = self.check_expr(e, None);
            }
            (None, None) => {}
        }
        let ok = elem.is_integer()
            || matches!(
                elem,
                Type::Char | Type::Unknown | Type::TypeParam(_) | Type::Error
            );
        if !ok {
            let span = start
                .as_ref()
                .map(|s| s.span)
                .or_else(|| end.as_ref().map(|e| e.span))
                .unwrap_or(Span::DUMMY);
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_UNSUPPORTED_OP,
                    format!("不支持对类型 `{elem}` 使用范围运算符 `..`"),
                )
                .with_primary(span, format!("类型 `{elem}` 不能用于范围表达式"))
                .with_note("范围表达式仅支持整数类型与字符类型")
                .with_help("请使用整数或字符作为范围的边界"),
            );
            return Type::Error;
        }
        elem
    }

    // ------------------------------------------------------------------
    // 控制流、闭包与内置宏
    // ------------------------------------------------------------------

    fn check_if(
        &mut self,
        cond: &Expr,
        then_block: &Block,
        else_branch: Option<&Expr>,
        expected: Option<&Type>,
    ) -> Type {
        let cond_ty = self.check_expr(cond, Some(&Type::Bool));
        if !is_compatible(&Type::Bool, &cond_ty) {
            self.push_mismatch(
                cond.span,
                &Type::Bool,
                &cond_ty,
                format!("`如果` 的条件必须为 `布尔` 类型，实际为 `{cond_ty}`"),
                "请使用比较表达式、布尔变量或逻辑运算作为条件",
            );
        }
        let then_ty = self.check_block(then_block, expected);
        match else_branch {
            Some(else_expr) => {
                let else_ty = self.check_expr(else_expr, Some(&then_ty));
                match merge_types(&then_ty, &else_ty) {
                    Some(t) => t,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_TYPE_MISMATCH,
                                format!("类型不匹配：期望 `{then_ty}`，实际找到 `{else_ty}`"),
                            )
                            .with_primary(
                                else_expr.span,
                                format!("`否则` 分支类型为 `{else_ty}`，与 `如果` 分支的 `{then_ty}` 不一致"),
                            )
                            .with_secondary(
                                then_block.span,
                                format!("`如果` 分支类型为 `{then_ty}`"),
                            )
                            .with_note("`如果` 与 `否则` 两个分支必须具有相同的类型")
                            .with_help("请调整两个分支的表达式，使其产生相同的类型"),
                        );
                        then_ty
                    }
                }
            }
            None => {
                if !is_compatible(&Type::Unit, &then_ty)
                    && !matches!(then_ty, Type::Unknown | Type::Never | Type::Error)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!(
                                "`如果` 表达式缺少 `否则` 分支，分支类型必须为 `空`，实际为 `{then_ty}`"
                            ),
                        )
                        .with_primary(
                            then_block.span,
                            format!("该分支产生 `{then_ty}` 类型的值，但没有对应的 `否则` 分支"),
                        )
                        .with_note("不带 `否则` 的 `如果` 表达式类型为 `空`，因此 `如果` 分支也必须是 `空` 类型")
                        .with_help("请为 `如果` 添加 `否则` 分支，或在分支末尾表达式后添加分号使其类型为 `空`"),
                    );
                }
                Type::Unit
            }
        }
    }

    fn check_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        expected: Option<&Type>,
        span: Span,
    ) -> Type {
        let scrut_ty = self.check_expr(scrutinee, None);
        let mut result_ty: Option<Type> = None;
        for arm in arms {
            self.scopes.push();
            self.check_pattern(&arm.pattern, &scrut_ty, false);
            if let Some(guard) = &arm.guard {
                let gty = self.check_expr(guard, Some(&Type::Bool));
                if !is_compatible(&Type::Bool, &gty) {
                    self.push_mismatch(
                        guard.span,
                        &Type::Bool,
                        &gty,
                        format!("匹配守卫必须为 `布尔` 类型，实际为 `{gty}`"),
                        "请使用布尔表达式作为匹配守卫",
                    );
                }
            }
            let arm_expected = match &result_ty {
                Some(t) => Some(t.clone()),
                None => expected.cloned(),
            };
            let body_ty = self.check_expr(&arm.body, arm_expected.as_ref());
            self.scopes.pop();
            match &result_ty {
                None => result_ty = Some(body_ty),
                Some(prev) => {
                    if let Some(merged) = merge_types(prev, &body_ty) {
                        result_ty = Some(merged);
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_TYPE_MISMATCH,
                                format!("类型不匹配：期望 `{prev}`，实际找到 `{body_ty}`"),
                            )
                            .with_primary(
                                arm.body.span,
                                format!("匹配分支类型不一致：期望 `{prev}`，实际为 `{body_ty}`"),
                            )
                            .with_secondary(arm.span, "该匹配分支位于此处")
                            .with_note("`匹配` 表达式的所有分支必须产生相同的类型")
                            .with_help("请调整各分支的表达式类型使其一致"),
                        );
                    }
                }
            }
        }
        self.check_match_coverage(&scrut_ty, arms, span);
        result_ty.unwrap_or(Type::Never)
    }

    fn check_loop(&mut self, body: &Block) -> Type {
        self.loop_stack.push(LoopCtx {
            is_loop_expr: true,
            has_break: false,
            break_ty: None,
        });
        let _ = self.check_block(body, None);
        match self.loop_stack.pop() {
            Some(c) => {
                if let Some(t) = c.break_ty {
                    t
                } else if c.has_break {
                    Type::Unit
                } else {
                    Type::Never
                }
            }
            None => Type::Never,
        }
    }

    fn check_while(&mut self, cond: &Expr, body: &Block) -> Type {
        let cond_ty = self.check_expr(cond, Some(&Type::Bool));
        if !is_compatible(&Type::Bool, &cond_ty) {
            self.push_mismatch(
                cond.span,
                &Type::Bool,
                &cond_ty,
                format!("`当` 循环的条件必须为 `布尔` 类型，实际为 `{cond_ty}`"),
                "请使用比较表达式或布尔变量作为循环条件",
            );
        }
        self.loop_stack.push(LoopCtx {
            is_loop_expr: false,
            has_break: false,
            break_ty: None,
        });
        let _ = self.check_block(body, None);
        self.loop_stack.pop();
        Type::Unit
    }

    fn check_for(&mut self, pattern: &Pattern, iter: &Expr, body: &Block) -> Type {
        let elem_ty = if let ExprKind::Range {
            start,
            end,
            inclusive,
        } = &iter.kind
        {
            let e = self.check_range_elem(start, end, *inclusive);
            self.expr_types
                .insert((iter.span.start, iter.span.end), Type::Unknown);
            e
        } else {
            let it_ty = self.check_expr(iter, None);
            self.iter_elem_type(&it_ty, iter.span)
        };
        self.scopes.push();
        self.loop_stack.push(LoopCtx {
            is_loop_expr: false,
            has_break: false,
            break_ty: None,
        });
        self.check_pattern(pattern, &elem_ty, false);
        let _ = self.check_block(body, None);
        self.loop_stack.pop();
        self.scopes.pop();
        Type::Unit
    }

    fn iter_elem_type(&mut self, ty: &Type, span: Span) -> Type {
        match peel_autoderef(ty) {
            Type::Vec(e) | Type::Slice(e) | Type::Array(e, _) => e.as_ref().clone(),
            Type::String | Type::Str => Type::Char,
            Type::Unknown | Type::TypeParam(_) => Type::Unknown,
            Type::Error => Type::Error,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_NOT_ITERABLE,
                        format!("类型 `{other}` 不支持迭代"),
                    )
                    .with_primary(span, format!("`对于` 循环无法迭代类型 `{other}`"))
                    .with_note("`对于 .. 在 ..` 循环支持范围表达式、数组、切片与 `向量<T>`")
                    .with_help("请改用范围循环（如 `0..长度`），或迭代向量/数组"),
                );
                Type::Error
            }
        }
    }

    fn check_return(&mut self, value: Option<&Expr>, span: Span) -> Type {
        if !self.in_function {
            if let Some(v) = value {
                let _ = self.check_expr(v, None);
            }
            self.diagnostics.push(
                Diagnostic::error(ERR_CONTROL_FLOW, "`返回` 只能用于函数或方法内部")
                    .with_primary(span, "此处不在函数体内")
                    .with_help("请将 `返回` 移入函数或方法体中"),
            );
            return Type::Never;
        }
        let ret_ty = self.ret_ty.clone();
        match value {
            Some(v) => {
                let expected = if matches!(ret_ty, Type::Unknown) {
                    None
                } else {
                    Some(ret_ty.clone())
                };
                let val_ty = self.check_expr(v, expected.as_ref());
                if !is_compatible(&ret_ty, &val_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!("返回类型不匹配：期望 `{ret_ty}`，实际找到 `{val_ty}`"),
                        )
                        .with_primary(
                            v.span,
                            format!("此处返回 `{val_ty}`，但函数声明返回 `{ret_ty}`"),
                        )
                        .with_note(format!(
                            "当前函数 `{}` 的返回类型为 `{ret_ty}`",
                            self.fn_name
                        ))
                        .with_help("请修改返回表达式的类型，或调整函数声明的返回类型"),
                    );
                }
            }
            None => {
                if !matches!(ret_ty, Type::Unit | Type::Unknown | Type::Error)
                    && !is_compatible(&ret_ty, &Type::Unit)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_TYPE_MISMATCH,
                            format!(
                                "返回类型不匹配：函数 `{}` 声明返回 `{ret_ty}`，但此处没有返回任何值",
                                self.fn_name
                            ),
                        )
                        .with_primary(span, format!("此处缺少类型为 `{ret_ty}` 的返回值"))
                        .with_note(format!(
                            "当前函数 `{}` 的返回类型为 `{ret_ty}`",
                            self.fn_name
                        ))
                        .with_help("请在 `返回` 后添加返回值，或将函数返回类型改为 `空`"),
                    );
                }
            }
        }
        Type::Never
    }

    fn check_break(&mut self, value: Option<&Expr>, span: Span) -> Type {
        if self.loop_stack.is_empty() {
            if let Some(v) = value {
                let _ = self.check_expr(v, None);
            }
            self.diagnostics.push(
                Diagnostic::error(ERR_CONTROL_FLOW, "`跳出` 只能用于循环内部")
                    .with_primary(span, "此处不在任何循环体内")
                    .with_help("请确保 `跳出` 位于 `循环`、`当` 或 `对于` 循环体内"),
            );
            return Type::Never;
        }
        let idx = self.loop_stack.len() - 1;
        let is_loop_expr = self.loop_stack[idx].is_loop_expr;
        let existing = self.loop_stack[idx].break_ty.clone();
        if let Some(v) = value {
            if !is_loop_expr {
                let _ = self.check_expr(v, None);
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_CONTROL_FLOW,
                        "`跳出` 不允许携带值，除非位于 `循环` 表达式中",
                    )
                    .with_primary(span, "`当` 与 `对于` 循环中的 `跳出` 不能返回值")
                    .with_help("如需返回循环结果，请改用 `循环` 表达式，或先给变量赋值再 `跳出`"),
                );
                self.loop_stack[idx].has_break = true;
            } else {
                let val_ty = self.check_expr(v, existing.as_ref());
                match existing {
                    Some(prev) => {
                        if let Some(merged) = merge_types(&prev, &val_ty) {
                            self.loop_stack[idx].break_ty = Some(merged);
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    ERR_TYPE_MISMATCH,
                                    format!("类型不匹配：期望 `{prev}`，实际找到 `{val_ty}`"),
                                )
                                .with_primary(
                                    v.span,
                                    format!(
                                        "`跳出` 的值类型不一致：期望 `{prev}`，实际为 `{val_ty}`"
                                    ),
                                )
                                .with_note("同一个 `循环` 中所有 `跳出` 携带的值必须具有相同类型")
                                .with_help("请统一各 `跳出` 返回值的类型"),
                            );
                        }
                        self.loop_stack[idx].has_break = true;
                    }
                    None => {
                        self.loop_stack[idx].break_ty = Some(val_ty);
                        self.loop_stack[idx].has_break = true;
                    }
                }
            }
        } else {
            if is_loop_expr {
                match existing {
                    Some(prev) => {
                        if !is_compatible(&prev, &Type::Unit) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    ERR_TYPE_MISMATCH,
                                    format!("类型不匹配：期望 `{prev}`，实际找到 `空`"),
                                )
                                .with_primary(
                                    span,
                                    format!(
                                        "不带值的 `跳出` 类型为 `空`，与先前 `跳出` 值的类型 `{prev}` 不一致"
                                    ),
                                )
                                .with_help("请统一 `跳出` 是否携带值以及值的类型"),
                            );
                        }
                    }
                    None => {
                        self.loop_stack[idx].break_ty = Some(Type::Unit);
                    }
                }
            }
            self.loop_stack[idx].has_break = true;
        }
        Type::Never
    }

    fn check_closure(
        &mut self,
        params: &[(Ident, Option<TypeExpr>)],
        ret_ty: Option<&TypeExpr>,
        body: &Expr,
        expected: Option<&Type>,
    ) -> Type {
        let expected_fn: Option<(Vec<Type>, Type)> = match expected {
            Some(Type::Fn { params: ep, ret }) => Some((ep.clone(), ret.as_ref().clone())),
            _ => None,
        };
        let mut param_infos: Vec<(String, Type, Span)> = Vec::new();
        for (idx, (ident, ann)) in params.iter().enumerate() {
            let ty = match ann {
                Some(te) => self.lower_ty_ast(te),
                None => expected_fn
                    .as_ref()
                    .and_then(|(ps, _)| ps.get(idx).cloned())
                    .unwrap_or(Type::Unknown),
            };
            param_infos.push((ident.name.clone(), ty, ident.span));
        }
        let declared_ret = ret_ty.map(|t| self.lower_ty_ast(t));
        let expected_ret_ctx = declared_ret
            .clone()
            .or_else(|| expected_fn.as_ref().map(|(_, r)| r.clone()));

        let saved_ret = self.ret_ty.clone();
        let saved_loops = std::mem::take(&mut self.loop_stack);
        let saved_in_fn = self.in_function;
        self.ret_ty = expected_ret_ctx.clone().unwrap_or(Type::Unknown);
        self.in_function = true;
        self.scopes.push();
        for (name, ty, span) in &param_infos {
            self.define_var(name, ty.clone(), false, *span);
        }
        let body_ty = self.check_expr(body, expected_ret_ctx.as_ref());
        let ret = match (&declared_ret, &expected_ret_ctx) {
            (Some(d), _) => {
                if !is_compatible(d, &body_ty) {
                    self.push_mismatch(
                        body.span,
                        d,
                        &body_ty,
                        format!("闭包返回类型不匹配：期望 `{d}`，实际找到 `{body_ty}`"),
                        "请修改闭包体，或调整闭包的返回类型标注",
                    );
                }
                d.clone()
            }
            (None, Some(exp)) => {
                if !is_compatible(exp, &body_ty) {
                    self.push_mismatch(
                        body.span,
                        exp,
                        &body_ty,
                        format!("闭包返回类型不匹配：期望 `{exp}`，实际找到 `{body_ty}`"),
                        "请修改闭包体，使其返回与上下文期望一致的类型",
                    );
                }
                exp.clone()
            }
            (None, None) => {
                if matches!(body_ty, Type::Never) && !matches!(self.ret_ty, Type::Unknown) {
                    self.ret_ty.clone()
                } else {
                    body_ty
                }
            }
        };
        self.scopes.pop();
        self.ret_ty = saved_ret;
        self.loop_stack = saved_loops;
        self.in_function = saved_in_fn;
        Type::Fn {
            params: param_infos.into_iter().map(|(_, t, _)| t).collect(),
            ret: Box::new(ret),
        }
    }

    fn check_macro_call(
        &mut self,
        name: &Ident,
        args: &[Expr],
        expected: Option<&Type>,
    ) -> Type {
        match name.name.as_str() {
            "打印" | "打印行" => {
                for a in args {
                    self.check_expr(a, None);
                }
                Type::Unit
            }
            "格式化" => {
                for a in args {
                    self.check_expr(a, None);
                }
                Type::String
            }
            "断言" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_ARG_COUNT,
                            format!(
                                "宏 `断言!` 的参数数量不匹配：期望 1 个参数，实际提供了 {} 个",
                                args.len()
                            ),
                        )
                        .with_primary(name.span, format!("`断言!` 需要 1 个条件参数，此处提供了 {} 个", args.len()))
                        .with_help("请以 `断言!(条件)` 的形式调用该宏"),
                    );
                }
                if let Some(a) = args.first() {
                    let t = self.check_expr(a, Some(&Type::Bool));
                    if !is_compatible(&Type::Bool, &t) {
                        self.push_mismatch(
                            a.span,
                            &Type::Bool,
                            &t,
                            format!("`断言!` 的条件必须为 `布尔` 类型，实际为 `{t}`"),
                            "请传入布尔表达式作为断言条件",
                        );
                    }
                }
                for extra in args.iter().skip(1) {
                    self.check_expr(extra, None);
                }
                Type::Unit
            }
            "断言相等" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            ERR_ARG_COUNT,
                            format!(
                                "宏 `断言相等!` 的参数数量不匹配：期望 2 个参数，实际提供了 {} 个",
                                args.len()
                            ),
                        )
                        .with_primary(name.span, format!("`断言相等!` 需要 2 个参数，此处提供了 {} 个", args.len()))
                        .with_help("请以 `断言相等!(左值, 右值)` 的形式调用该宏"),
                    );
                }
                let t1 = args.first().map(|a| self.check_expr(a, None));
                let t2 = args.get(1).map(|a| self.check_expr(a, None));
                if let (Some(a), Some(t1), Some(b), Some(t2)) =
                    (args.first(), &t1, args.get(1), &t2)
                {
                    if !is_compatible(t1, t2) && !is_compatible(t2, t1) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                ERR_TYPE_MISMATCH,
                                format!("`断言相等!` 两侧类型不一致：`{t1}` 与 `{t2}`"),
                            )
                            .with_primary(b.span, format!("右侧类型为 `{t2}`"))
                            .with_secondary(a.span, format!("左侧类型为 `{t1}`"))
                            .with_note("`断言相等!` 要求待比较的两个表达式具有可比较的相同类型")
                            .with_help("请确保两侧表达式类型一致"),
                        );
                    }
                }
                for extra in args.iter().skip(2) {
                    self.check_expr(extra, None);
                }
                Type::Unit
            }
            "向量" => {
                let expected_elem = match expected {
                    Some(Type::Vec(e)) | Some(Type::Slice(e)) | Some(Type::Array(e, _)) => {
                        Some(e.as_ref().clone())
                    }
                    _ => None,
                };
                let mut elem_ty: Option<Type> =
                    expected_elem.filter(|t| !has_type_param(t));
                for arg in args {
                    let exp = elem_ty.clone().filter(|t| !has_type_param(t));
                    let ty = self.check_expr(arg, exp.as_ref());
                    let current = elem_ty.clone();
                    match current {
                        None => {
                            if !matches!(ty, Type::Unknown) {
                                elem_ty = Some(ty);
                            }
                        }
                        Some(et) => {
                            if !is_compatible(&et, &ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        ERR_TYPE_MISMATCH,
                                        format!("类型不匹配：期望 `{et}`，实际找到 `{ty}`"),
                                    )
                                    .with_primary(
                                        arg.span,
                                        format!(
                                            "`向量!` 宏中的元素类型不一致：期望 `{et}`，实际为 `{ty}`"
                                        ),
                                    )
                                    .with_note("`向量![...]` 中所有元素的类型必须一致")
                                    .with_help("请统一向量元素的类型，或为变量添加明确的类型标注"),
                                );
                            }
                        }
                    }
                }
                let elem = elem_ty.unwrap_or(Type::Unknown);
                Type::Vec(Box::new(elem))
            }
            "恐慌" => {
                for a in args {
                    self.check_expr(a, None);
                }
                Type::Never
            }
            other => {
                for a in args {
                    self.check_expr(a, None);
                }
                self.diagnostics.push(
                    Diagnostic::error(ERR_UNKNOWN_MACRO, format!("未知的内置宏 `{other}!`"))
                        .with_primary(name.span, format!("未找到宏 `{other}!`"))
                        .with_note("锈语内置宏包括：`打印!`、`打印行!`、`格式化!`、`向量!`、`断言!`、`断言相等!`、`恐慌!`")
                        .with_help("请检查宏名称拼写是否正确"),
                );
                Type::Unknown
            }
        }
    }

    // ------------------------------------------------------------------
    // 模式检查
    // ------------------------------------------------------------------

    fn pattern_mismatch(&mut self, span: Span, expected: &Type, found_desc: &str) {
        self.diagnostics.push(
            Diagnostic::error(
                ERR_TYPE_MISMATCH,
                format!(
                    "模式类型不匹配：被匹配值的类型为 `{expected}`，无法使用{found_desc}"
                ),
            )
            .with_primary(span, format!("{found_desc}不能匹配 `{expected}` 类型的值"))
            .with_help("请检查 `匹配` 的待匹配值类型与各分支模式是否一致"),
        );
    }

    fn ident_is_unit_variant(&self, expected: &Type, name: &str) -> bool {
        match peel_refs(expected) {
            Type::Option(_) => name == "无",
            Type::Result(_, _) => false,
            Type::Enum { name: ename, .. } => self.hir.enums.get(ename).is_some_and(|info| {
                info.variants
                    .iter()
                    .any(|(v, ftys)| v == name && ftys.is_empty())
            }),
            _ => false,
        }
    }

    fn check_pattern(&mut self, pat: &Pattern, expected: &Type, default_mut: bool) -> Type {
        match &pat.kind {
            PatternKind::Wildcard => expected.clone(),
            PatternKind::Ident {
                is_mut,
                is_ref,
                name,
            } => {
                if self.ident_is_unit_variant(expected, &name.name) {
                    return expected.clone();
                }
                let ty = if *is_ref {
                    Type::Ref {
                        is_mut: false,
                        inner: Box::new(expected.clone()),
                    }
                } else {
                    expected.clone()
                };
                self.define_var(&name.name, ty.clone(), *is_mut || default_mut, name.span);
                ty
            }
            PatternKind::IntLit(_) => {
                match expected {
                    Type::Int(_) | Type::UInt(_) => expected.clone(),
                    Type::Unknown | Type::Error | Type::TypeParam(_) => {
                        Type::Int(IntWidth::I64)
                    }
                    other => {
                        self.pattern_mismatch(pat.span, other, "整数字面量模式");
                        Type::Int(IntWidth::I64)
                    }
                }
            }
            PatternKind::BoolLit(_) => {
                if !is_compatible(&Type::Bool, expected) {
                    self.pattern_mismatch(pat.span, expected, "布尔字面量模式");
                }
                Type::Bool
            }
            PatternKind::CharLit(_) => {
                if !is_compatible(&Type::Char, expected) {
                    self.pattern_mismatch(pat.span, expected, "字符字面量模式");
                }
                Type::Char
            }
            PatternKind::StringLit(_) => {
                if !(is_string_like(expected)
                    || matches!(expected, Type::Unknown | Type::Error | Type::TypeParam(_)))
                {
                    self.pattern_mismatch(pat.span, expected, "字符串字面量模式");
                }
                if is_string_like(expected) {
                    expected.clone()
                } else {
                    string_lit_ty()
                }
            }
            PatternKind::Tuple(pats) => match peel_refs(expected) {
                Type::Tuple(elems) if elems.len() == pats.len() => {
                    for (p, t) in pats.iter().zip(elems.iter()) {
                        self.check_pattern(p, t, default_mut);
                    }
                    expected.clone()
                }
                Type::Unknown | Type::Error | Type::TypeParam(_) => {
                    for p in pats {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                    expected.clone()
                }
                Type::Tuple(elems) => {
                    let found = format!("长度为 {} 的元组模式", pats.len());
                    self.pattern_mismatch(pat.span, expected, &found);
                    for (i, p) in pats.iter().enumerate() {
                        let t = elems.get(i).cloned().unwrap_or(Type::Unknown);
                        self.check_pattern(p, &t, default_mut);
                    }
                    expected.clone()
                }
                _ => {
                    self.pattern_mismatch(pat.span, expected, "元组模式");
                    for p in pats {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                    expected.clone()
                }
            },
            PatternKind::Variant { path, fields } => {
                let variant_name = path.last_name().unwrap_or("").to_string();
                self.check_variant_pattern(&variant_name, fields, expected, pat.span, default_mut)
            }
            PatternKind::Struct { path, fields, rest } => {
                self.check_struct_pattern(path, fields, *rest, expected, pat.span, default_mut)
            }
            PatternKind::Or(pats) => {
                for p in pats {
                    self.check_pattern(p, expected, default_mut);
                }
                expected.clone()
            }
            PatternKind::Range {
                start,
                end,
                inclusive: _,
            } => {
                let base = peel_refs(expected).clone();
                let valid = base.is_integer()
                    || matches!(
                        base,
                        Type::Char | Type::Unknown | Type::Error | Type::TypeParam(_)
                    );
                if !valid {
                    self.pattern_mismatch(pat.span, &base, "范围模式");
                }
                let elem = if base.is_integer() || matches!(base, Type::Char) {
                    base.clone()
                } else {
                    Type::Int(IntWidth::I64)
                };
                self.check_pattern(start, &elem, default_mut);
                self.check_pattern(end, &elem, default_mut);
                expected.clone()
            }
        }
    }

    fn check_variant_fields(
        &mut self,
        fields: &[Pattern],
        field_tys: &[Type],
        variant_name: &str,
        span: Span,
        default_mut: bool,
    ) {
        if fields.len() != field_tys.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    ERR_TYPE_MISMATCH,
                    format!(
                        "变体 `{variant_name}` 需要 {} 个字段，但模式中提供了 {} 个字段",
                        field_tys.len(),
                        fields.len()
                    ),
                )
                .with_primary(span, format!("变体 `{variant_name}` 的字段数量不匹配"))
                .with_note("枚举变体模式需要为变体的每个字段提供一个子模式")
                .with_help("请调整模式中字段的数量，使其与变体声明一致"),
            );
        }
        for (i, p) in fields.iter().enumerate() {
            let t = field_tys.get(i).cloned().unwrap_or(Type::Unknown);
            self.check_pattern(p, &t, default_mut);
        }
    }

    fn variant_pattern_unknown_error(
        &mut self,
        enum_name: &str,
        variant_name: &str,
        available: &[&str],
        span: Span,
    ) {
        let mut diag = Diagnostic::error(
            ERR_UNKNOWN_VARIANT,
            format!("枚举 `{enum_name}` 中不存在变体 `{variant_name}`"),
        )
        .with_primary(span, format!("未找到枚举变体 `{variant_name}`"))
        .with_help("请检查变体名称拼写是否正确");
        if !available.is_empty() {
            let list = available
                .iter()
                .map(|v| format!("`{v}`"))
                .collect::<Vec<_>>()
                .join("、");
            diag = diag.with_note(format!("枚举 `{enum_name}` 可用的变体：{list}"));
        }
        self.diagnostics.push(diag);
    }

    fn check_variant_pattern(
        &mut self,
        variant_name: &str,
        fields: &[Pattern],
        expected: &Type,
        span: Span,
        default_mut: bool,
    ) -> Type {
        let base = peel_refs(expected).clone();
        match &base {
            Type::Option(elem) => {
                match variant_name {
                    "有" => {
                        self.check_variant_fields(
                            fields,
                            &[elem.as_ref().clone()],
                            variant_name,
                            span,
                            default_mut,
                        );
                    }
                    "无" => {
                        if !fields.is_empty() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    ERR_TYPE_MISMATCH,
                                    format!(
                                        "变体 `无` 不携带字段，但模式中提供了 {} 个字段",
                                        fields.len()
                                    ),
                                )
                                .with_primary(span, "`无` 是无字段的单元变体")
                                .with_help("请将模式写为 `无`，不要添加字段"),
                            );
                            for p in fields {
                                self.check_pattern(p, &Type::Unknown, default_mut);
                            }
                        }
                    }
                    other => {
                        self.variant_pattern_unknown_error(
                            "选项",
                            other,
                            &["有", "无"],
                            span,
                        );
                        for p in fields {
                            self.check_pattern(p, &Type::Unknown, default_mut);
                        }
                    }
                }
                base
            }
            Type::Result(ok, err) => {
                match variant_name {
                    "成功" => {
                        self.check_variant_fields(
                            fields,
                            &[ok.as_ref().clone()],
                            variant_name,
                            span,
                            default_mut,
                        );
                    }
                    "失败" => {
                        self.check_variant_fields(
                            fields,
                            &[err.as_ref().clone()],
                            variant_name,
                            span,
                            default_mut,
                        );
                    }
                    other => {
                        self.variant_pattern_unknown_error(
                            "结果",
                            other,
                            &["成功", "失败"],
                            span,
                        );
                        for p in fields {
                            self.check_pattern(p, &Type::Unknown, default_mut);
                        }
                    }
                }
                base
            }
            Type::Enum { name: ename, args } => {
                let Some(info) = self.hir.enums.get(ename).cloned() else {
                    self.variant_pattern_unknown_error(ename, variant_name, &[], span);
                    for p in fields {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                    return base;
                };
                if let Some((_, ftys)) = info
                    .variants
                    .iter()
                    .find(|(v, _)| v == variant_name)
                    .cloned()
                {
                    let mut map: HashMap<String, Type> = HashMap::new();
                    for (g, a) in info.generics.iter().zip(args.iter()) {
                        map.insert(g.clone(), a.clone());
                    }
                    for g in &info.generics {
                        map.entry(g.clone()).or_insert(Type::Unknown);
                    }
                    let field_tys: Vec<Type> = ftys
                        .iter()
                        .map(|t| substitute_type(t, &map))
                        .collect();
                    self.check_variant_fields(fields, &field_tys, variant_name, span, default_mut);
                } else {
                    let names: Vec<&str> =
                        info.variants.iter().map(|(v, _)| v.as_str()).collect();
                    self.variant_pattern_unknown_error(ename, variant_name, &names, span);
                    for p in fields {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                }
                base
            }
            Type::Unknown | Type::Error | Type::TypeParam(_) => {
                if let Some((ename, _)) = self.find_unqualified_variant(variant_name) {
                    let info = self.hir.enums.get(&ename).cloned();
                    let mut map: HashMap<String, Type> = HashMap::new();
                    let mut count = 0;
                    if let Some(info) = &info {
                        count = info.generics.len();
                        for g in &info.generics {
                            map.insert(g.clone(), Type::Unknown);
                        }
                    }
                    let inst = enum_instance_type(&ename, vec![Type::Unknown; count]);
                    if let Some((_, ftys)) = info
                        .as_ref()
                        .and_then(|i| i.variants.iter().find(|(v, _)| v == variant_name).cloned())
                    {
                        let tys: Vec<Type> = ftys
                            .iter()
                            .map(|t| substitute_type(t, &map))
                            .collect();
                        self.check_variant_fields(fields, &tys, variant_name, span, default_mut);
                    } else {
                        for p in fields {
                            self.check_pattern(p, &Type::Unknown, default_mut);
                        }
                    }
                    inst
                } else {
                    self.variant_pattern_unknown_error("未知枚举", variant_name, &[], span);
                    for p in fields {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                    base
                }
            }
            other => {
                self.pattern_mismatch(span, other, &format!("枚举变体 `{variant_name}` 模式"));
                for p in fields {
                    self.check_pattern(p, &Type::Unknown, default_mut);
                }
                base
            }
        }
    }

    fn check_struct_pattern(
        &mut self,
        path: &Path,
        fields: &[(xiuyu_ast::Ident, Pattern)],
        rest: bool,
        expected: &Type,
        span: Span,
        default_mut: bool,
    ) -> Type {
        let base = peel_refs(expected).clone();
        let pattern_name = path.last_name().unwrap_or("").to_string();
        let mut resolved_ty = base.clone();
        let (struct_name, args) = match &base {
            Type::Struct { name, args } => (name.clone(), args.clone()),
            Type::Enum { name: ename, args } => {
                let variant_name = pattern_name.clone();
                let Some(info) = self.hir.enums.get(ename).cloned() else {
                    self.variant_pattern_unknown_error(ename, &variant_name, &[], span);
                    for (_, p) in fields {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                    return base;
                };
                if let Some((_, ftys)) = info
                    .variants
                    .iter()
                    .find(|(v, _)| v == &variant_name)
                    .cloned()
                {
                    let mut map: HashMap<String, Type> = HashMap::new();
                    for (g, a) in info.generics.iter().zip(args.iter()) {
                        map.insert(g.clone(), a.clone());
                    }
                    for g in &info.generics {
                        map.entry(g.clone()).or_insert(Type::Unknown);
                    }
                    let field_tys: Vec<Type> = ftys
                        .iter()
                        .map(|t| substitute_type(t, &map))
                        .collect();
                    let pats: Vec<Pattern> = fields.iter().map(|(_, p)| p.clone()).collect();
                    self.check_variant_fields(&pats, &field_tys, &variant_name, span, default_mut);
                } else {
                    let names: Vec<&str> =
                        info.variants.iter().map(|(v, _)| v.as_str()).collect();
                    self.variant_pattern_unknown_error(ename, &variant_name, &names, span);
                    for (_, p) in fields {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                }
                return base;
            }
            Type::Unknown | Type::Error | Type::TypeParam(_) => {
                if self.hir.structs.contains_key(&pattern_name) {
                    let count = self
                        .hir
                        .structs
                        .get(&pattern_name)
                        .map(|i| i.generics.len())
                        .unwrap_or(0);
                    let args = vec![Type::Unknown; count];
                    resolved_ty = Type::Struct {
                        name: pattern_name.clone(),
                        args: args.clone(),
                    };
                    (pattern_name.clone(), args)
                } else {
                    for (_, p) in fields {
                        self.check_pattern(p, &Type::Unknown, default_mut);
                    }
                    return base;
                }
            }
            other => {
                self.pattern_mismatch(span, other, "结构体模式");
                for (_, p) in fields {
                    self.check_pattern(p, &Type::Unknown, default_mut);
                }
                return base;
            }
        };
        let Some(info) = self.hir.structs.get(&struct_name).cloned() else {
            self.pattern_mismatch(span, &base, "结构体模式");
            for (_, p) in fields {
                self.check_pattern(p, &Type::Unknown, default_mut);
            }
            return base;
        };
        if !pattern_name.is_empty() && pattern_name != struct_name {
            self.pattern_mismatch(span, &base, &format!("结构体 `{pattern_name}` 模式"));
        }
        let mut map: HashMap<String, Type> = HashMap::new();
        for (g, a) in info.generics.iter().zip(args.iter()) {
            map.insert(g.clone(), a.clone());
        }
        for g in &info.generics {
            map.entry(g.clone()).or_insert(Type::Unknown);
        }
        for (fident, fpat) in fields {
            if let Some((_, fty)) = info
                .fields
                .iter()
                .find(|(f, _)| f == &fident.name)
                .cloned()
            {
                let t = substitute_type(&fty, &map);
                self.check_pattern(fpat, &t, default_mut);
            } else {
                let avail = info
                    .fields
                    .iter()
                    .map(|(f, _)| format!("`{f}`"))
                    .collect::<Vec<_>>()
                    .join("、");
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_UNKNOWN_FIELD,
                        format!("结构体 `{struct_name}` 中不存在字段 `{}`", fident.name),
                    )
                    .with_primary(fident.span, format!("未找到字段 `{}`", fident.name))
                    .with_note(format!("结构体 `{struct_name}` 可用的字段：{avail}"))
                    .with_help("请检查字段名称拼写是否正确"),
                );
                self.check_pattern(fpat, &Type::Unknown, default_mut);
            }
        }
        if !rest {
            let specified: HashSet<&str> =
                fields.iter().map(|(i, _)| i.name.as_str()).collect();
            let missing: Vec<String> = info
                .fields
                .iter()
                .filter(|(f, _)| !specified.contains(f.as_str()))
                .map(|(f, _)| format!("`{f}`"))
                .collect();
            if !missing.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        ERR_MISSING_FIELD,
                        format!(
                            "结构体模式 `{struct_name}` 缺少字段：{}",
                            missing.join("、")
                        ),
                    )
                    .with_primary(span, format!("缺少 {} 个字段模式", missing.len()))
                    .with_note("不带 `..` 的结构体模式必须列出结构体的所有字段")
                    .with_help("请补充缺失字段的模式，或在模式末尾添加 `..` 忽略其余字段"),
                );
            }
        }
        resolved_ty
    }

    // ------------------------------------------------------------------
    // 匹配穷尽性检查
    // ------------------------------------------------------------------

    fn pattern_irrefutable(&self, pat: &Pattern, base: &Type) -> bool {
        match &pat.kind {
            PatternKind::Wildcard => true,
            PatternKind::Ident { name, .. } => !self.ident_is_unit_variant(base, &name.name),
            PatternKind::Tuple(pats) => match base {
                Type::Tuple(elems) => {
                    elems.len() == pats.len()
                        && pats
                            .iter()
                            .zip(elems.iter())
                            .all(|(p, t)| self.pattern_irrefutable(p, t))
                }
                _ => false,
            },
            PatternKind::Struct {
                path,
                fields,
                rest,
            } => match base {
                Type::Struct { name, .. } => {
                    let pname = path.last_name().unwrap_or("");
                    if pname == name || pname.is_empty() {
                        if let Some(info) = self.hir.structs.get(name) {
                            if *rest || info.fields.len() == fields.len() {
                                return fields.iter().all(|(fid, fp)| {
                                    info.fields
                                        .iter()
                                        .find(|(f, _)| f == &fid.name)
                                        .map(|(_, ft)| self.pattern_irrefutable(fp, ft))
                                        .unwrap_or(false)
                                });
                            }
                        }
                    }
                    false
                }
                Type::Enum { name, .. } => {
                    if let Some(info) = self.hir.enums.get(name) {
                        if info.variants.len() == 1 {
                            return fields.iter().all(|(_, p)| {
                                matches!(p.kind, PatternKind::Wildcard | PatternKind::Ident { .. })
                            });
                        }
                    }
                    false
                }
                _ => false,
            },
            PatternKind::Variant { path, fields } => {
                let vname = path.last_name().unwrap_or("");
                match base {
                    Type::Enum { name, .. } => self.hir.enums.get(name).is_some_and(|info| {
                        info.variants.len() == 1
                            && info.variants[0].0 == vname
                            && fields.len() == info.variants[0].1.len()
                            && fields
                                .iter()
                                .zip(info.variants[0].1.iter())
                                .all(|(p, t)| self.pattern_irrefutable(p, t))
                    }),
                    _ => false,
                }
            }
            PatternKind::Or(pats) => pats.iter().any(|p| self.pattern_irrefutable(p, base)),
            _ => false,
        }
    }

    fn collect_covered_variants(
        &self,
        pat: &Pattern,
        base: &Type,
        variant_names: &[String],
        covered: &mut HashSet<String>,
    ) {
        match &pat.kind {
            PatternKind::Or(pats) => {
                for p in pats {
                    self.collect_covered_variants(p, base, variant_names, covered);
                }
            }
            PatternKind::Variant { path, .. } => {
                if let Some(vn) = path.last_name() {
                    if variant_names.iter().any(|v| v == vn) {
                        covered.insert(vn.to_string());
                    }
                }
            }
            PatternKind::Ident { name, .. } => {
                if self.ident_is_unit_variant(base, &name.name)
                    && variant_names.iter().any(|v| v == &name.name)
                {
                    covered.insert(name.name.clone());
                }
            }
            PatternKind::Struct { path, .. } => {
                if let Some(vn) = path.last_name() {
                    if variant_names.iter().any(|v| v == vn) {
                        covered.insert(vn.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    fn emit_non_exhaustive(
        &mut self,
        span: Span,
        missing: &[String],
        enum_kind: Option<&str>,
    ) {
        let list = missing
            .iter()
            .map(|m| format!("`{m}`"))
            .collect::<Vec<_>>()
            .join("、");
        let message = if missing.is_empty() {
            "非穷尽匹配：`匹配` 表达式没有覆盖所有可能的情况".to_string()
        } else if let Some(kind) = enum_kind {
            format!("非穷尽匹配：枚举 `{kind}` 缺少变体分支：{list}")
        } else {
            format!("非穷尽匹配：缺少以下覆盖模式：{list}")
        };
        let mut diag = Diagnostic::error(ERR_NON_EXHAUSTIVE, message)
            .with_primary(span, "此处的 `匹配` 可能遗漏部分情况")
            .with_help("请补充遗漏的模式分支，或添加 `_ => ...` 通配分支");
        if !missing.is_empty() {
            let list = missing
                .iter()
                .map(|m| format!("`{m}`"))
                .collect::<Vec<_>>()
                .join("、");
            if let Some(kind) = enum_kind {
                diag = diag.with_note(format!(
                    "枚举 `{kind}` 缺少以下变体分支：{list}"
                ));
            } else {
                diag = diag.with_note(format!("缺少以下覆盖模式：{list}"));
            }
        } else {
            diag = diag.with_note("存在未被任何分支覆盖的可能取值");
        }
        self.diagnostics.push(diag);
    }

    fn check_match_coverage(&mut self, scrut_ty: &Type, arms: &[MatchArm], span: Span) {
        let base = peel_refs(scrut_ty).clone();
        if matches!(
            base,
            Type::Error | Type::Unknown | Type::TypeParam(_) | Type::Never
        ) {
            return;
        }
        let unguarded: Vec<&Pattern> = arms
            .iter()
            .filter(|a| a.guard.is_none())
            .map(|a| &a.pattern)
            .collect();
        if unguarded.is_empty() {
            self.emit_non_exhaustive(span, &[], None);
            return;
        }
        if unguarded
            .iter()
            .any(|p| self.pattern_irrefutable(p, &base))
        {
            return;
        }
        match &base {
            Type::Bool => {
                let mut has_true = false;
                let mut has_false = false;
                for p in &unguarded {
                    collect_bool_literals(p, &mut has_true, &mut has_false);
                }
                if has_true && has_false {
                    return;
                }
                let mut missing = Vec::new();
                if !has_true {
                    missing.push("真".to_string());
                }
                if !has_false {
                    missing.push("假".to_string());
                }
                self.emit_non_exhaustive(span, &missing, None);
            }
            Type::Option(_) => {
                self.check_enum_coverage(
                    "选项",
                    &["有".to_string(), "无".to_string()],
                    &base,
                    &unguarded,
                    span,
                );
            }
            Type::Result(_, _) => {
                self.check_enum_coverage(
                    "结果",
                    &["成功".to_string(), "失败".to_string()],
                    &base,
                    &unguarded,
                    span,
                );
            }
            Type::Enum { name, .. } => {
                let Some(info) = self.hir.enums.get(name) else {
                    return;
                };
                let names: Vec<String> =
                    info.variants.iter().map(|(v, _)| v.clone()).collect();
                self.check_enum_coverage(name, &names, &base, &unguarded, span);
            }
            _ => {
                self.emit_non_exhaustive(span, &[], None);
            }
        }
    }

    fn check_enum_coverage(
        &mut self,
        enum_name: &str,
        variant_names: &[String],
        base: &Type,
        unguarded: &[&Pattern],
        span: Span,
    ) {
        let mut covered: HashSet<String> = HashSet::new();
        for p in unguarded {
            self.collect_covered_variants(p, base, variant_names, &mut covered);
        }
        let missing: Vec<String> = variant_names
            .iter()
            .filter(|v| !covered.contains(*v))
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        self.emit_non_exhaustive(span, &missing, Some(enum_name));
    }
}

fn collect_bool_literals(pat: &Pattern, has_true: &mut bool, has_false: &mut bool) {
    match &pat.kind {
        PatternKind::BoolLit(true) => *has_true = true,
        PatternKind::BoolLit(false) => *has_false = true,
        PatternKind::Or(pats) => {
            for p in pats {
                collect_bool_literals(p, has_true, has_false);
            }
        }
        _ => {}
    }
}

fn fn_value_type(sig: &FnSig, skip_self: bool) -> Type {
    let params: Vec<Type> = if skip_self && sig.has_self {
        sig.params.iter().skip(1).map(|(_, t)| t.clone()).collect()
    } else {
        sig.params.iter().map(|(_, t)| t.clone()).collect()
    };
    Type::Fn {
        params,
        ret: Box::new(sig.ret.clone()),
    }
}

fn enum_instance_type(enum_name: &str, args: Vec<Type>) -> Type {
    match enum_name {
        "选项" => {
            let elem = args.into_iter().next().unwrap_or(Type::Unknown);
            Type::Option(Box::new(elem))
        }
        "结果" => {
            let mut it = args.into_iter();
            let ok = it.next().unwrap_or(Type::Unknown);
            let err = it.next().unwrap_or(Type::Unknown);
            Type::Result(Box::new(ok), Box::new(err))
        }
        _ => Type::Enum {
            name: enum_name.to_string(),
            args,
        },
    }
}

fn string_lit_ty() -> Type {
    Type::Ref {
        is_mut: false,
        inner: Box::new(Type::Str),
    }
}

fn is_cast_allowed(src: &Type, dst: &Type) -> bool {
    if src == dst {
        return true;
    }
    if matches!(src, Type::Error | Type::Unknown | Type::TypeParam(_))
        || matches!(dst, Type::Error | Type::Unknown | Type::TypeParam(_))
    {
        return true;
    }
    match (src, dst) {
        (Type::Char, t) if t.is_numeric() => true,
        (t, Type::Char) if t.is_numeric() => true,
        (Type::Bool, t) if t.is_integer() => true,
        (t, Type::Bool) if t.is_integer() => true,
        (a, b) if a.is_numeric() && b.is_numeric() => true,
        _ => false,
    }
}
