//! 类型检查器单元测试（直接构造 AST，不依赖 xiuyu-parser）。

use xiuyu_ast::*;
use xiuyu_hir::{FloatWidth, IntWidth, Type, TypeckOutput};
use xiuyu_span::{FileId, Span};

struct B {
    pos: usize,
}

impl B {
    fn new() -> Self {
        Self { pos: 10 }
    }

    fn sp(&mut self, n: usize) -> Span {
        let start = self.pos;
        let len = n.max(1);
        self.pos += len + 3;
        Span::new(FileId(0), start, start + len)
    }

    fn ident(&mut self, name: &str) -> Ident {
        let sp = self.sp(name.chars().count());
        Ident::new(name, sp)
    }

    fn path(&mut self, name: &str) -> Path {
        Path::simple(self.ident(name))
    }

    fn ty(&mut self, name: &str) -> TypeExpr {
        let path = self.path(name);
        let span = path.span;
        TypeExpr {
            kind: TypeKind::Path(path),
            span,
        }
    }

    fn ty_generic(&mut self, name: &str, args: Vec<TypeExpr>) -> TypeExpr {
        let ident = self.ident(name);
        let span = ident.span;
        TypeExpr {
            kind: TypeKind::Path(Path {
                segments: vec![PathSegment {
                    ident,
                    generics: args,
                }],
                span,
            }),
            span,
        }
    }

    fn ty_ref(&mut self, inner: TypeExpr, is_mut: bool) -> TypeExpr {
        let span = self.sp(1);
        TypeExpr {
            kind: TypeKind::Ref {
                lifetime: None,
                is_mut,
                inner: Box::new(inner),
            },
            span,
        }
    }

    fn ty_self(&mut self) -> TypeExpr {
        let span = self.sp(6);
        TypeExpr {
            kind: TypeKind::SelfType,
            span,
        }
    }

    fn gparam(&mut self, name: &str) -> GenericParam {
        let id = self.ident(name);
        let span = self.sp(1);
        GenericParam {
            name: id,
            bounds: Vec::new(),
            is_lifetime: false,
            span,
        }
    }

    fn e_path(&mut self, name: &str) -> Expr {
        let path = self.path(name);
        let span = path.span;
        Expr {
            kind: ExprKind::Path(path),
            span,
        }
    }

    fn e_int(&mut self, v: i128) -> Expr {
        let span = self.sp(1);
        Expr {
            kind: ExprKind::IntLit(v),
            span,
        }
    }

    fn e_float(&mut self, v: f64) -> Expr {
        let span = self.sp(3);
        Expr {
            kind: ExprKind::FloatLit(v),
            span,
        }
    }

    fn e_str(&mut self, s: &str) -> Expr {
        let span = self.sp(s.len().max(1));
        Expr {
            kind: ExprKind::StringLit(s.to_string()),
            span,
        }
    }

    fn e_bool(&mut self, v: bool) -> Expr {
        let span = self.sp(1);
        Expr {
            kind: ExprKind::BoolLit(v),
            span,
        }
    }

    fn e_char(&mut self, c: char) -> Expr {
        let span = self.sp(1);
        Expr {
            kind: ExprKind::CharLit(c),
            span,
        }
    }

    fn e_self(&mut self) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::SelfVal,
            span,
        }
    }

    fn e_call(&mut self, callee: Expr, args: Vec<Expr>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span,
        }
    }

    fn e_call_path(&mut self, name: &str, args: Vec<Expr>) -> Expr {
        let callee = self.e_path(name);
        self.e_call(callee, args)
    }

    fn e_call_qual(&mut self, qual: &str, name: &str, args: Vec<Expr>) -> Expr {
        let qual_id = self.ident(qual);
        let name_id = self.ident(name);
        let span = self.sp(2);
        let path = Path {
            segments: vec![
                PathSegment {
                    ident: qual_id,
                    generics: vec![],
                },
                PathSegment {
                    ident: name_id,
                    generics: vec![],
                },
            ],
            span,
        };
        let callee = Expr {
            kind: ExprKind::Path(path),
            span,
        };
        self.e_call(callee, args)
    }

    fn e_method(&mut self, recv: Expr, name: &str, args: Vec<Expr>) -> Expr {
        let method = self.ident(name);
        let span = self.sp(2);
        Expr {
            kind: ExprKind::MethodCall {
                receiver: Box::new(recv),
                method,
                args,
            },
            span,
        }
    }

    fn e_field(&mut self, recv: Expr, name: &str) -> Expr {
        let field = self.ident(name);
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Field {
                receiver: Box::new(recv),
                field,
            },
            span,
        }
    }

    fn e_index(&mut self, recv: Expr, index: Expr) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Index {
                receiver: Box::new(recv),
                index: Box::new(index),
            },
            span,
        }
    }

    fn e_bin(&mut self, op: BinOp, left: Expr, right: Expr) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            },
            span,
        }
    }

    fn e_unary(&mut self, op: UnaryOp, inner: Expr) -> Expr {
        let span = self.sp(1);
        Expr {
            kind: ExprKind::Unary {
                op,
                expr: Box::new(inner),
            },
            span,
        }
    }

    fn e_assign(&mut self, target: Expr, value: Expr) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Assign {
                op: None,
                target: Box::new(target),
                value: Box::new(value),
            },
            span,
        }
    }

    fn e_struct_lit(&mut self, name: &str, fields: Vec<(&str, Expr)>) -> Expr {
        let path = self.path(name);
        let span = self.sp(2);
        let mut out_fields = Vec::new();
        for (fname, value) in fields {
            let fid = self.ident(fname);
            let fspan = fid.span;
            out_fields.push(StructLitField {
                name: fid,
                value,
                span: fspan,
            });
        }
        Expr {
            kind: ExprKind::StructLit {
                path,
                fields: out_fields,
            },
            span,
        }
    }

    fn e_macro(&mut self, name: &str, args: Vec<Expr>) -> Expr {
        let ident = self.ident(name);
        let span = ident.span;
        Expr {
            kind: ExprKind::MacroCall { name: ident, args },
            span,
        }
    }

    fn e_array(&mut self, elems: Vec<Expr>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Array(elems),
            span,
        }
    }

    fn e_tuple(&mut self, elems: Vec<Expr>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Tuple(elems),
            span,
        }
    }

    fn e_block(&mut self, block: Block) -> Expr {
        let span = block.span;
        Expr {
            kind: ExprKind::Block(block),
            span,
        }
    }

    fn block(&mut self, stmts: Vec<Stmt>, tail: Option<Expr>) -> Block {
        let span = self.sp(1);
        Block {
            stmts,
            tail: tail.map(Box::new),
            span,
        }
    }

    fn stmt_expr(&mut self, expr: Expr) -> Stmt {
        let span = expr.span;
        Stmt {
            kind: StmtKind::Expr {
                expr,
                has_semi: true,
            },
            span,
        }
    }

    fn pattern_ident(&mut self, name: &str, is_mut: bool) -> Pattern {
        let name_id = self.ident(name);
        let span = name_id.span;
        Pattern {
            kind: PatternKind::Ident {
                is_mut,
                is_ref: false,
                name: name_id,
            },
            span,
        }
    }

    fn stmt_let(
        &mut self,
        name: &str,
        is_mut: bool,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
    ) -> Stmt {
        let pattern = self.pattern_ident(name, is_mut);
        let span = pattern.span;
        Stmt {
            kind: StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            },
            span,
        }
    }

    fn typed_param(&mut self, name: &str, ty: TypeExpr) -> FnParam {
        let name_id = self.ident(name);
        let span = name_id.span;
        FnParam::Typed {
            name: name_id,
            is_mut: false,
            ty,
            span,
        }
    }

    fn self_param(&mut self, is_ref: bool, is_mut: bool) -> FnParam {
        FnParam::SelfParam {
            is_ref,
            is_mut,
            span: self.sp(2),
        }
    }

    fn make_fn(
        &mut self,
        name: &str,
        params: Vec<FnParam>,
        ret: Option<TypeExpr>,
        body: Option<Block>,
    ) -> FnItem {
        let name_id = self.ident(name);
        FnItem {
            name: name_id,
            is_async: false,
            is_unsafe: false,
            generics: Vec::new(),
            params,
            ret_ty: ret,
            body,
            span: self.sp(1),
        }
    }

    fn wrap_fn(&mut self, f: FnItem) -> Item {
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::Fn(f),
            span,
        }
    }

    fn fn_item(
        &mut self,
        name: &str,
        params: Vec<FnParam>,
        ret: Option<TypeExpr>,
        stmts: Vec<Stmt>,
        tail: Option<Expr>,
    ) -> Item {
        let body = self.block(stmts, tail);
        let f = self.make_fn(name, params, ret, Some(body));
        self.wrap_fn(f)
    }

    fn main_item(&mut self, stmts: Vec<Stmt>, tail: Option<Expr>) -> Item {
        self.fn_item("主", vec![], None, stmts, tail)
    }

    fn struct_item(&mut self, name: &str, fields: Vec<(&str, TypeExpr)>) -> Item {
        let name_id = self.ident(name);
        let mut out_fields = Vec::new();
        for (fname, ty) in fields {
            let fid = self.ident(fname);
            let span = fid.span;
            out_fields.push(StructField {
                vis: Visibility::Public,
                name: fid,
                ty,
                span,
            });
        }
        let s = StructItem {
            name: name_id,
            generics: Vec::new(),
            fields: out_fields,
            span: self.sp(1),
        };
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::Struct(s),
            span,
        }
    }

    fn enum_item(&mut self, name: &str, variants: Vec<(&str, Vec<TypeExpr>)>) -> Item {
        let name_id = self.ident(name);
        let mut out = Vec::new();
        for (vname, tys) in variants {
            let vid = self.ident(vname);
            let span = vid.span;
            let kind = if tys.is_empty() {
                VariantKind::Unit
            } else {
                VariantKind::Tuple(tys)
            };
            out.push(EnumVariant {
                name: vid,
                kind,
                span,
            });
        }
        let e = EnumItem {
            name: name_id,
            generics: Vec::new(),
            variants: out,
            span: self.sp(1),
        };
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::Enum(e),
            span,
        }
    }

    fn impl_item(
        &mut self,
        trait_name: Option<&str>,
        target: TypeExpr,
        methods: Vec<FnItem>,
    ) -> Item {
        let trait_path = trait_name.map(|t| self.path(t));
        let imp = ImplItem {
            generics: Vec::new(),
            trait_path,
            target_ty: target,
            methods,
            span: self.sp(1),
        };
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::Impl(imp),
            span,
        }
    }

    fn trait_item(&mut self, name: &str, methods: Vec<FnItem>) -> Item {
        let name_id = self.ident(name);
        let t = TraitItem {
            name: name_id,
            generics: Vec::new(),
            methods,
            span: self.sp(1),
        };
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::Trait(t),
            span,
        }
    }

    fn e_match(&mut self, scrutinee: Expr, arms: Vec<MatchArm>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span,
        }
    }

    fn pat_wildcard(&mut self) -> Pattern {
        let span = self.sp(1);
        Pattern {
            kind: PatternKind::Wildcard,
            span,
        }
    }

    fn pat_bool(&mut self, v: bool) -> Pattern {
        let span = self.sp(1);
        Pattern {
            kind: PatternKind::BoolLit(v),
            span,
        }
    }

    fn pat_variant(&mut self, qual: Option<&str>, name: &str, fields: Vec<Pattern>) -> Pattern {
        let path = match qual {
            Some(q) => {
                let qi = self.ident(q);
                let ni = self.ident(name);
                let span = self.sp(2);
                Path {
                    segments: vec![
                        PathSegment {
                            ident: qi,
                            generics: vec![],
                        },
                        PathSegment {
                            ident: ni,
                            generics: vec![],
                        },
                    ],
                    span,
                }
            }
            None => self.path(name),
        };
        let span = self.sp(1);
        Pattern {
            kind: PatternKind::Variant { path, fields },
            span,
        }
    }

    fn arm(&mut self, pattern: Pattern, body: Expr) -> MatchArm {
        let span = self.sp(1);
        MatchArm {
            pattern,
            guard: None,
            body,
            span,
        }
    }

    fn e_if(&mut self, cond: Expr, then_block: Block, else_branch: Option<Expr>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch: else_branch.map(Box::new),
            },
            span,
        }
    }

    fn e_return(&mut self, value: Option<Expr>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Return(value.map(Box::new)),
            span,
        }
    }

    fn e_break(&mut self, value: Option<Expr>) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Break(value.map(Box::new)),
            span,
        }
    }

    fn e_while(&mut self, cond: Expr, body: Block) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::While {
                cond: Box::new(cond),
                body,
            },
            span,
        }
    }

    fn e_loop(&mut self, body: Block) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Loop { body },
            span,
        }
    }

    fn e_for(&mut self, pattern: Pattern, iter: Expr, body: Block) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::For {
                pattern,
                iter: Box::new(iter),
                body,
            },
            span,
        }
    }

    fn e_range(&mut self, start: Option<Expr>, end: Option<Expr>, inclusive: bool) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Range {
                start: start.map(Box::new),
                end: end.map(Box::new),
                inclusive,
            },
            span,
        }
    }

    fn e_ref(&mut self, expr: Expr, is_mut: bool) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Ref {
                is_mut,
                expr: Box::new(expr),
            },
            span,
        }
    }

    fn e_deref(&mut self, expr: Expr) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Deref(Box::new(expr)),
            span,
        }
    }

    fn e_cast(&mut self, expr: Expr, ty: TypeExpr) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Cast {
                expr: Box::new(expr),
                ty,
            },
            span,
        }
    }

    fn e_closure(
        &mut self,
        params: Vec<(&str, Option<TypeExpr>)>,
        ret: Option<TypeExpr>,
        body: Expr,
    ) -> Expr {
        let mut ps = Vec::new();
        for (n, t) in params {
            let id = self.ident(n);
            ps.push((id, t));
        }
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Closure {
                is_move: false,
                params: ps,
                ret_ty: ret,
                body: Box::new(body),
            },
            span,
        }
    }

    fn e_assign_op(&mut self, op: BinOp, target: Expr, value: Expr) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::Assign {
                op: Some(op),
                target: Box::new(target),
                value: Box::new(value),
            },
            span,
        }
    }

    fn e_tuple_index(&mut self, recv: Expr, index: usize) -> Expr {
        let span = self.sp(2);
        Expr {
            kind: ExprKind::TupleIndex {
                receiver: Box::new(recv),
                index,
            },
            span,
        }
    }

    fn const_item(&mut self, name: &str, ty: TypeExpr, value: Expr) -> Item {
        let id = self.ident(name);
        let c = ConstItem {
            name: id,
            is_static: false,
            is_mut: false,
            ty,
            value,
            span: self.sp(1),
        };
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::Const(c),
            span,
        }
    }

    fn type_alias_item(&mut self, name: &str, ty: TypeExpr) -> Item {
        let id = self.ident(name);
        let a = TypeAliasItem {
            name: id,
            generics: Vec::new(),
            ty,
            span: self.sp(1),
        };
        let span = self.sp(1);
        Item {
            vis: Visibility::Private,
            kind: ItemKind::TypeAlias(a),
            span,
        }
    }
}

fn check(items: Vec<Item>) -> TypeckOutput {
    let program = Program {
        items,
        span: Span::new(FileId(0), 0, usize::MAX / 2),
    };
    crate::check_program(&program)
}

fn has_diag(out: &TypeckOutput, code: &str, needle: &str) -> bool {
    out.diagnostics
        .iter()
        .any(|d| d.code.as_deref() == Some(code) && d.message.contains(needle))
}

fn diag_count(out: &TypeckOutput, code: &str) -> usize {
    out.diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some(code))
        .count()
}

fn render_diags(out: &TypeckOutput) -> String {
    out.diagnostics
        .iter()
        .map(|d| {
            format!(
                "{:?} {} {}",
                d.code,
                d.message,
                d.labels
                    .iter()
                    .map(|l| l.message.clone())
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_ok(out: &TypeckOutput) {
    assert!(!out.has_errors(), "存在意外诊断:\n{}", render_diags(out));
}

fn var_info(out: &TypeckOutput, fname: &str, vname: &str) -> (Type, bool) {
    out.var_types
        .get(&(fname.to_string(), vname.to_string()))
        .unwrap_or_else(|| panic!("缺少变量类型信息: {fname}::{vname}"))
        .clone()
}

fn var_ty(out: &TypeckOutput, fname: &str, vname: &str) -> Type {
    var_info(out, fname, vname).0
}

fn expr_ty_at(out: &TypeckOutput, span: Span) -> Type {
    out.expr_types
        .get(&(span.start, span.end))
        .unwrap_or_else(|| panic!("缺少表达式类型信息: {:?}", (span.start, span.end)))
        .clone()
}

#[test]
fn valid_arithmetic_and_literal_adaptation() {
    let mut b = B::new();
    let lit8 = b.e_int(5);
    let lit8_span = lit8.span;
    let ty8 = b.ty("整8");
    let s1 = b.stmt_let("小", false, Some(ty8), Some(lit8));

    let px = b.e_path("小");
    let lit3 = b.e_int(3);
    let add = b.e_bin(BinOp::Add, px, lit3);
    let s2 = b.stmt_let("和", true, None, Some(add));

    let f1 = b.e_float(1.5);
    let f2 = b.e_float(2.5);
    let fadd = b.e_bin(BinOp::Add, f1, f2);
    let tyf = b.ty("浮64");
    let s3 = b.stmt_let("浮", false, Some(tyf), Some(fadd));

    let inner = b.e_int(4);
    let neg = b.e_unary(UnaryOp::Neg, inner);
    let lit2 = b.e_int(2);
    let mul = b.e_bin(BinOp::Mul, neg, lit2);
    let s4 = b.stmt_let("积", false, None, Some(mul));

    let m = b.main_item(vec![s1, s2, s3, s4], None);
    let out = check(vec![m]);
    assert_ok(&out);
    assert_eq!(var_ty(&out, "主", "小"), Type::Int(IntWidth::I8));
    assert_eq!(expr_ty_at(&out, lit8_span), Type::Int(IntWidth::I8));
    assert_eq!(var_ty(&out, "主", "和"), Type::Int(IntWidth::I8));
    assert!(var_info(&out, "主", "和").1);
    assert_eq!(var_ty(&out, "主", "浮"), Type::Float(FloatWidth::F64));
    assert_eq!(var_ty(&out, "主", "积"), Type::Int(IntWidth::I64));
}

#[test]
fn type_mismatch_let_reports_0308() {
    let mut b = B::new();
    let s = b.e_str("你好");
    let ty = b.ty("整64");
    let l1 = b.stmt_let("x", false, Some(ty), Some(s));
    let tyb = b.ty("布尔");
    let one = b.e_int(1);
    let l2 = b.stmt_let("y", false, Some(tyb), Some(one));
    let m = b.main_item(vec![l1, l2], None);
    let out = check(vec![m]);
    assert_eq!(diag_count(&out, "锈0308"), 2, "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "类型不匹配"));
    assert!(has_diag(&out, "锈0308", "串片"));
}

#[test]
fn undefined_variable_and_function_report_0202() {
    let mut b = B::new();
    let px = b.e_path("不存在");
    let one = b.e_int(1);
    let add = b.e_bin(BinOp::Add, px, one);
    let l = b.stmt_let("y", false, None, Some(add));
    let call = b.e_call_path("缺失函数", vec![]);
    let st = b.stmt_expr(call);
    let m = b.main_item(vec![l, st], None);
    let out = check(vec![m]);
    assert!(has_diag(&out, "锈0202", "不存在"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0202", "缺失函数"), "{}", render_diags(&out));
}

#[test]
fn wrong_argument_count_reports_0061() {
    let mut b = B::new();
    let t1 = b.ty("整64");
    let p1 = b.typed_param("甲", t1);
    let t2 = b.ty("整64");
    let p2 = b.typed_param("乙", t2);
    let pa = b.e_path("甲");
    let pb = b.e_path("乙");
    let body_add = b.e_bin(BinOp::Add, pa, pb);
    let ret = b.ty("整64");
    let body = b.block(vec![], Some(body_add));
    let f = b.make_fn("加", vec![p1, p2], Some(ret), Some(body));
    let fn_item = b.wrap_fn(f);

    let one = b.e_int(1);
    let call1 = b.e_call_path("加", vec![one]);
    let l1 = b.stmt_let("结果甲", false, None, Some(call1));
    let a = b.e_int(1);
    let c = b.e_int(2);
    let d = b.e_int(3);
    let call2 = b.e_call_path("加", vec![a, c, d]);
    let l2 = b.stmt_let("结果乙", false, None, Some(call2));

    let m = b.main_item(vec![l1, l2], None);
    let out = check(vec![fn_item, m]);
    assert_eq!(diag_count(&out, "锈0061"), 2, "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0061", "加"));
}

#[test]
fn unknown_method_reports_0599() {
    let mut b = B::new();
    let s = b.e_str("你好");
    let from = b.e_call_qual("字串", "从", vec![s]);
    let l = b.stmt_let("串", false, None, Some(from));
    let recv = b.e_path("串");
    let call = b.e_method(recv, "不存在", vec![]);
    let st = b.stmt_expr(call);
    let one = b.e_int(1);
    let call2 = b.e_method(one, "任意方法", vec![]);
    let st2 = b.stmt_expr(call2);
    let m = b.main_item(vec![l, st, st2], None);
    let out = check(vec![m]);
    assert_eq!(diag_count(&out, "锈0599"), 2, "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0599", "字串"));
    assert!(has_diag(&out, "锈0599", "任意方法"));
    assert!(has_diag(&out, "锈0599", "整64"));
}

#[test]
fn binary_operator_errors_report_0369_and_0308() {
    let mut b = B::new();
    let one = b.e_int(1);
    let t = b.e_bool(true);
    let e1 = b.e_bin(BinOp::Add, one, t);
    let l1 = b.stmt_let("甲", false, None, Some(e1));

    let tr = b.e_bool(true);
    let one2 = b.e_int(1);
    let e2 = b.e_bin(BinOp::Or, tr, one2);
    let l2 = b.stmt_let("乙", false, None, Some(e2));

    let s1 = b.e_str("甲");
    let s2 = b.e_str("乙");
    let e3 = b.e_bin(BinOp::Sub, s1, s2);
    let l3 = b.stmt_let("丙", false, None, Some(e3));

    let n1 = b.e_int(1);
    let n2 = b.e_int(2);
    let cmp = b.e_bin(BinOp::Lt, n1, n2);
    let bt = b.e_bool(true);
    let land = b.e_bin(BinOp::And, cmp, bt);
    let l4 = b.stmt_let("丁", false, None, Some(land));

    let m = b.main_item(vec![l1, l2, l3, l4], None);
    let out = check(vec![m]);
    assert!(has_diag(&out, "锈0369", "`+`"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0369", "`-`"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "布尔"), "{}", render_diags(&out));
    assert_eq!(var_ty(&out, "主", "丁"), Type::Bool);
}

#[test]
fn string_methods_and_concatenation() {
    let mut b = B::new();
    let s = b.e_str("你好");
    let from = b.e_call_qual("字串", "从", vec![s]);
    let from_span = from.span;
    let l1 = b.stmt_let("串", true, None, Some(from));
    let recv = b.e_path("串");
    let arg = b.e_str("，世界");
    let append = b.e_method(recv, "追加", vec![arg]);
    let st_append = b.stmt_expr(append);
    let p1 = b.e_path("串");
    let bang = b.e_str("!");
    let cat = b.e_bin(BinOp::Add, p1, bang);
    let l2 = b.stmt_let("结果", false, None, Some(cat));
    let p2 = b.e_path("结果");
    let len_call = b.e_method(p2, "长度", vec![]);
    let l3 = b.stmt_let("长度", false, None, Some(len_call));
    let p3 = b.e_path("结果");
    let clone_call = b.e_method(p3, "克隆", vec![]);
    let l4 = b.stmt_let("副本", false, None, Some(clone_call));
    let m = b.main_item(vec![l1, st_append, l2, l3, l4], None);
    let out = check(vec![m]);
    assert_ok(&out);
    assert_eq!(expr_ty_at(&out, from_span), Type::String);
    assert_eq!(var_ty(&out, "主", "串"), Type::String);
    assert!(var_info(&out, "主", "串").1);
    assert_eq!(var_ty(&out, "主", "结果"), Type::String);
    assert_eq!(var_ty(&out, "主", "长度"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "副本"), Type::String);
}

#[test]
fn struct_literal_impl_methods_and_fields() {
    let mut b = B::new();
    let tx = b.ty("整64");
    let ty = b.ty("整64");
    let struct_item = b.struct_item("点", vec![("横", tx), ("纵", ty)]);

    let ptx = b.ty("整64");
    let px = b.typed_param("横坐标", ptx);
    let pty = b.ty("整64");
    let py = b.typed_param("纵坐标", pty);
    let vx = b.e_path("横坐标");
    let vy = b.e_path("纵坐标");
    let lit = b.e_struct_lit("点", vec![("横", vx), ("纵", vy)]);
    let ret_self = b.ty_self();
    let body_new = b.block(vec![], Some(lit));
    let f_new = b.make_fn("新建", vec![px, py], Some(ret_self), Some(body_new));

    let sparam = b.self_param(true, false);
    let self_expr = b.e_self();
    let field_access = b.e_field(self_expr, "横");
    let ret64 = b.ty("整64");
    let body_get = b.block(vec![], Some(field_access));
    let f_get = b.make_fn("横坐标", vec![sparam], Some(ret64), Some(body_get));

    let target = b.ty("点");
    let impl_item = b.impl_item(None, target, vec![f_new, f_get]);

    let a1 = b.e_int(1);
    let a2 = b.e_int(2);
    let call_new = b.e_call_qual("点", "新建", vec![a1, a2]);
    let l_p = b.stmt_let("点甲", false, None, Some(call_new));
    let recv_p = b.e_path("点甲");
    let m_call = b.e_method(recv_p, "横坐标", vec![]);
    let l_h = b.stmt_let("横值", false, None, Some(m_call));
    let recv_field = b.e_path("点甲");
    let f_read = b.e_field(recv_field, "纵");
    let l_y = b.stmt_let("纵值", false, None, Some(f_read));

    let main_item = b.main_item(vec![l_p, l_h, l_y], None);
    let out = check(vec![struct_item, impl_item, main_item]);
    assert_ok(&out);
    let point_ty = Type::Struct {
        name: "点".to_string(),
        args: vec![],
    };
    assert_eq!(var_ty(&out, "主", "点甲"), point_ty);
    assert_eq!(var_ty(&out, "主", "横值"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "纵值"), Type::Int(IntWidth::I64));
    assert!(out
        .hir
        .methods
        .contains_key(&("点".to_string(), "横坐标".to_string())));
    assert_eq!(
        var_ty(&out, "横坐标", "自身"),
        Type::Ref {
            is_mut: false,
            inner: Box::new(point_ty)
        }
    );
}

#[test]
fn struct_literal_field_errors() {
    let mut b = B::new();
    let tx = b.ty("整64");
    let ty = b.ty("整64");
    let struct_item = b.struct_item("点", vec![("横", tx), ("纵", ty)]);

    // 缺少字段 纵，且 横 类型错误
    let wrong = b.e_str("错");
    let lit_missing = b.e_struct_lit("点", vec![("横", wrong)]);
    let l1 = b.stmt_let("甲", false, None, Some(lit_missing));

    // 未知字段 + 缺少字段
    let one = b.e_int(1);
    let two = b.e_int(2);
    let lit_unknown = b.e_struct_lit("点", vec![("横", one), ("不存在", two)]);
    let l2 = b.stmt_let("乙", false, None, Some(lit_unknown));

    let main_item = b.main_item(vec![l1, l2], None);
    let out = check(vec![struct_item, main_item]);
    assert!(has_diag(&out, "锈0315", "纵"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0209", "不存在"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "整64"), "{}", render_diags(&out));
}

#[test]
fn enum_construct_and_exhaustive_match() {
    let mut b = B::new();
    let f1 = b.ty("浮64");
    let f2 = b.ty("浮64");
    let f3 = b.ty("浮64");
    let shape_enum = b.enum_item("形状", vec![("圆", vec![f1]), ("矩形", vec![f2, f3])]);

    let arg = b.e_float(1.5);
    let circle = b.e_call_qual("形状", "圆", vec![arg]);
    let l_shape = b.stmt_let("形", false, None, Some(circle));
    let scrut = b.e_path("形");
    let r_pat = b.pattern_ident("半径", false);
    let r_body = b.e_path("半径");
    let pat1 = b.pat_variant(Some("形状"), "圆", vec![r_pat]);
    let arm1 = b.arm(pat1, r_body);
    let w_pat = b.pattern_ident("宽", false);
    let h_pat = b.pattern_ident("高", false);
    let w_expr = b.e_path("宽");
    let h_expr = b.e_path("高");
    let area_expr = b.e_bin(BinOp::Mul, w_expr, h_expr);
    let pat2 = b.pat_variant(Some("形状"), "矩形", vec![w_pat, h_pat]);
    let arm2 = b.arm(pat2, area_expr);
    let m_expr = b.e_match(scrut, vec![arm1, arm2]);
    let l_area = b.stmt_let("面积", false, None, Some(m_expr));
    let main_item = b.main_item(vec![l_shape, l_area], None);
    let out = check(vec![shape_enum, main_item]);
    assert_ok(&out);
    assert_eq!(
        var_ty(&out, "主", "形"),
        Type::Enum {
            name: "形状".to_string(),
            args: vec![],
        }
    );
    assert_eq!(var_ty(&out, "主", "面积"), Type::Float(FloatWidth::F64));
    assert_eq!(var_ty(&out, "主", "半径"), Type::Float(FloatWidth::F64));
    assert_eq!(var_ty(&out, "主", "宽"), Type::Float(FloatWidth::F64));
    assert_eq!(var_ty(&out, "主", "高"), Type::Float(FloatWidth::F64));
}

#[test]
fn option_and_result_builtins_and_match_forms() {
    let mut b = B::new();
    let five = b.e_int(5);
    let opt = b.e_call_qual("选项", "有", vec![five]);
    let l1 = b.stmt_let("选", false, None, Some(opt));

    let scrut = b.e_path("选");
    let vpat = b.pattern_ident("值项", false);
    let vbody = b.e_path("值项");
    let p_some = b.pat_variant(None, "有", vec![vpat]);
    let arm1 = b.arm(p_some, vbody);
    let zero = b.e_int(0);
    let p_none = b.pat_variant(None, "无", vec![]);
    let arm2 = b.arm(p_none, zero);
    let m = b.e_match(scrut, vec![arm1, arm2]);
    let l2 = b.stmt_let("值", false, None, Some(m));

    let inner_ty = b.ty("整64");
    let opt_ty = b.ty_generic("选项", vec![inner_ty]);
    let none_expr = b.e_path("无");
    let l3 = b.stmt_let("空值", false, Some(opt_ty), Some(none_expr));

    let one = b.e_int(1);
    let res = b.e_call_qual("结果", "成功", vec![one]);
    let l4 = b.stmt_let("成", false, None, Some(res));

    let main_item = b.main_item(vec![l1, l2, l3, l4], None);
    let out = check(vec![main_item]);
    assert_ok(&out);
    let i64_ty = Type::Int(IntWidth::I64);
    assert_eq!(
        var_ty(&out, "主", "选"),
        Type::Option(Box::new(i64_ty.clone()))
    );
    assert_eq!(var_ty(&out, "主", "值"), i64_ty);
    assert_eq!(
        var_ty(&out, "主", "空值"),
        Type::Option(Box::new(i64_ty.clone()))
    );
    assert_eq!(
        var_ty(&out, "主", "成"),
        Type::Result(Box::new(i64_ty), Box::new(Type::Unknown))
    );
}

#[test]
fn non_exhaustive_match_reports_0304() {
    let mut b = B::new();
    let bt = b.e_bool(true);
    let l1 = b.stmt_let("布", false, None, Some(bt));
    let scrut = b.e_path("布");
    let ptrue = b.pat_bool(true);
    let one = b.e_int(1);
    let arm = b.arm(ptrue, one);
    let m1 = b.e_match(scrut, vec![arm]);
    let l2 = b.stmt_let("甲", false, None, Some(m1));
    let main1 = b.main_item(vec![l1, l2], None);
    let out1 = check(vec![main1]);
    assert!(
        has_diag(&out1, "锈0304", "假"),
        "{}",
        render_diags(&out1)
    );

    let mut b2 = B::new();
    let f1 = b2.ty("浮64");
    let f2 = b2.ty("浮64");
    let f3 = b2.ty("浮64");
    let shape_enum = b2.enum_item("形状", vec![("圆", vec![f1]), ("矩形", vec![f2, f3])]);
    let arg = b2.e_float(2.0);
    let circle = b2.e_call_qual("形状", "圆", vec![arg]);
    let l3 = b2.stmt_let("形", false, None, Some(circle));
    let scrut2 = b2.e_path("形");
    let wild = b2.pat_wildcard();
    let pat_circle = b2.pat_variant(Some("形状"), "圆", vec![wild]);
    let body2 = b2.e_int(0);
    let arm2 = b2.arm(pat_circle, body2);
    let m2 = b2.e_match(scrut2, vec![arm2]);
    let l4 = b2.stmt_let("面积", false, None, Some(m2));
    let main2 = b2.main_item(vec![l3, l4], None);
    let out2 = check(vec![shape_enum, main2]);
    assert!(
        has_diag(&out2, "锈0304", "矩形"),
        "{}",
        render_diags(&out2)
    );

    // 带通配分支则穷尽
    let mut b3 = B::new();
    let bt3 = b3.e_bool(true);
    let l5 = b3.stmt_let("布", false, None, Some(bt3));
    let scrut3 = b3.e_path("布");
    let ptrue3 = b3.pat_bool(true);
    let one3 = b3.e_int(1);
    let arm3 = b3.arm(ptrue3, one3);
    let wild3 = b3.pat_wildcard();
    let zero3 = b3.e_int(0);
    let arm4 = b3.arm(wild3, zero3);
    let m3 = b3.e_match(scrut3, vec![arm3, arm4]);
    let l6 = b3.stmt_let("乙", false, None, Some(m3));
    let main3 = b3.main_item(vec![l5, l6], None);
    let out3 = check(vec![main3]);
    assert_ok(&out3);
}

#[test]
fn if_else_branch_typing() {
    let mut b = B::new();
    let cond = b.e_bool(true);
    let t1 = b.e_int(1);
    let then_blk = b.block(vec![], Some(t1));
    let e1 = b.e_int(2);
    let iff = b.e_if(cond, then_blk, Some(e1));
    let l1 = b.stmt_let("甲", false, None, Some(iff));

    let cond2 = b.e_bool(true);
    let t2 = b.e_int(1);
    let then2 = b.block(vec![], Some(t2));
    let e2 = b.e_str("错");
    let iff2 = b.e_if(cond2, then2, Some(e2));
    let l2 = b.stmt_let("乙", false, None, Some(iff2));

    let cond3 = b.e_int(1);
    let t3 = b.e_int(2);
    let then3 = b.block(vec![], Some(t3));
    let iff3 = b.e_if(cond3, then3, None);
    let l3 = b.stmt_let("丙", false, None, Some(iff3));

    let main_item = b.main_item(vec![l1, l2, l3], None);
    let out = check(vec![main_item]);
    assert_eq!(var_ty(&out, "主", "甲"), Type::Int(IntWidth::I64));
    assert!(has_diag(&out, "锈0308", "串片"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "布尔"), "{}", render_diags(&out));
    assert_eq!(var_ty(&out, "主", "丙"), Type::Unit);
}

#[test]
fn loops_ranges_break_and_iteration() {
    let mut b = B::new();
    let zero = b.e_int(0);
    let t64 = b.ty("整64");
    let l_sum = b.stmt_let("和", true, Some(t64), Some(zero));
    let zero2 = b.e_int(0);
    let t64b = b.ty("整64");
    let l_i = b.stmt_let("下标", true, Some(t64b), Some(zero2));

    let i1 = b.e_path("下标");
    let ten = b.e_int(10);
    let cond = b.e_bin(BinOp::Lt, i1, ten);
    let sum_l = b.e_path("和");
    let i2 = b.e_path("下标");
    let add_assign = b.e_assign_op(BinOp::Add, sum_l, i2);
    let st1 = b.stmt_expr(add_assign);
    let i3 = b.e_path("下标");
    let one = b.e_int(1);
    let inc = b.e_assign_op(BinOp::Add, i3, one);
    let st2 = b.stmt_expr(inc);
    let wbody = b.block(vec![st1, st2], None);
    let while_e = b.e_while(cond, wbody);
    let st_while = b.stmt_expr(while_e);

    let kpat = b.pattern_ident("项", false);
    let range_s = b.e_int(0);
    let range_e = b.e_int(5);
    let range = b.e_range(Some(range_s), Some(range_e), false);
    let sum_l2 = b.e_path("和");
    let kexpr = b.e_path("项");
    let add2 = b.e_assign_op(BinOp::Add, sum_l2, kexpr);
    let st_add2 = b.stmt_expr(add2);
    let fbody = b.block(vec![st_add2], None);
    let for_e = b.e_for(kpat, range, fbody);
    let st_for = b.stmt_expr(for_e);

    let v_elem1 = b.e_int(1);
    let v_elem2 = b.e_int(2);
    let vec_macro = b.e_macro("向量", vec![v_elem1, v_elem2]);
    let l_vec = b.stmt_let("列表", false, None, Some(vec_macro));
    let list_path = b.e_path("列表");
    let epat = b.pattern_ident("元素", false);
    let print_call = b.e_macro("打印", vec![]);
    let st_print = b.stmt_expr(print_call);
    let fbody2 = b.block(vec![st_print], None);
    let for2 = b.e_for(epat, list_path, fbody2);
    let st_for2 = b.stmt_expr(for2);

    let forty = b.e_int(42);
    let brk = b.e_break(Some(forty));
    let brk_stmt = b.stmt_expr(brk);
    let lbody = b.block(vec![brk_stmt], None);
    let loop_e = b.e_loop(lbody);
    let tret = b.ty("整64");
    let l_res = b.stmt_let("结果", false, Some(tret), Some(loop_e));

    let b1 = b.e_int(1);
    let brk1 = b.e_break(Some(b1));
    let brk1_stmt = b.stmt_expr(brk1);
    let bt = b.e_bool(true);
    let brk2 = b.e_break(Some(bt));
    let brk2_stmt = b.stmt_expr(brk2);
    let bad_body = b.block(vec![brk1_stmt, brk2_stmt], None);
    let bad_loop = b.e_loop(bad_body);
    let l_bad = b.stmt_let("坏循环", false, None, Some(bad_loop));

    let out_brk = b.e_break(None);
    let st_out = b.stmt_expr(out_brk);

    let main_item = b.main_item(
        vec![
            l_sum, l_i, st_while, st_for, l_vec, st_for2, l_res, l_bad, st_out,
        ],
        None,
    );
    let out = check(vec![main_item]);
    assert_eq!(diag_count(&out, "锈0308"), 1, "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0306", "跳出"), "{}", render_diags(&out));
    assert_eq!(var_ty(&out, "主", "项"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "元素"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "结果"), Type::Int(IntWidth::I64));
}

#[test]
fn references_deref_and_cast() {
    let mut b = B::new();
    let one = b.e_int(1);
    let t = b.ty("整64");
    let l1 = b.stmt_let("甲", true, Some(t), Some(one));
    let p = b.e_path("甲");
    let r = b.e_ref(p, false);
    let l2 = b.stmt_let("引", false, None, Some(r));
    let p2 = b.e_path("引");
    let d = b.e_deref(p2);
    let l3 = b.stmt_let("解", false, None, Some(d));
    let p3 = b.e_path("甲");
    let mr = b.e_ref(p3, true);
    let l4 = b.stmt_let("变引", false, None, Some(mr));
    let f = b.e_float(1.5);
    let t2 = b.ty("整64");
    let cast = b.e_cast(f, t2);
    let l5 = b.stmt_let("转", false, None, Some(cast));
    let bt = b.e_bool(true);
    let not = b.e_unary(UnaryOp::Not, bt);
    let l6 = b.stmt_let("非", false, None, Some(not));
    let s = b.e_str("甲");
    let t3 = b.ty("整64");
    let bad_cast = b.e_cast(s, t3);
    let l7 = b.stmt_let("坏转", false, None, Some(bad_cast));
    let lit = b.e_int(1);
    let bad_deref = b.e_deref(lit);
    let l8 = b.stmt_let("坏解", false, None, Some(bad_deref));
    let main_item = b.main_item(vec![l1, l2, l3, l4, l5, l6, l7, l8], None);
    let out = check(vec![main_item]);
    assert!(has_diag(&out, "锈0317", "作为"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0311", "解引用"), "{}", render_diags(&out));
    let i64_ty = Type::Int(IntWidth::I64);
    assert_eq!(var_ty(&out, "主", "解"), i64_ty);
    assert_eq!(
        var_ty(&out, "主", "变引"),
        Type::Ref {
            is_mut: true,
            inner: Box::new(Type::Int(IntWidth::I64))
        }
    );
    assert_eq!(var_ty(&out, "主", "转"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "非"), Type::Bool);
}

#[test]
fn builtin_macros_type_inference() {
    let mut b = B::new();
    let fmt_str = b.e_str("你好");
    let one = b.e_int(1);
    let print = b.e_macro("打印行", vec![fmt_str, one]);
    let print_span = print.span;
    let st_print = b.stmt_expr(print);
    let fmt = b.e_str("{}");
    let bt = b.e_bool(true);
    let format = b.e_macro("格式化", vec![fmt, bt]);
    let format_span = format.span;
    let l_fmt = b.stmt_let("文", false, None, Some(format));
    let e1 = b.e_int(1);
    let e2 = b.e_int(2);
    let e3 = b.e_int(3);
    let vec_m = b.e_macro("向量", vec![e1, e2, e3]);
    let vec_span = vec_m.span;
    let l_vec = b.stmt_let("列", false, None, Some(vec_m));
    let vnew = b.e_call_qual("向量", "新建", vec![]);
    let vnew_span = vnew.span;
    let inner_ty = b.ty("整64");
    let vec_ty = b.ty_generic("向量", vec![inner_ty]);
    let l_vnew = b.stmt_let("空列", false, Some(vec_ty), Some(vnew));
    let cond = b.e_bool(true);
    let assert1 = b.e_macro("断言", vec![cond]);
    let st_assert = b.stmt_expr(assert1);
    let a = b.e_int(1);
    let bb = b.e_int(1);
    let assert_eq = b.e_macro("断言相等", vec![a, bb]);
    let st_assert_eq = b.stmt_expr(assert_eq);
    let pmsg = b.e_str("炸");
    let panic_e = b.e_macro("恐慌", vec![pmsg]);
    let l_panic = b.stmt_let("永", false, None, Some(panic_e));
    let bad_cond = b.e_int(1);
    let bad_assert = b.e_macro("断言", vec![bad_cond]);
    let st_bad_assert = b.stmt_expr(bad_assert);
    let x = b.e_int(1);
    let y = b.e_str("x");
    let bad_eq = b.e_macro("断言相等", vec![x, y]);
    let st_bad_eq = b.stmt_expr(bad_eq);
    let unk_arg = b.e_int(1);
    let unknown_macro = b.e_macro("未知", vec![unk_arg]);
    let st_unknown = b.stmt_expr(unknown_macro);

    let main_item = b.main_item(
        vec![
            st_print,
            l_fmt,
            l_vec,
            l_vnew,
            st_assert,
            st_assert_eq,
            l_panic,
            st_bad_assert,
            st_bad_eq,
            st_unknown,
        ],
        None,
    );
    let out = check(vec![main_item]);
    let i64_ty = Type::Int(IntWidth::I64);
    assert_eq!(expr_ty_at(&out, print_span), Type::Unit);
    assert_eq!(expr_ty_at(&out, format_span), Type::String);
    assert_eq!(
        expr_ty_at(&out, vec_span),
        Type::Vec(Box::new(i64_ty.clone()))
    );
    assert_eq!(
        expr_ty_at(&out, vnew_span),
        Type::Vec(Box::new(i64_ty.clone()))
    );
    assert_eq!(var_ty(&out, "主", "文"), Type::String);
    assert_eq!(
        var_ty(&out, "主", "列"),
        Type::Vec(Box::new(i64_ty.clone()))
    );
    assert_eq!(
        var_ty(&out, "主", "空列"),
        Type::Vec(Box::new(i64_ty))
    );
    assert_eq!(var_ty(&out, "主", "永"), Type::Never);
    assert_eq!(diag_count(&out, "锈0308"), 2, "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0210", "未知"), "{}", render_diags(&out));
}

#[test]
fn trait_impl_missing_method_reports_0206() {
    let mut b = B::new();
    let sparam = b.self_param(true, false);
    let ret = b.ty("字串");
    let decl = b.make_fn("问好", vec![sparam], Some(ret), None);
    let tr = b.trait_item("问候", vec![decl]);
    let tname = b.ty("字串");
    let person = b.struct_item("人", vec![("名字", tname)]);
    let body = b.block(vec![], None);
    let other = b.make_fn("别的", vec![], None, Some(body));
    let target = b.ty("人");
    let impl_bad = b.impl_item(Some("问候"), target, vec![other]);
    let main_item = b.main_item(vec![], None);
    let out = check(vec![tr, person, impl_bad, main_item]);
    assert!(
        has_diag(&out, "锈0206", "问好"),
        "{}",
        render_diags(&out)
    );
    assert!(has_diag(&out, "锈0206", "问候"));

    let mut b2 = B::new();
    let tname2 = b2.ty("整64");
    let person2 = b2.struct_item("人", vec![("名字", tname2)]);
    let target2 = b2.ty("人");
    let impl2 = b2.impl_item(Some("不存在特质"), target2, vec![]);
    let main2 = b2.main_item(vec![], None);
    let out2 = check(vec![person2, impl2, main2]);
    assert!(
        has_diag(&out2, "锈0204", "不存在特质"),
        "{}",
        render_diags(&out2)
    );

    let mut b3 = B::new();
    let sp = b3.self_param(true, false);
    let ret3 = b3.ty("字串");
    let decl3 = b3.make_fn("问好", vec![sp], Some(ret3), None);
    let tr3 = b3.trait_item("问候", vec![decl3]);
    let tname3 = b3.ty("字串");
    let person3 = b3.struct_item("人", vec![("名字", tname3)]);
    let pt3 = b3.ty("人");
    let pref3 = b3.ty_ref(pt3, false);
    let p_self = b3.typed_param("自己", pref3);
    let sarg = b3.e_str("你好");
    let from = b3.e_call_qual("字串", "从", vec![sarg]);
    let body3 = b3.block(vec![], Some(from));
    let ret3b = b3.ty("字串");
    let m3 = b3.make_fn("问好", vec![p_self], Some(ret3b), Some(body3));
    let target3 = b3.ty("人");
    let impl3 = b3.impl_item(Some("问候"), target3, vec![m3]);
    let main3 = b3.main_item(vec![], None);
    let out3 = check(vec![tr3, person3, impl3, main3]);
    assert_ok(&out3);
}

#[test]
fn closures_params_returns_and_calls() {
    let mut b = B::new();
    let t1 = b.ty("整64");
    let t2 = b.ty("整64");
    let pa = b.e_path("甲");
    let pb = b.e_path("乙");
    let sum = b.e_bin(BinOp::Add, pa, pb);
    let cbody = b.block(vec![], Some(sum));
    let cbody_expr = b.e_block(cbody);
    let cret = b.ty("整64");
    let closure = b.e_closure(
        vec![("甲", Some(t1)), ("乙", Some(t2))],
        Some(cret),
        cbody_expr,
    );
    let l_f = b.stmt_let("加", false, None, Some(closure));
    let callee = b.e_path("加");
    let a1 = b.e_int(1);
    let a2 = b.e_int(2);
    let call = b.e_call(callee, vec![a1, a2]);
    let l_r = b.stmt_let("和", false, None, Some(call));
    let callee2 = b.e_path("加");
    let b1 = b.e_int(1);
    let b2 = b.e_str("错");
    let call_bad = b.e_call(callee2, vec![b1, b2]);
    let l_bad = b.stmt_let("错", false, None, Some(call_bad));
    let one = b.e_int(1);
    let l_num = b.stmt_let("数", false, None, Some(one));
    let callee3 = b.e_path("数");
    let arg3 = b.e_int(2);
    let call_non = b.e_call(callee3, vec![arg3]);
    let st_non = b.stmt_expr(call_non);
    let main_item = b.main_item(vec![l_f, l_r, l_bad, l_num, st_non], None);
    let out = check(vec![main_item]);
    let i64_ty = Type::Int(IntWidth::I64);
    assert_eq!(var_ty(&out, "主", "和"), i64_ty);
    assert_eq!(var_ty(&out, "主", "甲"), Type::Int(IntWidth::I64));
    assert_eq!(
        var_ty(&out, "主", "加"),
        Type::Fn {
            params: vec![Type::Int(IntWidth::I64), Type::Int(IntWidth::I64)],
            ret: Box::new(Type::Int(IntWidth::I64)),
        }
    );
    assert!(has_diag(&out, "锈0308", "串片"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0303", "不可调用"), "{}", render_diags(&out));
    let _ = i64_ty;
}

#[test]
fn generic_function_and_struct_inference() {
    let mut b = B::new();
    let tparam = b.ty("T");
    let p_val = b.typed_param("值", tparam);
    let e_val = b.e_path("值");
    let ret_t = b.ty("T");
    let body = b.block(vec![], Some(e_val));
    let mut f = b.make_fn("恒等", vec![p_val], Some(ret_t), Some(body));
    let gp = b.gparam("T");
    f.generics = vec![gp];
    let fn_item = b.wrap_fn(f);

    let tfield = b.ty("T");
    let fid = b.ident("值");
    let fspan = fid.span;
    let box_name = b.ident("盒");
    let box_gp = b.gparam("T");
    let box_span = b.sp(1);
    let box_struct = StructItem {
        name: box_name,
        generics: vec![box_gp],
        fields: vec![StructField {
            vis: Visibility::Public,
            name: fid,
            ty: tfield,
            span: fspan,
        }],
        span: box_span,
    };
    let box_item_span = b.sp(1);
    let box_item = Item {
        vis: Visibility::Private,
        kind: ItemKind::Struct(box_struct),
        span: box_item_span,
    };

    let targ = b.ty("T");
    let box_t = b.ty_generic("盒", vec![targ]);
    let sparam = b.self_param(true, false);
    let self_e = b.e_self();
    let field_e = b.e_field(self_e, "值");
    let ret_t2 = b.ty("T");
    let mbody = b.block(vec![], Some(field_e));
    let get_fn = b.make_fn("取", vec![sparam], Some(ret_t2), Some(mbody));
    let impl_gp = b.gparam("T");
    let impl_span = b.sp(1);
    let imp = ImplItem {
        generics: vec![impl_gp],
        trait_path: None,
        target_ty: box_t,
        methods: vec![get_fn],
        span: impl_span,
    };
    let impl_item_span = b.sp(1);
    let impl_item = Item {
        vis: Visibility::Private,
        kind: ItemKind::Impl(imp),
        span: impl_item_span,
    };

    let cval = b.e_int(42);
    let call1 = b.e_call_path("恒等", vec![cval]);
    let l1 = b.stmt_let("甲", false, None, Some(call1));
    let sarg = b.e_str("嗨");
    let call2 = b.e_call_path("恒等", vec![sarg]);
    let l2 = b.stmt_let("乙", false, None, Some(call2));
    let five = b.e_int(5);
    let box_lit = b.e_struct_lit("盒", vec![("值", five)]);
    let l_box = b.stmt_let("盒甲", false, None, Some(box_lit));
    let recv = b.e_path("盒甲");
    let get_call = b.e_method(recv, "取", vec![]);
    let l_get = b.stmt_let("内容", false, None, Some(get_call));
    let main_item = b.main_item(vec![l1, l2, l_box, l_get], None);
    let out = check(vec![fn_item, box_item, impl_item, main_item]);
    assert_ok(&out);
    let i64_ty = Type::Int(IntWidth::I64);
    assert_eq!(var_ty(&out, "主", "甲"), i64_ty);
    assert_eq!(
        var_ty(&out, "主", "乙"),
        Type::Ref {
            is_mut: false,
            inner: Box::new(Type::Str)
        }
    );
    assert_eq!(
        var_ty(&out, "主", "盒甲"),
        Type::Struct {
            name: "盒".to_string(),
            args: vec![Type::Int(IntWidth::I64)]
        }
    );
    assert_eq!(var_ty(&out, "主", "内容"), Type::Int(IntWidth::I64));
}

#[test]
fn const_type_alias_and_duplicate_checks() {
    let mut b = B::new();
    let ty64 = b.ty("整64");
    let ten = b.e_int(10);
    let c1 = b.const_item("极限", ty64, ten);
    let ty64b = b.ty("整64");
    let alias = b.type_alias_item("坐标", ty64b);
    let alias_ty = b.ty("坐标");
    let const_e = b.e_path("极限");
    let l1 = b.stmt_let("甲", false, Some(alias_ty), Some(const_e));
    let ty64c = b.ty("整64");
    let bad = b.e_str("错");
    let c_bad = b.const_item("坏常量", ty64c, bad);
    let empty1 = b.block(vec![], None);
    let f1 = b.make_fn("重复", vec![], None, Some(empty1));
    let i1 = b.wrap_fn(f1);
    let empty2 = b.block(vec![], None);
    let f2 = b.make_fn("重复", vec![], None, Some(empty2));
    let i2 = b.wrap_fn(f2);
    let main_item = b.main_item(vec![l1], None);
    let out = check(vec![c1, alias, c_bad, i1, i2, main_item]);
    assert_eq!(var_ty(&out, "主", "甲"), Type::Int(IntWidth::I64));
    assert!(
        has_diag(&out, "锈0308", "坏常量"),
        "{}",
        render_diags(&out)
    );
    assert!(
        has_diag(&out, "锈0201", "重复"),
        "{}",
        render_diags(&out)
    );
}

#[test]
fn arrays_tuples_indexing_and_access_errors() {
    let mut b = B::new();
    let e1 = b.e_int(1);
    let e2 = b.e_int(2);
    let e3 = b.e_int(3);
    let arr = b.e_array(vec![e1, e2, e3]);
    let l_arr = b.stmt_let("数", false, None, Some(arr));
    let p = b.e_path("数");
    let zero = b.e_int(0);
    let idx = b.e_index(p, zero);
    let l_first = b.stmt_let("首", false, None, Some(idx));
    let t1 = b.e_int(1);
    let t2 = b.e_bool(true);
    let tup = b.e_tuple(vec![t1, t2]);
    let l_tup = b.stmt_let("对", false, None, Some(tup));
    let pt = b.e_path("对");
    let ti0 = b.e_tuple_index(pt, 0);
    let l_t0 = b.stmt_let("第零", false, None, Some(ti0));
    let pt2 = b.e_path("对");
    let ti1 = b.e_tuple_index(pt2, 1);
    let l_t1 = b.stmt_let("第一", false, None, Some(ti1));
    let pt3 = b.e_path("对");
    let ti5 = b.e_tuple_index(pt3, 5);
    let l_bad_t = b.stmt_let("越界", false, None, Some(ti5));
    let lit = b.e_int(1);
    let z2 = b.e_int(0);
    let bad_idx = b.e_index(lit, z2);
    let l_bad_i = b.stmt_let("错标", false, None, Some(bad_idx));
    let s = b.e_str("你好");
    let z3 = b.e_int(0);
    let s_idx = b.e_index(s, z3);
    let l_s = b.stmt_let("字", false, None, Some(s_idx));
    let ch = b.e_char('锈');
    let l_ch = b.stmt_let("字符值", false, None, Some(ch));
    let m1 = b.e_int(1);
    let m2 = b.e_str("甲");
    let mixed = b.e_array(vec![m1, m2]);
    let l_mixed = b.stmt_let("错", false, None, Some(mixed));
    let rep_val = b.e_int(7);
    let rep_cnt = b.e_int(4);
    let rep_span = b.sp(2);
    let rep = Expr {
        kind: ExprKind::ArrayRepeat {
            value: Box::new(rep_val),
            count: Box::new(rep_cnt),
        },
        span: rep_span,
    };
    let l_rep = b.stmt_let("重复", false, None, Some(rep));
    let main_item = b.main_item(
        vec![
            l_arr, l_first, l_tup, l_t0, l_t1, l_bad_t, l_bad_i, l_s, l_ch, l_mixed, l_rep,
        ],
        None,
    );
    let out = check(vec![main_item]);
    let i64_ty = Type::Int(IntWidth::I64);
    assert_eq!(
        var_ty(&out, "主", "数"),
        Type::Array(Box::new(i64_ty.clone()), 3)
    );
    assert_eq!(var_ty(&out, "主", "首"), i64_ty);
    assert_eq!(
        var_ty(&out, "主", "对"),
        Type::Tuple(vec![Type::Int(IntWidth::I64), Type::Bool])
    );
    assert_eq!(var_ty(&out, "主", "第零"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "第一"), Type::Bool);
    assert_eq!(var_ty(&out, "主", "字"), Type::Char);
    assert_eq!(var_ty(&out, "主", "字符值"), Type::Char);
    assert_eq!(
        var_ty(&out, "主", "重复"),
        Type::Array(Box::new(Type::Int(IntWidth::I64)), 4)
    );
    assert!(has_diag(&out, "锈0313", "越界"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0314", "索引"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "整64"), "{}", render_diags(&out));
}

#[test]
fn assignment_and_compound_assign() {
    let mut b = B::new();
    let one = b.e_int(1);
    let t = b.ty("整64");
    let l1 = b.stmt_let("数", true, Some(t), Some(one));
    let target = b.e_path("数");
    let val = b.e_int(2);
    let assign = b.e_assign(target, val);
    let st1 = b.stmt_expr(assign);
    let target2 = b.e_path("数");
    let val2 = b.e_str("错");
    let bad = b.e_assign(target2, val2);
    let st2 = b.stmt_expr(bad);
    let target3 = b.e_path("数");
    let val3 = b.e_int(5);
    let comp = b.e_assign_op(BinOp::Add, target3, val3);
    let st3 = b.stmt_expr(comp);
    let lit_target = b.e_int(1);
    let val4 = b.e_int(2);
    let bad_target = b.e_assign(lit_target, val4);
    let st4 = b.stmt_expr(bad_target);
    let main_item = b.main_item(vec![l1, st1, st2, st3, st4], None);
    let out = check(vec![main_item]);
    assert!(has_diag(&out, "锈0308", "串片"), "{}", render_diags(&out));
    assert!(
        has_diag(&out, "锈0305", "赋值目标"),
        "{}",
        render_diags(&out)
    );
    assert_eq!(var_ty(&out, "主", "数"), Type::Int(IntWidth::I64));
}

#[test]
fn scopes_shadowing_and_bindings_do_not_leak() {
    let mut b = B::new();
    let one = b.e_int(1);
    let l1 = b.stmt_let("甲", false, None, Some(one));
    let inner_s = b.e_str("内");
    let l2 = b.stmt_let("甲", false, None, Some(inner_s));
    let inner_block = b.block(vec![l2], None);
    let block_expr = b.e_block(inner_block);
    let st_block = b.stmt_expr(block_expr);
    let outer = b.e_path("甲");
    let two = b.e_int(2);
    let add = b.e_bin(BinOp::Add, outer, two);
    let l3 = b.stmt_let("乙", false, None, Some(add));
    let scrut = b.e_bool(true);
    let wild = b.pat_wildcard();
    let one2 = b.e_int(1);
    let arm = b.arm(wild, one2);
    let m = b.e_match(scrut, vec![arm]);
    let l4 = b.stmt_let("检", false, None, Some(m));
    let leak = b.e_path("臂变量未定义");
    let l5 = b.stmt_let("泄露", false, None, Some(leak));
    let main_item = b.main_item(vec![l1, st_block, l3, l4, l5], None);
    let out = check(vec![main_item]);
    assert_eq!(var_ty(&out, "主", "甲"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "乙"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "检"), Type::Int(IntWidth::I64));
    assert!(
        has_diag(&out, "锈0202", "臂变量未定义"),
        "{}",
        render_diags(&out)
    );
}

#[test]
fn return_type_checking_and_divergence() {
    let mut b = B::new();
    // fn 好() -> 整64 { return 42; }
    let forty = b.e_int(42);
    let ret_expr = b.e_return(Some(forty));
    let st_ret = b.stmt_expr(ret_expr);
    let ret_ty = b.ty("整64");
    let good = b.fn_item("好", vec![], Some(ret_ty), vec![st_ret], None);

    // fn 错() -> 整64 { return true; }
    let bt = b.e_bool(true);
    let ret_bad = b.e_return(Some(bt));
    let st_bad = b.stmt_expr(ret_bad);
    let ret_ty2 = b.ty("整64");
    let bad = b.fn_item("错", vec![], Some(ret_ty2), vec![st_bad], None);

    // fn 缺() -> 整64 { }
    let ret_ty3 = b.ty("整64");
    let missing = b.fn_item("缺", vec![], Some(ret_ty3), vec![], None);

    // fn 空返() -> 整64 { return; }
    let ret_none = b.e_return(None);
    let st_none = b.stmt_expr(ret_none);
    let ret_ty4 = b.ty("整64");
    let empty_ret = b.fn_item("空返", vec![], Some(ret_ty4), vec![st_none], None);

    let main_item = b.main_item(vec![], None);
    let out = check(vec![good, bad, missing, empty_ret, main_item]);
    assert_eq!(diag_count(&out, "锈0308"), 3, "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "返回类型不匹配"), "{}", render_diags(&out));
    assert!(has_diag(&out, "锈0308", "缺"), "{}", render_diags(&out));
}

// __MORE_TESTS__

#[test]
fn bootstrap_global_builtins_have_expected_types() {
    let mut b = B::new();

    let args_call = b.e_call_path("命令行参数", vec![]);
    let l_args = b.stmt_let("参数", false, None, Some(args_call));

    let path_lit = b.e_str("输入.txt");
    let read_call = b.e_call_path("读文件", vec![path_lit]);
    let l_read = b.stmt_let("读到", false, None, Some(read_call));

    let w_path = b.e_str("输出.txt");
    let w_content = b.e_str("内容");
    let write_call = b.e_call_path("写文件", vec![w_path, w_content]);
    let l_write = b.stmt_let("写入", false, None, Some(write_call));

    let prog = b.e_str("gcc");
    let varg = b.e_str("a.c");
    let vec_args = b.e_macro("向量", vec![varg]);
    let run_call = b.e_call_path("调用命令", vec![prog, vec_args]);
    let l_run = b.stmt_let("状态", false, None, Some(run_call));

    let code = b.e_int(0);
    let exit_call = b.e_call_path("退出", vec![code]);
    let st_exit = b.stmt_expr(exit_call);

    let num = b.e_int(42);
    let to_str_call = b.e_call_path("整64转字串", vec![num]);
    let to_str_span = to_str_call.span;
    let l_to_str = b.stmt_let("文本", false, None, Some(to_str_call));

    let text = b.e_str("42");
    let to_int_call = b.e_call_path("字串转整64", vec![text]);
    let to_int_span = to_int_call.span;
    let l_to_int = b.stmt_let("数值", false, None, Some(to_int_call));

    let main_item = b.main_item(
        vec![
            l_args, l_read, l_write, l_run, st_exit, l_to_str, l_to_int,
        ],
        None,
    );
    let out = check(vec![main_item]);
    assert_ok(&out);
    assert_eq!(
        var_ty(&out, "主", "参数"),
        Type::Vec(Box::new(Type::String))
    );
    assert_eq!(
        var_ty(&out, "主", "读到"),
        Type::Result(Box::new(Type::String), Box::new(Type::String))
    );
    assert_eq!(
        var_ty(&out, "主", "写入"),
        Type::Result(Box::new(Type::Unit), Box::new(Type::String))
    );
    assert_eq!(var_ty(&out, "主", "状态"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "文本"), Type::String);
    assert_eq!(expr_ty_at(&out, to_str_span), Type::String);
    assert_eq!(var_ty(&out, "主", "数值"), Type::Int(IntWidth::I64));
    assert_eq!(expr_ty_at(&out, to_int_span), Type::Int(IntWidth::I64));
}

#[test]
fn string_byte_methods_and_equality_have_expected_types() {
    let mut b = B::new();
    let s = b.e_str("甲乙");
    let from = b.e_call_qual("字串", "从", vec![s]);
    let l_s = b.stmt_let("串", true, None, Some(from));

    let recv1 = b.e_path("串");
    let call_len = b.e_method(recv1, "字节长", vec![]);
    let l_len = b.stmt_let("字节数", false, None, Some(call_len));

    let recv2 = b.e_path("串");
    let zero = b.e_int(0);
    let call_at = b.e_method(recv2, "按字节取", vec![zero]);
    let l_at = b.stmt_let("首字节", false, None, Some(call_at));

    let recv3 = b.e_path("串");
    let start = b.e_int(0);
    let end = b.e_int(3);
    let call_slice = b.e_method(recv3, "切片", vec![start, end]);
    let l_slice = b.stmt_let("片段", false, None, Some(call_slice));

    let recv4 = b.e_path("串");
    let byte = b.e_int(65);
    let call_push = b.e_method(recv4, "推入字节", vec![byte]);
    let st_push = b.stmt_expr(call_push);

    let recv5 = b.e_path("串");
    let other = b.e_str("甲");
    let call_eq = b.e_method(recv5, "等于", vec![other]);
    let l_eq = b.stmt_let("是否相等", false, None, Some(call_eq));

    let lit = b.e_str("abc");
    let call_lit_len = b.e_method(lit, "字节长", vec![]);
    let l_lit_len = b.stmt_let("字面量字节数", false, None, Some(call_lit_len));

    // 原有方法继续可用
    let recv6 = b.e_path("串");
    let tail_arg = b.e_str("!");
    let call_append = b.e_method(recv6, "追加", vec![tail_arg]);
    let st_append = b.stmt_expr(call_append);

    let main_item = b.main_item(
        vec![
            l_s, l_len, l_at, l_slice, st_push, l_eq, l_lit_len, st_append,
        ],
        None,
    );
    let out = check(vec![main_item]);
    assert_ok(&out);
    assert_eq!(var_ty(&out, "主", "字节数"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "首字节"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "片段"), Type::String);
    assert_eq!(var_ty(&out, "主", "是否相等"), Type::Bool);
    assert_eq!(
        var_ty(&out, "主", "字面量字节数"),
        Type::Int(IntWidth::I64)
    );
}

#[test]
fn string_ref_autoderef_and_equality_types() {
    let mut b = B::new();

    // fn 比较(s: &字串, t: &字串) -> 布尔
    let s_ty = b.ty("字串");
    let s_ref = b.ty_ref(s_ty, false);
    let s_param = b.typed_param("s", s_ref);
    let t_ty = b.ty("字串");
    let t_ref = b.ty_ref(t_ty, false);
    let t_param = b.typed_param("t", t_ref);

    let s1 = b.e_path("s");
    let byte_len = b.e_method(s1, "字节长", vec![]);
    let l_byte_len = b.stmt_let("字节数", false, None, Some(byte_len));
    let s2 = b.e_path("s");
    let at_zero = b.e_int(0);
    let byte_at = b.e_method(s2, "按字节取", vec![at_zero]);
    let l_byte_at = b.stmt_let("字节值", false, None, Some(byte_at));
    let s3 = b.e_path("s");
    let sl_start = b.e_int(0);
    let sl_end = b.e_int(1);
    let slice = b.e_method(s3, "切片", vec![sl_start, sl_end]);
    let l_slice = b.stmt_let("切片结果", false, None, Some(slice));
    // &字串 自动解引用作为 `等于` 的字串参数
    let s4 = b.e_path("s");
    let t1 = b.e_path("t");
    let eq_method = b.e_method(s4, "等于", vec![t1]);
    let l_eq_method = b.stmt_let("方法相等", false, None, Some(eq_method));

    let s5 = b.e_path("s");
    let t2 = b.e_path("t");
    let eq_bin = b.e_bin(BinOp::Eq, s5, t2);
    let ne_bin = {
        let s6 = b.e_path("s");
        let t3 = b.e_path("t");
        b.e_bin(BinOp::Ne, s6, t3)
    };
    let l_ne_method = b.stmt_let("不相等", false, None, Some(ne_bin));
    let body = b.block(
        vec![l_byte_len, l_byte_at, l_slice, l_eq_method, l_ne_method],
        Some(eq_bin),
    );
    let bool_ty = b.ty("布尔");
    let cmp_fn = b.make_fn("比较", vec![s_param, t_param], Some(bool_ty), Some(body));
    let cmp_item = b.wrap_fn(cmp_fn);

    // fn 修改(s: &可变 字串) { s.推入字节(65); }
    let ms_ty = b.ty("字串");
    let ms_ref = b.ty_ref(ms_ty, true);
    let ms_param = b.typed_param("s", ms_ref);
    let ms1 = b.e_path("s");
    let byte = b.e_int(65);
    let push = b.e_method(ms1, "推入字节", vec![byte]);
    let st_push = b.stmt_expr(push);
    let ms2 = b.e_path("s");
    let imm = b.e_method(ms2, "字节长", vec![]);
    let st_imm = b.stmt_expr(imm);
    let mut_body = b.block(vec![st_push, st_imm], None);
    let mut_fn = b.make_fn("修改", vec![ms_param], None, Some(mut_body));
    let mut_item = b.wrap_fn(mut_fn);

    // 主函数：&字串 自动解引用、== 与 !=、本地引用
    let x_lit = b.e_str("甲");
    let from_x = b.e_call_qual("字串", "从", vec![x_lit]);
    let l_x = b.stmt_let("x", false, None, Some(from_x));
    let y_lit = b.e_str("乙");
    let from_y = b.e_call_qual("字串", "从", vec![y_lit]);
    let l_y = b.stmt_let("y", false, None, Some(from_y));

    let x1 = b.e_path("x");
    let y1 = b.e_path("y");
    let eq = b.e_bin(BinOp::Eq, x1, y1);
    let l_eq = b.stmt_let("等", false, None, Some(eq));
    let x2 = b.e_path("x");
    let y2 = b.e_path("y");
    let ne = b.e_bin(BinOp::Ne, x2, y2);
    let l_ne = b.stmt_let("不等", false, None, Some(ne));

    let x_ref_inner = b.e_path("x");
    let x_ref = b.e_ref(x_ref_inner, false);
    let l_r = b.stmt_let("引用", false, None, Some(x_ref));
    let r1 = b.e_path("引用");
    let r_len = b.e_method(r1, "字节长", vec![]);
    let l_r_len = b.stmt_let("引用字节", false, None, Some(r_len));
    let r2 = b.e_path("引用");
    let y3 = b.e_path("y");
    let r_eq = b.e_method(r2, "等于", vec![y3]);
    let l_r_eq = b.stmt_let("引用相等", false, None, Some(r_eq));

    let x3 = b.e_path("x");
    let y_ref_inner = b.e_path("y");
    let y_ref = b.e_ref(y_ref_inner, false);
    let eq_deref_arg = b.e_method(x3, "等于", vec![y_ref]);
    let l_eq_deref = b.stmt_let("解引用相等", false, None, Some(eq_deref_arg));

    let path_borrow_inner = b.e_path("x");
    let path_borrow = b.e_ref(path_borrow_inner, false);
    let read_call = b.e_call_path("读文件", vec![path_borrow]);
    let l_read = b.stmt_let("读出", false, None, Some(read_call));

    let main_item = b.main_item(
        vec![
            l_x, l_y, l_eq, l_ne, l_r, l_r_len, l_r_eq, l_eq_deref, l_read,
        ],
        None,
    );
    let out = check(vec![cmp_item, mut_item, main_item]);
    assert_ok(&out);
    assert_eq!(var_ty(&out, "比较", "字节数"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "比较", "字节值"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "比较", "切片结果"), Type::String);
    assert_eq!(var_ty(&out, "比较", "方法相等"), Type::Bool);
    assert_eq!(var_ty(&out, "比较", "不相等"), Type::Bool);
    assert_eq!(var_ty(&out, "主", "等"), Type::Bool);
    assert_eq!(var_ty(&out, "主", "不等"), Type::Bool);
    assert_eq!(var_ty(&out, "主", "引用字节"), Type::Int(IntWidth::I64));
    assert_eq!(var_ty(&out, "主", "引用相等"), Type::Bool);
    assert_eq!(var_ty(&out, "主", "解引用相等"), Type::Bool);
    assert_eq!(
        var_ty(&out, "主", "读出"),
        Type::Result(Box::new(Type::String), Box::new(Type::String))
    );
}

#[test]
fn bootstrap_builtin_argument_mismatches_report_0308_and_0061() {
    let mut b = B::new();
    let s_lit = b.e_str("x");
    let from = b.e_call_qual("字串", "从", vec![s_lit]);
    let l_s = b.stmt_let("串", true, None, Some(from));

    let r1 = b.e_path("串");
    let c1 = b.e_method(r1, "按字节取", vec![]);
    let st1 = b.stmt_expr(c1);

    let r2 = b.e_path("串");
    let bad_byte = b.e_str("x");
    let c2 = b.e_method(r2, "推入字节", vec![bad_byte]);
    let st2 = b.stmt_expr(c2);

    let r3 = b.e_path("串");
    let zero = b.e_int(0);
    let bad_end = b.e_str("x");
    let c3 = b.e_method(r3, "切片", vec![zero, bad_end]);
    let st3 = b.stmt_expr(c3);

    let r4 = b.e_path("串");
    let one = b.e_int(1);
    let c4 = b.e_method(r4, "等于", vec![one]);
    let st4 = b.stmt_expr(c4);

    let bad_path = b.e_int(1);
    let c5 = b.e_call_path("读文件", vec![bad_path]);
    let st5 = b.stmt_expr(c5);

    let prog = b.e_str("gcc");
    let bad_args = b.e_str("args");
    let c6 = b.e_call_path("调用命令", vec![prog, bad_args]);
    let st6 = b.stmt_expr(c6);

    let bad_num = b.e_str("x");
    let c7 = b.e_call_path("整64转字串", vec![bad_num]);
    let st7 = b.stmt_expr(c7);

    let bad_text = b.e_int(1);
    let c8 = b.e_call_path("字串转整64", vec![bad_text]);
    let st8 = b.stmt_expr(c8);

    let c9 = b.e_call_path("退出", vec![]);
    let st9 = b.stmt_expr(c9);

    let main_item = b.main_item(
        vec![l_s, st1, st2, st3, st4, st5, st6, st7, st8, st9],
        None,
    );
    let out = check(vec![main_item]);
    assert_eq!(diag_count(&out, "锈0061"), 2, "{}", render_diags(&out));
    assert_eq!(diag_count(&out, "锈0308"), 7, "{}", render_diags(&out));
    let all_diags = render_diags(&out);
    assert!(all_diags.contains("读文件"), "{all_diags}");
    assert!(all_diags.contains("调用命令"), "{all_diags}");
    assert!(has_diag(&out, "锈0061", "退出"), "{all_diags}");
}
