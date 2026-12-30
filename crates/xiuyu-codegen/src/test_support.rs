//! 代码生成单元测试共用的 AST 构造辅助。

#![allow(dead_code)]

use xiuyu_ast::*;
use xiuyu_span::{FileId, Span};

pub fn sp(start: usize, end: usize) -> Span {
    Span::new(FileId(1), start, end)
}

pub fn ident(name: &str, pos: usize) -> Ident {
    Ident::new(name, sp(pos, pos + 1))
}

pub fn path(name: &str, pos: usize) -> Path {
    if name.contains("::") {
        let segments = name
            .split("::")
            .enumerate()
            .map(|(i, n)| PathSegment {
                ident: ident(n, pos + i),
                generics: Vec::new(),
            })
            .collect();
        Path {
            span: sp(pos, pos + 1),
            segments,
        }
    } else {
        Path::simple(ident(name, pos))
    }
}

pub fn path_expr(name: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Path(path(name, pos)),
        span: sp(pos, pos + 1),
    }
}

pub fn self_expr(pos: usize) -> Expr {
    Expr {
        kind: ExprKind::SelfVal,
        span: sp(pos, pos + 1),
    }
}

pub fn int(v: i128, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::IntLit(v),
        span: sp(pos, pos + 1),
    }
}

pub fn float(v: f64, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::FloatLit(v),
        span: sp(pos, pos + 1),
    }
}

pub fn boolean(v: bool, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::BoolLit(v),
        span: sp(pos, pos + 1),
    }
}

pub fn char_lit(c: char, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::CharLit(c),
        span: sp(pos, pos + 1),
    }
}

pub fn str_lit(s: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::StringLit(s.to_string()),
        span: sp(pos, pos + 1),
    }
}

pub fn unary(op: UnaryOp, e: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Unary {
            op,
            expr: Box::new(e),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn binary(op: BinOp, left: Expr, right: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn assign(op: Option<BinOp>, target: Expr, value: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Assign {
            op,
            target: Box::new(target),
            value: Box::new(value),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn cast(e: Expr, ty_name: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Cast {
            expr: Box::new(e),
            ty: ty_from_str(ty_name),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn ref_expr(is_mut: bool, inner: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Ref {
            is_mut,
            expr: Box::new(inner),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn deref(inner: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Deref(Box::new(inner)),
        span: sp(pos, pos + 1),
    }
}

pub fn call(callee: &str, args: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Call {
            callee: Box::new(path_expr(callee, pos)),
            args,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn method(receiver: Expr, name: &str, args: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::MethodCall {
            receiver: Box::new(receiver),
            method: ident(name, pos),
            args,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn field(receiver: Expr, name: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Field {
            receiver: Box::new(receiver),
            field: ident(name, pos),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn tuple_index(receiver: Expr, index: usize, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::TupleIndex {
            receiver: Box::new(receiver),
            index,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn index(receiver: Expr, index: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Index {
            receiver: Box::new(receiver),
            index: Box::new(index),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn tuple(es: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Tuple(es),
        span: sp(pos, pos + 1),
    }
}

pub fn array(es: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Array(es),
        span: sp(pos, pos + 1),
    }
}

pub fn array_repeat(value: Expr, count: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::ArrayRepeat {
            value: Box::new(value),
            count: Box::new(count),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn struct_lit(path_str: &str, fields: Vec<(&str, Expr)>, pos: usize) -> Expr {
    let fields = fields
        .into_iter()
        .enumerate()
        .map(|(i, (name, value))| StructLitField {
            name: ident(name, pos + i),
            value,
            span: sp(pos + i, pos + i + 1),
        })
        .collect();
    Expr {
        kind: ExprKind::StructLit {
            path: path(path_str, pos),
            fields,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn range(
    start: Option<Expr>,
    end: Option<Expr>,
    inclusive: bool,
    pos: usize,
) -> Expr {
    Expr {
        kind: ExprKind::Range {
            start: start.map(Box::new),
            end: end.map(Box::new),
            inclusive,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn block_expr(b: Block, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Block(b),
        span: sp(pos, pos + 1),
    }
}

pub fn if_expr(cond: Expr, then: Block, els: Option<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::If {
            cond: Box::new(cond),
            then_block: then,
            else_branch: els.map(Box::new),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn match_expr(scrut: Expr, arms: Vec<MatchArm>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Match {
            scrutinee: Box::new(scrut),
            arms,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn arm(pattern: Pattern, guard: Option<Expr>, body: Expr, pos: usize) -> MatchArm {
    MatchArm {
        pattern,
        guard,
        body,
        span: sp(pos, pos + 1),
    }
}

pub fn loop_expr(body: Block, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Loop { body },
        span: sp(pos, pos + 1),
    }
}

pub fn while_expr(cond: Expr, body: Block, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::While {
            cond: Box::new(cond),
            body,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn for_expr(pattern: Pattern, iter: Expr, body: Block, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::For {
            pattern,
            iter: Box::new(iter),
            body,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn ret(opt: Option<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Return(opt.map(Box::new)),
        span: sp(pos, pos + 1),
    }
}

pub fn brk(opt: Option<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Break(opt.map(Box::new)),
        span: sp(pos, pos + 1),
    }
}

pub fn cont(pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Continue,
        span: sp(pos, pos + 1),
    }
}

pub fn closure(
    is_move: bool,
    params: Vec<(&str, Option<TypeExpr>)>,
    body: Expr,
    pos: usize,
) -> Expr {
    Expr {
        kind: ExprKind::Closure {
            is_move,
            params: params
                .into_iter()
                .map(|(n, ty)| (ident(n, pos), ty))
                .collect(),
            ret_ty: None,
            body: Box::new(body),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn macro_call(name: &str, args: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::MacroCall {
            name: ident(name, pos),
            args,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn pat_ident(name: &str, is_mut: bool, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Ident {
            is_mut,
            is_ref: false,
            name: ident(name, pos),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn pat_wild(pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Wildcard,
        span: sp(pos, pos + 1),
    }
}

pub fn pat_int(v: i128, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::IntLit(v),
        span: sp(pos, pos + 1),
    }
}

pub fn pat_bool(v: bool, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::BoolLit(v),
        span: sp(pos, pos + 1),
    }
}

pub fn pat_tuple(ps: Vec<Pattern>, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Tuple(ps),
        span: sp(pos, pos + 1),
    }
}

pub fn pat_variant(path_str: &str, fields: Vec<Pattern>, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Variant {
            path: path(path_str, pos),
            fields,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn pat_struct(
    path_str: &str,
    fields: Vec<(&str, Pattern)>,
    rest: bool,
    pos: usize,
) -> Pattern {
    Pattern {
        kind: PatternKind::Struct {
            path: path(path_str, pos),
            fields: fields
                .into_iter()
                .map(|(n, p)| (ident(n, pos), p))
                .collect(),
            rest,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn pat_or(ps: Vec<Pattern>, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Or(ps),
        span: sp(pos, pos + 1),
    }
}

pub fn pat_range(start: Pattern, end: Pattern, inclusive: bool, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Range {
            start: Box::new(start),
            end: Box::new(end),
            inclusive,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn ty_path(name: &str, pos: usize) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Path(path(name, pos)),
        span: sp(pos, pos + 1),
    }
}

pub fn ty_ref(is_mut: bool, inner: TypeExpr, pos: usize) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Ref {
            lifetime: None,
            is_mut,
            inner: Box::new(inner),
        },
        span: sp(pos, pos + 1),
    }
}

pub fn ty_from_str(s: &str) -> TypeExpr {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("&可变 ") {
        return ty_ref(true, ty_from_str(rest), 0);
    }
    if let Some(rest) = s.strip_prefix("&") {
        return ty_ref(false, ty_from_str(rest), 0);
    }
    ty_from_str_plain(s)
}

fn ty_from_str_plain(s: &str) -> TypeExpr {
    let s = s.trim();
    if let Some(lt) = s.find('<') {
        if s.ends_with('>') {
            let base = &s[..lt];
            let inner = &s[lt + 1..s.len() - 1];
            let mut parts = Vec::new();
            let mut depth = 0i32;
            let mut start = 0usize;
            for (i, c) in inner.char_indices() {
                match c {
                    '<' => depth += 1,
                    '>' => depth -= 1,
                    ',' if depth == 0 => {
                        parts.push(inner[start..i].trim().to_string());
                        start = i + 1;
                    }
                    _ => {}
                }
            }
            parts.push(inner[start..].trim().to_string());
            let generics = parts.iter().map(|p| ty_from_str(p)).collect();
            let mut p = path(base, 0);
            p.segments.last_mut().unwrap().generics = generics;
            return TypeExpr {
                kind: TypeKind::Path(p),
                span: sp(0, 1),
            };
        }
    }
    if s == "空" || s == "()" {
        return TypeExpr {
            kind: TypeKind::Unit,
            span: sp(0, 1),
        };
    }
    if let Some(rest) = s.strip_prefix('[') {
        if let Some(body) = rest.strip_suffix(']') {
            if let Some((elem, len)) = body.rsplit_once(';') {
                if let Ok(n) = len.trim().parse::<usize>() {
                    return TypeExpr {
                        kind: TypeKind::Array {
                            elem: Box::new(ty_from_str(elem)),
                            len: n,
                        },
                        span: sp(0, 1),
                    };
                }
            }
        }
    }
    ty_path(s, 0)
}

pub fn param_typed(name: &str, is_mut: bool, ty: &str, pos: usize) -> FnParam {
    FnParam::Typed {
        name: ident(name, pos),
        is_mut,
        ty: ty_from_str(ty),
        span: sp(pos, pos + 1),
    }
}

pub fn param_self(is_ref: bool, is_mut: bool, pos: usize) -> FnParam {
    FnParam::SelfParam {
        is_ref,
        is_mut,
        span: sp(pos, pos + 1),
    }
}

pub fn stmt_let(name: &str, is_mut: bool, init: Option<Expr>, pos: usize) -> Stmt {
    stmt_let_pat(pat_ident(name, is_mut, pos), is_mut, None, init, pos)
}

pub fn stmt_let_ty(
    name: &str,
    is_mut: bool,
    ty: Option<TypeExpr>,
    init: Option<Expr>,
    pos: usize,
) -> Stmt {
    stmt_let_pat(pat_ident(name, is_mut, pos), is_mut, ty, init, pos)
}

pub fn stmt_let_pat(
    pattern: Pattern,
    is_mut: bool,
    ty: Option<TypeExpr>,
    init: Option<Expr>,
    pos: usize,
) -> Stmt {
    Stmt {
        kind: StmtKind::Let {
            pattern,
            is_mut,
            ty,
            init,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn stmt_expr(expr: Expr, pos: usize) -> Stmt {
    Stmt {
        kind: StmtKind::Expr {
            expr,
            has_semi: true,
        },
        span: sp(pos, pos + 1),
    }
}

pub fn block(stmts: Vec<Stmt>, tail: Option<Expr>, pos: usize) -> Block {
    Block {
        stmts,
        tail: tail.map(Box::new),
        span: sp(pos, pos + 1),
    }
}

pub fn fn_decl(
    name: &str,
    params: Vec<FnParam>,
    ret: Option<&str>,
    body: Block,
    pos: usize,
) -> FnItem {
    FnItem {
        name: ident(name, pos),
        is_async: false,
        is_unsafe: false,
        generics: Vec::new(),
        params,
        ret_ty: ret.map(ty_from_str),
        body: Some(body),
        span: sp(pos, pos + 1),
    }
}

pub fn fn_item(
    name: &str,
    params: Vec<FnParam>,
    ret: Option<&str>,
    body: Block,
    pos: usize,
) -> Item {
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Fn(fn_decl(name, params, ret, body, pos)),
        span: sp(pos, pos + 1),
    }
}

pub fn main_item(body: Block) -> Item {
    fn_item("主", Vec::new(), None, body, 0)
}

pub fn pub_item(mut item: Item) -> Item {
    item.vis = Visibility::Public;
    item
}

pub fn struct_item(name: &str, fields: Vec<(&str, &str)>, pos: usize) -> Item {
    let fields = fields
        .into_iter()
        .enumerate()
        .map(|(i, (fname, fty))| StructField {
            vis: Visibility::Private,
            name: ident(fname, pos + i),
            ty: ty_from_str(fty),
            span: sp(pos + i, pos + i + 1),
        })
        .collect();
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Struct(StructItem {
            name: ident(name, pos),
            generics: Vec::new(),
            fields,
            span: sp(pos, pos + 1),
        }),
        span: sp(pos, pos + 1),
    }
}

pub fn enum_item(name: &str, variants: Vec<(&str, Vec<&str>)>, pos: usize) -> Item {
    let variants = variants
        .into_iter()
        .enumerate()
        .map(|(i, (vname, field_tys))| EnumVariant {
            name: ident(vname, pos + i),
            kind: if field_tys.is_empty() {
                VariantKind::Unit
            } else {
                VariantKind::Tuple(field_tys.iter().map(|t| ty_from_str(t)).collect())
            },
            span: sp(pos + i, pos + i + 1),
        })
        .collect();
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Enum(EnumItem {
            name: ident(name, pos),
            generics: Vec::new(),
            variants,
            span: sp(pos, pos + 1),
        }),
        span: sp(pos, pos + 1),
    }
}

pub fn impl_item(target: &str, methods: Vec<FnItem>, pos: usize) -> Item {
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Impl(ImplItem {
            generics: Vec::new(),
            trait_path: None,
            target_ty: ty_path(target, pos),
            methods,
            span: sp(pos, pos + 1),
        }),
        span: sp(pos, pos + 1),
    }
}

pub fn const_item(name: &str, ty: &str, value: Expr, pos: usize) -> Item {
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Const(ConstItem {
            name: ident(name, pos),
            is_static: false,
            is_mut: false,
            ty: ty_from_str(ty),
            value,
            span: sp(pos, pos + 1),
        }),
        span: sp(pos, pos + 1),
    }
}

pub fn static_item(name: &str, ty: &str, value: Expr, pos: usize) -> Item {
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Const(ConstItem {
            name: ident(name, pos),
            is_static: true,
            is_mut: false,
            ty: ty_from_str(ty),
            value,
            span: sp(pos, pos + 1),
        }),
        span: sp(pos, pos + 1),
    }
}

pub fn program(items: Vec<Item>) -> Program {
    Program {
        items,
        span: sp(0, 1_000_000),
    }
}

pub fn println_call(args: Vec<Expr>, pos: usize) -> Stmt {
    stmt_expr(macro_call("打印行", args, pos), pos)
}
