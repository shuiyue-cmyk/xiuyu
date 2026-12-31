//! 所有权与借用检查器内部实现。

use std::collections::{HashMap, HashSet};
use xiuyu_ast::*;
use xiuyu_hir::{FloatWidth, IntWidth, Type, TypeckOutput};
use xiuyu_span::{Diagnostic, Span};

#[derive(Clone, Debug, PartialEq)]
enum VarState {
    Owned,
    Moved { span: Span, maybe: bool },
}

#[derive(Clone, Debug)]
struct VarInfo {
    id: usize,
    ty: Type,
    is_mut: bool,
    state: VarState,
    decl_span: Span,
}

#[derive(Clone, Debug)]
struct BorrowRecord {
    target: String,
    is_mut: bool,
    origin_span: Span,
    origin_id: usize,
    ref_var: Option<String>,
    release_at: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelfKind {
    None,
    Ref,
    RefMut,
    Value,
}

#[derive(Clone, Debug)]
struct MethodSig {
    ret: Type,
    self_kind: SelfKind,
}

#[derive(Clone, Debug)]
struct FnSigLite {
    params: Vec<(String, Type)>,
    ret: Type,
}

#[derive(Clone, Debug)]
struct CheckedExpr {
    ty: Type,
    root_var: Option<String>,
    is_borrow: bool,
    no_move: bool,
}

impl CheckedExpr {
    fn plain(ty: Type) -> Self {
        Self {
            ty,
            root_var: None,
            is_borrow: false,
            no_move: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MethodKind {
    Value,
    RefSelf,
    MutSelf,
    Unknown,
}

fn ty_i64() -> Type {
    Type::Int(IntWidth::I64)
}

fn ty_f64() -> Type {
    Type::Float(FloatWidth::F64)
}

fn is_unknown(ty: &Type) -> bool {
    matches!(ty, Type::Unknown | Type::Error)
}

fn path_last(te: &TypeExpr) -> Option<String> {
    match &te.kind {
        TypeKind::Path(p) => p.last_name().map(|s| s.to_string()),
        _ => None,
    }
}

fn type_expr_to_type(
    te: &TypeExpr,
    enum_names: &HashSet<String>,
    struct_names: &HashSet<String>,
    self_ty: Option<&Type>,
) -> Type {
    match &te.kind {
        TypeKind::Path(p) => {
            let last = p.segments.last().map(|s| s.ident.name.as_str()).unwrap_or("");
            if last == "本型" || last == "Self" {
                return self_ty.cloned().unwrap_or(Type::Unknown);
            }
            let generics: Vec<Type> = p
                .segments
                .last()
                .map(|s| {
                    s.generics
                        .iter()
                        .map(|g| type_expr_to_type(g, enum_names, struct_names, self_ty))
                        .collect()
                })
                .unwrap_or_default();
            match last {
                "向量" | "Vec" => Type::Vec(Box::new(
                    generics.first().cloned().unwrap_or(Type::Unknown),
                )),
                "箱" | "Box" => Type::Box(Box::new(
                    generics.first().cloned().unwrap_or(Type::Unknown),
                )),
                "选项" | "Option" => Type::Option(Box::new(
                    generics.first().cloned().unwrap_or(Type::Unknown),
                )),
                "结果" | "Result" => Type::Result(
                    Box::new(generics.first().cloned().unwrap_or(Type::Unknown)),
                    Box::new(generics.get(1).cloned().unwrap_or(Type::Unknown)),
                ),
                _ => {
                    if let Some(t) = Type::from_builtin_name(last) {
                        t
                    } else if enum_names.contains(last) {
                        Type::Enum {
                            name: last.to_string(),
                            args: generics,
                        }
                    } else if struct_names.contains(last) {
                        Type::Struct {
                            name: last.to_string(),
                            args: generics,
                        }
                    } else {
                        // 未知名称保守视为结构体（非 Copy），若为空则 Unknown
                        if last.is_empty() {
                            Type::Unknown
                        } else {
                            Type::Struct {
                                name: last.to_string(),
                                args: generics,
                            }
                        }
                    }
                }
            }
        }
        TypeKind::Ref { is_mut, inner, .. } => Type::Ref {
            is_mut: *is_mut,
            inner: Box::new(type_expr_to_type(inner, enum_names, struct_names, self_ty)),
        },
        TypeKind::Tuple(ts) => Type::Tuple(
            ts.iter()
                .map(|t| type_expr_to_type(t, enum_names, struct_names, self_ty))
                .collect(),
        ),
        TypeKind::Array { elem, len } => Type::Array(
            Box::new(type_expr_to_type(elem, enum_names, struct_names, self_ty)),
            *len,
        ),
        TypeKind::Slice(elem) => Type::Slice(Box::new(type_expr_to_type(
            elem,
            enum_names,
            struct_names,
            self_ty,
        ))),
        TypeKind::FnPtr { params, ret } => Type::Fn {
            params: params
                .iter()
                .map(|t| type_expr_to_type(t, enum_names, struct_names, self_ty))
                .collect(),
            ret: Box::new(
                ret.as_ref()
                    .map(|t| type_expr_to_type(t, enum_names, struct_names, self_ty))
                    .unwrap_or(Type::Unit),
            ),
        },
        TypeKind::Unit => Type::Unit,
        TypeKind::SelfType => self_ty.cloned().unwrap_or(Type::Unknown),
        TypeKind::Infer => Type::Unknown,
    }
}

fn flatten_items<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
    for item in items {
        out.push(item);
        if let ItemKind::Mod(m) = &item.kind {
            if let Some(inner) = &m.items {
                flatten_items(inner, out);
            }
        }
    }
}

fn self_kind_of(f: &FnItem) -> SelfKind {
    match f.params.first() {
        Some(FnParam::SelfParam { is_ref, is_mut, .. }) => {
            if *is_ref && *is_mut {
                SelfKind::RefMut
            } else if *is_ref {
                SelfKind::Ref
            } else if *is_mut {
                SelfKind::RefMut
            } else {
                SelfKind::Value
            }
        }
        _ => SelfKind::None,
    }
}

fn mutating_builtin(name: &str) -> bool {
    matches!(
        name,
        "追加"
            | "推入"
            | "弹出"
            | "清空"
            | "移除"
            | "插入"
            | "排序"
            | "反转"
            | "追加字符"
            | "扩展"
            | "推入字节"
    )
}

fn immutable_builtin(name: &str) -> bool {
    matches!(
        name,
        "长度"
            | "克隆"
            | "包含"
            | "为空"
            | "转大写"
            | "转小写"
            | "获取"
            | "是有"
            | "是无"
            | "解包"
            | "解包或"
            | "是成功"
            | "是失败"
            | "解包错"
            | "首"
            | "尾"
            | "连接"
            | "字节长"
            | "按字节取"
            | "切片"
            | "等于"
    )
}

// ============================ 预扫描：最后使用位置 ============================

struct Prepass {
    last_use: HashMap<String, usize>,
    pos_map: HashMap<usize, usize>,
    clock: usize,
}

impl Prepass {
    fn run(block: &Block) -> (HashMap<String, usize>, HashMap<usize, usize>, usize) {
        let mut p = Prepass {
            last_use: HashMap::new(),
            pos_map: HashMap::new(),
            clock: 0,
        };
        p.walk_block(block);
        (p.last_use, p.pos_map, p.clock)
    }

    fn walk_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.walk_stmt(stmt);
        }
        if let Some(t) = &block.tail {
            self.walk_expr(t);
        }
    }

    fn walk_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let { init, .. } => {
                if let Some(e) = init {
                    self.walk_expr(e);
                }
            }
            StmtKind::Expr { expr, .. } => self.walk_expr(expr),
            StmtKind::Item(it) => {
                if let ItemKind::Fn(f) = &it.kind {
                    if let Some(b) = &f.body {
                        self.walk_block(b);
                    }
                }
            }
        }
    }

    fn walk_opt(&mut self, e: &Option<Box<Expr>>) {
        if let Some(e) = e {
            self.walk_expr(e);
        }
    }

    fn walk_expr(&mut self, expr: &Expr) {
        self.clock += 1;
        let ts = self.clock;
        self.pos_map.insert(expr as *const Expr as usize, ts);
        match &expr.kind {
            ExprKind::Path(p) => {
                if p.segments.len() == 1 {
                    let name = p.segments[0].ident.name.clone();
                    let slot = self.last_use.entry(name).or_insert(0);
                    if ts > *slot {
                        *slot = ts;
                    }
                }
            }
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => self.walk_expr(expr),
            ExprKind::Ref { expr, .. } | ExprKind::Deref(expr) => self.walk_expr(expr),
            ExprKind::Binary { left, right, .. } => {
                self.walk_expr(left);
                self.walk_expr(right);
            }
            ExprKind::Assign { target, value, .. } => {
                self.walk_expr(target);
                self.walk_expr(value);
            }
            ExprKind::Call { callee, args } => {
                self.walk_expr(callee);
                for a in args {
                    self.walk_expr(a);
                }
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                self.walk_expr(receiver);
                for a in args {
                    self.walk_expr(a);
                }
            }
            ExprKind::Field { receiver, .. } | ExprKind::TupleIndex { receiver, .. } => {
                self.walk_expr(receiver)
            }
            ExprKind::Index { receiver, index } => {
                self.walk_expr(receiver);
                self.walk_expr(index);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.walk_expr(e);
                }
            }
            ExprKind::ArrayRepeat { value, count } => {
                self.walk_expr(value);
                self.walk_expr(count);
            }
            ExprKind::StructLit { fields, .. } => {
                for f in fields {
                    self.walk_expr(&f.value);
                }
            }
            ExprKind::Range { start, end, .. } => {
                self.walk_opt(start);
                self.walk_opt(end);
            }
            ExprKind::Block(b) => self.walk_block(b),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.walk_expr(cond);
                self.walk_block(then_block);
                self.walk_opt(else_branch);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee);
                for arm in arms {
                    if let Some(g) = &arm.guard {
                        self.walk_expr(g);
                    }
                    self.walk_expr(&arm.body);
                }
            }
            ExprKind::Loop { body } => self.walk_block(body),
            ExprKind::While { cond, body } => {
                self.walk_expr(cond);
                self.walk_block(body);
            }
            ExprKind::For { iter, body, .. } => {
                self.walk_expr(iter);
                self.walk_block(body);
            }
            ExprKind::Return(e) | ExprKind::Break(e) => self.walk_opt(e),
            ExprKind::Continue => {}
            ExprKind::Closure { body, .. } => self.walk_expr(body),
            ExprKind::MacroCall { args, .. } => {
                for a in args {
                    self.walk_expr(a);
                }
            }
            ExprKind::Try(e) | ExprKind::Await(e) => self.walk_expr(e),
            ExprKind::Unsafe(b) => self.walk_block(b),
            ExprKind::SelfVal
            | ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::CharLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Unit => {}
        }
    }
}

pub(crate) fn check_borrows(program: &Program, typed: &TypeckOutput) -> Vec<Diagnostic> {
    let mut all_items = Vec::new();
    flatten_items(&program.items, &mut all_items);

    // 第一遍：收集结构体/枚举名称
    let mut struct_names = HashSet::new();
    let mut enum_names = HashSet::new();
    enum_names.insert("选项".to_string());
    enum_names.insert("结果".to_string());
    for item in &all_items {
        match &item.kind {
            ItemKind::Struct(s) => {
                struct_names.insert(s.name.name.clone());
            }
            ItemKind::Enum(e) => {
                enum_names.insert(e.name.name.clone());
            }
            _ => {}
        }
    }

    // 第二遍：解析结构体字段、枚举变体、函数与方法签名、常量
    let mut struct_defs: HashMap<String, Vec<(String, Type)>> = HashMap::new();
    let mut enum_defs: HashMap<String, Vec<(String, Vec<Type>)>> = HashMap::new();
    for item in &all_items {
        match &item.kind {
            ItemKind::Struct(s) => {
                let fields = s
                    .fields
                    .iter()
                    .map(|f| {
                        (
                            f.name.name.clone(),
                            type_expr_to_type(&f.ty, &enum_names, &struct_names, None),
                        )
                    })
                    .collect();
                struct_defs.insert(s.name.name.clone(), fields);
            }
            ItemKind::Enum(e) => {
                let variants = e
                    .variants
                    .iter()
                    .map(|v| {
                        let tys = match &v.kind {
                            VariantKind::Unit => Vec::new(),
                            VariantKind::Tuple(ts) => ts
                                .iter()
                                .map(|t| type_expr_to_type(t, &enum_names, &struct_names, None))
                                .collect(),
                            VariantKind::Struct(fs) => fs
                                .iter()
                                .map(|f| {
                                    type_expr_to_type(&f.ty, &enum_names, &struct_names, None)
                                })
                                .collect(),
                        };
                        (v.name.name.clone(), tys)
                    })
                    .collect();
                enum_defs.insert(e.name.name.clone(), variants);
            }
            _ => {}
        }
    }

    let mut fn_sigs: HashMap<String, FnSigLite> = HashMap::new();
    let mut methods: HashMap<(String, String), MethodSig> = HashMap::new();
    for item in &all_items {
        match &item.kind {
            ItemKind::Fn(f) => {
                let params = f
                    .params
                    .iter()
                    .filter_map(|p| match p {
                        FnParam::Typed { name, ty, .. } => Some((
                            name.name.clone(),
                            type_expr_to_type(ty, &enum_names, &struct_names, None),
                        )),
                        _ => None,
                    })
                    .collect();
                let ret = f
                    .ret_ty
                    .as_ref()
                    .map(|t| type_expr_to_type(t, &enum_names, &struct_names, None))
                    .unwrap_or(Type::Unit);
                fn_sigs.insert(f.name.name.clone(), FnSigLite { params, ret });
            }
            ItemKind::Impl(imp) => {
                let target_name = path_last(&imp.target_ty).unwrap_or_default();
                let self_ty = if enum_names.contains(&target_name)
                    && !struct_names.contains(&target_name)
                {
                    Type::Enum {
                        name: target_name.clone(),
                        args: Vec::new(),
                    }
                } else {
                    Type::Struct {
                        name: target_name.clone(),
                        args: Vec::new(),
                    }
                };
                for m in &imp.methods {
                    let ret = m
                        .ret_ty
                        .as_ref()
                        .map(|t| type_expr_to_type(t, &enum_names, &struct_names, Some(&self_ty)))
                        .unwrap_or(Type::Unit);
                    methods.insert(
                        (target_name.clone(), m.name.name.clone()),
                        MethodSig {
                            ret,
                            self_kind: self_kind_of(m),
                        },
                    );
                }
            }
            _ => {}
        }
    }

    // 过滤类型检查自身产生的错误之外，仍检查所有用户函数
    let mut ctx = Ctx {
        typed,
        struct_defs,
        enum_defs,
        fn_sigs,
        methods,
        diagnostics: Vec::new(),
        scopes: Vec::new(),
        borrows: Vec::new(),
        next_var_id: 0,
        last_use: HashMap::new(),
        pos_map: HashMap::new(),
        clock: 0,
        func_keys: Vec::new(),
        cur_ret_ty: Type::Unit,
        cur_self_ty: None,
    };

    for item in &all_items {
        match &item.kind {
            ItemKind::Fn(f) => {
                let func_keys = vec![f.name.name.clone()];
                ctx.check_function(f, func_keys, None, None);
            }
            ItemKind::Impl(imp) => {
                let target_name = path_last(&imp.target_ty).unwrap_or_default();
                let self_ty = if ctx.enum_defs.contains_key(&target_name)
                    && !ctx.struct_defs.contains_key(&target_name)
                {
                    Type::Enum {
                        name: target_name.clone(),
                        args: Vec::new(),
                    }
                } else {
                    Type::Struct {
                        name: target_name.clone(),
                        args: Vec::new(),
                    }
                };
                for m in &imp.methods {
                    let func_keys = vec![
                        m.name.name.clone(),
                        format!("{}::{}", target_name, m.name.name),
                        format!("实现::{}", m.name.name),
                    ];
                    ctx.check_function(m, func_keys, Some((target_name.clone(), self_ty.clone())), Some(&imp.target_ty));
                }
            }
            _ => {}
        }
    }

    ctx.diagnostics
}

struct Ctx<'a> {
    typed: &'a TypeckOutput,
    struct_defs: HashMap<String, Vec<(String, Type)>>,
    enum_defs: HashMap<String, Vec<(String, Vec<Type>)>>,
    fn_sigs: HashMap<String, FnSigLite>,
    methods: HashMap<(String, String), MethodSig>,
    diagnostics: Vec<Diagnostic>,
    scopes: Vec<HashMap<String, VarInfo>>,
    borrows: Vec<BorrowRecord>,
    next_var_id: usize,
    last_use: HashMap<String, usize>,
    pos_map: HashMap<usize, usize>,
    clock: usize,
    func_keys: Vec<String>,
    cur_ret_ty: Type,
    cur_self_ty: Option<Type>,
}

impl<'a> Ctx<'a> {
    fn resolve_ty(&self, te: &TypeExpr, self_ty: Option<&Type>) -> Type {
        let enums: HashSet<String> = self.enum_defs.keys().cloned().collect();
        let structs: HashSet<String> = self.struct_defs.keys().cloned().collect();
        type_expr_to_type(te, &enums, &structs, self_ty)
    }

    fn resolve_ty_cur(&self, te: &TypeExpr) -> Type {
        self.resolve_ty(te, self.cur_self_ty.as_ref())
    }

    fn check_function(
        &mut self,
        f: &FnItem,
        func_keys: Vec<String>,
        self_binding: Option<(String, Type)>,
        _target_ty: Option<&TypeExpr>,
    ) {
        let Some(body) = &f.body else {
            return;
        };
        self.scopes = vec![HashMap::new()];
        self.borrows.clear();
        self.next_var_id = 0;
        self.func_keys = func_keys;
        self.cur_self_ty = self_binding.as_ref().map(|(_, t)| t.clone());
        self.cur_ret_ty = f
            .ret_ty
            .as_ref()
            .map(|t| self.resolve_ty_cur(t))
            .unwrap_or(Type::Unit);
        if is_unknown(&self.cur_ret_ty) {
            if let Some(sig) = self.fn_sigs.get(&f.name.name) {
                self.cur_ret_ty = sig.ret.clone();
            }
        }
        let (last_use, pos_map, clock) = Prepass::run(body);
        self.last_use = last_use;
        self.pos_map = pos_map;
        self.clock = clock;

        if let Some((self_name, self_ty)) = self_binding {
            let smut = match f.params.first() {
                Some(FnParam::SelfParam { is_mut, .. }) => *is_mut,
                _ => false,
            };
            self.bind_var(self_name, self_ty, smut, f.span);
        }
        for param in &f.params {
            if let FnParam::Typed {
                name,
                is_mut,
                ty,
                span,
            } = param
            {
                let mut pty = self
                    .typed_var_ty(&name.name)
                    .map(|(t, _)| t)
                    .unwrap_or_else(|| self.resolve_ty_cur(ty));
                if is_unknown(&pty) {
                    pty = self.resolve_ty_cur(ty);
                }
                let pmut = *is_mut
                    || self
                        .typed_var_ty(&name.name)
                        .map(|(_, m)| m)
                        .unwrap_or(false);
                self.bind_var(name.name.clone(), pty, pmut, *span);
            }
        }
        self.check_block_scoped(body);
    }

    // ------------------------- 诊断辅助 -------------------------

    fn emit(&mut self, d: Diagnostic) {
        self.diagnostics.push(d);
    }

    fn report_moved(&mut self, name: &str, moved_at: Span, maybe: bool, use_span: Span) {
        let primary = if maybe {
            "值可能已被移动，不能再次使用"
        } else {
            "值在此处被使用，但其所有权已经转移"
        };
        let secondary = if maybe {
            "值可能在此处被移动"
        } else {
            "值在此处被移动"
        };
        let d = Diagnostic::error("锈0382", format!("使用了已被移动的值 `{}`", name))
            .with_primary(use_span, primary)
            .with_secondary(moved_at, secondary)
            .with_help(format!(
                "建议: 如果需要保留所有权，请考虑传递引用 `&{}` 或调用 `.克隆()`",
                name
            ));
        self.emit(d);
    }

    fn report_immutable_assign(&mut self, name: &str, span: Span, decl_span: Span, what: &str) {
        let mut d = Diagnostic::error("锈0384", format!("无法对不可变变量 `{}` 重新赋值", name))
            .with_primary(span, format!("不能对不可变变量 `{}` 执行{}", name, what))
            .with_help(format!(
                "建议: 将其声明为可变变量: `让 可变 {} = ...`",
                name
            ));
        if decl_span != Span::DUMMY || !decl_span.is_empty() {
            d = d.with_secondary(decl_span, "变量在此处被声明为不可变");
        }
        self.emit(d);
    }

    fn report_borrow_conflict(&mut self, existing: &BorrowRecord, new_is_mut: bool, span: Span) {
        if existing.is_mut && new_is_mut {
            let d = Diagnostic::error(
                "锈0499",
                format!("无法同时对 `{}` 进行多次可变借用", existing.target),
            )
            .with_primary(span, "第二轮可变借用在此处发生")
            .with_secondary(existing.origin_span, "第一次可变借用在此处发生")
            .with_help("建议: 缩小借用作用域，或使用块 `{ ... }` 显式结束先前的借用");
            self.emit(d);
        } else if new_is_mut {
            let d = Diagnostic::error(
                "锈0502",
                format!(
                    "无法在存在不可变借用的同时将 `{}` 可变借用",
                    existing.target
                ),
            )
            .with_primary(span, "可变借用在此处发生")
            .with_secondary(existing.origin_span, "不可变借用在此处仍然有效")
            .with_help("建议: 等待不可变借用结束后再进行可变借用");
            self.emit(d);
        } else {
            let d = Diagnostic::error(
                "锈0502",
                format!(
                    "无法在存在可变借用的同时将 `{}` 借用为不可变引用",
                    existing.target
                ),
            )
            .with_primary(span, "不可变借用在此处发生")
            .with_secondary(existing.origin_span, "可变借用在此处仍然有效")
            .with_help("建议: 等待可变借用结束后再进行不可变借用");
            self.emit(d);
        }
    }

    fn report_borrow_period_modify(&mut self, name: &str, existing: &BorrowRecord, span: Span) {
        let d = Diagnostic::error("锈0506", format!("无法在存在借用时对 `{}` 赋值", name))
            .with_primary(span, format!("在借用仍然有效时修改 `{}`", name))
            .with_secondary(existing.origin_span, "借用在此处发生并仍被使用")
            .with_help("建议: 将修改操作移到借用结束之后，或缩短引用的生命周期");
        self.emit(d);
    }

    fn report_borrow_period_move(&mut self, name: &str, existing: &BorrowRecord, span: Span) {
        let d = Diagnostic::error("锈0505", format!("无法在存在借用时移动 `{}`", name))
            .with_primary(span, format!("在借用仍然有效时移动 `{}`", name))
            .with_secondary(existing.origin_span, "借用在此处发生并仍被使用")
            .with_help("建议: 等待借用结束后再移动该值，或改为传递引用");
        self.emit(d);
    }

    // ------------------------- 变量与作用域 -------------------------

    fn typed_var_ty(&self, name: &str) -> Option<(Type, bool)> {
        for key in &self.func_keys {
            if let Some(v) = self.typed.var_types.get(&(key.clone(), name.to_string())) {
                return Some(v.clone());
            }
        }
        None
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        if let Some(scope) = self.scopes.pop() {
            let names: Vec<String> = scope.keys().cloned().collect();
            if !names.is_empty() {
                self.borrows
                    .retain(|b| !b.ref_var.as_deref().map(|n| names.iter().any(|x| x == n)).unwrap_or(false));
            }
        }
        if self.scopes.is_empty() {
            self.scopes.push(HashMap::new());
        }
    }

    fn bind_var(&mut self, name: String, ty: Type, is_mut: bool, decl_span: Span) {
        let id = self.next_var_id;
        self.next_var_id += 1;
        self.borrows
            .retain(|b| b.ref_var.as_deref() != Some(name.as_str()));
        if self.scopes.is_empty() {
            self.scopes.push(HashMap::new());
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                name,
                VarInfo {
                    id,
                    ty,
                    is_mut,
                    state: VarState::Owned,
                    decl_span,
                },
            );
        }
    }

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn set_var_state(&mut self, name: &str, state: VarState) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(v) = scope.get_mut(name) {
                v.state = state;
                return;
            }
        }
    }

    fn snapshot(&self) -> HashMap<usize, VarState> {
        let mut map = HashMap::new();
        for scope in &self.scopes {
            for v in scope.values() {
                map.insert(v.id, v.state.clone());
            }
        }
        map
    }

    fn restore(&mut self, snap: &HashMap<usize, VarState>) {
        for scope in self.scopes.iter_mut() {
            for v in scope.values_mut() {
                if let Some(s) = snap.get(&v.id) {
                    v.state = s.clone();
                }
            }
        }
    }

    fn merge_snapshots(
        base: &HashMap<usize, VarState>,
        a: &HashMap<usize, VarState>,
        b: &HashMap<usize, VarState>,
    ) -> HashMap<usize, VarState> {
        let mut out = HashMap::new();
        for (id, base_state) in base {
            let sa = a.get(id).cloned().unwrap_or_else(|| base_state.clone());
            let sb = b.get(id).cloned().unwrap_or_else(|| base_state.clone());
            let merged = match (&sa, &sb) {
                (VarState::Owned, VarState::Owned) => VarState::Owned,
                (VarState::Moved { span, .. }, VarState::Owned)
                | (VarState::Owned, VarState::Moved { span, .. }) => VarState::Moved {
                    span: *span,
                    maybe: true,
                },
                (VarState::Moved { span, .. }, VarState::Moved { .. }) => VarState::Moved {
                    span: *span,
                    maybe: true,
                },
            };
            out.insert(*id, merged);
        }
        out
    }

    fn pos_of(&mut self, expr: &Expr) -> usize {
        let key = expr as *const Expr as usize;
        if let Some(&p) = self.pos_map.get(&key) {
            p
        } else {
            self.clock += 1;
            self.clock
        }
    }

    fn active_borrows_at(&self, target: &str, pos: usize) -> Vec<BorrowRecord> {
        self.borrows
            .iter()
            .filter(|b| {
                b.target == target
                    && match b.release_at {
                        None => true,
                        Some(r) => pos <= r,
                    }
            })
            .cloned()
            .collect()
    }

    fn check_borrow_conflicts(&mut self, target: &str, is_mut: bool, span: Span, pos: usize) {
        let actives = self.active_borrows_at(target, pos);
        for b in &actives {
            if b.is_mut && is_mut {
                self.report_borrow_conflict(b, is_mut, span);
                return;
            }
            if b.is_mut != is_mut {
                self.report_borrow_conflict(b, is_mut, span);
                return;
            }
        }
    }

    fn promote_borrow(&mut self, origin_id: usize, ref_var: &str, base_pos: usize) {
        let release = self.last_use.get(ref_var).copied().unwrap_or(base_pos);
        let release = release.max(base_pos);
        for b in self.borrows.iter_mut() {
            if b.origin_id == origin_id && b.release_at.is_none() {
                b.ref_var = Some(ref_var.to_string());
                b.release_at = Some(release);
                break;
            }
        }
    }

    fn clear_temp_borrows(&mut self) {
        self.borrows.retain(|b| b.release_at.is_some());
    }
}

fn root_ident(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Path(p) if p.segments.len() == 1 => Some(p.segments[0].ident.name.clone()),
        ExprKind::SelfVal => Some("自身".to_string()),
        ExprKind::Field { receiver, .. }
        | ExprKind::TupleIndex { receiver, .. }
        | ExprKind::Index { receiver, .. } => root_ident(receiver),
        _ => None,
    }
}

fn write_root(expr: &Expr) -> (Option<String>, bool) {
    match &expr.kind {
        ExprKind::Path(p) if p.segments.len() == 1 => {
            (Some(p.segments[0].ident.name.clone()), false)
        }
        ExprKind::SelfVal => (Some("自身".to_string()), false),
        ExprKind::Field { receiver, .. }
        | ExprKind::TupleIndex { receiver, .. }
        | ExprKind::Index { receiver, .. } => write_root(receiver),
        ExprKind::Deref(inner) => (root_ident(inner), true),
        _ => (None, false),
    }
}

impl<'a> Ctx<'a> {
    fn expr_hint(&self, expr: &Expr) -> Option<Type> {
        self.typed
            .expr_types
            .get(&(expr.span.start, expr.span.end))
            .cloned()
    }

    fn var_value_ty(&self, var: &VarInfo, expr: &Expr) -> Type {
        if is_unknown(&var.ty) {
            if let Some(h) = self.expr_hint(expr) {
                if !is_unknown(&h) {
                    return h;
                }
            }
        }
        var.ty.clone()
    }

    fn is_unit_variant_name(&self, name: &str, ty: &Type) -> bool {
        match ty {
            Type::Option(_) => name == "无",
            Type::Result(_, _) => false,
            Type::Enum { name: ename, .. } => self
                .enum_defs
                .get(ename)
                .map(|vs| vs.iter().any(|(v, ts)| v == name && ts.is_empty()))
                .unwrap_or(false),
            _ => name == "无",
        }
    }

    fn variant_field_types(&self, vname: &str, ty: &Type) -> Vec<Type> {
        match ty {
            Type::Option(inner) => {
                if vname == "有" {
                    vec![(**inner).clone()]
                } else {
                    vec![]
                }
            }
            Type::Result(ok, err) => {
                if vname == "成功" {
                    vec![(**ok).clone()]
                } else if vname == "失败" {
                    vec![(**err).clone()]
                } else {
                    vec![]
                }
            }
            Type::Enum { name, args } => {
                if name == "选项" {
                    return if vname == "有" {
                        vec![args.first().cloned().unwrap_or(Type::Unknown)]
                    } else {
                        vec![]
                    };
                }
                if name == "结果" {
                    return if vname == "成功" {
                        vec![args.first().cloned().unwrap_or(Type::Unknown)]
                    } else if vname == "失败" {
                        vec![args.get(1).cloned().unwrap_or(Type::Unknown)]
                    } else {
                        vec![]
                    };
                }
                if let Some(vs) = self.enum_defs.get(name) {
                    if let Some((_, ts)) = vs.iter().find(|(v, _)| v == vname) {
                        return ts.clone();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn bind_pattern(&mut self, pat: &Pattern, ty: &Type, default_mut: bool) -> Vec<String> {
        let mut names = Vec::new();
        match &pat.kind {
            PatternKind::Wildcard
            | PatternKind::IntLit(_)
            | PatternKind::BoolLit(_)
            | PatternKind::CharLit(_)
            | PatternKind::StringLit(_)
            | PatternKind::Range { .. } => {}
            PatternKind::Ident {
                is_mut,
                is_ref,
                name,
            } => {
                if self.is_unit_variant_name(&name.name, ty) {
                    return names;
                }
                let mut vty = self
                    .typed_var_ty(&name.name)
                    .map(|(t, _)| t)
                    .unwrap_or_else(|| ty.clone());
                if is_unknown(&vty) {
                    vty = ty.clone();
                }
                if *is_ref {
                    vty = Type::Ref {
                        is_mut: false,
                        inner: Box::new(vty),
                    };
                }
                let tmut = self
                    .typed_var_ty(&name.name)
                    .map(|(_, m)| m)
                    .unwrap_or(false);
                self.bind_var(
                    name.name.clone(),
                    vty,
                    default_mut || *is_mut || tmut,
                    name.span,
                );
                names.push(name.name.clone());
            }
            PatternKind::Tuple(ps) => {
                if let Type::Tuple(ts) = ty {
                    for (i, p) in ps.iter().enumerate() {
                        let t = ts.get(i).cloned().unwrap_or(Type::Unknown);
                        names.extend(self.bind_pattern(p, &t, default_mut));
                    }
                } else {
                    for p in ps {
                        names.extend(self.bind_pattern(p, &Type::Unknown, default_mut));
                    }
                }
            }
            PatternKind::Variant { path, fields } => {
                let vname = path.last_name().unwrap_or("").to_string();
                let tys = self.variant_field_types(&vname, ty);
                for (i, p) in fields.iter().enumerate() {
                    let t = tys.get(i).cloned().unwrap_or(Type::Unknown);
                    names.extend(self.bind_pattern(p, &t, default_mut));
                }
            }
            PatternKind::Struct { path, fields, .. } => {
                let sname = path.last_name().unwrap_or("").to_string();
                let defs = self.struct_defs.get(&sname).cloned().unwrap_or_default();
                for (fname, p) in fields {
                    let t = defs
                        .iter()
                        .find(|(n, _)| n == &fname.name)
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Type::Unknown);
                    names.extend(self.bind_pattern(p, &t, default_mut));
                }
            }
            PatternKind::Or(ps) => {
                if let Some(first) = ps.first() {
                    names.extend(self.bind_pattern(first, ty, default_mut));
                }
            }
        }
        names
    }

    fn consume_checked(&mut self, checked: &CheckedExpr, expr: &Expr) {
        if checked.is_borrow || checked.no_move || checked.ty.is_copy() {
            return;
        }
        if matches!(checked.ty, Type::Ref { .. }) {
            return;
        }
        let Some(name) = &checked.root_var else {
            return;
        };
        let Some(var) = self.lookup_var(name).cloned() else {
            return;
        };
        if !matches!(var.state, VarState::Owned) {
            return;
        }
        let pos = self.pos_of(expr);
        if let Some(b) = self.active_borrows_at(name, pos).into_iter().next() {
            self.report_borrow_period_move(name, &b, expr.span);
        }
        self.set_var_state(
            name,
            VarState::Moved {
                span: expr.span,
                maybe: false,
            },
        );
    }

    fn check_block_scoped(&mut self, block: &Block) -> CheckedExpr {
        self.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
            self.clear_temp_borrows();
        }
        let last = if let Some(tail) = &block.tail {
            self.check_expr(tail)
        } else {
            CheckedExpr::plain(Type::Unit)
        };
        self.clear_temp_borrows();
        self.pop_scope();
        last
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            } => {
                let mut base_ty = ty
                    .as_ref()
                    .map(|t| self.resolve_ty_cur(t))
                    .unwrap_or(Type::Unknown);
                let mut ref_origin: Option<usize> = None;
                if let Some(init_expr) = init {
                    let chk = self.check_expr(init_expr);
                    if matches!(init_expr.kind, ExprKind::Ref { .. }) {
                        ref_origin = Some(init_expr as *const Expr as usize);
                    }
                    self.consume_checked(&chk, init_expr);
                    if is_unknown(&base_ty) {
                        base_ty = chk.ty.clone();
                    }
                }
                let names = self.bind_pattern(pattern, &base_ty, *is_mut);
                if let (Some(origin_id), Some(first_name), Some(init_expr)) =
                    (ref_origin, names.first(), init.as_ref())
                {
                    let base_pos = self.pos_of(init_expr);
                    self.promote_borrow(origin_id, first_name, base_pos);
                }
            }
            StmtKind::Expr { expr, .. } => {
                self.check_expr(expr);
            }
            StmtKind::Item(_) => {}
        }
    }
}

fn peel_ref_ty(ty: &Type) -> &Type {
    match ty {
        Type::Ref { inner, .. } => peel_ref_ty(inner),
        other => other,
    }
}

fn base_type_name(ty: &Type) -> Option<String> {
    match peel_ref_ty(ty) {
        Type::Struct { name, .. } | Type::Enum { name, .. } => Some(name.clone()),
        Type::String | Type::Str => Some("字串".to_string()),
        Type::Vec(_) | Type::Array(_, _) => Some("向量".to_string()),
        Type::Option(_) => Some("选项".to_string()),
        Type::Result(_, _) => Some("结果".to_string()),
        Type::Tuple(_) => Some("元组".to_string()),
        _ => None,
    }
}

impl<'a> Ctx<'a> {
    fn infer_path_ty(&self, path: &Path, expr: &Expr) -> Type {
        if let Some(h) = self.expr_hint(expr) {
            if !is_unknown(&h) {
                return h;
            }
        }
        match path.segments.len() {
            1 => {
                let name = path.segments[0].ident.name.as_str();
                if let Some(sig) = self.fn_sigs.get(name) {
                    return Type::Fn {
                        params: sig.params.iter().map(|(_, t)| t.clone()).collect(),
                        ret: Box::new(sig.ret.clone()),
                    };
                }
                if let Some(t) = self.typed.hir.consts.get(name) {
                    return t.clone();
                }
                if name == "无" {
                    return Type::Option(Box::new(Type::Unknown));
                }
                for vs in self.enum_defs.values() {
                    if vs.iter().any(|(v, ts)| v == name && ts.is_empty()) {
                        return Type::Enum {
                            name: String::new(),
                            args: Vec::new(),
                        };
                    }
                }
                Type::Unknown
            }
            2 => {
                let tyn = path.segments[0].ident.name.as_str();
                let last = path.segments[1].ident.name.as_str();
                match (tyn, last) {
                    ("选项", "无") | ("选项", "有") => Type::Option(Box::new(Type::Unknown)),
                    ("结果", "成功") | ("结果", "失败") => {
                        Type::Result(Box::new(Type::Unknown), Box::new(Type::Unknown))
                    }
                    _ => {
                        if self
                            .enum_defs
                            .get(tyn)
                            .map(|vs| vs.iter().any(|(v, _)| v == last))
                            .unwrap_or(false)
                        {
                            Type::Enum {
                                name: tyn.to_string(),
                                args: Vec::new(),
                            }
                        } else {
                            Type::Unknown
                        }
                    }
                }
            }
            _ => Type::Unknown,
        }
    }

    fn infer_call_ty(&self, callee: &Expr, args: &[CheckedExpr]) -> Type {
        if let ExprKind::Path(p) = &callee.kind {
            let segs: Vec<&str> = p
                .segments
                .iter()
                .map(|s| s.ident.name.as_str())
                .collect();
            if segs.len() == 1 {
                let name = segs[0];
                if let Some(sig) = self.fn_sigs.get(name) {
                    return sig.ret.clone();
                }
                if let Some(sig) = self.typed.hir.functions.get(name) {
                    return sig.ret.clone();
                }
                match name {
                    "有" => {
                        if let Some(a) = args.first() {
                            return Type::Option(Box::new(a.ty.clone()));
                        }
                    }
                    "无" => return Type::Option(Box::new(Type::Unknown)),
                    "成功" => {
                        return Type::Result(
                            Box::new(args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unknown)),
                            Box::new(
                                args.get(1)
                                    .map(|a| a.ty.clone())
                                    .unwrap_or(Type::Unknown),
                            ),
                        )
                    }
                    "失败" => {
                        return Type::Result(
                            Box::new(Type::Unknown),
                            Box::new(args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unknown)),
                        )
                    }
                    _ => {}
                }
            } else if segs.len() >= 2 {
                let tyn = segs[segs.len() - 2];
                let m = segs[segs.len() - 1];
                match (tyn, m) {
                    ("字串", "从") | ("字串", "新建") => return Type::String,
                    ("向量", "新建") => return Type::Vec(Box::new(Type::Unknown)),
                    ("向量", "从") => {
                        let elem = args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unknown);
                        return Type::Vec(Box::new(elem));
                    }
                    ("选项", "有") => {
                        let t = args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unknown);
                        return Type::Option(Box::new(t));
                    }
                    ("选项", "无") => return Type::Option(Box::new(Type::Unknown)),
                    ("结果", "成功") => {
                        let t = args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unknown);
                        return Type::Result(Box::new(t), Box::new(Type::Unknown));
                    }
                    ("结果", "失败") => {
                        let t = args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unknown);
                        return Type::Result(Box::new(Type::Unknown), Box::new(t));
                    }
                    _ => {
                        if let Some(ms) = self.methods.get(&(tyn.to_string(), m.to_string())) {
                            return ms.ret.clone();
                        }
                        if self
                            .enum_defs
                            .get(tyn)
                            .map(|vs| vs.iter().any(|(v, _)| v == m))
                            .unwrap_or(false)
                        {
                            return Type::Enum {
                                name: tyn.to_string(),
                                args: Vec::new(),
                            };
                        }
                    }
                }
            }
        }
        Type::Unknown
    }

    fn method_kind(&self, recv_ty: &Type, method: &str) -> MethodKind {
        if let Some(tname) = base_type_name(recv_ty) {
            if let Some(ms) = self.methods.get(&(tname.clone(), method.to_string())) {
                return match ms.self_kind {
                    SelfKind::RefMut => MethodKind::MutSelf,
                    SelfKind::Ref => MethodKind::RefSelf,
                    SelfKind::Value => MethodKind::Value,
                    SelfKind::None => MethodKind::Unknown,
                };
            }
            if let Ok(sig) = self
                .typed
                .hir
                .methods
                .get(&(tname.clone(), method.to_string()))
                .ok_or(())
            {
                if sig.has_self {
                    return if sig.self_is_mut {
                        MethodKind::MutSelf
                    } else {
                        MethodKind::RefSelf
                    };
                }
            }
            if matches!(tname.as_str(), "字串" | "向量" | "选项" | "结果") {
                if method == "克隆" {
                    return MethodKind::RefSelf;
                }
                if mutating_builtin(method) {
                    return MethodKind::MutSelf;
                }
                if immutable_builtin(method) {
                    return MethodKind::RefSelf;
                }
            }
        }
        if method == "克隆" {
            MethodKind::RefSelf
        } else {
            MethodKind::Unknown
        }
    }

    fn infer_method_ret(&self, recv_ty: &Type, method: &str, expr: &Expr) -> Type {
        if let Some(h) = self.expr_hint(expr) {
            if !is_unknown(&h) {
                return h;
            }
        }
        if let Some(tname) = base_type_name(recv_ty) {
            if let Some(ms) = self.methods.get(&(tname.clone(), method.to_string())) {
                return ms.ret.clone();
            }
            if let Ok(sig) = self
                .typed
                .hir
                .methods
                .get(&(tname.clone(), method.to_string()))
                .ok_or(())
            {
                return sig.ret.clone();
            }
            if let Some(t) = self.typed.hir.functions.get(method) {
                let _ = t;
            }
        }
        match peel_ref_ty(recv_ty) {
            Type::String | Type::Str => match method {
                "长度" | "字节长" | "按字节取" => ty_i64(),
                "克隆" | "转大写" | "转小写" | "切片" => Type::String,
                "包含" | "为空" | "等于" => Type::Bool,
                "追加" | "推入字节" => Type::Unit,
                _ => Type::Unknown,
            },
            Type::Vec(elem) => match method {
                "长度" => ty_i64(),
                "为空" | "包含" => Type::Bool,
                "推入" | "清空" | "插入" | "排序" | "反转" => Type::Unit,
                "弹出" | "获取" => Type::Option(elem.clone()),
                "移除" => (**elem).clone(),
                "克隆" => Type::Vec(elem.clone()),
                "连接" => Type::String,
                _ => Type::Unknown,
            },
            Type::Array(elem, _) => match method {
                "长度" => ty_i64(),
                "为空" | "包含" => Type::Bool,
                "推入" | "清空" | "插入" | "排序" | "反转" => Type::Unit,
                "弹出" | "获取" => Type::Option(elem.clone()),
                "移除" => (**elem).clone(),
                "克隆" => Type::Vec(elem.clone()),
                _ => Type::Unknown,
            },
            Type::Option(inner) => match method {
                "是有" | "是无" => Type::Bool,
                "解包" | "解包或" => (**inner).clone(),
                "克隆" => Type::Option(inner.clone()),
                _ => Type::Unknown,
            },
            Type::Result(ok, err) => match method {
                "是成功" | "是失败" => Type::Bool,
                "解包" => (**ok).clone(),
                "解包错" => (**err).clone(),
                "克隆" => Type::Result(ok.clone(), err.clone()),
                _ => Type::Unknown,
            },
            _ => {
                if method == "克隆" {
                    peel_ref_ty(recv_ty).clone()
                } else {
                    Type::Unknown
                }
            }
        }
    }

    fn field_ty(&self, recv_ty: &Type, field: &str, expr: &Expr) -> Type {
        if let Some(h) = self.expr_hint(expr) {
            if !is_unknown(&h) {
                return h;
            }
        }
        match peel_ref_ty(recv_ty) {
            Type::Struct { name, .. } => self
                .struct_defs
                .get(name)
                .and_then(|fs| fs.iter().find(|(n, _)| n == field).map(|(_, t)| t.clone()))
                .unwrap_or(Type::Unknown),
            _ => Type::Unknown,
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> CheckedExpr {
        match &expr.kind {
            ExprKind::IntLit(_) => CheckedExpr::plain(ty_i64()),
            ExprKind::FloatLit(_) => CheckedExpr::plain(ty_f64()),
            ExprKind::BoolLit(_) => CheckedExpr::plain(Type::Bool),
            ExprKind::CharLit(_) => CheckedExpr::plain(Type::Char),
            ExprKind::StringLit(_) => CheckedExpr::plain(Type::String),
            ExprKind::Unit => CheckedExpr::plain(Type::Unit),
            ExprKind::SelfVal => {
                let name = "自身".to_string();
                if let Some(var) = self.lookup_var(&name).cloned() {
                    if let VarState::Moved { span, maybe } = var.state {
                        self.report_moved(&name, span, maybe, expr.span);
                    }
                    let ty = self.var_value_ty(&var, expr);
                    CheckedExpr {
                        ty,
                        root_var: Some(name),
                        is_borrow: false,
                        no_move: false,
                    }
                } else {
                    CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Unknown))
                }
            }
            ExprKind::Path(path) => {
                if path.segments.len() == 1 {
                    let name = path.segments[0].ident.name.clone();
                    if let Some(var) = self.lookup_var(&name).cloned() {
                        if let VarState::Moved { span, maybe } = var.state {
                            self.report_moved(&name, span, maybe, expr.span);
                        }
                        let ty = self.var_value_ty(&var, expr);
                        return CheckedExpr {
                            ty,
                            root_var: Some(name),
                            is_borrow: false,
                            no_move: false,
                        };
                    }
                }
                let ty = self.infer_path_ty(path, expr);
                CheckedExpr::plain(ty)
            }
            ExprKind::Unary { op, expr: inner } => {
                let chk = self.check_expr(inner);
                let ty = match op {
                    UnaryOp::Not => {
                        if matches!(chk.ty, Type::Bool) {
                            Type::Bool
                        } else {
                            self.expr_hint(expr).unwrap_or(chk.ty.clone())
                        }
                    }
                    UnaryOp::Neg => self.expr_hint(expr).unwrap_or(chk.ty.clone()),
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Binary { op, left, right } => {
                let l = self.check_expr(left);
                let r = self.check_expr(right);
                let ty = match op {
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                    | BinOp::And | BinOp::Or => Type::Bool,
                    _ => {
                        if let Some(h) = self.expr_hint(expr) {
                            if !is_unknown(&h) {
                                h
                            } else if !is_unknown(&l.ty) {
                                l.ty.clone()
                            } else {
                                r.ty.clone()
                            }
                        } else if !is_unknown(&l.ty) {
                            l.ty.clone()
                        } else {
                            r.ty.clone()
                        }
                    }
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Assign { op, target, value } => {
                let val_chk = self.check_expr(value);
                self.consume_checked(&val_chk, value);
                let is_direct_ref = matches!(value.kind, ExprKind::Ref { .. });
                let val_origin = &**value as *const Expr as usize;
                let val_pos = self.pos_of(value);
                let (root, through_deref) = write_root(target);
                match &target.kind {
                    ExprKind::Path(p) if p.segments.len() == 1 => {}
                    ExprKind::SelfVal => {}
                    ExprKind::Field { receiver, .. }
                    | ExprKind::TupleIndex { receiver, .. } => {
                        let _ = self.check_expr(receiver);
                    }
                    ExprKind::Index { receiver, index } => {
                        let _ = self.check_expr(receiver);
                        let _ = self.check_expr(index);
                    }
                    ExprKind::Deref(inner) => {
                        let _ = self.check_expr(inner);
                    }
                    _ => {
                        let _ = self.check_expr(target);
                    }
                }
                if let Some(name) = &root {
                    if let Some(var) = self.lookup_var(name).cloned() {
                        if !through_deref {
                            let place_target = matches!(
                                target.kind,
                                ExprKind::Field { .. }
                                    | ExprKind::TupleIndex { .. }
                                    | ExprKind::Index { .. }
                            );
                            let mut_ref = matches!(var.ty, Type::Ref { is_mut: true, .. });
                            let can_mut = var.is_mut || (place_target && mut_ref);
                            if !can_mut {
                                let what = if op.is_some() { "复合赋值" } else { "赋值" };
                                self.report_immutable_assign(name, target.span, var.decl_span, what);
                            } else {
                                let pos = self.pos_of(target);
                                if let Some(b) =
                                    self.active_borrows_at(name, pos).into_iter().next()
                                {
                                    self.report_borrow_period_modify(name, &b, target.span);
                                }
                            }
                        }
                        self.set_var_state(name, VarState::Owned);
                        if is_direct_ref && !through_deref {
                            self.borrows
                                .retain(|b| b.ref_var.as_deref() != Some(name.as_str()));
                            let target_pos = self.pos_of(target);
                            let base = target_pos.max(val_pos);
                            self.promote_borrow(val_origin, name, base);
                        }
                    }
                }
                CheckedExpr::plain(Type::Unit)
            }
            ExprKind::Cast { expr: inner, ty } => {
                let _ = self.check_expr(inner);
                let t = self.resolve_ty_cur(ty);
                CheckedExpr::plain(t)
            }
            ExprKind::Ref {
                is_mut,
                expr: inner,
            } => {
                let inner_chk = self.check_expr(inner);
                let pos = self.pos_of(expr);
                let mut inner_ty = inner_chk.ty.clone();
                if is_unknown(&inner_ty) {
                    if let Some(r) = &inner_chk.root_var {
                        if let Some(v) = self.lookup_var(r) {
                            inner_ty = v.ty.clone();
                        }
                    }
                }
                if let Some(name) = &inner_chk.root_var {
                    if let Some(var) = self.lookup_var(name).cloned() {
                        if matches!(var.state, VarState::Owned) {
                            if *is_mut && !var.is_mut {
                                let d = Diagnostic::error(
                                    "锈0596",
                                    format!("无法将不可变变量 `{}` 借用为可变引用", name),
                                )
                                .with_primary(
                                    expr.span,
                                    format!("不能将不可变变量 `{}` 借用为 `&可变`", name),
                                )
                                .with_secondary(var.decl_span, "变量在此处被声明为不可变")
                                .with_help(format!(
                                    "建议: 将其声明为可变变量: `让 可变 {} = ...`",
                                    name
                                ));
                                self.emit(d);
                            } else {
                                self.check_borrow_conflicts(name, *is_mut, expr.span, pos);
                                self.borrows.push(BorrowRecord {
                                    target: name.clone(),
                                    is_mut: *is_mut,
                                    origin_span: expr.span,
                                    origin_id: expr as *const Expr as usize,
                                    ref_var: None,
                                    release_at: None,
                                });
                            }
                        }
                    }
                }
                CheckedExpr {
                    ty: Type::Ref {
                        is_mut: *is_mut,
                        inner: Box::new(inner_ty),
                    },
                    root_var: None,
                    is_borrow: true,
                    no_move: true,
                }
            }
            ExprKind::Deref(inner) => {
                let chk = self.check_expr(inner);
                let ty = match &chk.ty {
                    Type::Ref { inner: it, .. } => (**it).clone(),
                    _ => self.expr_hint(expr).unwrap_or(Type::Unknown),
                };
                CheckedExpr {
                    ty,
                    root_var: None,
                    is_borrow: false,
                    no_move: true,
                }
            }
            ExprKind::Call { callee, args } => {
                let _callee_chk = self.check_expr(callee);
                let mut arg_checks = Vec::with_capacity(args.len());
                for arg in args {
                    let c = self.check_expr(arg);
                    self.consume_checked(&c, arg);
                    arg_checks.push(c);
                }
                let ty = match self.expr_hint(expr) {
                    Some(h) if !is_unknown(&h) => h,
                    _ => self.infer_call_ty(callee, &arg_checks),
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => {
                let recv = self.check_expr(receiver);
                let mname = method.name.as_str();
                let kind = self.method_kind(&recv.ty, mname);
                let pos = self.pos_of(receiver);
                if let Some(root) = &recv.root_var {
                    if let Some(var) = self.lookup_var(root).cloned() {
                        match kind {
                            MethodKind::MutSelf => {
                                let mut_ref =
                                    matches!(var.ty, Type::Ref { is_mut: true, .. });
                                if !var.is_mut && !mut_ref {
                                    let d = Diagnostic::error(
                                        "锈0384",
                                        format!("无法对不可变变量 `{}` 重新赋值", root),
                                    )
                                    .with_primary(
                                        receiver.span,
                                        format!(
                                            "调用方法 `{}` 需要可变接收者 `&可变 自身`，但 `{}` 不是可变变量",
                                            mname, root
                                        ),
                                    )
                                    .with_secondary(var.decl_span, "变量在此处被声明为不可变")
                                    .with_help(format!(
                                        "建议: 将其声明为可变变量: `让 可变 {} = ...`",
                                        root
                                    ))
                                    .with_note(format!(
                                        "方法 `{}` 的接收者为 `&可变 自身`",
                                        mname
                                    ));
                                    self.emit(d);
                                } else {
                                    self.check_borrow_conflicts(
                                        root,
                                        true,
                                        receiver.span,
                                        pos,
                                    );
                                }
                            }
                            MethodKind::RefSelf => {
                                self.check_borrow_conflicts(root, false, receiver.span, pos);
                            }
                            _ => {}
                        }
                    }
                }
                // `等于` 是纯比较方法，不消耗参数（与 `==` / `!=` 一致）。
                let is_pure_eq = mname == "等于"
                    && matches!(peel_ref_ty(&recv.ty), Type::String | Type::Str);
                let mut arg_checks = Vec::with_capacity(args.len());
                for arg in args {
                    let c = self.check_expr(arg);
                    if !is_pure_eq {
                        self.consume_checked(&c, arg);
                    }
                    arg_checks.push(c);
                }
                let ty = self.infer_method_ret(&recv.ty, mname, expr);
                CheckedExpr::plain(ty)
            }
            ExprKind::Field { receiver, field } => {
                let recv = self.check_expr(receiver);
                let ty = self.field_ty(&recv.ty, &field.name, expr);
                CheckedExpr {
                    ty,
                    root_var: recv.root_var,
                    is_borrow: false,
                    no_move: false,
                }
            }
            ExprKind::TupleIndex { receiver, index } => {
                let recv = self.check_expr(receiver);
                let ty = match peel_ref_ty(&recv.ty) {
                    Type::Tuple(ts) => ts.get(*index).cloned().unwrap_or(Type::Unknown),
                    _ => self.expr_hint(expr).unwrap_or(Type::Unknown),
                };
                CheckedExpr {
                    ty,
                    root_var: recv.root_var,
                    is_borrow: false,
                    no_move: false,
                }
            }
            ExprKind::Index { receiver, index } => {
                let recv = self.check_expr(receiver);
                let _idx = self.check_expr(index);
                let ty = match peel_ref_ty(&recv.ty) {
                    Type::Array(e, _) | Type::Vec(e) => (**e).clone(),
                    Type::String | Type::Str => Type::Char,
                    _ => self.expr_hint(expr).unwrap_or(Type::Unknown),
                };
                CheckedExpr {
                    ty,
                    root_var: recv.root_var,
                    is_borrow: false,
                    no_move: true,
                }
            }
            ExprKind::Tuple(es) => {
                let mut tys = Vec::with_capacity(es.len());
                for e in es {
                    let c = self.check_expr(e);
                    self.consume_checked(&c, e);
                    tys.push(c.ty);
                }
                CheckedExpr::plain(Type::Tuple(tys))
            }
            ExprKind::Array(es) => {
                let mut elem_ty = Type::Unknown;
                for (i, e) in es.iter().enumerate() {
                    let c = self.check_expr(e);
                    self.consume_checked(&c, e);
                    if i == 0 {
                        elem_ty = c.ty;
                    }
                }
                CheckedExpr::plain(Type::Array(Box::new(elem_ty), es.len()))
            }
            ExprKind::ArrayRepeat { value, count } => {
                let v = self.check_expr(value);
                let _c = self.check_expr(count);
                let len = match &count.kind {
                    ExprKind::IntLit(n) => (*n).max(0) as usize,
                    _ => 0,
                };
                CheckedExpr::plain(Type::Array(Box::new(v.ty), len))
            }
            ExprKind::StructLit { path, fields } => {
                for f in fields {
                    let c = self.check_expr(&f.value);
                    self.consume_checked(&c, &f.value);
                }
                let name = path.last_name().unwrap_or("").to_string();
                CheckedExpr::plain(Type::Struct {
                    name,
                    args: Vec::new(),
                })
            }
            ExprKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    let _ = self.check_expr(s);
                }
                if let Some(e) = end {
                    let _ = self.check_expr(e);
                }
                CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Unknown))
            }
            ExprKind::Block(b) => self.check_block_scoped(b),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let _cond = self.check_expr(cond);
                let base = self.snapshot();
                let then_chk = self.check_block_scoped(then_block);
                let then_snap = self.snapshot();
                self.restore(&base);
                let (else_snap, else_ty) = if let Some(eb) = else_branch {
                    let c = self.check_expr(eb);
                    (self.snapshot(), Some(c.ty))
                } else {
                    (base.clone(), None)
                };
                let merged = Self::merge_snapshots(&base, &then_snap, &else_snap);
                self.restore(&merged);
                let ty = if let Some(h) = self.expr_hint(expr) {
                    if !is_unknown(&h) {
                        h
                    } else {
                        else_ty.unwrap_or(then_chk.ty)
                    }
                } else {
                    else_ty.unwrap_or(then_chk.ty)
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Match { scrutinee, arms } => {
                let scr = self.check_expr(scrutinee);
                let base = self.snapshot();
                let mut merged = base.clone();
                let mut arm_ty: Option<Type> = None;
                for arm in arms {
                    self.restore(&base);
                    self.push_scope();
                    let _ = self.bind_pattern(&arm.pattern, &scr.ty, false);
                    if let Some(g) = &arm.guard {
                        let _ = self.check_expr(g);
                    }
                    let body_chk = self.check_expr(&arm.body);
                    if arm_ty.is_none() {
                        arm_ty = Some(body_chk.ty.clone());
                    }
                    self.pop_scope();
                    let arm_snap = self.snapshot();
                    merged = Self::merge_snapshots(&base, &merged, &arm_snap);
                }
                self.restore(&merged);
                let ty = match self.expr_hint(expr) {
                    Some(h) if !is_unknown(&h) => h,
                    _ => arm_ty.unwrap_or(Type::Unknown),
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Loop { body } => {
                let base = self.snapshot();
                self.check_block_scoped(body);
                let after = self.snapshot();
                let merged = Self::merge_snapshots(&base, &base, &after);
                self.restore(&merged);
                CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Unit))
            }
            ExprKind::While { cond, body } => {
                let _cond = self.check_expr(cond);
                let base = self.snapshot();
                self.check_block_scoped(body);
                let after = self.snapshot();
                let merged = Self::merge_snapshots(&base, &base, &after);
                self.restore(&merged);
                CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Unit))
            }
            ExprKind::For {
                pattern,
                iter,
                body,
            } => {
                let iter_chk = self.check_expr(iter);
                let elem_ty = match peel_ref_ty(&iter_chk.ty) {
                    Type::Array(e, _) | Type::Vec(e) => (**e).clone(),
                    Type::String | Type::Str => Type::Char,
                    _ => {
                        if matches!(&iter.kind, ExprKind::Range { .. }) {
                            ty_i64()
                        } else {
                            Type::Unknown
                        }
                    }
                };
                let base = self.snapshot();
                self.push_scope();
                let _ = self.bind_pattern(pattern, &elem_ty, false);
                self.check_block_scoped(body);
                self.pop_scope();
                let after = self.snapshot();
                let merged = Self::merge_snapshots(&base, &base, &after);
                self.restore(&merged);
                CheckedExpr::plain(Type::Unit)
            }
            ExprKind::Return(opt) => {
                if let Some(e) = opt {
                    let c = self.check_expr(e);
                    self.consume_checked(&c, e);
                    if matches!(self.cur_ret_ty, Type::Ref { .. }) {
                        if let ExprKind::Ref { expr: inner, .. } = &e.kind {
                            if let Some(root) = root_ident(inner) {
                                if root != "自身" {
                                    if let Some(var) = self.lookup_var(&root).cloned() {
                                        // 指向引用参数所借用数据的引用是合法的
                                        if !matches!(var.ty, Type::Ref { .. }) {
                                            self.report_dangling_ref(&root, e.span, var.decl_span);
                                        }
                                    }
                                }
                            }
                        } else if let ExprKind::Path(p) = &e.kind {
                            if p.segments.len() == 1 {
                                let rname = p.segments[0].ident.name.as_str();
                                if let Some(b) = self
                                    .borrows
                                    .iter()
                                    .find(|b| b.ref_var.as_deref() == Some(rname))
                                    .cloned()
                                {
                                    if b.target != "自身" {
                                        if let Some(var) = self.lookup_var(&b.target).cloned() {
                                            if !matches!(var.ty, Type::Ref { .. }) {
                                                self.report_dangling_ref(
                                                    &b.target,
                                                    e.span,
                                                    var.decl_span,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Never))
            }
            ExprKind::Break(opt) => {
                if let Some(e) = opt {
                    let c = self.check_expr(e);
                    self.consume_checked(&c, e);
                }
                CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Never))
            }
            ExprKind::Continue => {
                CheckedExpr::plain(self.expr_hint(expr).unwrap_or(Type::Unit))
            }
            ExprKind::Closure {
                params,
                ret_ty,
                body,
                ..
            } => {
                self.push_scope();
                let mut ptys = Vec::new();
                for (pname, pty) in params {
                    let t = pty
                        .as_ref()
                        .map(|t| self.resolve_ty_cur(t))
                        .unwrap_or(Type::Unknown);
                    self.bind_var(pname.name.clone(), t.clone(), false, pname.span);
                    ptys.push(t);
                }
                let body_chk = self.check_expr(body);
                self.pop_scope();
                let rty = ret_ty
                    .as_ref()
                    .map(|t| self.resolve_ty_cur(t))
                    .unwrap_or_else(|| body_chk.ty.clone());
                let ty = match self.expr_hint(expr) {
                    Some(h) if !is_unknown(&h) => h,
                    _ => Type::Fn {
                        params: ptys,
                        ret: Box::new(rty),
                    },
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::MacroCall { name, args } => {
                let mname = name.name.as_str();
                let consume = mname == "向量";
                let mut arg_tys = Vec::new();
                for a in args {
                    let c = self.check_expr(a);
                    if consume {
                        self.consume_checked(&c, a);
                    }
                    arg_tys.push(c.ty);
                }
                let ty = match mname {
                    "向量" => Type::Vec(Box::new(
                        arg_tys.first().cloned().unwrap_or(Type::Unknown),
                    )),
                    "格式化" => Type::String,
                    "打印" | "打印行" | "断言" | "断言相等" => Type::Unit,
                    "恐慌" => Type::Never,
                    _ => Type::Unknown,
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Try(inner) => {
                let c = self.check_expr(inner);
                let ty = match peel_ref_ty(&c.ty) {
                    Type::Option(it) => (**it).clone(),
                    Type::Result(ok, _) => (**ok).clone(),
                    _ => self.expr_hint(expr).unwrap_or(Type::Unknown),
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Await(inner) => {
                let c = self.check_expr(inner);
                let ty = match self.expr_hint(expr) {
                    Some(h) if !is_unknown(&h) => h,
                    _ => c.ty,
                };
                CheckedExpr::plain(ty)
            }
            ExprKind::Unsafe(b) => self.check_block_scoped(b),
        }
    }
}

impl<'a> Ctx<'a> {
    fn report_dangling_ref(&mut self, name: &str, span: Span, decl_span: Span) {
        let d = Diagnostic::error(
            "锈0597",
            format!("无法返回对局部变量 `{}` 的引用（生命周期不够长）", name),
        )
        .with_primary(span, "返回的引用指向局部变量，局部变量在函数返回时被销毁")
        .with_secondary(decl_span, "局部变量在此处被声明")
        .with_help("建议: 改为返回所有权（直接返回值本身），或接受来自调用方传入的引用");
        self.emit(d);
    }
}
