//! 借用检查器单元测试（直接构造 AST，不依赖解析器）。

use crate::check_borrows;
use xiuyu_ast::*;
use xiuyu_hir::TypeckOutput;
use xiuyu_span::{Diagnostic, FileId, Span};

fn sp(start: usize, end: usize) -> Span {
    Span::new(FileId(1), start, end)
}

fn ident(name: &str, pos: usize) -> Ident {
    Ident::new(name, sp(pos, pos + 1))
}

fn path1(name: &str, pos: usize) -> Path {
    Path::simple(ident(name, pos))
}

fn multi_path(full: &str, pos: usize) -> Path {
    let segments = full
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
}

fn pexpr(name: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Path(path1(name, pos)),
        span: sp(pos, pos + 1),
    }
}

fn int(v: i128, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::IntLit(v),
        span: sp(pos, pos + 1),
    }
}

fn boolean(v: bool, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::BoolLit(v),
        span: sp(pos, pos + 1),
    }
}

fn str_lit(v: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::StringLit(v.to_string()),
        span: sp(pos, pos + 1),
    }
}

fn call(callee: &str, args: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Call {
            callee: Box::new(Expr {
                kind: ExprKind::Path(multi_path(callee, pos)),
                span: sp(pos, pos + 1),
            }),
            args,
        },
        span: sp(pos, pos + 1),
    }
}

fn method_call(receiver: Expr, method: &str, args: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::MethodCall {
            receiver: Box::new(receiver),
            method: ident(method, pos),
            args,
        },
        span: sp(pos, pos + 1),
    }
}

fn field(receiver: Expr, name: &str, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Field {
            receiver: Box::new(receiver),
            field: ident(name, pos),
        },
        span: sp(pos, pos + 1),
    }
}

fn ref_expr(is_mut: bool, inner: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Ref {
            is_mut,
            expr: Box::new(inner),
        },
        span: sp(pos, pos + 1),
    }
}

fn deref_expr(inner: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Deref(Box::new(inner)),
        span: sp(pos, pos + 1),
    }
}

fn assign_expr(op: Option<BinOp>, target: Expr, value: Expr, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Assign {
            op,
            target: Box::new(target),
            value: Box::new(value),
        },
        span: sp(pos, pos + 1),
    }
}

fn macro_call(name: &str, args: Vec<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::MacroCall {
            name: ident(name, pos),
            args,
        },
        span: sp(pos, pos + 1),
    }
}

fn return_expr(value: Option<Expr>, pos: usize) -> Expr {
    Expr {
        kind: ExprKind::Return(value.map(Box::new)),
        span: sp(pos, pos + 1),
    }
}

fn pattern_ident(name: &str, is_mut: bool, pos: usize) -> Pattern {
    Pattern {
        kind: PatternKind::Ident {
            is_mut,
            is_ref: false,
            name: ident(name, pos),
        },
        span: sp(pos, pos + 1),
    }
}

fn stmt_let(name: &str, is_mut: bool, init: Option<Expr>, pos: usize) -> Stmt {
    Stmt {
        kind: StmtKind::Let {
            pattern: pattern_ident(name, is_mut, pos),
            is_mut,
            ty: None,
            init,
        },
        span: sp(pos, pos + 1),
    }
}

fn stmt_expr(expr: Expr, pos: usize) -> Stmt {
    Stmt {
        kind: StmtKind::Expr {
            expr,
            has_semi: true,
        },
        span: sp(pos, pos + 1),
    }
}

fn block(stmts: Vec<Stmt>, tail: Option<Expr>, pos: usize) -> Block {
    Block {
        stmts,
        tail: tail.map(Box::new),
        span: sp(pos, pos + 1),
    }
}

fn free_fn(
    name: &str,
    params: Vec<FnParam>,
    ret: Option<TypeExpr>,
    body: Block,
    pos: usize,
) -> Item {
    Item {
        vis: Visibility::Private,
        kind: ItemKind::Fn(FnItem {
            name: ident(name, pos),
            is_async: false,
            is_unsafe: false,
            generics: Vec::new(),
            params,
            ret_ty: ret,
            body: Some(body),
            span: sp(pos, pos + 1),
        }),
        span: sp(pos, pos + 1),
    }
}

fn main_item(stmts: Vec<Stmt>) -> Item {
    free_fn("主", Vec::new(), None, block(stmts, None, 0), 0)
}

fn program(items: Vec<Item>) -> Program {
    Program {
        items,
        span: sp(0, 100_000),
    }
}

fn ty_path(name: &str) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Path(path1(name, 0)),
        span: sp(0, 1),
    }
}

fn ty_ref(is_mut: bool, inner: TypeExpr) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Ref {
            lifetime: None,
            is_mut,
            inner: Box::new(inner),
        },
        span: sp(0, 1),
    }
}

fn run(p: &Program) -> Vec<Diagnostic> {
    check_borrows(p, &TypeckOutput::default())
}

fn codes(ds: &[Diagnostic]) -> Vec<String> {
    ds.iter()
        .filter_map(|d| d.code.clone())
        .collect::<Vec<_>>()
}

fn find<'a>(ds: &'a [Diagnostic], code: &str) -> &'a Diagnostic {
    ds.iter()
        .find(|d| d.code.as_deref() == Some(code))
        .unwrap_or_else(|| panic!("期望诊断 {}，实际得到 {:?}", code, codes(ds)))
}

#[test]
fn test_move_then_use_0382() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            false,
            Some(call("字串::从", vec![str_lit("hi", 10)], 11)),
            12,
        ),
        stmt_let("t", false, Some(pexpr("s", 20)), 21),
        stmt_let("u", false, Some(pexpr("s", 30)), 31),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0382");
    assert_eq!(d.message, "使用了已被移动的值 `s`");
    assert!(d.labels.len() >= 2, "应同时具有主标与次标: {:?}", d.labels);
    assert!(d.labels.iter().any(|l| l.is_primary));
    assert!(d.labels.iter().any(|l| !l.is_primary));
    assert!(d.help.as_deref().unwrap_or("").contains("克隆"));
}

#[test]
fn test_immutable_assign_0384() {
    let p = program(vec![main_item(vec![
        stmt_let("x", false, Some(int(1, 10)), 11),
        stmt_expr(assign_expr(None, pexpr("x", 20), int(2, 22), 21), 21),
        stmt_expr(
            assign_expr(Some(BinOp::Add), pexpr("x", 30), int(1, 32), 31),
            31,
        ),
    ])]);
    let ds = run(&p);
    assert_eq!(codes(&ds).iter().filter(|c| c.as_str() == "锈0384").count(), 2);
    let d = find(&ds, "锈0384");
    assert_eq!(d.message, "无法对不可变变量 `x` 重新赋值");
    assert_eq!(
        d.help.as_deref(),
        Some("建议: 将其声明为可变变量: `让 可变 x = ...`")
    );
}

#[test]
fn test_mutable_assign_ok() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_expr(assign_expr(None, pexpr("x", 20), int(2, 22), 21), 21),
        stmt_expr(
            assign_expr(Some(BinOp::Add), pexpr("x", 30), int(1, 32), 31),
            31,
        ),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "不应有诊断: {:?}", ds);
}

#[test]
fn test_mutating_method_on_immutable_0384() {
    let p = program(vec![main_item(vec![
        stmt_let("v", false, Some(call("向量::新建", vec![], 10)), 11),
        stmt_expr(
            method_call(pexpr("v", 20), "推入", vec![int(1, 24)], 21),
            21,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0384");
    assert!(d.message.contains("`v`"));
    assert!(d.help.as_deref().unwrap_or("").contains("让 可变 v"));
}

#[test]
fn test_mutating_method_on_mutable_ok() {
    let p = program(vec![main_item(vec![
        stmt_let("v", true, Some(call("向量::新建", vec![], 10)), 11),
        stmt_expr(
            method_call(pexpr("v", 20), "推入", vec![int(1, 24)], 21),
            21,
        ),
        stmt_expr(method_call(pexpr("v", 30), "长度", vec![], 31), 31),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "不应有诊断: {:?}", ds);
}

#[test]
fn test_double_mutable_borrow_0499() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_expr(
            call(
                "使用两个",
                vec![
                    ref_expr(true, pexpr("x", 20), 21),
                    ref_expr(true, pexpr("x", 30), 31),
                ],
                32,
            ),
            32,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0499");
    assert_eq!(d.message, "无法同时对 `x` 进行多次可变借用");
}

#[test]
fn test_immutable_then_mutable_borrow_0502() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_expr(
            call(
                "使用两个",
                vec![
                    ref_expr(false, pexpr("x", 20), 21),
                    ref_expr(true, pexpr("x", 30), 31),
                ],
                32,
            ),
            32,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0502");
    assert_eq!(
        d.message,
        "无法在存在不可变借用的同时将 `x` 可变借用"
    );
}

#[test]
fn test_mutable_then_immutable_borrow_0502() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_expr(
            call(
                "使用两个",
                vec![
                    ref_expr(true, pexpr("x", 20), 21),
                    ref_expr(false, pexpr("x", 30), 31),
                ],
                32,
            ),
            32,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0502");
    assert!(d.message.contains("可变借用"));
}

#[test]
fn test_nll_borrow_released_after_last_use() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_let("r", false, Some(ref_expr(false, pexpr("x", 20), 21)), 22),
        stmt_let("z", false, Some(deref_expr(pexpr("r", 30), 31)), 32),
        stmt_expr(assign_expr(None, pexpr("x", 40), int(2, 42), 41), 41),
        // 第二次 NLL：打印借用后结束
        stmt_let("r2", false, Some(ref_expr(false, pexpr("x", 50), 51)), 52),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 60), pexpr("r2", 61)], 62),
            62,
        ),
        stmt_expr(assign_expr(None, pexpr("x", 70), int(3, 72), 71), 71),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "NLL 合法借用不应报错: {:?}", ds);
}

#[test]
fn test_borrow_modify_0506() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_let("r", false, Some(ref_expr(false, pexpr("x", 20), 21)), 22),
        stmt_expr(assign_expr(None, pexpr("x", 30), int(2, 32), 31), 31),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 40), pexpr("r", 41)], 42),
            42,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0506");
    assert_eq!(d.message, "无法在存在借用时对 `x` 赋值");
}

#[test]
fn test_move_while_borrowed_0505() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            false,
            Some(call("字串::从", vec![str_lit("a", 9)], 10)),
            11,
        ),
        stmt_let("r", false, Some(ref_expr(false, pexpr("s", 20), 21)), 22),
        stmt_let("t", false, Some(pexpr("s", 30)), 31),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 40), pexpr("r", 41)], 42),
            42,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0505");
    assert_eq!(d.message, "无法在存在借用时移动 `s`");
}

#[test]
fn test_mutable_borrow_of_immutable_0596() {
    let p = program(vec![main_item(vec![
        stmt_let("x", false, Some(int(1, 10)), 11),
        stmt_let("r", false, Some(ref_expr(true, pexpr("x", 20), 21)), 22),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0596");
    assert_eq!(d.message, "无法将不可变变量 `x` 借用为可变引用");
    assert!(d.help.as_deref().unwrap_or("").contains("让 可变 x"));
}

#[test]
fn test_return_ref_to_local_0597() {
    let body = block(
        vec![
            stmt_let("x", false, Some(int(1, 10)), 11),
            stmt_expr(return_expr(Some(ref_expr(false, pexpr("x", 20), 21)), 22), 22),
        ],
        None,
        5,
    );
    let func = free_fn(
        "取引用",
        Vec::new(),
        Some(ty_ref(false, ty_path("整64"))),
        body,
        1,
    );
    let p = program(vec![func]);
    let ds = run(&p);
    let d = find(&ds, "锈0597");
    assert_eq!(
        d.message,
        "无法返回对局部变量 `x` 的引用（生命周期不够长）"
    );
}

#[test]
fn test_copy_type_reuse_ok() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_let("y", false, Some(pexpr("x", 20)), 21),
        stmt_let("z", false, Some(pexpr("x", 30)), 31),
        stmt_expr(
            assign_expr(Some(BinOp::Add), pexpr("x", 40), pexpr("y", 42), 41),
            41,
        ),
        stmt_expr(
            macro_call(
                "打印行",
                vec![str_lit("{}", 50), pexpr("z", 51)],
                52,
            ),
            52,
        ),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "Copy 类型重复使用不应报错: {:?}", ds);
}

#[test]
fn test_reassign_restores_ownership() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            true,
            Some(call("字串::从", vec![str_lit("a", 9)], 10)),
            11,
        ),
        stmt_let("t", false, Some(pexpr("s", 20)), 21),
        stmt_expr(
            assign_expr(
                None,
                pexpr("s", 30),
                call("字串::从", vec![str_lit("b", 34)], 35),
                31,
            ),
            31,
        ),
        stmt_let("u", false, Some(pexpr("s", 40)), 41),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "重新赋值后应恢复所有权: {:?}", ds);
}

#[test]
fn test_borrow_does_not_move_and_nll_allows_move() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            false,
            Some(call("字串::从", vec![str_lit("a", 9)], 10)),
            11,
        ),
        stmt_let("r1", false, Some(ref_expr(false, pexpr("s", 20), 21)), 22),
        stmt_let("r2", false, Some(ref_expr(false, pexpr("s", 30), 31)), 32),
        stmt_expr(
            macro_call(
                "打印行",
                vec![str_lit("{}", 40), pexpr("r1", 41)],
                42,
            ),
            42,
        ),
        stmt_expr(
            macro_call(
                "打印行",
                vec![str_lit("{}", 50), pexpr("r2", 51)],
                52,
            ),
            52,
        ),
        // 两个不可变借用都已结束，移动合法
        stmt_let("t", false, Some(pexpr("s", 60)), 61),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 70), pexpr("t", 71)], 72),
            72,
        ),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "借用不应触发移动且 NLL 应放行: {:?}", ds);
}

#[test]
fn test_if_branch_move_marks_maybe_moved() {
    let if_expr = Expr {
        kind: ExprKind::If {
            cond: Box::new(pexpr("cond", 10)),
            then_block: block(
                vec![
                    stmt_let("t", false, Some(pexpr("s", 20)), 21),
                ],
                None,
                15,
            ),
            else_branch: None,
        },
        span: sp(5, 25),
    };
    let p = program(vec![main_item(vec![
        stmt_let("cond", false, Some(boolean(true, 1)), 2),
        stmt_let(
            "s",
            false,
            Some(call("字串::从", vec![str_lit("a", 8)], 9)),
            10,
        ),
        stmt_expr(if_expr, 15),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 30), pexpr("s", 31)], 32),
            32,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0382");
    assert_eq!(d.message, "使用了已被移动的值 `s`");
    assert!(d.labels.iter().any(|l| l.message.contains("可能")));
}

#[test]
fn test_mutable_borrow_and_deref_ok() {
    let p = program(vec![main_item(vec![
        stmt_let("x", true, Some(int(1, 10)), 11),
        stmt_let("r", false, Some(ref_expr(true, pexpr("x", 20), 21)), 22),
        stmt_expr(
            assign_expr(None, deref_expr(pexpr("r", 30), 31), int(5, 33), 32),
            32,
        ),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 40), pexpr("r", 41)], 42),
            42,
        ),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "可变引用解引用读写应合法: {:?}", ds);
}

#[test]
fn test_struct_method_self_mutability() {
    let make_impl = |self_mut: bool| -> Item {
        let method_add = Item {
            vis: Visibility::Private,
            kind: ItemKind::Impl(ImplItem {
                generics: Vec::new(),
                trait_path: None,
                target_ty: ty_path("计数"),
                methods: vec![FnItem {
                    name: ident("加", 100),
                    is_async: false,
                    is_unsafe: false,
                    generics: Vec::new(),
                    params: vec![FnParam::SelfParam {
                        is_ref: true,
                        is_mut: true,
                        span: sp(99, 100),
                    }],
                    ret_ty: None,
                    body: Some(block(
                        vec![stmt_expr(
                            assign_expr(
                                Some(BinOp::Add),
                                field(
                                    Expr {
                                        kind: ExprKind::SelfVal,
                                        span: sp(110, 111),
                                    },
                                    "值",
                                    112,
                                ),
                                int(1, 115),
                                114,
                            ),
                            113,
                        )],
                        None,
                        105,
                    )),
                    span: sp(101, 102),
                }],
                span: sp(90, 91),
            }),
            span: sp(90, 91),
        };
        let _ = self_mut;
        method_add
    };
    let struct_item = Item {
        vis: Visibility::Private,
        kind: ItemKind::Struct(StructItem {
            name: ident("计数", 1),
            generics: Vec::new(),
            fields: vec![StructField {
                vis: Visibility::Private,
                name: ident("值", 2),
                ty: ty_path("整64"),
                span: sp(2, 3),
            }],
            span: sp(1, 4),
        }),
        span: sp(1, 4),
    };
    let struct_lit = Expr {
        kind: ExprKind::StructLit {
            path: path1("计数", 20),
            fields: vec![StructLitField {
                name: ident("值", 22),
                value: int(0, 24),
                span: sp(22, 25),
            }],
        },
        span: sp(20, 26),
    };
    // 可变变量调用 &mut 自身方法：合法
    let ok_prog = program(vec![
        struct_item.clone(),
        make_impl(true),
        main_item(vec![
            stmt_let("c", true, Some(struct_lit.clone()), 30),
            stmt_expr(method_call(pexpr("c", 40), "加", vec![], 41), 41),
        ]),
    ]);
    let ds = run(&ok_prog);
    assert!(ds.is_empty(), "可变实例调用 &mut 方法应合法: {:?}", ds);

    // 不可变变量调用 &mut 自身方法：锈0384
    let bad_prog = program(vec![
        struct_item,
        make_impl(true),
        main_item(vec![
            stmt_let("c", false, Some(struct_lit), 30),
            stmt_expr(method_call(pexpr("c", 40), "加", vec![], 41), 41),
        ]),
    ]);
    let ds = run(&bad_prog);
    let d = find(&ds, "锈0384");
    assert!(d.message.contains("`c`"));
}

#[test]
fn test_mutate_through_mut_ref_allowed() {
    let struct_item = Item {
        vis: Visibility::Private,
        kind: ItemKind::Struct(StructItem {
            name: ident("计数", 0),
            generics: Vec::new(),
            fields: vec![StructField {
                vis: Visibility::Private,
                name: ident("值", 1),
                ty: ty_path("整64"),
                span: sp(1, 2),
            }],
            span: sp(0, 3),
        }),
        span: sp(0, 3),
    };
    let update_fn = free_fn(
        "修改",
        vec![FnParam::Typed {
            name: ident("p", 2),
            is_mut: false,
            ty: ty_ref(true, ty_path("计数")),
            span: sp(2, 3),
        }],
        None,
        block(
            vec![stmt_expr(
                assign_expr(
                    Some(BinOp::Add),
                    field(pexpr("p", 10), "值", 11),
                    int(1, 12),
                    13,
                ),
                13,
            )],
            None,
            5,
        ),
        0,
    );
    let p = program(vec![
        struct_item,
        update_fn,
        main_item(vec![
            stmt_let(
                "s",
                true,
                Some(call("字串::从", vec![str_lit("a", 20)], 21)),
                22,
            ),
            stmt_let("r", false, Some(ref_expr(true, pexpr("s", 23), 24)), 25),
            stmt_expr(
                method_call(pexpr("r", 26), "追加", vec![str_lit("!", 28)], 27),
                29,
            ),
        ]),
    ]);
    let ds = run(&p);
    assert!(ds.is_empty(), "通过 &可变 引用修改字段/方法应合法: {:?}", ds);
}

#[test]
fn test_return_ref_to_param_field_allowed() {
    let name_fn = free_fn(
        "取名",
        vec![FnParam::Typed {
            name: ident("p", 2),
            is_mut: false,
            ty: ty_ref(false, ty_path("人")),
            span: sp(2, 3),
        }],
        Some(ty_ref(false, ty_path("字串"))),
        block(
            vec![stmt_expr(
                return_expr(
                    Some(ref_expr(false, field(pexpr("p", 10), "名", 11), 12)),
                    13,
                ),
                13,
            )],
            None,
            5,
        ),
        0,
    );
    let p = program(vec![name_fn]);
    let ds = run(&p);
    assert!(ds.is_empty(), "返回引用参数的字段引用应合法: {:?}", ds);
}

#[test]
fn test_string_equality_does_not_move() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            false,
            Some(call("字串::从", vec![str_lit("甲", 1)], 2)),
            3,
        ),
        stmt_let(
            "t",
            false,
            Some(call("字串::从", vec![str_lit("乙", 4)], 5)),
            6,
        ),
        stmt_let(
            "等",
            false,
            Some(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Eq,
                    left: Box::new(pexpr("s", 10)),
                    right: Box::new(pexpr("t", 11)),
                },
                span: sp(10, 12),
            }),
            13,
        ),
        stmt_let(
            "不等",
            false,
            Some(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Ne,
                    left: Box::new(pexpr("s", 14)),
                    right: Box::new(pexpr("t", 15)),
                },
                span: sp(14, 16),
            }),
            17,
        ),
        // 方法形式 `等于` 同样不应消耗参数
        stmt_let(
            "方法等",
            false,
            Some(method_call(
                pexpr("s", 20),
                "等于",
                vec![pexpr("t", 21)],
                22,
            )),
            23,
        ),
        // 之后继续使用 s 与 t：若比较消耗了它们，这里会报 锈0382
        stmt_expr(
            macro_call(
                "打印行",
                vec![str_lit("{} {}", 30), pexpr("s", 31), pexpr("t", 32)],
                33,
            ),
            34,
        ),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "字符串比较不应消耗变量: {:?}", ds);
}

#[test]
fn test_string_byte_methods_borrow_rules() {
    let ok_prog = program(vec![main_item(vec![
        stmt_let(
            "s",
            true,
            Some(call("字串::从", vec![str_lit("a", 1)], 2)),
            3,
        ),
        stmt_expr(
            method_call(pexpr("s", 10), "推入字节", vec![int(65, 11)], 12),
            13,
        ),
        stmt_expr(method_call(pexpr("s", 14), "字节长", vec![], 15), 16),
        stmt_expr(
            method_call(pexpr("s", 17), "按字节取", vec![int(0, 18)], 19),
            20,
        ),
        stmt_expr(
            method_call(
                pexpr("s", 21),
                "切片",
                vec![int(0, 22), int(1, 23)],
                24,
            ),
            25,
        ),
        stmt_expr(
            method_call(pexpr("s", 26), "等于", vec![str_lit("a", 27)], 28),
            29,
        ),
    ])]);
    let ds = run(&ok_prog);
    assert!(ds.is_empty(), "可变字符串字节方法应合法: {:?}", ds);

    let bad_prog = program(vec![main_item(vec![
        stmt_let(
            "s",
            false,
            Some(call("字串::从", vec![str_lit("a", 1)], 2)),
            3,
        ),
        stmt_expr(
            method_call(pexpr("s", 10), "推入字节", vec![int(65, 11)], 12),
            13,
        ),
    ])]);
    let ds = run(&bad_prog);
    let d = find(&ds, "锈0384");
    assert!(d.message.contains("`s`"));
}

#[test]
fn test_mutating_string_method_while_borrowed_0502() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            true,
            Some(call("字串::从", vec![str_lit("a", 1)], 2)),
            3,
        ),
        stmt_let("r", false, Some(ref_expr(false, pexpr("s", 10), 11)), 12),
        stmt_expr(
            method_call(pexpr("s", 20), "推入字节", vec![int(65, 21)], 22),
            23,
        ),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 30), pexpr("r", 31)], 32),
            33,
        ),
    ])]);
    let ds = run(&p);
    let d = find(&ds, "锈0502");
    assert!(d.message.contains("可变借用"));
}

#[test]
fn test_string_ref_autoderef_methods_ok() {
    let p = program(vec![main_item(vec![
        stmt_let(
            "s",
            true,
            Some(call("字串::从", vec![str_lit("a", 1)], 2)),
            3,
        ),
        stmt_let("r", false, Some(ref_expr(false, pexpr("s", 10), 11)), 12),
        stmt_expr(method_call(pexpr("r", 20), "字节长", vec![], 21), 22),
        stmt_expr(
            method_call(pexpr("r", 23), "按字节取", vec![int(0, 24)], 25),
            26,
        ),
        stmt_expr(
            method_call(
                pexpr("r", 27),
                "切片",
                vec![int(0, 28), int(1, 29)],
                30,
            ),
            31,
        ),
        stmt_expr(
            method_call(pexpr("r", 32), "等于", vec![pexpr("s", 33)], 34),
            35,
        ),
        stmt_expr(
            macro_call("打印行", vec![str_lit("{}", 40), pexpr("r", 41)], 42),
            43,
        ),
    ])]);
    let ds = run(&p);
    assert!(ds.is_empty(), "&字串 引用接收者应可调用只读字节方法: {:?}", ds);
}
