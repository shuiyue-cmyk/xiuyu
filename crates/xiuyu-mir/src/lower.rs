//! AST/HIR -> MIR 降级：生成函数摘要与可读的中文 MIR 文本表示。

use crate::{MirFuncSummary, MirModule};
use xiuyu_ast::*;
use xiuyu_hir::TypeckOutput;

pub fn lower_to_mir(program: &Program, _typed: &TypeckOutput) -> MirModule {
    let mut functions = Vec::new();
    let mut dump = String::new();
    dump.push_str("; 锈语 (Xiuyu) MIR 模块\n");
    dump.push_str("; 说明: %N 表示临时值，bbN 表示基本块\n\n");

    let mut items = Vec::new();
    flatten_items(&program.items, &mut items);
    let mut fn_count = 0usize;
    for item in &items {
        match &item.kind {
            ItemKind::Fn(f) => {
                if let Some(body) = &f.body {
                    fn_count += 1;
                    let func_name = f.name.name.clone();
                    let summary = dump_function(&func_name, f, body, &mut dump);
                    functions.push(summary);
                }
            }
            ItemKind::Impl(imp) => {
                let target = type_te_name(&imp.target_ty);
                for m in &imp.methods {
                    if let Some(body) = &m.body {
                        fn_count += 1;
                        let func_name = format!("{}::{}", target, m.name.name);
                        let summary = dump_function(&func_name, m, body, &mut dump);
                        functions.push(summary);
                    }
                }
            }
            _ => {}
        }
    }
    dump.push_str(&format!("; 共降级 {} 个函数\n", fn_count));

    MirModule {
        program: program.clone(),
        functions,
        mir_dump: dump,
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

fn type_te_name(te: &TypeExpr) -> String {
    match &te.kind {
        TypeKind::Path(p) => p.full_name(),
        _ => type_te_text(te),
    }
}

fn dump_function(name: &str, f: &FnItem, body: &Block, dump: &mut String) -> MirFuncSummary {
    let mut params = Vec::new();
    for p in &f.params {
        match p {
            FnParam::SelfParam { is_ref, is_mut, .. } => {
                let _ = (is_ref, is_mut);
                params.push("自身".to_string());
            }
            FnParam::Typed { name, .. } => params.push(name.name.clone()),
        }
    }
    let ret_text = f
        .ret_ty
        .as_ref()
        .map(type_te_text)
        .unwrap_or_else(|| "空".to_string());

    let mut d = Dumper::new();
    d.emit_label("bb0");
    d.dump_block(body, true);
    let blocks = d.blocks.max(1);

    dump.push_str(&format!(
        "fn {}({}) -> {} {{\n",
        name,
        params.join(", "),
        ret_text
    ));
    dump.push_str(&format!("    ; 基本块: {}\n", blocks));
    dump.push_str(&d.lines.join("\n"));
    if !d.lines.is_empty() {
        dump.push('\n');
    }
    dump.push_str("}\n\n");

    MirFuncSummary {
        name: name.to_string(),
        params,
        basic_blocks: blocks,
    }
}

fn type_te_text(te: &TypeExpr) -> String {
    match &te.kind {
        TypeKind::Path(p) => {
            let base = p.full_name();
            if let Some(last) = p.segments.last() {
                if !last.generics.is_empty() {
                    let gs: Vec<String> = last.generics.iter().map(type_te_text).collect();
                    return format!("{}<{}>", base, gs.join(", "));
                }
            }
            base
        }
        TypeKind::Ref { is_mut, inner, .. } => {
            if *is_mut {
                format!("&可变 {}", type_te_text(inner))
            } else {
                format!("&{}", type_te_text(inner))
            }
        }
        TypeKind::Tuple(ts) => {
            let parts: Vec<String> = ts.iter().map(type_te_text).collect();
            format!("({})", parts.join(", "))
        }
        TypeKind::Array { elem, len } => format!("[{}; {}]", type_te_text(elem), len),
        TypeKind::Slice(elem) => format!("[{}]", type_te_text(elem)),
        TypeKind::FnPtr { params, ret } => {
            let ps: Vec<String> = params.iter().map(type_te_text).collect();
            let r = ret
                .as_ref()
                .map(|t| type_te_text(t))
                .unwrap_or_else(|| "空".to_string());
            format!("函数({}) -> {}", ps.join(", "), r)
        }
        TypeKind::Unit => "空".to_string(),
        TypeKind::SelfType => "本型".to_string(),
        TypeKind::Infer => "_".to_string(),
    }
}

fn pattern_text(pat: &Pattern) -> String {
    match &pat.kind {
        PatternKind::Wildcard => "_".to_string(),
        PatternKind::Ident {
            is_mut,
            is_ref,
            name,
        } => {
            let mut s = String::new();
            if *is_ref {
                s.push_str("引用 ");
            }
            if *is_mut {
                s.push_str("可变 ");
            }
            s.push_str(&name.name);
            s
        }
        PatternKind::IntLit(v) => v.to_string(),
        PatternKind::BoolLit(b) => if *b { "真" } else { "假" }.to_string(),
        PatternKind::CharLit(c) => format!("'{}'", c),
        PatternKind::StringLit(s) => format!("\"{}\"", s),
        PatternKind::Tuple(ps) => {
            let parts: Vec<String> = ps.iter().map(pattern_text).collect();
            format!("({})", parts.join(", "))
        }
        PatternKind::Variant { path, fields } => {
            let base = path.full_name();
            if fields.is_empty() {
                base
            } else {
                let parts: Vec<String> = fields.iter().map(pattern_text).collect();
                format!("{}({})", base, parts.join(", "))
            }
        }
        PatternKind::Struct { path, fields, rest } => {
            let parts: Vec<String> = fields
                .iter()
                .map(|(f, p)| format!("{}: {}", f.name, pattern_text(p)))
                .collect();
            let mut s = format!("{} {{ {}", path.full_name(), parts.join(", "));
            if *rest {
                if !parts.is_empty() {
                    s.push_str(", ");
                }
                s.push_str("..");
            }
            s.push_str(" }");
            s
        }
        PatternKind::Or(ps) => {
            let parts: Vec<String> = ps.iter().map(pattern_text).collect();
            parts.join(" | ")
        }
        PatternKind::Range {
            start,
            end,
            inclusive,
        } => format!(
            "{}..{}{}",
            pattern_text(start),
            if *inclusive { "=" } else { "" },
            pattern_text(end)
        ),
    }
}

fn pattern_has_mut(pat: &Pattern) -> bool {
    match &pat.kind {
        PatternKind::Ident { is_mut, .. } => *is_mut,
        PatternKind::Tuple(ps) | PatternKind::Or(ps) => ps.iter().any(pattern_has_mut),
        PatternKind::Variant { fields, .. } => fields.iter().any(pattern_has_mut),
        PatternKind::Struct { fields, .. } => fields.iter().any(|(_, p)| pattern_has_mut(p)),
        PatternKind::Range { start, end, .. } => pattern_has_mut(start) || pattern_has_mut(end),
        _ => false,
    }
}

fn binop_text(op: BinOp) -> &'static str {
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

struct Dumper {
    lines: Vec<String>,
    temp: usize,
    label: usize,
    blocks: usize,
}

impl Dumper {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            temp: 0,
            label: 1,
            blocks: 0,
        }
    }

    fn fresh_temp(&mut self) -> String {
        let t = format!("%{}", self.temp);
        self.temp += 1;
        t
    }

    fn fresh_label(&mut self) -> String {
        let l = format!("bb{}", self.label);
        self.label += 1;
        l
    }

    fn emit(&mut self, line: impl Into<String>) {
        self.lines.push(format!("        {}", line.into()));
    }

    fn emit_label(&mut self, label: &str) {
        self.lines.push(format!("    {}:", label));
        self.blocks += 1;
    }

    fn dump_block(&mut self, block: &Block, emit_ret: bool) {
        for stmt in &block.stmts {
            self.dump_stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            let v = self.dump_expr(tail);
            if emit_ret {
                self.emit(format!("ret {}", v));
            }
        } else if emit_ret {
            self.emit("ret 空");
        }
    }

    fn dump_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            } => {
                let init_text = match init {
                    Some(e) => self.dump_expr(e),
                    None => "_".to_string(),
                };
                let ty_text = ty
                    .as_ref()
                    .map(|t| format!(": {}", type_te_text(t)))
                    .unwrap_or_default();
                let pat_has_mut = pattern_has_mut(pattern);
                let m = if *is_mut && !pat_has_mut { "可变 " } else { "" };
                self.emit(format!(
                    "let {}{}{} = {};",
                    m,
                    pattern_text(pattern),
                    ty_text,
                    init_text
                ));
            }
            StmtKind::Expr { expr, .. } => {
                let v = self.dump_expr(expr);
                if v.starts_with('%') && !expr_is_unit_like(expr) {
                    let _ = v;
                }
            }
            StmtKind::Item(it) => {
                if let ItemKind::Fn(f) = &it.kind {
                    self.emit(format!("; 局部函数 {}", f.name.name));
                }
            }
        }
    }

    fn dump_expr(&mut self, expr: &Expr) -> String {
        match &expr.kind {
            ExprKind::IntLit(v) => v.to_string(),
            ExprKind::FloatLit(v) => format!("{}", v),
            ExprKind::BoolLit(b) => if *b { "真" } else { "假" }.to_string(),
            ExprKind::CharLit(c) => format!("'{}'", c),
            ExprKind::StringLit(s) => format!("\"{}\"", s),
            ExprKind::Unit => "空".to_string(),
            ExprKind::SelfVal => "自身".to_string(),
            ExprKind::Path(p) => p.full_name(),
            ExprKind::Unary { op, expr } => {
                let inner = self.dump_expr(expr);
                let t = self.fresh_temp();
                let op_s = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                };
                self.emit(format!("{} = {}{}", t, op_s, inner));
                t
            }
            ExprKind::Binary { op, left, right } => {
                let l = self.dump_expr(left);
                let r = self.dump_expr(right);
                let t = self.fresh_temp();
                self.emit(format!("{} = {} {} {}", t, l, binop_text(*op), r));
                t
            }
            ExprKind::Assign { op, target, value } => {
                let tgt = self.dump_place(target);
                let val = self.dump_expr(value);
                match op {
                    Some(o) => self.emit(format!("{} {}= {}", tgt, binop_text(*o), val)),
                    None => self.emit(format!("{} = {}", tgt, val)),
                }
                "空".to_string()
            }
            ExprKind::Cast { expr, ty } => {
                let v = self.dump_expr(expr);
                let t = self.fresh_temp();
                self.emit(format!("{} = {} 作为 {}", t, v, type_te_text(ty)));
                t
            }
            ExprKind::Ref { is_mut, expr } => {
                let v = self.dump_expr(expr);
                let t = self.fresh_temp();
                if *is_mut {
                    self.emit(format!("{} = &可变 {}", t, v));
                } else {
                    self.emit(format!("{} = &{}", t, v));
                }
                t
            }
            ExprKind::Deref(inner) => {
                let v = self.dump_expr(inner);
                let t = self.fresh_temp();
                self.emit(format!("{} = *{}", t, v));
                t
            }
            ExprKind::Call { callee, args } => {
                let c = self.dump_expr(callee);
                let a: Vec<String> = args.iter().map(|x| self.dump_expr(x)).collect();
                let t = self.fresh_temp();
                self.emit(format!("{} = 调用 {}({})", t, c, a.join(", ")));
                t
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => {
                let r = self.dump_place(receiver);
                let a: Vec<String> = args.iter().map(|x| self.dump_expr(x)).collect();
                let t = self.fresh_temp();
                self.emit(format!("{} = {}.{}({})", t, r, method.name, a.join(", ")));
                t
            }
            ExprKind::Field { receiver, field } => {
                let r = self.dump_place(receiver);
                format!("{}.{}", r, field.name)
            }
            ExprKind::TupleIndex { receiver, index } => {
                let r = self.dump_place(receiver);
                format!("{}.{}", r, index)
            }
            ExprKind::Index { receiver, index } => {
                let r = self.dump_place(receiver);
                let i = self.dump_expr(index);
                format!("{}[{}]", r, i)
            }
            ExprKind::Tuple(es) => {
                let parts: Vec<String> = es.iter().map(|e| self.dump_expr(e)).collect();
                let t = self.fresh_temp();
                self.emit(format!("{} = ({})", t, parts.join(", ")));
                t
            }
            ExprKind::Array(es) => {
                let parts: Vec<String> = es.iter().map(|e| self.dump_expr(e)).collect();
                let t = self.fresh_temp();
                self.emit(format!("{} = [{}]", t, parts.join(", ")));
                t
            }
            ExprKind::ArrayRepeat { value, count } => {
                let v = self.dump_expr(value);
                let c = self.dump_expr(count);
                let t = self.fresh_temp();
                self.emit(format!("{} = [{}; {}]", t, v, c));
                t
            }
            ExprKind::StructLit { path, fields } => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|f| {
                        let v = self.dump_expr(&f.value);
                        format!("{}: {}", f.name.name, v)
                    })
                    .collect();
                let t = self.fresh_temp();
                self.emit(format!(
                    "{} = {} {{ {} }}",
                    t,
                    path.full_name(),
                    parts.join(", ")
                ));
                t
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = start
                    .as_ref()
                    .map(|e| self.dump_expr(e))
                    .unwrap_or_default();
                let e = end
                    .as_ref()
                    .map(|e| self.dump_expr(e))
                    .unwrap_or_default();
                let t = self.fresh_temp();
                self.emit(format!(
                    "{} = {}..{}{}",
                    t,
                    s,
                    if *inclusive { "=" } else { "" },
                    e
                ));
                t
            }
            ExprKind::Block(b) => {
                let t = self.fresh_temp();
                self.emit(format!("{} = 块 {{", t));
                self.lines.push("            ; 进入块".to_string());
                self.dump_block(b, false);
                self.lines.push(format!("        }}; // {}", t));
                if let Some(tail) = &b.tail {
                    let _ = tail;
                }
                t
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let c = self.dump_expr(cond);
                let then_l = self.fresh_label();
                let else_l = self.fresh_label();
                let end_l = self.fresh_label();
                self.emit(format!(
                    "条件分支 {} ? {} : {}",
                    c, then_l, else_l
                ));
                self.emit_label(&then_l);
                self.dump_block(then_block, false);
                self.emit(format!("跳转 {}", end_l));
                self.emit_label(&else_l);
                if let Some(eb) = else_branch {
                    let _ = self.dump_expr(eb);
                }
                self.emit_label(&end_l);
                "空".to_string()
            }
            ExprKind::Match { scrutinee, arms } => {
                let s = self.dump_expr(scrutinee);
                let end_l = self.fresh_label();
                let mut arm_labels = Vec::new();
                for _ in arms {
                    arm_labels.push(self.fresh_label());
                }
                self.emit(format!("匹配 {} => [{}]", s, arm_labels.join(", ")));
                for (arm, lbl) in arms.iter().zip(arm_labels.iter()) {
                    self.emit_label(lbl);
                    self.emit(format!("; 模式 {}", pattern_text(&arm.pattern)));
                    if let Some(g) = &arm.guard {
                        let _ = self.dump_expr(g);
                    }
                    let _ = self.dump_expr(&arm.body);
                    self.emit(format!("跳转 {}", end_l));
                }
                self.emit_label(&end_l);
                "空".to_string()
            }
            ExprKind::Loop { body } => {
                let body_l = self.fresh_label();
                let end_l = self.fresh_label();
                self.emit(format!("循环 -> {}", body_l));
                self.emit_label(&body_l);
                self.dump_block(body, false);
                self.emit(format!("跳转 {}", body_l));
                self.emit_label(&end_l);
                "空".to_string()
            }
            ExprKind::While { cond, body } => {
                let cond_l = self.fresh_label();
                let body_l = self.fresh_label();
                let end_l = self.fresh_label();
                self.emit(format!("跳转 {}", cond_l));
                self.emit_label(&cond_l);
                let c = self.dump_expr(cond);
                self.emit(format!("当 {} 为真则跳转 {}，否则 {}", c, body_l, end_l));
                self.emit_label(&body_l);
                self.dump_block(body, false);
                self.emit(format!("跳转 {}", cond_l));
                self.emit_label(&end_l);
                "空".to_string()
            }
            ExprKind::For {
                pattern,
                iter,
                body,
            } => {
                let it = self.dump_expr(iter);
                let body_l = self.fresh_label();
                let end_l = self.fresh_label();
                self.emit(format!("对于 {} 在 {} 中迭代 -> {}", pattern_text(pattern), it, body_l));
                self.emit_label(&body_l);
                self.dump_block(body, false);
                self.emit(format!("跳转 {}", body_l));
                self.emit_label(&end_l);
                "空".to_string()
            }
            ExprKind::Return(opt) => {
                let v = opt
                    .as_ref()
                    .map(|e| self.dump_expr(e))
                    .unwrap_or_else(|| "空".to_string());
                self.emit(format!("ret {}", v));
                "空".to_string()
            }
            ExprKind::Break(opt) => {
                let v = opt
                    .as_ref()
                    .map(|e| self.dump_expr(e))
                    .unwrap_or_else(|| "空".to_string());
                self.emit(format!("跳出 {}", v));
                "空".to_string()
            }
            ExprKind::Continue => {
                self.emit("继续");
                "空".to_string()
            }
            ExprKind::Closure {
                is_move,
                params,
                body,
                ..
            } => {
                let ps: Vec<String> = params.iter().map(|(n, _)| n.name.clone()).collect();
                let t = self.fresh_temp();
                self.emit(format!(
                    "{} = {}闭包({}) {{ ... }}",
                    t,
                    if *is_move { "移动 " } else { "" },
                    ps.join(", ")
                ));
                let _ = body;
                t
            }
            ExprKind::MacroCall { name, args } => {
                let a: Vec<String> = args.iter().map(|x| self.dump_expr(x)).collect();
                let t = self.fresh_temp();
                self.emit(format!("{} = 宏 {}!({})", t, name.name, a.join(", ")));
                t
            }
            ExprKind::Try(inner) => {
                let v = self.dump_expr(inner);
                let t = self.fresh_temp();
                self.emit(format!("{} = {}?", t, v));
                t
            }
            ExprKind::Await(inner) => {
                let v = self.dump_expr(inner);
                let t = self.fresh_temp();
                self.emit(format!("{} = {}.等待", t, v));
                t
            }
            ExprKind::Unsafe(b) => {
                let t = self.fresh_temp();
                self.emit(format!("{} = 不安全块 {{", t));
                self.dump_block(b, false);
                self.lines.push(format!("        }}; // {}", t));
                t
            }
        }
    }

    fn dump_place(&mut self, expr: &Expr) -> String {
        match &expr.kind {
            ExprKind::Field { receiver, field } => {
                let r = self.dump_place(receiver);
                format!("{}.{}", r, field.name)
            }
            ExprKind::TupleIndex { receiver, index } => {
                let r = self.dump_place(receiver);
                format!("{}.{}", r, index)
            }
            ExprKind::Index { receiver, index } => {
                let r = self.dump_place(receiver);
                let i = self.dump_expr(index);
                format!("{}[{}]", r, i)
            }
            ExprKind::Deref(inner) => {
                let v = self.dump_expr(inner);
                format!("*{}", v)
            }
            _ => self.dump_expr(expr),
        }
    }
}

fn expr_is_unit_like(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Assign { .. }
            | ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Loop { .. }
            | ExprKind::While { .. }
            | ExprKind::For { .. }
            | ExprKind::Return(_)
            | ExprKind::Break(_)
            | ExprKind::Continue
            | ExprKind::MacroCall { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::test_support::*;
    use xiuyu_hir::TypeckOutput;

    #[test]
    fn test_lower_summaries_and_dump() {
        let add = fn_item(
            "加法",
            vec![
                param_typed("甲", false, "整64", 1),
                param_typed("乙", false, "整64", 2),
            ],
            Some("整64"),
            block(
                vec![stmt_expr(
                    ret(
                        Some(binary(
                            BinOp::Add,
                            path_expr("甲", 10),
                            path_expr("乙", 11),
                            12,
                        )),
                        13,
                    ),
                    13,
                )],
                None,
                5,
            ),
            0,
        );
        let new_method = fn_decl(
            "新建",
            vec![param_typed("名字", false, "字串", 1)],
            Some("问候者"),
            block(
                vec![stmt_expr(
                    ret(
                        Some(struct_lit(
                            "问候者",
                            vec![("名字", path_expr("名字", 3))],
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
        let greet_method = fn_decl(
            "问候",
            vec![param_self(true, true, 1)],
            Some("字串"),
            block(vec![stmt_expr(
                ret(
                    Some(macro_call(
                        "格式化",
                        vec![
                            str_lit("你好，{}", 10),
                            field(self_expr(11), "名字", 12),
                        ],
                        13,
                    )),
                    14,
                ),
                14,
            )], None, 15),
            16,
        );
        let main = main_item(block(
            vec![
                stmt_let(
                    "x",
                    true,
                    Some(call("加法", vec![int(2, 20), int(3, 21)], 22)),
                    23,
                ),
                stmt_expr(
                    if_expr(
                        binary(BinOp::Gt, path_expr("x", 24), int(0, 25), 26),
                        block(
                            vec![println_call_test(
                                vec![str_lit("{}", 27), path_expr("x", 28)],
                                29,
                            )],
                            None,
                            30,
                        ),
                        Some(block_expr(
                            block(
                                vec![println_call_test(
                                    vec![str_lit("零", 31)],
                                    32,
                                )],
                                None,
                                33,
                            ),
                            34,
                        )),
                        35,
                    ),
                    36,
                ),
            ],
            None,
            37,
        ));
        let items = vec![
            struct_item("问候者", vec![("名字", "字串")], 1),
            add,
            impl_item("问候者", vec![new_method, greet_method], 2),
            main,
        ];
        let p = program(items);
        let m = lower_to_mir(&p, &TypeckOutput::default());

        assert_eq!(m.functions.len(), 4);
        let main_sum = m
            .functions
            .iter()
            .find(|f| f.name == "主")
            .expect("应包含主函数摘要");
        assert!(main_sum.basic_blocks >= 2, "包含条件分支应至少有 2 个基本块");
        assert!(main_sum.params.is_empty());
        let add_sum = m
            .functions
            .iter()
            .find(|f| f.name == "加法")
            .expect("应包含加法函数摘要");
        assert_eq!(add_sum.params, vec!["甲".to_string(), "乙".to_string()]);
        assert!(add_sum.basic_blocks >= 1);
        let greet_sum = m
            .functions
            .iter()
            .find(|f| f.name == "问候者::问候")
            .expect("应包含问候方法摘要");
        assert_eq!(greet_sum.params, vec!["自身".to_string()]);
        assert!(m
            .functions
            .iter()
            .any(|f| f.name == "问候者::新建"));

        assert!(m.mir_dump.contains("fn 主() -> 空 {"), "dump: {}", m.mir_dump);
        assert!(m.mir_dump.contains("fn 加法(甲, 乙) -> 整64 {"));
        assert!(m.mir_dump.contains("fn 问候者::问候(自身) -> 字串 {"));
        assert!(m.mir_dump.contains("bb0:"));
        assert!(m.mir_dump.contains("条件分支"));
        assert!(m.mir_dump.contains("ret "));
    }

    fn println_call_test(args: Vec<Expr>, pos: usize) -> Stmt {
        stmt_expr(macro_call("打印行", args, pos), pos)
    }

    #[test]
    fn test_lower_dump_loops_match_and_mutable() {
        let arms = vec![
            arm(
                pat_variant("选项::有", vec![pat_ident("v", false, 10)], 11),
                None,
                path_expr("v", 12),
                13,
            ),
            arm(
                pat_variant("选项::无", vec![], 14),
                None,
                int(0, 15),
                16,
            ),
        ];
        let main = main_item(block(
            vec![
                stmt_let("可变变量", true, Some(int(0, 20)), 21),
                stmt_expr(
                    while_expr(
                        binary(
                            BinOp::Lt,
                            path_expr("可变变量", 22),
                            int(3, 23),
                            24,
                        ),
                        block(
                            vec![stmt_expr(
                                assign(
                                    Some(BinOp::Add),
                                    path_expr("可变变量", 25),
                                    int(1, 26),
                                    27,
                                ),
                                28,
                            )],
                            None,
                            29,
                        ),
                        30,
                    ),
                    31,
                ),
                stmt_expr(
                    for_expr(
                        pat_ident("i", false, 32),
                        range(Some(int(0, 33)), Some(int(3, 34)), false, 35),
                        block(
                            vec![println_call_test(
                                vec![str_lit("{}", 36), path_expr("i", 37)],
                                38,
                            )],
                            None,
                            39,
                        ),
                        40,
                    ),
                    41,
                ),
                stmt_let(
                    "结果",
                    false,
                    Some(loop_expr(
                        block(
                            vec![stmt_expr(brk(Some(int(7, 42)), 43), 43)],
                            None,
                            44,
                        ),
                        45,
                    )),
                    46,
                ),
                stmt_let(
                    "匹配值",
                    false,
                    Some(match_expr(
                        call("选项::有", vec![int(5, 47)], 48),
                        arms,
                        49,
                    )),
                    50,
                ),
            ],
            None,
            51,
        ));
        let p = program(vec![main]);
        let m = lower_to_mir(&p, &TypeckOutput::default());
        let sum = &m.functions[0];
        assert!(sum.basic_blocks >= 5, "循环/匹配应生成多个基本块: {}", sum.basic_blocks);
        assert!(m.mir_dump.contains("当 "));
        assert!(m.mir_dump.contains("对于 i 在 "));
        assert!(m.mir_dump.contains("循环 ->"));
        assert!(m.mir_dump.contains("匹配 "));
        assert!(m.mir_dump.contains("let 可变 可变变量 = 0;"));
        assert!(m.mir_dump.contains("跳出 7"));
        assert!(m.mir_dump.contains("; 共降级 1 个函数"));
    }

    #[test]
    fn test_lower_types_render_and_program_preserved() {
        let f = fn_item(
            "带引用",
            vec![
                param_typed("输入", false, "&字串", 1),
                param_typed("缓冲", false, "&可变 向量<整64>", 2),
            ],
            Some("选项<整64>"),
            block(
                vec![stmt_expr(
                    ret(Some(call("选项::有", vec![int(1, 10)], 11)), 12),
                    12,
                )],
                None,
                5,
            ),
            0,
        );
        let p = program(vec![f]);
        let m = lower_to_mir(&p, &TypeckOutput::default());
        assert_eq!(m.program.items.len(), 1);
        assert_eq!(m.functions.len(), 1);
        assert_eq!(m.functions[0].name, "带引用");
        assert_eq!(
            m.functions[0].params,
            vec!["输入".to_string(), "缓冲".to_string()]
        );
        assert!(m
            .mir_dump
            .contains("fn 带引用(输入, 缓冲) -> 选项<整64> {"));
        assert!(m.mir_dump.contains("%0 = 调用 选项::有(1)"));
    }
}
