//! 锈语 (Xiuyu) 代码格式化器。
//!
//! 将 [`Program`] 格式化为风格统一、4 空格缩进、半角标点的简体中文锈语源码，
//! 并保证格式化结果可以被解析器无损重新解析（幂等）。
//!
//! 入口：
//! - [`format_program`]：格式化 AST；
//! - [`format_source`]：解析源码并格式化，返回中文错误摘要；
//! - [`format_source_with_diagnostics`]：与 [`format_source`] 相同，但在语法错误时返回完整诊断列表，
//!   供命令行工具使用 Rustc 风格中文渲染器展示。

use xiuyu_ast::*;
use xiuyu_span::{str_display_width, Diagnostic, FileId};

/// 单行最大推荐显示宽度（超出后参数列表自动换行）。
const MAX_LINE_WIDTH: usize = 100;

const INDENT_WIDTH: usize = 4;

// Pratt 优先级（与 `xiuyu-parser` 保持一致，数值越大结合越紧）。
const PREC_LOWEST: u8 = 0;
const PREC_ASSIGN: u8 = 1;
const PREC_RANGE: u8 = 2;
const PREC_OR: u8 = 3;
const PREC_AND: u8 = 4;
const PREC_CMP: u8 = 5;
const PREC_BITOR: u8 = 6;
const PREC_BITXOR: u8 = 7;
const PREC_BITAND: u8 = 8;
const PREC_SHIFT: u8 = 9;
const PREC_ADD: u8 = 10;
const PREC_MUL: u8 = 11;
const PREC_CAST: u8 = 12;
const PREC_UNARY: u8 = 13;
const PREC_POSTFIX: u8 = 14;
const PREC_ATOM: u8 = 15;

/// 格式化一个锈语程序（返回以换行结尾的规范源码；空程序返回空字符串）。
pub fn format_program(program: &Program) -> String {
    let mut f = Formatter::new();
    f.format_item_list(&program.items);
    if !f.out.is_empty() && !f.out.ends_with('\n') {
        f.out.push('\n');
    }
    f.out
}

/// 解析源码并格式化。若存在任何语法/词法错误，返回中文错误摘要。
pub fn format_source(source: &str) -> Result<String, String> {
    match format_source_with_diagnostics(FileId(0), source) {
        Ok(formatted) => Ok(formatted),
        Err(diags) => Err(format!("格式化失败：存在 {} 个语法错误", diags.len())),
    }
}

/// 解析源码并格式化；失败时返回全部词法/语法诊断，便于调用方渲染。
pub fn format_source_with_diagnostics(
    file: FileId,
    source: &str,
) -> Result<String, Vec<Diagnostic>> {
    let (program, diags) = xiuyu_parser::parse_source(file, source);
    if !diags.is_empty() {
        return Err(diags);
    }
    Ok(format_program(&program))
}

struct Formatter {
    out: String,
    indent: usize,
}

impl Formatter {
    fn new() -> Self {
        Self {
            out: String::new(),
            indent: 0,
        }
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent * INDENT_WIDTH {
            self.out.push(' ');
        }
    }

    fn newline(&mut self) {
        self.out.push('\n');
    }

    // ── 顶层项与项列表 ──────────────────────────────────────────────

    fn format_item_list(&mut self, items: &[Item]) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                // 顶层项之间保留一个空行
                self.newline();
                self.newline();
            }
            self.write_indent();
            self.format_item(item);
        }
    }

    fn format_item(&mut self, item: &Item) {
        if matches!(item.vis, Visibility::Public) {
            self.out.push_str("公开 ");
        }
        match &item.kind {
            ItemKind::Fn(f) => self.format_fn(f),
            ItemKind::Struct(s) => self.format_struct(s),
            ItemKind::Enum(e) => self.format_enum(e),
            ItemKind::Trait(t) => self.format_trait(t),
            ItemKind::Impl(imp) => self.format_impl(imp),
            ItemKind::TypeAlias(a) => self.format_type_alias(a),
            ItemKind::Const(c) => self.format_const(c),
            ItemKind::Mod(m) => self.format_mod(m),
            ItemKind::Use(u) => self.format_use(u),
        }
    }

    fn format_fn(&mut self, f: &FnItem) {
        if f.is_async {
            self.out.push_str("异步 ");
        }
        if f.is_unsafe {
            self.out.push_str("不安全 ");
        }
        self.out.push_str("函数 ");
        self.out.push_str(&f.name.name);
        self.format_generics(&f.generics);

        // 先渲染单行参数列表，若整行超过宽度限制则改为每行一个参数。
        let params_inline = self.capture(|s| {
            for (i, p) in f.params.iter().enumerate() {
                if i > 0 {
                    s.out.push_str(", ");
                }
                s.format_fn_param(p);
            }
        });
        let prefix_width = self.current_line_width();
        let fits = f.params.is_empty()
            || prefix_width + str_display_width(&params_inline) + 2 <= MAX_LINE_WIDTH;
        if fits {
            self.out.push('(');
            self.out.push_str(&params_inline);
            self.out.push(')');
        } else {
            let base = self.indent;
            self.out.push('(');
            self.newline();
            self.indent = base + 1;
            for p in &f.params {
                self.write_indent();
                self.format_fn_param(p);
                self.out.push(',');
                self.newline();
            }
            self.indent = base;
            self.write_indent();
            self.out.push(')');
        }

        if let Some(ret) = &f.ret_ty {
            self.out.push_str(" -> ");
            self.format_type(ret);
        }
        match &f.body {
            Some(body) => {
                self.out.push(' ');
                self.format_block(body);
            }
            None => self.out.push(';'),
        }
    }

    /// 把 `self.out` 暂时替换为空缓冲区执行格式化闭包，并返回新写入的文本。
    fn capture<F: FnOnce(&mut Self)>(&mut self, f: F) -> String {
        let saved = std::mem::take(&mut self.out);
        f(self);
        std::mem::replace(&mut self.out, saved)
    }

    /// 当前输出末尾所在行的显示宽度（CJK 字符按 2 列计）。
    fn current_line_width(&self) -> usize {
        let line = self.out.rsplit('\n').next().unwrap_or("");
        str_display_width(line)
    }

    fn format_fn_param(&mut self, p: &FnParam) {
        match p {
            FnParam::SelfParam { is_ref, is_mut, .. } => {
                if *is_ref {
                    self.out.push('&');
                    if *is_mut {
                        self.out.push_str("可变 ");
                    }
                    self.out.push_str("自身");
                } else if *is_mut {
                    self.out.push_str("可变 自身");
                } else {
                    self.out.push_str("自身");
                }
            }
            FnParam::Typed { name, is_mut, ty, .. } => {
                if *is_mut {
                    self.out.push_str("可变 ");
                }
                self.out.push_str(&name.name);
                self.out.push_str(": ");
                self.format_type(ty);
            }
        }
    }

    fn format_generics(&mut self, generics: &[GenericParam]) {
        if generics.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, g) in generics.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            if g.is_lifetime {
                self.out.push('\'');
                self.out.push_str(&g.name.name);
            } else {
                self.out.push_str(&g.name.name);
                if !g.bounds.is_empty() {
                    self.out.push_str(": ");
                    for (j, b) in g.bounds.iter().enumerate() {
                        if j > 0 {
                            self.out.push_str(" + ");
                        }
                        self.format_type_path(b);
                    }
                }
            }
        }
        self.out.push('>');
    }

    fn format_struct(&mut self, s: &StructItem) {
        self.out.push_str("结构 ");
        self.out.push_str(&s.name.name);
        self.format_generics(&s.generics);
        if s.fields.is_empty() {
            self.out.push(';');
            return;
        }
        self.out.push_str(" {");
        self.newline();
        self.indent += 1;
        for field in &s.fields {
            self.write_indent();
            self.format_struct_field(field);
            self.out.push(',');
            self.newline();
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
    }

    fn format_struct_field(&mut self, field: &StructField) {
        if matches!(field.vis, Visibility::Public) {
            self.out.push_str("公开 ");
        }
        self.out.push_str(&field.name.name);
        self.out.push_str(": ");
        self.format_type(&field.ty);
    }

    fn format_enum(&mut self, e: &EnumItem) {
        self.out.push_str("枚举 ");
        self.out.push_str(&e.name.name);
        self.format_generics(&e.generics);
        if e.variants.is_empty() {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {");
        self.newline();
        self.indent += 1;
        for v in &e.variants {
            self.write_indent();
            self.out.push_str(&v.name.name);
            match &v.kind {
                VariantKind::Unit => {}
                VariantKind::Tuple(tys) => {
                    self.out.push('(');
                    for (i, ty) in tys.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.format_type(ty);
                    }
                    self.out.push(')');
                }
                VariantKind::Struct(fields) => {
                    if fields.is_empty() {
                        self.out.push_str(" {}");
                    } else {
                        self.out.push_str(" { ");
                        for (i, field) in fields.iter().enumerate() {
                            if i > 0 {
                                self.out.push_str(", ");
                            }
                            self.format_struct_field(field);
                        }
                        self.out.push_str(" }");
                    }
                }
            }
            self.out.push(',');
            self.newline();
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
    }

    fn format_trait(&mut self, t: &TraitItem) {
        self.out.push_str("特质 ");
        self.out.push_str(&t.name.name);
        self.format_generics(&t.generics);
        self.format_member_block(&t.methods);
    }

    fn format_impl(&mut self, imp: &ImplItem) {
        self.out.push_str("实现");
        self.format_generics(&imp.generics);
        self.out.push(' ');
        if let Some(tp) = &imp.trait_path {
            self.format_type_path(tp);
            self.out.push_str(" 为 ");
        }
        self.format_type(&imp.target_ty);
        self.format_member_block(&imp.methods);
    }

    /// 格式化特质/实现块的方法列表。
    fn format_member_block(&mut self, methods: &[FnItem]) {
        if methods.is_empty() {
            self.out.push_str(" {}");
            return;
        }
        self.out.push_str(" {");
        self.newline();
        self.indent += 1;
        for (i, m) in methods.iter().enumerate() {
            if i > 0 {
                self.newline();
            }
            self.write_indent();
            self.format_fn(m);
            self.newline();
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
    }

    fn format_type_alias(&mut self, a: &TypeAliasItem) {
        self.out.push_str("类型 ");
        self.out.push_str(&a.name.name);
        self.format_generics(&a.generics);
        self.out.push_str(" = ");
        self.format_type(&a.ty);
        self.out.push(';');
    }

    fn format_const(&mut self, c: &ConstItem) {
        if c.is_static {
            self.out.push_str("静态");
        } else {
            self.out.push_str("常量");
        }
        if c.is_mut {
            self.out.push_str(" 可变");
        }
        self.out.push(' ');
        self.out.push_str(&c.name.name);
        self.out.push_str(": ");
        self.format_type(&c.ty);
        self.out.push_str(" = ");
        self.format_expr(&c.value, PREC_LOWEST, false);
        self.out.push(';');
    }

    fn format_mod(&mut self, m: &ModItem) {
        self.out.push_str("模块 ");
        self.out.push_str(&m.name.name);
        match &m.items {
            None => self.out.push(';'),
            Some(items) => {
                if items.is_empty() {
                    self.out.push_str(" {}");
                    return;
                }
                self.out.push_str(" {");
                self.newline();
                self.indent += 1;
                self.format_item_list(items);
                self.newline();
                self.indent -= 1;
                self.write_indent();
                self.out.push('}');
            }
        }
    }

    fn format_use(&mut self, u: &UseItem) {
        self.out.push_str("使用 ");
        let segs: Vec<&str> = u
            .path
            .segments
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect();
        if segs.is_empty() && !u.glob {
            self.out.push_str("错误路径");
            if let Some(alias) = &u.alias {
                self.out.push_str(" 作为 ");
                self.out.push_str(&alias.name);
            }
            self.out.push(';');
            return;
        }
        if !segs.is_empty() {
            self.out.push_str(&segs.join("::"));
        }
        if u.glob {
            if !segs.is_empty() {
                self.out.push_str("::");
            }
            self.out.push('*');
        }
        if let Some(alias) = &u.alias {
            self.out.push_str(" 作为 ");
            self.out.push_str(&alias.name);
        }
        self.out.push(';');
    }

    // ── 类型 ────────────────────────────────────────────────────────

    fn format_type(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            TypeKind::Path(p) => self.format_type_path(p),
            TypeKind::Ref {
                lifetime,
                is_mut,
                inner,
            } => {
                self.out.push('&');
                let mut had_space = false;
                if let Some(lt) = lifetime {
                    self.out.push('\'');
                    self.out.push_str(lt);
                    self.out.push(' ');
                    had_space = true;
                }
                if *is_mut {
                    self.out.push_str("可变 ");
                    had_space = true;
                }
                // 避免嵌套引用 `& &T` 被词法分析为 `&&`。
                if !had_space && matches!(inner.kind, TypeKind::Ref { .. }) {
                    self.out.push(' ');
                }
                self.format_type(inner);
            }
            TypeKind::Tuple(tys) => {
                if tys.is_empty() {
                    self.out.push_str("()");
                } else if tys.len() == 1 {
                    self.out.push('(');
                    self.format_type(&tys[0]);
                    self.out.push_str(",)");
                } else {
                    self.out.push('(');
                    for (i, t) in tys.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.format_type(t);
                    }
                    self.out.push(')');
                }
            }
            TypeKind::Array { elem, len } => {
                self.out.push('[');
                self.format_type(elem);
                self.out.push_str("; ");
                self.out.push_str(&len.to_string());
                self.out.push(']');
            }
            TypeKind::Slice(elem) => {
                self.out.push('[');
                self.format_type(elem);
                self.out.push(']');
            }
            TypeKind::FnPtr { params, ret } => {
                self.out.push_str("函数(");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_type(p);
                }
                self.out.push(')');
                if let Some(r) = ret {
                    self.out.push_str(" -> ");
                    self.format_type(r);
                }
            }
            TypeKind::Unit => self.out.push_str("()"),
            TypeKind::SelfType => self.out.push_str("本型"),
            TypeKind::Infer => self.out.push('_'),
        }
    }

    /// 类型上下文中的路径：泛型参数直接写作 `名称<T, U>`。
    fn format_type_path(&mut self, p: &Path) {
        for (i, seg) in p.segments.iter().enumerate() {
            if i > 0 {
                self.out.push_str("::");
            }
            self.out.push_str(&seg.ident.name);
            if !seg.generics.is_empty() {
                self.out.push('<');
                for (j, g) in seg.generics.iter().enumerate() {
                    if j > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_type(g);
                }
                self.out.push('>');
            }
        }
    }

    /// 表达式上下文中的路径：泛型参数使用 turbofish 语法 `名称::<T>`。
    fn format_expr_path(&mut self, p: &Path) {
        for (i, seg) in p.segments.iter().enumerate() {
            if i > 0 {
                self.out.push_str("::");
            }
            self.out.push_str(&seg.ident.name);
            if !seg.generics.is_empty() {
                self.out.push_str("::<");
                for (j, g) in seg.generics.iter().enumerate() {
                    if j > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_type(g);
                }
                self.out.push('>');
            }
        }
    }

    /// 模式上下文中的路径：仅由 `::` 连接的名称组成。
    fn format_pattern_path(&mut self, p: &Path) {
        for (i, seg) in p.segments.iter().enumerate() {
            if i > 0 {
                self.out.push_str("::");
            }
            self.out.push_str(&seg.ident.name);
        }
    }

    // ── 模式 ────────────────────────────────────────────────────────

    fn format_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Wildcard => self.out.push('_'),
            PatternKind::Ident {
                is_mut,
                is_ref,
                name,
            } => {
                if *is_ref {
                    self.out.push_str("引用 ");
                }
                if *is_mut {
                    self.out.push_str("可变 ");
                }
                self.out.push_str(&name.name);
            }
            PatternKind::IntLit(v) => self.out.push_str(&v.to_string()),
            PatternKind::BoolLit(b) => self.out.push_str(if *b { "真" } else { "假" }),
            PatternKind::CharLit(c) => self.out.push_str(&escape_char(*c)),
            PatternKind::StringLit(s) => self.out.push_str(&escape_string(s)),
            PatternKind::Tuple(ps) => {
                if ps.is_empty() {
                    self.out.push_str("()");
                } else if ps.len() == 1 {
                    self.out.push('(');
                    self.format_pattern(&ps[0]);
                    self.out.push_str(",)");
                } else {
                    self.out.push('(');
                    for (i, p) in ps.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.format_pattern(p);
                    }
                    self.out.push(')');
                }
            }
            PatternKind::Variant { path, fields } => {
                self.format_pattern_path(path);
                if !fields.is_empty() {
                    self.out.push('(');
                    for (i, p) in fields.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.format_pattern(p);
                    }
                    self.out.push(')');
                }
            }
            PatternKind::Struct { path, fields, rest } => {
                self.format_pattern_path(path);
                if fields.is_empty() && !*rest {
                    self.out.push_str(" {}");
                } else {
                    self.out.push_str(" { ");
                    let mut first = true;
                    for (field_name, sub) in fields {
                        if !first {
                            self.out.push_str(", ");
                        }
                        first = false;
                        let shorthand = match &sub.kind {
                            PatternKind::Ident {
                                is_ref,
                                is_mut,
                                name,
                            } if name.name == field_name.name => {
                                Some((*is_ref, *is_mut))
                            }
                            _ => None,
                        };
                        if let Some((is_ref, is_mut)) = shorthand {
                            if is_ref {
                                self.out.push_str("引用 ");
                            }
                            if is_mut {
                                self.out.push_str("可变 ");
                            }
                            self.out.push_str(&field_name.name);
                        } else {
                            self.out.push_str(&field_name.name);
                            self.out.push_str(": ");
                            self.format_pattern(sub);
                        }
                    }
                    if *rest {
                        if !first {
                            self.out.push_str(", ");
                        }
                        self.out.push_str("..");
                    }
                    self.out.push_str(" }");
                }
            }
            PatternKind::Or(ps) => {
                for (i, p) in ps.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(" | ");
                    }
                    if matches!(p.kind, PatternKind::Or(_)) {
                        self.out.push('(');
                        self.format_pattern(p);
                        self.out.push(')');
                    } else {
                        self.format_pattern(p);
                    }
                }
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                self.format_pattern(start);
                if *inclusive {
                    self.out.push_str("..=");
                } else {
                    self.out.push_str("..");
                }
                self.format_pattern(end);
            }
        }
    }

    // ── 语句与代码块 ────────────────────────────────────────────────

    fn format_block(&mut self, block: &Block) {
        if block.stmts.is_empty() && block.tail.is_none() {
            self.out.push_str("{}");
            return;
        }
        let base = self.indent;
        self.out.push('{');
        self.newline();
        self.indent = base + 1;
        for stmt in &block.stmts {
            self.write_indent();
            self.format_stmt(stmt);
            self.newline();
        }
        if let Some(tail) = &block.tail {
            self.write_indent();
            self.format_expr(tail, PREC_LOWEST, false);
            self.newline();
        }
        self.indent = base;
        self.write_indent();
        self.out.push('}');
    }

    fn format_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                pattern,
                is_mut,
                ty,
                init,
            } => {
                self.out.push_str("让 ");
                if *is_mut {
                    self.out.push_str("可变 ");
                }
                self.format_pattern(pattern);
                if let Some(ty) = ty {
                    self.out.push_str(": ");
                    self.format_type(ty);
                }
                if let Some(init) = init {
                    self.out.push_str(" = ");
                    self.format_expr(init, PREC_LOWEST, false);
                }
                self.out.push(';');
            }
            StmtKind::Expr { expr, has_semi } => {
                self.format_expr(expr, PREC_LOWEST, false);
                if *has_semi || !is_block_like(expr) {
                    self.out.push(';');
                }
            }
            StmtKind::Item(item) => self.format_item(item),
        }
    }

    // ── 表达式 ──────────────────────────────────────────────────────

    /// 格式化表达式；当 `min_prec` 高于该表达式的结合强度，或 `no_struct` 下出现歧义
    /// 结构体字面量时，自动添加圆括号。
    fn format_expr(&mut self, expr: &Expr, min_prec: u8, no_struct: bool) {
        let prec = expr_prec(&expr.kind);
        let needs_parens = prec < min_prec
            || (no_struct && matches!(expr.kind, ExprKind::StructLit { .. }));
        if needs_parens {
            self.out.push('(');
            self.format_expr_inner(expr, false);
            self.out.push(')');
        } else {
            self.format_expr_inner(expr, no_struct);
        }
    }

    fn format_expr_inner(&mut self, expr: &Expr, no_struct: bool) {
        match &expr.kind {
            ExprKind::IntLit(v) => self.out.push_str(&v.to_string()),
            ExprKind::FloatLit(v) => self.out.push_str(&format_float(*v)),
            ExprKind::BoolLit(b) => self.out.push_str(if *b { "真" } else { "假" }),
            ExprKind::CharLit(c) => self.out.push_str(&escape_char(*c)),
            ExprKind::StringLit(s) => self.out.push_str(&escape_string(s)),
            ExprKind::Unit => self.out.push_str("()"),
            ExprKind::Path(p) => self.format_expr_path(p),
            ExprKind::SelfVal => self.out.push_str("自身"),

            ExprKind::Unary { op, expr } => match op {
                UnaryOp::Neg => {
                    self.out.push('-');
                    if matches!(
                        expr.kind,
                        ExprKind::Unary {
                            op: UnaryOp::Neg,
                            ..
                        }
                    ) {
                        // 避免 `--x` 造成视觉歧义，嵌套负号统一加括号。
                        self.out.push('(');
                        self.format_expr_inner(expr, false);
                        self.out.push(')');
                    } else {
                        self.format_expr(expr, PREC_UNARY, no_struct);
                    }
                }
                UnaryOp::Not => {
                    self.out.push('!');
                    self.format_expr(expr, PREC_UNARY, no_struct);
                }
            },
            ExprKind::Binary { op, left, right } => {
                let prec = binop_prec(*op);
                self.format_expr(left, prec, no_struct);
                self.out.push(' ');
                self.out.push_str(binop_symbol(*op));
                self.out.push(' ');
                self.format_expr(right, prec + 1, no_struct);
            }
            ExprKind::Assign { op, target, value } => {
                self.format_expr(target, PREC_ASSIGN + 1, no_struct);
                self.out.push(' ');
                self.out.push_str(assign_symbol(*op));
                self.out.push(' ');
                self.format_expr(value, PREC_ASSIGN, no_struct);
            }
            ExprKind::Cast { expr, ty } => {
                self.format_expr(expr, PREC_CAST, no_struct);
                self.out.push_str(" 作为 ");
                self.format_type(ty);
            }
            ExprKind::Ref { is_mut, expr } => {
                self.out.push('&');
                if *is_mut {
                    self.out.push_str("可变 ");
                } else if matches!(
                    expr.kind,
                    ExprKind::Ref { .. } | ExprKind::Unary { .. } | ExprKind::Deref(_)
                ) && expr_prec(&expr.kind) >= PREC_UNARY
                {
                    // 避免 `&&` 被词法分析为逻辑与；对嵌套引用/前缀一元运算加空格以保持清晰。
                    self.out.push(' ');
                }
                self.format_expr(expr, PREC_UNARY, no_struct);
            }
            ExprKind::Deref(inner) => {
                self.out.push('*');
                self.format_expr(inner, PREC_UNARY, no_struct);
            }

            ExprKind::Call { callee, args } => {
                self.format_expr(callee, PREC_POSTFIX, no_struct);
                self.out.push('(');
                self.format_expr_list(args);
                self.out.push(')');
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => {
                self.format_expr(receiver, PREC_POSTFIX, no_struct);
                self.out.push('.');
                self.out.push_str(&method.name);
                self.out.push('(');
                self.format_expr_list(args);
                self.out.push(')');
            }
            ExprKind::Field { receiver, field } => {
                self.format_expr(receiver, PREC_POSTFIX, no_struct);
                self.out.push('.');
                self.out.push_str(&field.name);
            }
            ExprKind::TupleIndex { receiver, index } => {
                self.format_expr(receiver, PREC_POSTFIX, no_struct);
                self.out.push('.');
                self.out.push_str(&index.to_string());
            }
            ExprKind::Index { receiver, index } => {
                self.format_expr(receiver, PREC_POSTFIX, no_struct);
                self.out.push('[');
                self.format_expr(index, PREC_LOWEST, false);
                self.out.push(']');
            }

            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    self.out.push_str("()");
                } else if elems.len() == 1 {
                    self.out.push('(');
                    self.format_expr(&elems[0], PREC_LOWEST, false);
                    self.out.push_str(",)");
                } else {
                    self.out.push('(');
                    self.format_expr_list(elems);
                    self.out.push(')');
                }
            }
            ExprKind::Array(elems) => {
                self.out.push('[');
                self.format_expr_list(elems);
                self.out.push(']');
            }
            ExprKind::ArrayRepeat { value, count } => {
                self.out.push('[');
                self.format_expr(value, PREC_LOWEST, false);
                self.out.push_str("; ");
                self.format_expr(count, PREC_LOWEST, false);
                self.out.push(']');
            }
            ExprKind::StructLit { path, fields } => {
                self.format_expr_path(path);
                if fields.is_empty() {
                    self.out.push_str(" {}");
                } else {
                    self.out.push_str(" { ");
                    for (i, field) in fields.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        let shorthand = matches!(
                            &field.value.kind,
                            ExprKind::Path(p)
                                if p.segments.len() == 1
                                    && p.segments[0].generics.is_empty()
                                    && p.segments[0].ident.name == field.name.name
                        );
                        if shorthand {
                            self.out.push_str(&field.name.name);
                        } else {
                            self.out.push_str(&field.name.name);
                            self.out.push_str(": ");
                            self.format_expr(&field.value, PREC_LOWEST, false);
                        }
                    }
                    self.out.push_str(" }");
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                if let Some(start) = start {
                    self.format_expr(start, PREC_RANGE, no_struct);
                }
                if *inclusive {
                    self.out.push_str("..=");
                } else {
                    self.out.push_str("..");
                }
                if let Some(end) = end {
                    self.format_expr(end, PREC_RANGE + 1, no_struct);
                }
            }

            ExprKind::Block(block) => self.format_block(block),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.out.push_str("如果 ");
                self.format_expr(cond, PREC_LOWEST, true);
                self.out.push(' ');
                self.format_block(then_block);
                if let Some(else_expr) = else_branch {
                    self.out.push_str(" 否则 ");
                    self.format_expr(else_expr, PREC_LOWEST, false);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.out.push_str("匹配 ");
                self.format_expr(scrutinee, PREC_LOWEST, true);
                if arms.is_empty() {
                    self.out.push_str(" {}");
                    return;
                }
                self.out.push_str(" {");
                self.newline();
                let base = self.indent;
                self.indent = base + 1;
                for arm in arms {
                    self.write_indent();
                    self.format_match_arm(arm);
                    self.newline();
                }
                self.indent = base;
                self.write_indent();
                self.out.push('}');
            }
            ExprKind::Loop { body } => {
                self.out.push_str("循环 ");
                self.format_block(body);
            }
            ExprKind::While { cond, body } => {
                self.out.push_str("当 ");
                self.format_expr(cond, PREC_LOWEST, true);
                self.out.push(' ');
                self.format_block(body);
            }
            ExprKind::For {
                pattern,
                iter,
                body,
            } => {
                self.out.push_str("对于 ");
                self.format_pattern(pattern);
                self.out.push_str(" 在 ");
                self.format_expr(iter, PREC_LOWEST, true);
                self.out.push(' ');
                self.format_block(body);
            }
            ExprKind::Return(val) => {
                self.out.push_str("返回");
                if let Some(v) = val {
                    self.out.push(' ');
                    self.format_expr(v, PREC_LOWEST, no_struct);
                }
            }
            ExprKind::Break(val) => {
                self.out.push_str("跳出");
                if let Some(v) = val {
                    self.out.push(' ');
                    self.format_expr(v, PREC_LOWEST, no_struct);
                }
            }
            ExprKind::Continue => self.out.push_str("继续"),

            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => {
                if *is_move {
                    self.out.push_str("移动 ");
                }
                if params.is_empty() {
                    self.out.push_str("||");
                } else {
                    self.out.push('|');
                    for (i, (name, ty)) in params.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.out.push_str(&name.name);
                        if let Some(ty) = ty {
                            self.out.push_str(": ");
                            self.format_type(ty);
                        }
                    }
                    self.out.push('|');
                }
                if let Some(ret) = ret_ty {
                    self.out.push_str(" -> ");
                    self.format_type(ret);
                }
                self.out.push(' ');
                self.format_expr(body, PREC_LOWEST, false);
            }
            ExprKind::MacroCall { name, args } => {
                if name.name == "向量" {
                    self.out.push_str("向量![");
                    self.format_expr_list(args);
                    self.out.push(']');
                } else {
                    self.out.push_str(&name.name);
                    self.out.push_str("!(");
                    self.format_expr_list(args);
                    self.out.push(')');
                }
            }
            ExprKind::Try(inner) => {
                self.format_expr(inner, PREC_POSTFIX, no_struct);
                self.out.push('?');
            }
            ExprKind::Await(inner) => {
                self.out.push_str("等待 ");
                self.format_expr(inner, PREC_UNARY, no_struct);
            }
            ExprKind::Unsafe(block) => {
                self.out.push_str("不安全 ");
                self.format_block(block);
            }
        }
    }

    fn format_expr_list(&mut self, exprs: &[Expr]) {
        for (i, e) in exprs.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.format_expr(e, PREC_LOWEST, false);
        }
    }

    fn format_match_arm(&mut self, arm: &MatchArm) {
        self.format_pattern(&arm.pattern);
        if let Some(guard) = &arm.guard {
            self.out.push_str(" 如果 ");
            self.format_expr(guard, PREC_LOWEST, true);
        }
        self.out.push_str(" => ");
        let block_like = is_block_like(&arm.body);
        self.format_expr(&arm.body, PREC_LOWEST, false);
        if !block_like {
            self.out.push(',');
        }
    }
}

/// 表达式是否属于「块状表达式」（作为语句时可省略分号）。
fn is_block_like(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Block(_)
            | ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Loop { .. }
            | ExprKind::While { .. }
            | ExprKind::For { .. }
            | ExprKind::Unsafe(_)
    )
}

fn expr_prec(kind: &ExprKind) -> u8 {
    match kind {
        // 闭包与 `返回`/`跳出`/`继续` 会尽可能吞掉后续表达式，嵌套时必须加括号。
        ExprKind::Closure { .. }
        | ExprKind::Return(_)
        | ExprKind::Break(_)
        | ExprKind::Continue => PREC_LOWEST,
        ExprKind::Assign { .. } => PREC_ASSIGN,
        ExprKind::Range { .. } => PREC_RANGE,
        ExprKind::Binary { op, .. } => binop_prec(*op),
        ExprKind::Cast { .. } => PREC_CAST,
        ExprKind::Unary { .. }
        | ExprKind::Ref { .. }
        | ExprKind::Deref(_)
        | ExprKind::Await(_) => PREC_UNARY,
        ExprKind::Call { .. }
        | ExprKind::MethodCall { .. }
        | ExprKind::Field { .. }
        | ExprKind::TupleIndex { .. }
        | ExprKind::Index { .. }
        | ExprKind::Try(_) => PREC_POSTFIX,
        _ => PREC_ATOM,
    }
}

fn binop_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Or => PREC_OR,
        BinOp::And => PREC_AND,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => PREC_CMP,
        BinOp::BitOr => PREC_BITOR,
        BinOp::BitXor => PREC_BITXOR,
        BinOp::BitAnd => PREC_BITAND,
        BinOp::Shl | BinOp::Shr => PREC_SHIFT,
        BinOp::Add | BinOp::Sub => PREC_ADD,
        BinOp::Mul | BinOp::Div | BinOp::Rem => PREC_MUL,
    }
}

fn binop_symbol(op: BinOp) -> &'static str {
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

fn assign_symbol(op: Option<BinOp>) -> &'static str {
    match op {
        None => "=",
        Some(BinOp::Add) => "+=",
        Some(BinOp::Sub) => "-=",
        Some(BinOp::Mul) => "*=",
        Some(BinOp::Div) => "/=",
        Some(BinOp::Rem) => "%=",
        Some(BinOp::BitAnd) => "&=",
        Some(BinOp::BitOr) => "|=",
        Some(BinOp::BitXor) => "^=",
        Some(BinOp::Shl) => "<<=",
        Some(BinOp::Shr) => ">>=",
        Some(_) => "=",
    }
}

fn format_float(v: f64) -> String {
    if v.is_nan() {
        return "0.0".to_string();
    }
    if v.is_infinite() {
        return if v > 0.0 {
            "1e999".to_string()
        } else {
            "-1e999".to_string()
        };
    }
    let mut s = format!("{:?}", v);
    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
        s.push_str(".0");
    }
    s
}

fn escape_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:X}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn escape_char(c: char) -> String {
    let mut out = String::with_capacity(4);
    out.push('\'');
    match c {
        '\\' => out.push_str("\\\\"),
        '\'' => out.push_str("\\'"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        '\0' => out.push_str("\\0"),
        c if c.is_control() => out.push_str(&format!("\\u{{{:X}}}", c as u32)),
        c => out.push(c),
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> Program {
        let (program, diags) = xiuyu_parser::parse_source(FileId(0), src);
        assert!(diags.is_empty(), "解析失败: {:?}", diags);
        program
    }

    /// 解析 -> 格式化 -> 再解析 -> 再格式化，验证语法无损且幂等。
    fn assert_roundtrip(src: &str) -> String {
        let p1 = parse_ok(src);
        let f1 = format_program(&p1);
        let p2 = parse_ok(&f1);
        let f2 = format_program(&p2);
        assert_eq!(f1, f2, "格式化结果不幂等:\n--- 第一次 ---\n{f1}\n--- 第二次 ---\n{f2}");
        f1
    }

    #[test]
    fn formats_empty_program() {
        assert_eq!(format_program(&parse_ok("")), "");
        assert_eq!(format_program(&parse_ok("// 只有注释\n")), "");
        assert_eq!(format_source("").unwrap(), "");
    }

    #[test]
    fn formats_simple_function_with_four_space_indent() {
        let src = "函数 主( ){\n让 甲=1;打印行!(\"你好，{}！\",甲) ;\n}\n";
        let out = assert_roundtrip(src);
        let expected = "函数 主() {\n    让 甲 = 1;\n    打印行!(\"你好，{}！\", 甲);\n}\n";
        assert_eq!(out, expected);
        assert!(out.contains("    让 甲 = 1;"));
    }

    #[test]
    fn formats_all_item_kinds() {
        let src = r#"
公开 结构 点<T: 显示 + 克隆> {
    公开 x: T,
    y: 整64,
}

公开 枚举 形状 {
    圆(浮64),
    矩形 { 公开 宽: 浮64, 高: 浮64 },
    点,
}

公开 特质 显示 {
    函数 显示(&自身) -> 字串;
    函数 默认(&自身) {
        返回 "默认";
    }
}

实现 显示 为 点<整64> {
    函数 显示(&自身) -> 字串 {
        "点"
    }
}

公开 类型 坐标 = 点<整64>;

公开 常量 原点: 点<整64> = 点 { x: 0, y: 0 };
静态 可变 计数: 整数 = 0;

模块 工具 {
    公开 使用 标准::打印;
    使用 数学::* 作为 数学;
    函数 辅助() {}
}

使用 甲::乙 作为 丙;
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("公开 结构 点<T: 显示 + 克隆> {\n    公开 x: T,\n    y: 整64,\n}"));
        assert!(out.contains("公开 枚举 形状 {"));
        assert!(out.contains("    矩形 { 公开 宽: 浮64, 高: 浮64 },"));
        assert!(out.contains("公开 特质 显示 {\n    函数 显示(&自身) -> 字串;\n"));
        assert!(out.contains("实现 显示 为 点<整64> {"));
        assert!(out.contains("公开 类型 坐标 = 点<整64>;"));
        assert!(out.contains("公开 常量 原点: 点<整64> = 点 { x: 0, y: 0 };"));
        assert!(out.contains("静态 可变 计数: 整数 = 0;"));
        assert!(out.contains("    公开 使用 标准::打印;"));
        assert!(out.contains("    使用 数学::* 作为 数学;"));
        assert!(out.contains("使用 甲::乙 作为 丙;"));
    }

    #[test]
    fn preserves_expression_precedence_with_parens() {
        let src = r#"
函数 主() {
    让 a = (1 + 2) * 3;
    让 b = 1 - (2 - 3);
    让 c = -(a 作为 整数);
    让 d = (a + b).方法();
    让 e = (a || b) && 真;
    让 f = (1..=10).长度();
    让 g = & &a;
    让 h = -(-a);
    让 i = 1 - (2 + 3) * 4;
    让 j = (a = b) ;
    让 k = x?.字段.0;
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("让 a = (1 + 2) * 3;"));
        assert!(out.contains("让 b = 1 - (2 - 3);"));
        assert!(out.contains("让 c = -(a 作为 整数);"));
        assert!(out.contains("让 d = (a + b).方法();"));
        assert!(out.contains("让 e = (a || b) && 真;"));
        assert!(out.contains("让 f = (1..=10).长度();"));
        assert!(out.contains("让 g = & &a;"));
        assert!(out.contains("让 h = -(-a);"));
        assert!(out.contains("让 i = 1 - (2 + 3) * 4;"));
        assert!(out.contains("让 k = x?.字段.0;"));
    }

    #[test]
    fn formats_control_flow_and_patterns() {
        let src = r#"
函数 分类(值: 整数) -> 字串 {
    如果 值 < 0 {
        返回 "负数";
    } 否则 如果 值 == 0 {
        返回 "零";
    } 否则 {
        返回 "正数";
    };
    匹配 值 {
        -10..=0 | 100 => "范围",
        1 | 2 | 3 如果 值 > 0 => "小数",
        选项::有(x) => "有",
        无 => "无",
        _ => "其他",
    };
    让 可变 合计 = 0;
    对于 i 在 0..10 {
        如果 i % 2 == 0 {
            继续;
        }
        合计 += i;
    };
    当 合计 > 0 {
        合计 -= 1;
        如果 合计 == 2 {
            跳出;
        }
    };
    循环 {
        跳出 1;
    };
    合计
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("如果 值 < 0 {"));
        assert!(out.contains("} 否则 如果 值 == 0 {"));
        assert!(out.contains("} 否则 {"));
        assert!(out.contains("        -10..=0 | 100 => \"范围\","));
        assert!(out.contains("        1 | 2 | 3 如果 值 > 0 => \"小数\","));
        assert!(out.contains("        选项::有(x) => \"有\","));
        assert!(out.contains("        无 => \"无\","));
        assert!(out.contains("    对于 i 在 0..10 {"));
        assert!(out.contains("    当 合计 > 0 {"));
        assert!(out.contains("    循环 {"));
    }

    #[test]
    fn formats_closures_struct_literals_macros_and_literals() {
        let src = r#"
函数 主() {
    让 点对象 = 点 { x: 1, y };
    让 加一 = |x: 整64| x + 1;
    让 常量闭包 = 移动 || 42;
    让 元组 = (1,);
    让 大元组 = (1, 2, 3);
    让 数组 = [1, 2, 3];
    让 重复 = [0; 4];
    让 列表 = 向量![1, 2, 3];
    让 文本 = 格式化!("值={}", 0x10 + 0b10 + 0o7);
    让 字符 = '\n';
    让 转义 = "甲\n\"乙\"\\";
    让 浮点 = 1.5 + 2.0e3;
    让 范围 = ..=10;
    让 全范围 = ..;
    断言!(真);
    断言相等!(1, 1);
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("让 点对象 = 点 { x: 1, y };"));
        assert!(out.contains("让 加一 = |x: 整64| x + 1;"));
        assert!(out.contains("让 常量闭包 = 移动 || 42;"));
        assert!(out.contains("让 元组 = (1,);"));
        assert!(out.contains("让 大元组 = (1, 2, 3);"));
        assert!(out.contains("让 数组 = [1, 2, 3];"));
        assert!(out.contains("让 重复 = [0; 4];"));
        assert!(out.contains("让 列表 = 向量![1, 2, 3];"));
        assert!(out.contains("让 范围 = ..=10;"));
        assert!(out.contains("让 全范围 = ..;"));
        assert!(out.contains("    断言!(真);"));
        assert!(out.contains("    断言相等!(1, 1);"));
    }

    #[test]
    fn formats_all_type_forms() {
        let src = r#"
函数 类型测试<'甲, T: 显示, U>(
    可变 a: &'甲 可变 [整32; 4],
    b: [整64],
    c: 函数(整64, 字串) -> 布尔,
    d: (整64, 字串),
    e: 向量<选项<整数>>,
    f: & &整数,
    g: 本型,
    可变 h: (整数,),
) -> 空 {
    ()
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("函数 类型测试<'甲, T: 显示, U>("), "输出:\n{out}");
        assert!(out.contains("    可变 a: &'甲 可变 [整32; 4],"), "输出:\n{out}");
        assert!(out.contains("    b: [整64],"));
        assert!(out.contains("    c: 函数(整64, 字串) -> 布尔,"));
        assert!(out.contains("    d: (整64, 字串),"));
        assert!(out.contains("    e: 向量<选项<整数>>,"));
        assert!(out.contains("    f: & &整数,"));
        assert!(out.contains("    g: 本型,"));
        assert!(out.contains("    可变 h: (整数,),"));
        assert!(out.contains(") -> () {"));
    }

    #[test]
    fn parents_struct_literal_in_condition_context() {
        let src = r#"
函数 主() {
    如果 (点 { x: 1 }).x == 1 {
        打印行!("命中");
    }
    匹配 (点 { x: 1 }).x {
        1 => (),
        _ => (),
    }
    当 (点 { x: 1 }).x == 1 {
        跳出;
    }
    对于 i 在 (0..点 { x: 3 }.x) {
        打印行!("{}", i);
    }
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("如果 (点 { x: 1 }).x == 1 {"));
        assert!(out.contains("匹配 (点 { x: 1 }).x {"));
        assert!(out.contains("当 (点 { x: 1 }).x == 1 {"));
        assert!(out.contains("对于 i 在 0..(点 { x: 3 }).x {"));
    }

    #[test]
    fn formats_realistic_chinese_program_and_roundtrips() {
        let src = r#"
// 问候程序
结构 问候 {
    公开 对象: 字串,
    公开 次数: 整数,
}

实现 问候 {
    函数 新建(对象: 字串, 次数: 整数) -> 问候 {
        问候 { 对象, 次数 }
    }

    函数 致意(&自身) {
        让 可变 i = 0;
        当 i < 自身.次数 {
            打印行!("你好，{}！({}/{})", 自身.对象, i + 1, 自身.次数);
            i = i + 1;
        }
    }
}

函数 主() {
    让 问候对象 = 问候::新建("世界", 2);
    问候对象.致意();
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.starts_with("结构 问候 {\n    公开 对象: 字串,\n    公开 次数: 整数,\n}\n"));
        assert!(out.contains("实现 问候 {\n    函数 新建(对象: 字串, 次数: 整数) -> 问候 {"));
        assert!(out.contains("        问候 { 对象, 次数 }"));
        assert!(out.contains("            打印行!(\"你好，{}！({}/{})\", 自身.对象, i + 1, 自身.次数);"));
        assert!(out.contains("    让 问候对象 = 问候::新建(\"世界\", 2);"));
        // 再次以解析结果格式化应完全一致
        let p2 = parse_ok(&out);
        assert_eq!(format_program(&p2), out);
    }

    #[test]
    fn normalizes_fullwidth_punctuation_to_halfwidth() {
        // 支持规范中列出的全角标点：`（）｛｝；，：！？“”` 等。
        let ok = "函数 主（）｛\n让 甲：整数 = 1；\n打印行！（“你好，世界！”）；\n｝";
        let out = assert_roundtrip(ok);
        assert_eq!(
            out,
            "函数 主() {\n    让 甲: 整数 = 1;\n    打印行!(\"你好，世界！\");\n}\n"
        );
    }

    #[test]
    fn format_source_reports_syntax_errors_in_chinese() {
        let err = format_source("函数 主( {").unwrap_err();
        assert!(err.contains("格式化失败"));
        assert!(err.contains("语法错误"));
        let diags = format_source_with_diagnostics(FileId(0), "函数 主( {").unwrap_err();
        assert!(!diags.is_empty());
        assert!(diags.iter().all(|d| d.code.is_some()));
    }

    #[test]
    fn formats_advanced_patterns_and_expressions_roundtrip() {
        let src = r#"
函数 高级(参数: 点) -> 整数 {
    让 点 { x, y: 可变 乙, .. } = 参数;
    让 (甲, 乙2) = (1, 2);
    让 引用 可变 视图 = &可变 参数;
    让 闭包 = 移动 |值: 整64| -> 整64 {
        值 * 2
    };
    让 结果 = 不安全 {
        闭包(甲) + 乙2
    };
    让 异步值 = 等待 异步函数();
    让 尝试值 = 可能失败(1)?;
    让 向量值 = 向量!(1, 2, 3);
    让 下标 = 向量值[0] + 向量值.长度();
    让 元组 = (下标, 结果).0;
    让 重复 = [真; 3];
    让 区间1 = ..;
    让 区间2 = 甲..;
    让 区间3 = ..=10;
    让 区间4 = 0..=甲;
    让 转换 = (甲 作为 整64) 作为 整32;
    让 复合 = {
        让 可变 数 = 甲;
        数 += 1;
        数 -= 2;
        数 *= 3;
        数 /= 4;
        数 %= 5;
        数
    };
    匹配 参数 {
        点 { x: 0, .. } => 返回 0,
        点 { x: 1..=9, y } 如果 y > 0 => 返回 1,
        点 { x: -10 | 10, .. } => 返回 2,
        _ => (),
    };
    循环 {
        如果 真 {
            跳出 1;
        }
    };
    当 假 {
        继续;
    };
    对于 (键, 值) 在 映射 {
        打印行!("{}={}", 键, 值);
    };
    结果
}

函数 异步函数() -> 整数 {
    1
}

函数 可能失败(n: 整64) -> 结果<整64, 字串> {
    成功(n)
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("    让 点 { x, y: 可变 乙, .. } = 参数;"));
        assert!(out.contains("    让 (甲, 乙2) = (1, 2);"));
        assert!(out.contains("    让 引用 可变 视图 = &可变 参数;"));
        assert!(out.contains("    让 闭包 = 移动 |值: 整64| -> 整64 {"));
        assert!(out.contains("    让 结果 = 不安全 {"));
        assert!(out.contains("    让 异步值 = 等待 异步函数();"));
        assert!(out.contains("    让 尝试值 = 可能失败(1)?;"));
        assert!(out.contains("    让 向量值 = 向量![1, 2, 3];"));
        assert!(out.contains("    让 区间4 = 0..=甲;"));
        assert!(out.contains("    让 转换 = 甲 作为 整64 作为 整32;"));
        assert!(out.contains("        点 { x: 1..=9, y } 如果 y > 0 => 返回 1,"));
        assert!(out.contains("        点 { x: -10 | 10, .. } => 返回 2,"));
        assert!(out.contains("        跳出 1;"));
        assert!(out.contains("    对于 (键, 值) 在 映射 {"));
    }

    #[test]
    fn formats_nested_blocks_items_stmt_and_tail() {
        let src = r#"
函数 主() {
    函数 局部(甲: 整64) -> 整64 {
        甲 + 1
    }
    让 可变 值: 整64;
    值 = 局部(1);
    如果 值 == 2 {
        打印行!("{}", 值);
    }
    返回值测试()
}

函数 返回值测试() -> 整64 {
    {
        让 临时 = 1;
        42
    }
}
"#;
        let out = assert_roundtrip(src);
        assert!(out.contains("    函数 局部(甲: 整64) -> 整64 {\n        甲 + 1\n    }"));
        assert!(out.contains("    让 可变 值: 整64;"));
        assert!(out.contains("    如果 值 == 2 {"));
        assert!(out.contains("    返回值测试()"));
    }
}

