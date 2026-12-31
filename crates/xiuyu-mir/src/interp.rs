//! 锈语 (Xiuyu) MIR 解释器：直接对 AST/MIR 模块执行，支持完整语言特性。

use crate::{MirModule, MirValue};
use std::collections::HashMap;
use std::io::Write;
use xiuyu_ast::*;

#[derive(Debug, Clone)]
pub struct ExecResult {
    pub value: MirValue,
    pub stdout: String,
    pub exit_code: i32,
}

pub fn interpret(module: &MirModule) -> Result<ExecResult, String> {
    interpret_with_output(module, false)
}

pub fn interpret_with_output(module: &MirModule, print_live: bool) -> Result<ExecResult, String> {
    interpret_with_args(module, print_live, std::env::args().collect())
}

pub(crate) fn interpret_with_args(
    module: &MirModule,
    print_live: bool,
    args: Vec<String>,
) -> Result<ExecResult, String> {
    let mut interp = Interp::new(module, print_live, args);
    match interp.run() {
        Ok((value, exit_code)) => Ok(ExecResult {
            value,
            stdout: std::mem::take(&mut interp.stdout),
            exit_code,
        }),
        Err(msg) => Err(msg),
    }
}

#[derive(Debug, Clone)]
enum Signal {
    Return(MirValue),
    Break(MirValue),
    Continue,
    Exit(i64),
    Error(String),
}

type R<T> = Result<T, Signal>;

fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(Signal::Error(msg.into()))
}

fn expect_nargs(name: &str, got: usize, expected: usize) -> R<()> {
    if got != expected {
        return err(format!(
            "函数 `{}` 期望 {} 个参数，但传入了 {} 个",
            name, expected, got
        ));
    }
    Ok(())
}

fn signal_message(sig: Signal) -> String {
    match sig {
        Signal::Error(m) => m,
        Signal::Return(_) => "运行时错误: 在函数外部出现了 `返回`".to_string(),
        Signal::Break(_) => "运行时错误: 在循环外部出现了 `跳出`".to_string(),
        Signal::Continue => "运行时错误: 在循环外部出现了 `继续`".to_string(),
        Signal::Exit(code) => format!("运行时错误: 程序以退出码 {} 结束", code),
    }
}

#[derive(Debug, Clone)]
struct ClosureObj {
    params: Vec<(Ident, Option<TypeExpr>)>,
    ret_ty: Option<TypeExpr>,
    body: Expr,
    captured: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct VariantInfo {
    arity: usize,
    field_names: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
struct Location {
    root: String,
    access: Vec<Access>,
}

#[derive(Debug, Clone)]
enum Access {
    Field(String),
    Tuple(usize),
    Index(usize),
}

struct Interp<'a> {
    print_live: bool,
    stdout: String,
    slots: Vec<MirValue>,
    globals: HashMap<String, String>,
    frames: Vec<Vec<HashMap<String, String>>>,
    functions: HashMap<String, &'a FnItem>,
    methods: HashMap<(String, String), &'a FnItem>,
    enum_variants: HashMap<String, HashMap<String, VariantInfo>>,
    consts: Vec<&'a ConstItem>,
    closures: Vec<ClosureObj>,
    depth: usize,
    args: Vec<String>,
}

impl<'a> Interp<'a> {
    fn new(module: &'a MirModule, print_live: bool, args: Vec<String>) -> Self {
        let mut interp = Interp {
            print_live,
            stdout: String::new(),
            slots: Vec::new(),
            globals: HashMap::new(),
            frames: Vec::new(),
            functions: HashMap::new(),
            methods: HashMap::new(),
            enum_variants: HashMap::new(),
            consts: Vec::new(),
            closures: Vec::new(),
            depth: 0,
            args,
        };
        interp.collect_items(&module.program.items);
        interp
    }

    fn collect_items(&mut self, items: &'a [Item]) {
        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    self.functions.insert(f.name.name.clone(), f);
                }
                ItemKind::Impl(imp) => {
                    let target = type_expr_name(&imp.target_ty);
                    for m in &imp.methods {
                        self.methods
                            .insert((target.clone(), m.name.name.clone()), m);
                    }
                }
                ItemKind::Enum(e) => {
                    let mut map = HashMap::new();
                    for v in &e.variants {
                        let (arity, field_names) = match &v.kind {
                            VariantKind::Unit => (0, None),
                            VariantKind::Tuple(ts) => (ts.len(), None),
                            VariantKind::Struct(fs) => (
                                fs.len(),
                                Some(fs.iter().map(|f| f.name.name.clone()).collect()),
                            ),
                        };
                        map.insert(v.name.name.clone(), VariantInfo { arity, field_names });
                    }
                    self.enum_variants.insert(e.name.name.clone(), map);
                }
                ItemKind::Const(c) => {
                    self.consts.push(c);
                }
                ItemKind::Mod(m) => {
                    if let Some(inner) = &m.items {
                        self.collect_items(inner);
                    }
                }
                _ => {}
            }
        }
    }

    fn run(&mut self) -> Result<(MirValue, i32), String> {
        self.frames.push(vec![HashMap::new()]);
        if let Err(sig) = self.init_globals() {
            self.frames.pop();
            return match sig {
                Signal::Exit(code) => Ok((MirValue::Unit, code as i32)),
                other => Err(format!("初始化全局常量失败: {}", signal_message(other))),
            };
        }
        self.frames.pop();

        let main = match self.functions.get("主").copied() {
            Some(f) => f,
            None => return Err("未找到入口函数 `主`，无法执行程序".to_string()),
        };
        match self.call_fn_item(main, Vec::new()) {
            Ok(v) => Ok((v, 0)),
            Err(Signal::Exit(code)) => Ok((MirValue::Unit, code as i32)),
            Err(sig) => Err(signal_message(sig)),
        }
    }

    fn init_globals(&mut self) -> R<()> {
        let consts = self.consts.clone();
        for c in consts {
            let v = match self.eval_expr(&c.value) {
                Ok(v) => v,
                Err(Signal::Error(m)) => {
                    return err(format!("求值常量 `{}` 失败: {}", c.name.name, m))
                }
                Err(e) => return Err(e),
            };
            let key = self.alloc_slot(v);
            self.globals.insert(c.name.name.clone(), key);
        }
        Ok(())
    }

    // ------------------------- 变量槽与作用域 -------------------------

    fn alloc_slot(&mut self, value: MirValue) -> String {
        let key = format!("#{}", self.slots.len());
        self.slots.push(value);
        key
    }

    fn slot_index(key: &str) -> Option<usize> {
        key.strip_prefix('#').and_then(|s| s.parse::<usize>().ok())
    }

    fn get_slot(&self, key: &str) -> R<MirValue> {
        match Self::slot_index(key).and_then(|i| self.slots.get(i)) {
            Some(v) => Ok(v.clone()),
            None => err(format!("内部错误: 无效的变量槽 `{}`", key)),
        }
    }

    fn set_slot(&mut self, key: &str, value: MirValue) -> R<()> {
        match Self::slot_index(key) {
            Some(i) if i < self.slots.len() => {
                self.slots[i] = value;
                Ok(())
            }
            _ => err(format!("内部错误: 无效的变量槽 `{}`", key)),
        }
    }

    fn lookup_key(&self, name: &str) -> Option<String> {
        if let Some(frame) = self.frames.last() {
            for scope in frame.iter().rev() {
                if let Some(k) = scope.get(name) {
                    return Some(k.clone());
                }
            }
        }
        self.globals.get(name).cloned()
    }

    fn current_scope_mut(&mut self) -> &mut HashMap<String, String> {
        self.frames
            .last_mut()
            .expect("解释器帧栈不应为空")
            .last_mut()
            .expect("解释器作用域栈不应为空")
    }

    fn push_scope(&mut self) {
        if let Some(frame) = self.frames.last_mut() {
            frame.push(HashMap::new());
        }
    }

    fn pop_scope(&mut self) {
        if let Some(frame) = self.frames.last_mut() {
            if frame.len() > 1 {
                frame.pop();
            }
        }
    }

    fn collect_visible_bindings(&self) -> Vec<(String, String)> {
        let mut seen: HashMap<String, bool> = HashMap::new();
        let mut out = Vec::new();
        if let Some(frame) = self.frames.last() {
            for scope in frame.iter().rev() {
                for (name, key) in scope {
                    if !seen.contains_key(name) {
                        seen.insert(name.clone(), true);
                        out.push((name.clone(), key.clone()));
                    }
                }
            }
        }
        out
    }

    // ------------------------- 调用机制 -------------------------

    fn eval_args(&mut self, exprs: &[Expr]) -> R<Vec<MirValue>> {
        let mut args = Vec::with_capacity(exprs.len());
        for e in exprs {
            args.push(self.eval_expr(e)?);
        }
        Ok(args)
    }

    fn bind_params(&mut self, params: &[FnParam], args: Vec<MirValue>, fname: &str) -> R<()> {
        if params.len() != args.len() {
            return err(format!(
                "函数 `{}` 期望 {} 个参数，但传入了 {} 个",
                fname,
                params.len(),
                args.len()
            ));
        }
        for (p, arg) in params.iter().zip(args) {
            match p {
                FnParam::SelfParam { .. } => {
                    let key = self.alloc_slot(arg);
                    self.current_scope_mut().insert("自身".to_string(), key);
                }
                FnParam::Typed { name, ty, .. } => {
                    let final_val = if is_ref_type(ty) {
                        match arg {
                            MirValue::Ref(_) => arg,
                            other => {
                                let key = self.alloc_slot(other);
                                MirValue::Ref(key)
                            }
                        }
                    } else if matches!(arg, MirValue::Ref(_)) {
                        self.resolve_value(&arg)?
                    } else {
                        arg
                    };
                    let key = self.alloc_slot(final_val);
                    self.current_scope_mut().insert(name.name.clone(), key);
                }
            }
        }
        Ok(())
    }

    fn call_fn_item(&mut self, f: &'a FnItem, args: Vec<MirValue>) -> R<MirValue> {
        if self.depth >= 1024 {
            return err("调用栈溢出：递归深度超过上限（1024）");
        }
        self.frames.push(vec![HashMap::new()]);
        self.depth += 1;
        let res = (|| -> R<MirValue> {
            self.bind_params(&f.params, args, &f.name.name)?;
            match &f.body {
                Some(body) => match self.eval_block(body) {
                    Ok(v) => Ok(v),
                    Err(Signal::Return(v)) => Ok(v),
                    Err(e) => Err(e),
                },
                None => Ok(MirValue::Unit),
            }
        })();
        self.depth -= 1;
        self.frames.pop();
        res
    }

    fn call_closure(&mut self, idx: usize, args: Vec<MirValue>) -> R<MirValue> {
        let closure = match self.closures.get(idx) {
            Some(c) => c.clone(),
            None => return err("内部错误: 无效的闭包引用"),
        };
        if closure.params.len() != args.len() {
            return err(format!(
                "闭包期望 {} 个参数，但传入了 {} 个",
                closure.params.len(),
                args.len()
            ));
        }
        if self.depth >= 1024 {
            return err("调用栈溢出：递归深度超过上限（1024）");
        }
        let _ = (&closure.ret_ty, &closure.body);
        self.frames.push(vec![HashMap::new()]);
        self.depth += 1;
        let res = {
            for (name, key) in &closure.captured {
                self.current_scope_mut().insert(name.clone(), key.clone());
            }
            for ((pname, _ty), arg) in closure.params.iter().zip(args) {
                let key = self.alloc_slot(arg);
                self.current_scope_mut().insert(pname.name.clone(), key);
            }
            match self.eval_expr(&closure.body) {
                Ok(v) => Ok(v),
                Err(Signal::Return(v)) => Ok(v),
                Err(e) => Err(e),
            }
        };
        self.depth -= 1;
        self.frames.pop();
        res
    }

    fn make_closure_value(&mut self, obj: ClosureObj) -> MirValue {
        let idx = self.closures.len();
        self.closures.push(obj);
        let mut fields = HashMap::new();
        fields.insert("__id".to_string(), MirValue::Int(idx as i64));
        MirValue::Struct {
            name: "__闭包".to_string(),
            fields,
        }
    }

    fn call_value(&mut self, callee: &MirValue, args: Vec<MirValue>) -> R<MirValue> {
        if let Some(idx) = as_closure_idx(callee) {
            return self.call_closure(idx, args);
        }
        if let MirValue::Enum {
            enum_name, variant, ..
        } = callee
        {
            if enum_name == "__函数" {
                if let Some(f) = self.functions.get(variant.as_str()).copied() {
                    return self.call_fn_item(f, args);
                }
                return err(format!("未找到函数 `{}`", variant));
            }
        }
        err(format!("该值不可调用: {}", callee))
    }

    fn call_method_item(
        &mut self,
        m: &'a FnItem,
        loc: Location,
        recv_val: MirValue,
        args: Vec<MirValue>,
    ) -> R<MirValue> {
        let self_kind = match m.params.first() {
            Some(FnParam::SelfParam { is_ref, .. }) => Some(*is_ref),
            _ => None,
        };
        let mut full_args = Vec::with_capacity(args.len() + 1);
        let mut writeback_key: Option<String> = None;
        match self_kind {
            Some(true) => {
                // &self / &mut self：绑定为指向接收者槽的引用
                if loc.access.is_empty() {
                    full_args.push(MirValue::Ref(loc.root.clone()));
                } else {
                    let key = self.alloc_slot(recv_val);
                    full_args.push(MirValue::Ref(key.clone()));
                    writeback_key = Some(key);
                }
            }
            Some(false) => {
                full_args.push(recv_val);
            }
            None => {}
        }
        full_args.extend(args);
        let res = self.call_fn_item(m, full_args);
        if let Some(key) = writeback_key {
            if res.is_ok() {
                let updated = self.get_slot(&key)?;
                self.write_loc(&loc, updated)?;
            }
        }
        res
    }
}

fn is_ref_type(te: &TypeExpr) -> bool {
    matches!(te.kind, TypeKind::Ref { .. })
}

fn type_expr_name(te: &TypeExpr) -> String {
    match &te.kind {
        TypeKind::Path(p) => p.full_name(),
        _ => String::new(),
    }
}

fn as_closure_idx(v: &MirValue) -> Option<usize> {
    if let MirValue::Struct { name, fields } = v {
        if name == "__闭包" {
            if let Some(MirValue::Int(i)) = fields.get("__id") {
                return Some(*i as usize);
            }
        }
    }
    None
}

fn pattern_const_num(p: &Pattern) -> Option<i64> {
    match &p.kind {
        PatternKind::IntLit(v) => Some(*v as i64),
        PatternKind::CharLit(c) => Some(*c as i64),
        _ => None,
    }
}

impl<'a> Interp<'a> {
    fn eval_block(&mut self, block: &Block) -> R<MirValue> {
        self.push_scope();
        let res = (|| -> R<MirValue> {
            for stmt in &block.stmts {
                self.eval_stmt(stmt)?;
            }
            if let Some(tail) = &block.tail {
                self.eval_expr(tail)
            } else {
                Ok(MirValue::Unit)
            }
        })();
        self.pop_scope();
        res
    }

    fn eval_stmt(&mut self, stmt: &Stmt) -> R<()> {
        match &stmt.kind {
            StmtKind::Let { pattern, init, .. } => {
                let val = match init {
                    Some(e) => self.eval_expr(e)?,
                    None => MirValue::Unit,
                };
                self.bind_pattern(pattern, val)
            }
            StmtKind::Expr { expr, .. } => {
                self.eval_expr(expr)?;
                Ok(())
            }
            StmtKind::Item(_) => Ok(()),
        }
    }

    fn match_pattern(
        &self,
        pat: &Pattern,
        val: &MirValue,
        binds: &mut Vec<(String, MirValue)>,
    ) -> R<bool> {
        match &pat.kind {
            PatternKind::Wildcard => Ok(true),
            PatternKind::Ident { name, .. } => {
                if let MirValue::Enum {
                    variant, fields, ..
                } = val
                {
                    if fields.is_empty() && variant == &name.name {
                        return Ok(true);
                    }
                }
                binds.push((name.name.clone(), val.clone()));
                Ok(true)
            }
            PatternKind::IntLit(n) => {
                if let MirValue::Int(v) = val {
                    Ok(*v == *n as i64)
                } else {
                    Ok(false)
                }
            }
            PatternKind::BoolLit(b) => {
                if let MirValue::Bool(v) = val {
                    Ok(*v == *b)
                } else {
                    Ok(false)
                }
            }
            PatternKind::CharLit(c) => {
                if let MirValue::Char(v) = val {
                    Ok(*v == *c)
                } else {
                    Ok(false)
                }
            }
            PatternKind::StringLit(s) => {
                if let MirValue::Str(v) = val {
                    Ok(v == s)
                } else {
                    Ok(false)
                }
            }
            PatternKind::Tuple(ps) => {
                let MirValue::Tuple(vs) = val else {
                    return Ok(false);
                };
                if ps.len() != vs.len() {
                    return Ok(false);
                }
                for (p, v) in ps.iter().zip(vs.iter()) {
                    if !self.match_pattern(p, v, binds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            PatternKind::Variant { path, fields } => {
                let vname = path.last_name().unwrap_or("");
                let MirValue::Enum {
                    variant,
                    fields: vfs,
                    ..
                } = val
                else {
                    return Ok(false);
                };
                if variant != vname || vfs.len() != fields.len() {
                    return Ok(false);
                }
                for (p, v) in fields.iter().zip(vfs.iter()) {
                    if !self.match_pattern(p, v, binds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            PatternKind::Struct { path, fields, .. } => {
                let pname = path.last_name().unwrap_or("");
                match val {
                    MirValue::Struct { name, fields: map } => {
                        if !pname.is_empty() && pname != name {
                            return Ok(false);
                        }
                        for (fname, sub) in fields {
                            let Some(fv) = map.get(&fname.name) else {
                                return Ok(false);
                            };
                            if !self.match_pattern(sub, fv, binds)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    MirValue::Enum {
                        enum_name,
                        variant,
                        fields: vfs,
                    } => {
                        if pname != variant {
                            return Ok(false);
                        }
                        let names: Vec<String> = self
                            .enum_variants
                            .get(enum_name)
                            .and_then(|vs| vs.get(variant))
                            .and_then(|vi| vi.field_names.clone())
                            .unwrap_or_default();
                        for (fname, sub) in fields {
                            let Some(idx) = names.iter().position(|n| n == &fname.name) else {
                                return Ok(false);
                            };
                            let Some(fv) = vfs.get(idx) else {
                                return Ok(false);
                            };
                            if !self.match_pattern(sub, fv, binds)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            }
            PatternKind::Or(ps) => {
                for p in ps {
                    let saved = binds.len();
                    if self.match_pattern(p, val, binds)? {
                        return Ok(true);
                    }
                    binds.truncate(saved);
                }
                Ok(false)
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let (Some(a), Some(b)) = (pattern_const_num(start), pattern_const_num(end))
                else {
                    return Ok(false);
                };
                let num = match val {
                    MirValue::Int(v) => Some(*v),
                    MirValue::Char(c) => Some(*c as i64),
                    _ => None,
                };
                match num {
                    Some(v) => Ok(v >= a && if *inclusive { v <= b } else { v < b }),
                    None => Ok(false),
                }
            }
        }
    }

    fn bind_pattern(&mut self, pat: &Pattern, value: MirValue) -> R<()> {
        let mut binds = Vec::new();
        if !self.match_pattern(pat, &value, &mut binds)? {
            return err(format!("模式不匹配：无法将值 `{}` 绑定到该模式", value));
        }
        for (name, v) in binds {
            let key = self.alloc_slot(v);
            self.current_scope_mut().insert(name, key);
        }
        Ok(())
    }

    fn truthy(&mut self, expr: &Expr) -> R<bool> {
        let v = self.eval_expr(expr)?;
        let v = self.resolve_value(&v)?;
        match v {
            MirValue::Bool(b) => Ok(b),
            other => err(format!(
                "条件表达式必须是布尔值，实际得到 `{}`（{}）",
                other,
                value_type_desc(&other)
            )),
        }
    }

    fn as_int(&mut self, v: &MirValue) -> R<i64> {
        let rv = self.resolve_value(v)?;
        match rv {
            MirValue::Int(i) => Ok(i),
            other => err(format!(
                "期望整数值，实际得到 `{}`（{}）",
                other,
                value_type_desc(&other)
            )),
        }
    }

    fn resolve_value(&self, v: &MirValue) -> R<MirValue> {
        let mut cur = v.clone();
        let mut guard = 0;
        while let MirValue::Ref(k) = cur {
            guard += 1;
            if guard > 128 {
                return err("引用解引用层级过深（可能存在循环引用）");
            }
            cur = self.get_slot(&k)?;
        }
        Ok(cur)
    }

    fn deref_once(&self, v: &MirValue) -> R<MirValue> {
        match v {
            MirValue::Ref(k) => self.get_slot(k),
            other => err(format!("无法解引用非引用值 `{}`", other)),
        }
    }

    fn write_stdout(&mut self, text: &str) {
        self.stdout.push_str(text);
        if self.print_live {
            print!("{}", text);
            let _ = std::io::stdout().flush();
        }
    }
}

impl<'a> Interp<'a> {
    fn eval_var_value(&mut self, name: &str) -> R<MirValue> {
        let key = match self.lookup_key(name) {
            Some(k) => k,
            None => return err(format!("未定义的变量或常量 `{}`", name)),
        };
        self.get_slot(&key)
    }

    fn eval_path(&mut self, p: &Path) -> R<MirValue> {
        if p.segments.len() == 1 {
            let name = p.segments[0].ident.name.clone();
            if let Some(key) = self.lookup_key(&name) {
                return self.get_slot(&key);
            }
            if self.functions.contains_key(name.as_str()) {
                return Ok(MirValue::Enum {
                    enum_name: "__函数".to_string(),
                    variant: name,
                    fields: Vec::new(),
                });
            }
            if name == "无" {
                return Ok(none_option());
            }
            if let Some((ename, _)) = self.find_unit_variant(&name) {
                return Ok(MirValue::Enum {
                    enum_name: ename,
                    variant: name,
                    fields: Vec::new(),
                });
            }
            return err(format!("未定义的变量、常量或路径 `{}`", name));
        }
        let full = p.full_name();
        let segs: Vec<&str> = p
            .segments
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect();
        if segs.len() == 2 {
            let tyn = segs[0];
            let last = segs[1];
            if tyn == "选项" && last == "无" {
                return Ok(none_option());
            }
            if let Some(vs) = self.enum_variants.get(tyn) {
                if let Some(info) = vs.get(last) {
                    if info.arity == 0 {
                        return Ok(MirValue::Enum {
                            enum_name: tyn.to_string(),
                            variant: last.to_string(),
                            fields: Vec::new(),
                        });
                    }
                    return err(format!(
                        "枚举变体 `{}::{}` 需要 {} 个参数",
                        tyn, last, info.arity
                    ));
                }
            }
            if tyn == "选项" && last == "有" {
                return err("枚举变体 `选项::有` 需要 1 个参数");
            }
            if tyn == "结果" && (last == "成功" || last == "失败") {
                return err(format!("枚举变体 `{}` 需要 1 个参数", full));
            }
        }
        err(format!("未定义的路径 `{}`", full))
    }

    fn find_unit_variant(&self, name: &str) -> Option<(String, usize)> {
        for (ename, vs) in &self.enum_variants {
            if let Some(info) = vs.get(name) {
                if info.arity == 0 {
                    return Some((ename.clone(), 0));
                }
            }
        }
        None
    }

    fn eval_cast(&mut self, inner: &Expr, ty: &TypeExpr) -> R<MirValue> {
        let raw = self.eval_expr(inner)?;
        let v = self.resolve_value(&raw)?;
        let target = match &ty.kind {
            TypeKind::Path(p) => p.last_name().unwrap_or("").to_string(),
            _ => return err("不支持的 `作为` 类型转换目标"),
        };
        let is_int = matches!(
            target.as_str(),
            "整8"
                | "整16"
                | "整32"
                | "整64"
                | "整长"
                | "整数"
                | "无8"
                | "无16"
                | "无32"
                | "无64"
                | "无长"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "usize"
        );
        let is_float = matches!(
            target.as_str(),
            "浮32" | "浮64" | "浮点" | "f32" | "f64"
        );
        if is_int {
            return match v {
                MirValue::Int(i) => Ok(MirValue::Int(i)),
                MirValue::Float(f) => Ok(MirValue::Int(f as i64)),
                MirValue::Bool(b) => Ok(MirValue::Int(if b { 1 } else { 0 })),
                MirValue::Char(c) => Ok(MirValue::Int(c as i64)),
                MirValue::Str(s) => match s.trim().parse::<i64>() {
                    Ok(i) => Ok(MirValue::Int(i)),
                    Err(_) => err(format!("无法将字符串 `{}` 转换为整数", s)),
                },
                other => err(format!("无法将 `{}` 转换为整数", other)),
            };
        }
        if is_float {
            return match v {
                MirValue::Float(f) => Ok(MirValue::Float(f)),
                MirValue::Int(i) => Ok(MirValue::Float(i as f64)),
                MirValue::Str(s) => match s.trim().parse::<f64>() {
                    Ok(f) => Ok(MirValue::Float(f)),
                    Err(_) => err(format!("无法将字符串 `{}` 转换为浮点数", s)),
                },
                other => err(format!("无法将 `{}` 转换为浮点数", other)),
            };
        }
        match target.as_str() {
            "布尔" | "bool" => match v {
                MirValue::Bool(b) => Ok(MirValue::Bool(b)),
                MirValue::Int(i) => Ok(MirValue::Bool(i != 0)),
                MirValue::Float(f) => Ok(MirValue::Bool(f != 0.0)),
                other => err(format!("无法将 `{}` 转换为布尔值", other)),
            },
            "字符" | "char" => match v {
                MirValue::Char(c) => Ok(MirValue::Char(c)),
                MirValue::Int(i) => {
                    let code = i as u32;
                    match char::from_u32(code) {
                        Some(c) => Ok(MirValue::Char(c)),
                        None => err(format!("无效的字符码点: {}", i)),
                    }
                }
                other => err(format!("无法将 `{}` 转换为字符", other)),
            },
            "字串" | "String" | "串片" | "str" => {
                let text = self.value_to_text(&v);
                Ok(MirValue::Str(text))
            }
            _ => Ok(v),
        }
    }

    fn eval_call(&mut self, callee: &Expr, args_exprs: &[Expr]) -> R<MirValue> {
        if let ExprKind::Path(p) = &callee.kind {
            if p.segments.len() == 1 {
                let name = p.segments[0].ident.name.clone();
                if let Some(key) = self.lookup_key(&name) {
                    let v = self.get_slot(&key)?;
                    let args = self.eval_args(args_exprs)?;
                    if as_closure_idx(&v).is_some() || is_fn_ref(&v) {
                        return self.call_value(&v, args);
                    }
                    if let Some(f) = self.functions.get(name.as_str()).copied() {
                        return self.call_fn_item(f, args);
                    }
                    return err(format!("变量 `{}` 不是可调用对象", name));
                }
                if let Some(f) = self.functions.get(name.as_str()).copied() {
                    let args = self.eval_args(args_exprs)?;
                    return self.call_fn_item(f, args);
                }
                if let Some(res) = self.eval_global_builtin(&name, args_exprs) {
                    return res;
                }
                match name.as_str() {
                    "有" => {
                        let args = self.eval_args(args_exprs)?;
                        if args.len() != 1 {
                            return err("枚举变体构造 `有` 需要恰好 1 个参数");
                        }
                        return Ok(some_option(args.into_iter().next().unwrap()));
                    }
                    "无" => {
                        if !args_exprs.is_empty() {
                            return err("枚举变体 `无` 不接受参数");
                        }
                        return Ok(none_option());
                    }
                    "成功" => {
                        let args = self.eval_args(args_exprs)?;
                        if args.len() != 1 {
                            return err("枚举变体构造 `成功` 需要恰好 1 个参数");
                        }
                        return Ok(ok_result(args.into_iter().next().unwrap()));
                    }
                    "失败" => {
                        let args = self.eval_args(args_exprs)?;
                        if args.len() != 1 {
                            return err("枚举变体构造 `失败` 需要恰好 1 个参数");
                        }
                        return Ok(err_result(args.into_iter().next().unwrap()));
                    }
                    _ => return err(format!("未定义的函数 `{}`", name)),
                }
            } else if p.segments.len() >= 2 {
                let segs: Vec<String> = p
                    .segments
                    .iter()
                    .map(|s| s.ident.name.clone())
                    .collect();
                let m = segs[segs.len() - 1].clone();
                let tyn = segs[segs.len() - 2].clone();
                match (tyn.as_str(), m.as_str()) {
                    ("字串", "从") => {
                        let raw = self.eval_args(args_exprs)?;
                        let arg = match raw.first() {
                            Some(a) => a,
                            None => return err("`字串::从` 需要恰好 1 个参数"),
                        };
                        let rv = self.resolve_value(arg)?;
                        let s = self.value_to_text(&rv);
                        return Ok(MirValue::Str(s));
                    }
                    ("字串", "新建") | ("字串", "空") => {
                        self.eval_args(args_exprs)?;
                        return Ok(MirValue::Str(String::new()));
                    }
                    ("字串", "重复") => {
                        let raw = self.eval_args(args_exprs)?;
                        if raw.len() != 2 {
                            return err("`字串::重复` 需要 2 个参数");
                        }
                        let rv = self.resolve_value(&raw[0])?;
                        let s = self.value_to_text(&rv);
                        let n = self.as_int(&raw[1])?;
                        if !(0..=10_000_000).contains(&n) {
                            return err(format!("`字串::重复` 的次数无效: {}", n));
                        }
                        return Ok(MirValue::Str(s.repeat(n as usize)));
                    }
                    ("向量", "新建") | ("向量", "空") => {
                        self.eval_args(args_exprs)?;
                        return Ok(MirValue::Array(Vec::new()));
                    }
                    ("向量", "从") => {
                        let raw = self.eval_args(args_exprs)?;
                        if let Some(a) = raw.first() {
                            let rv = self.resolve_value(a)?;
                            let items = self.iterable_values(&rv)?;
                            return Ok(MirValue::Array(items));
                        }
                        return Ok(MirValue::Array(Vec::new()));
                    }
                    ("向量", "重复") => {
                        let raw = self.eval_args(args_exprs)?;
                        if raw.len() != 2 {
                            return err("`向量::重复` 需要 2 个参数");
                        }
                        let n = self.as_int(&raw[1])?;
                        if !(0..=10_000_000).contains(&n) {
                            return err(format!("`向量::重复` 的次数无效: {}", n));
                        }
                        return Ok(MirValue::Array(vec![raw[0].clone(); n as usize]));
                    }
                    ("选项", "有") => {
                        let raw = self.eval_args(args_exprs)?;
                        if raw.len() != 1 {
                            return err("`选项::有` 需要恰好 1 个参数");
                        }
                        return Ok(some_option(raw.into_iter().next().unwrap()));
                    }
                    ("选项", "无") => {
                        if !args_exprs.is_empty() {
                            return err("`选项::无` 不接受参数");
                        }
                        return Ok(none_option());
                    }
                    ("结果", "成功") => {
                        let raw = self.eval_args(args_exprs)?;
                        if raw.len() != 1 {
                            return err("`结果::成功` 需要恰好 1 个参数");
                        }
                        return Ok(ok_result(raw.into_iter().next().unwrap()));
                    }
                    ("结果", "失败") => {
                        let raw = self.eval_args(args_exprs)?;
                        if raw.len() != 1 {
                            return err("`结果::失败` 需要恰好 1 个参数");
                        }
                        return Ok(err_result(raw.into_iter().next().unwrap()));
                    }
                    _ => {
                        let raw = self.eval_args(args_exprs)?;
                        if let Some(vs) = self.enum_variants.get(&tyn) {
                            if let Some(info) = vs.get(&m) {
                                if raw.len() != info.arity {
                                    return err(format!(
                                        "枚举变体 `{}::{}` 期望 {} 个参数，但传入了 {}",
                                        tyn,
                                        m,
                                        info.arity,
                                        raw.len()
                                    ));
                                }
                                return Ok(MirValue::Enum {
                                    enum_name: tyn,
                                    variant: m,
                                    fields: raw,
                                });
                            }
                        }
                        if let Some(f) = self.methods.get(&(tyn.clone(), m.clone())).copied() {
                            return self.call_fn_item(f, raw);
                        }
                        return err(format!("未找到关联函数或枚举变体 `{}::{}`", tyn, m));
                    }
                }
            }
        }
        let callee_val = self.eval_expr(callee)?;
        let args = self.eval_args(args_exprs)?;
        self.call_value(&callee_val, args)
    }

    fn eval_global_builtin(&mut self, name: &str, args_exprs: &[Expr]) -> Option<R<MirValue>> {
        let is_builtin = matches!(
            name,
            "命令行参数"
                | "读文件"
                | "写文件"
                | "调用命令"
                | "退出"
                | "整64转字串"
                | "字串转整64"
        );
        if !is_builtin {
            return None;
        }
        Some(self.eval_global_builtin_inner(name, args_exprs))
    }

    fn eval_global_builtin_inner(&mut self, name: &str, args_exprs: &[Expr]) -> R<MirValue> {
        match name {
            "命令行参数" => {
                if !args_exprs.is_empty() {
                    return err(format!(
                        "函数 `命令行参数` 不接受参数，但传入了 {} 个",
                        args_exprs.len()
                    ));
                }
                let items = self.args.iter().cloned().map(MirValue::Str).collect();
                Ok(MirValue::Array(items))
            }
            "读文件" => {
                let raw = self.eval_args(args_exprs)?;
                expect_nargs(name, raw.len(), 1)?;
                let pv = self.resolve_value(&raw[0])?;
                let path = self.value_to_text(&pv);
                match std::fs::read_to_string(&path) {
                    Ok(content) => Ok(ok_result(MirValue::Str(content))),
                    Err(e) => Ok(err_result(MirValue::Str(format!(
                        "无法读取文件 `{}`：{}",
                        path, e
                    )))),
                }
            }
            "写文件" => {
                let raw = self.eval_args(args_exprs)?;
                expect_nargs(name, raw.len(), 2)?;
                let pv = self.resolve_value(&raw[0])?;
                let path = self.value_to_text(&pv);
                let cv = self.resolve_value(&raw[1])?;
                let content = self.value_to_text(&cv);
                match std::fs::write(&path, content) {
                    Ok(()) => Ok(ok_result(MirValue::Unit)),
                    Err(e) => Ok(err_result(MirValue::Str(format!(
                        "无法写入文件 `{}`：{}",
                        path, e
                    )))),
                }
            }
            "调用命令" => {
                let raw = self.eval_args(args_exprs)?;
                expect_nargs(name, raw.len(), 2)?;
                let pv = self.resolve_value(&raw[0])?;
                let program = self.value_to_text(&pv);
                let av = self.resolve_value(&raw[1])?;
                let items = match av {
                    MirValue::Array(vs) => vs,
                    other => {
                        return err(format!(
                            "函数 `调用命令` 的第二个参数必须是 `向量<字串>`，实际得到 `{}`（{}）",
                            other,
                            value_type_desc(&other)
                        ))
                    }
                };
                let mut cmd_args = Vec::with_capacity(items.len());
                for item in &items {
                    let rv = self.resolve_value(item)?;
                    cmd_args.push(self.value_to_text(&rv));
                }
                let code = match std::process::Command::new(&program)
                    .args(&cmd_args)
                    .status()
                {
                    Ok(status) => status.code().map(|c| c as i64).unwrap_or(-1),
                    Err(_) => -1,
                };
                Ok(MirValue::Int(code))
            }
            "退出" => {
                let raw = self.eval_args(args_exprs)?;
                expect_nargs(name, raw.len(), 1)?;
                let code = self.as_int(&raw[0])?;
                Err(Signal::Exit(code))
            }
            "整64转字串" => {
                let raw = self.eval_args(args_exprs)?;
                expect_nargs(name, raw.len(), 1)?;
                let value = self.as_int(&raw[0])?;
                Ok(MirValue::Str(value.to_string()))
            }
            "字串转整64" => {
                let raw = self.eval_args(args_exprs)?;
                expect_nargs(name, raw.len(), 1)?;
                let tv = self.resolve_value(&raw[0])?;
                let text = self.value_to_text(&tv);
                let value = text.trim().parse::<i64>().unwrap_or(0);
                Ok(MirValue::Int(value))
            }
            _ => err(format!("未定义的函数 `{}`", name)),
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> R<MirValue> {
        match &expr.kind {
            ExprKind::IntLit(v) => Ok(MirValue::Int(*v as i64)),
            ExprKind::FloatLit(v) => Ok(MirValue::Float(*v)),
            ExprKind::BoolLit(b) => Ok(MirValue::Bool(*b)),
            ExprKind::CharLit(c) => Ok(MirValue::Char(*c)),
            ExprKind::StringLit(s) => Ok(MirValue::Str(s.clone())),
            ExprKind::Unit => Ok(MirValue::Unit),
            ExprKind::SelfVal => self.eval_var_value("自身"),
            ExprKind::Path(p) => self.eval_path(p),
            ExprKind::Unary { op, expr: inner } => {
                let raw = self.eval_expr(inner)?;
                let v = self.resolve_value(&raw)?;
                match op {
                    UnaryOp::Neg => match v {
                        MirValue::Int(i) => match i.checked_neg() {
                            Some(n) => Ok(MirValue::Int(n)),
                            None => err("整数取负溢出"),
                        },
                        MirValue::Float(f) => Ok(MirValue::Float(-f)),
                        other => err(format!("无法对 `{}` 取负", other)),
                    },
                    UnaryOp::Not => match v {
                        MirValue::Bool(b) => Ok(MirValue::Bool(!b)),
                        MirValue::Int(i) => Ok(MirValue::Int(!i)),
                        other => err(format!("无法对 `{}` 执行逻辑/按位取反", other)),
                    },
                }
            }
            ExprKind::Binary { op, left, right } => match op {
                BinOp::And => {
                    let lraw = self.eval_expr(left)?;
                    let l = self.resolve_value(&lraw)?;
                    if !as_bool(&l)? {
                        return Ok(MirValue::Bool(false));
                    }
                    let rraw = self.eval_expr(right)?;
                    let r = self.resolve_value(&rraw)?;
                    Ok(MirValue::Bool(as_bool(&r)?))
                }
                BinOp::Or => {
                    let lraw = self.eval_expr(left)?;
                    let l = self.resolve_value(&lraw)?;
                    if as_bool(&l)? {
                        return Ok(MirValue::Bool(true));
                    }
                    let rraw = self.eval_expr(right)?;
                    let r = self.resolve_value(&rraw)?;
                    Ok(MirValue::Bool(as_bool(&r)?))
                }
                _ => {
                    let lraw = self.eval_expr(left)?;
                    let rraw = self.eval_expr(right)?;
                    self.eval_binop(*op, &lraw, &rraw)
                }
            },
            ExprKind::Assign { op, target, value } => {
                let loc = match self.try_place(target)? {
                    Some(l) => l,
                    None => return err("无法对赋值目标求值：该表达式不是可赋值的位置"),
                };
                let rhs_raw = self.eval_expr(value)?;
                let new_val = match op {
                    Some(o) => {
                        let cur = self.read_loc(&loc)?;
                        self.eval_binop(*o, &cur, &rhs_raw)?
                    }
                    None => rhs_raw,
                };
                self.write_loc(&loc, new_val)?;
                Ok(MirValue::Unit)
            }
            ExprKind::Cast { expr: inner, ty } => self.eval_cast(inner, ty),
            ExprKind::Ref { expr: inner, .. } => {
                if let Some(loc) = self.try_place(inner)? {
                    if loc.access.is_empty() {
                        return Ok(MirValue::Ref(loc.root));
                    }
                    let v = self.read_loc(&loc)?;
                    let key = self.alloc_slot(v);
                    return Ok(MirValue::Ref(key));
                }
                let v = self.eval_expr(inner)?;
                let key = self.alloc_slot(v);
                Ok(MirValue::Ref(key))
            }
            ExprKind::Deref(inner) => {
                let raw = self.eval_expr(inner)?;
                self.deref_once(&raw)
            }
            ExprKind::Call { callee, args } => self.eval_call(callee, args),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
            } => self.eval_method_call(receiver, &method.name, args),
            ExprKind::Field { .. }
            | ExprKind::TupleIndex { .. }
            | ExprKind::Index { .. } => self.eval_place_like(expr),
            ExprKind::Tuple(es) => {
                let mut vs = Vec::with_capacity(es.len());
                for e in es {
                    vs.push(self.eval_expr(e)?);
                }
                Ok(MirValue::Tuple(vs))
            }
            ExprKind::Array(es) => {
                let mut vs = Vec::with_capacity(es.len());
                for e in es {
                    vs.push(self.eval_expr(e)?);
                }
                Ok(MirValue::Array(vs))
            }
            ExprKind::ArrayRepeat { value, count } => {
                let v = self.eval_expr(value)?;
                let craw = self.eval_expr(count)?;
                let n = self.as_int(&craw)?;
                if !(0..=10_000_000).contains(&n) {
                    return err(format!("数组重复长度无效: {}", n));
                }
                Ok(MirValue::Array(vec![v; n as usize]))
            }
            ExprKind::StructLit { path, fields } => {
                let mut map = HashMap::new();
                let mut order = Vec::new();
                for f in fields {
                    let v = self.eval_expr(&f.value)?;
                    order.push(v.clone());
                    map.insert(f.name.name.clone(), v);
                }
                if path.segments.len() >= 2 {
                    let tyn = path.segments[path.segments.len() - 2]
                        .ident
                        .name
                        .clone();
                    let variant = path.segments[path.segments.len() - 1]
                        .ident
                        .name
                        .clone();
                    let info = self
                        .enum_variants
                        .get(&tyn)
                        .and_then(|vs| vs.get(&variant))
                        .cloned();
                    if let Some(info) = info {
                        let ordered = if let Some(names) = &info.field_names {
                            let mut vals = Vec::new();
                            for n in names {
                                match map.get(n) {
                                    Some(v) => vals.push(v.clone()),
                                    None => {
                                        return err(format!(
                                            "构造 `{}::{}` 时缺少字段 `{}`",
                                            tyn, variant, n
                                        ))
                                    }
                                }
                            }
                            vals
                        } else {
                            order
                        };
                        return Ok(MirValue::Enum {
                            enum_name: tyn,
                            variant,
                            fields: ordered,
                        });
                    }
                }
                let name = path.last_name().unwrap_or("").to_string();
                Ok(MirValue::Struct { name, fields: map })
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = match start {
                    Some(e) => {
                        let raw = self.eval_expr(e)?;
                        self.as_int(&raw)?
                    }
                    None => 0,
                };
                let e = match end {
                    Some(e) => {
                        let raw = self.eval_expr(e)?;
                        self.as_int(&raw)?
                    }
                    None => return err("范围表达式缺少结束值，无法求值"),
                };
                Ok(MirValue::Range {
                    start: s,
                    end: e,
                    inclusive: *inclusive,
                })
            }
            ExprKind::Block(b) => self.eval_block(b),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                if self.truthy(cond)? {
                    self.eval_block(then_block)
                } else if let Some(eb) = else_branch {
                    self.eval_expr(eb)
                } else {
                    Ok(MirValue::Unit)
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let scr = self.eval_expr(scrutinee)?;
                for arm in arms {
                    let mut binds = Vec::new();
                    if !self.match_pattern(&arm.pattern, &scr, &mut binds)? {
                        continue;
                    }
                    self.push_scope();
                    for (n, v) in binds {
                        let key = self.alloc_slot(v);
                        self.current_scope_mut().insert(n, key);
                    }
                    if let Some(g) = &arm.guard {
                        match self.truthy(g) {
                            Ok(true) => {}
                            Ok(false) => {
                                self.pop_scope();
                                continue;
                            }
                            Err(e) => {
                                self.pop_scope();
                                return Err(e);
                            }
                        }
                    }
                    let res = self.eval_expr(&arm.body);
                    self.pop_scope();
                    return res;
                }
                err(format!(
                    "匹配表达式没有匹配到任何分支，被匹配值为 `{}`",
                    scr
                ))
            }
            ExprKind::Loop { body } => {
                let mut iters: u64 = 0;
                loop {
                    iters += 1;
                    if iters > 5_000_000 {
                        return err("循环执行次数超过上限（5000000），可能存在死循环");
                    }
                    match self.eval_block(body) {
                        Ok(_) => {}
                        Err(Signal::Break(v)) => return Ok(v),
                        Err(Signal::Continue) => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
            ExprKind::While { cond, body } => {
                let mut iters: u64 = 0;
                loop {
                    iters += 1;
                    if iters > 5_000_000 {
                        return err("循环执行次数超过上限（5000000），可能存在死循环");
                    }
                    if !self.truthy(cond)? {
                        break;
                    }
                    match self.eval_block(body) {
                        Ok(_) => {}
                        Err(Signal::Break(v)) => return Ok(v),
                        Err(Signal::Continue) => continue,
                        Err(e) => return Err(e),
                    }
                }
                Ok(MirValue::Unit)
            }
            ExprKind::For {
                pattern,
                iter,
                body,
            } => {
                let iraw = self.eval_expr(iter)?;
                let ival = self.resolve_value(&iraw)?;
                let items = self.iterable_values(&ival)?;
                let mut iters: u64 = 0;
                for item in items {
                    iters += 1;
                    if iters > 5_000_000 {
                        return err("循环执行次数超过上限（5000000），可能存在死循环");
                    }
                    self.push_scope();
                    let step = (|| -> R<()> {
                        self.bind_pattern(pattern, item)?;
                        match self.eval_block(body) {
                            Ok(_) => Ok(()),
                            Err(Signal::Continue) => Ok(()),
                            Err(Signal::Break(v)) => Err(Signal::Break(v)),
                            Err(e) => Err(e),
                        }
                    })();
                    self.pop_scope();
                    match step {
                        Ok(()) => {}
                        Err(Signal::Break(v)) => return Ok(v),
                        Err(Signal::Continue) => continue,
                        Err(e) => return Err(e),
                    }
                }
                Ok(MirValue::Unit)
            }
            ExprKind::Return(opt) => {
                let v = match opt {
                    Some(e) => self.eval_expr(e)?,
                    None => MirValue::Unit,
                };
                Err(Signal::Return(v))
            }
            ExprKind::Break(opt) => {
                let v = match opt {
                    Some(e) => self.eval_expr(e)?,
                    None => MirValue::Unit,
                };
                Err(Signal::Break(v))
            }
            ExprKind::Continue => Err(Signal::Continue),
            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => {
                let visible = self.collect_visible_bindings();
                let mut captured = Vec::with_capacity(visible.len());
                for (name, key) in visible {
                    if *is_move {
                        let v = self.get_slot(&key)?;
                        let nk = self.alloc_slot(v);
                        captured.push((name, nk));
                    } else {
                        captured.push((name, key));
                    }
                }
                let obj = ClosureObj {
                    params: params.clone(),
                    ret_ty: ret_ty.clone(),
                    body: (**body).clone(),
                    captured,
                };
                Ok(self.make_closure_value(obj))
            }
            ExprKind::MacroCall { name, args } => self.eval_macro(&name.name, args),
            ExprKind::Try(inner) => {
                let v = self.eval_expr(inner)?;
                if let MirValue::Enum { variant, fields, .. } = &v {
                    if variant == "有" || variant == "成功" {
                        if let Some(f) = fields.first() {
                            return Ok(f.clone());
                        }
                    }
                    if variant == "无" || variant == "失败" {
                        return Err(Signal::Return(v));
                    }
                }
                err(format!("`?` 运算符不能用于值 `{}`", v))
            }
            ExprKind::Await(inner) => self.eval_expr(inner),
            ExprKind::Unsafe(b) => self.eval_block(b),
        }
    }
}

fn is_fn_ref(v: &MirValue) -> bool {
    matches!(v, MirValue::Enum { enum_name, .. } if enum_name == "__函数")
}

fn some_option(v: MirValue) -> MirValue {
    MirValue::Enum {
        enum_name: String::new(),
        variant: "有".to_string(),
        fields: vec![v],
    }
}

fn none_option() -> MirValue {
    MirValue::Enum {
        enum_name: String::new(),
        variant: "无".to_string(),
        fields: Vec::new(),
    }
}

fn ok_result(v: MirValue) -> MirValue {
    MirValue::Enum {
        enum_name: String::new(),
        variant: "成功".to_string(),
        fields: vec![v],
    }
}

fn err_result(e: MirValue) -> MirValue {
    MirValue::Enum {
        enum_name: String::new(),
        variant: "失败".to_string(),
        fields: vec![e],
    }
}

fn as_bool(v: &MirValue) -> R<bool> {
    match v {
        MirValue::Bool(b) => Ok(*b),
        other => err(format!("期望布尔值，实际得到 `{}`", other)),
    }
}

impl<'a> Interp<'a> {
    fn eval_macro(&mut self, name: &str, args: &[Expr]) -> R<MirValue> {
        match name {
            "打印" | "打印行" | "格式化" => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.eval_expr(a)?);
                }
                let template = match vals.first() {
                    Some(v) => {
                        let rv = self.resolve_value(v)?;
                        self.value_to_text(&rv)
                    }
                    None => {
                        return err(format!("宏 `{}!` 至少需要 1 个格式化字符串参数", name))
                    }
                };
                let mut fmt_args = Vec::new();
                for v in vals.iter().skip(1) {
                    let rv = self.resolve_value(v)?;
                    fmt_args.push(rv);
                }
                let text = format_template(&template, &fmt_args).map_err(Signal::Error)?;
                if name == "格式化" {
                    return Ok(MirValue::Str(text));
                }
                if name == "打印行" {
                    let mut t = text;
                    t.push('\n');
                    self.write_stdout(&t);
                } else {
                    self.write_stdout(&text);
                }
                Ok(MirValue::Unit)
            }
            "向量" => {
                let mut vs = Vec::new();
                for a in args {
                    vs.push(self.eval_expr(a)?);
                }
                Ok(MirValue::Array(vs))
            }
            "断言" => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.eval_expr(a)?);
                }
                let cond = match vals.first() {
                    Some(c) => c,
                    None => return err("宏 `断言!` 至少需要 1 个条件参数"),
                };
                let rv = self.resolve_value(cond)?;
                if !as_bool(&rv)? {
                    let extra = if let Some(m) = vals.get(1) {
                        let mv = self.resolve_value(m)?;
                        format!("：{}", self.value_to_text(&mv))
                    } else {
                        String::new()
                    };
                    return err(format!("断言失败{}", extra));
                }
                Ok(MirValue::Unit)
            }
            "断言相等" => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.eval_expr(a)?);
                }
                if vals.len() < 2 {
                    return err("宏 `断言相等!` 需要 2 个参数");
                }
                let a = self.resolve_value(&vals[0])?;
                let b = self.resolve_value(&vals[1])?;
                if !values_equal(&a, &b) {
                    return err(format!(
                        "断言相等失败：左侧为 `{}`，右侧为 `{}`",
                        a, b
                    ));
                }
                Ok(MirValue::Unit)
            }
            "恐慌" => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.eval_expr(a)?);
                }
                let msg = match vals.first() {
                    Some(v) => {
                        let rv = self.resolve_value(v)?;
                        self.value_to_text(&rv)
                    }
                    None => "显式触发恐慌".to_string(),
                };
                err(format!("运行时恐慌: {}", msg))
            }
            _ => err(format!("未知内置宏 `{}!`", name)),
        }
    }

    fn iterable_values(&self, v: &MirValue) -> R<Vec<MirValue>> {
        match v {
            MirValue::Range {
                start,
                end,
                inclusive,
            } => {
                let mut out = Vec::new();
                if *start <= *end {
                    let stop = if *inclusive {
                        match end.checked_add(1) {
                            Some(s) => s,
                            None => return err("范围上界溢出"),
                        }
                    } else {
                        *end
                    };
                    let count = if stop > *start {
                        (stop as i128 - *start as i128) as u64
                    } else {
                        0
                    };
                    if count > 5_000_000 {
                        return err(format!("范围过大（{} 个元素），无法展开迭代", count));
                    }
                    let mut i = *start;
                    while i < stop {
                        out.push(MirValue::Int(i));
                        i += 1;
                    }
                }
                Ok(out)
            }
            MirValue::Array(vs) => Ok(vs.clone()),
            MirValue::Str(s) => Ok(s.chars().map(MirValue::Char).collect()),
            other => err(format!("无法对类型 `{}` 进行迭代", value_type_desc(other))),
        }
    }

    fn value_to_text(&self, v: &MirValue) -> String {
        match v {
            MirValue::Ref(_) => match self.resolve_value(v) {
                Ok(rv) => self.value_to_text(&rv),
                Err(_) => "<无效引用>".to_string(),
            },
            MirValue::Str(s) => s.clone(),
            other => format!("{}", other),
        }
    }

    fn eval_binop(&mut self, op: BinOp, left: &MirValue, right: &MirValue) -> R<MirValue> {
        let l = self.resolve_value(left)?;
        let r = self.resolve_value(right)?;
        match op {
            BinOp::Add => match (&l, &r) {
                (MirValue::Str(a), MirValue::Str(b)) => {
                    Ok(MirValue::Str(format!("{}{}", a, b)))
                }
                (MirValue::Int(a), MirValue::Int(b)) => match a.checked_add(*b) {
                    Some(v) => Ok(MirValue::Int(v)),
                    None => err("整数加法溢出"),
                },
                (MirValue::Float(a), MirValue::Float(b)) => Ok(MirValue::Float(a + b)),
                (MirValue::Int(a), MirValue::Float(b)) => Ok(MirValue::Float(*a as f64 + b)),
                (MirValue::Float(a), MirValue::Int(b)) => Ok(MirValue::Float(a + *b as f64)),
                _ => err(format!(
                    "无法对类型 `{}` 与 `{}` 执行加法运算",
                    value_type_desc(&l),
                    value_type_desc(&r)
                )),
            },
            BinOp::Sub => match (&l, &r) {
                (MirValue::Int(a), MirValue::Int(b)) => match a.checked_sub(*b) {
                    Some(v) => Ok(MirValue::Int(v)),
                    None => err("整数减法溢出"),
                },
                (MirValue::Float(a), MirValue::Float(b)) => Ok(MirValue::Float(a - b)),
                (MirValue::Int(a), MirValue::Float(b)) => Ok(MirValue::Float(*a as f64 - b)),
                (MirValue::Float(a), MirValue::Int(b)) => Ok(MirValue::Float(a - *b as f64)),
                _ => err(format!(
                    "无法对类型 `{}` 与 `{}` 执行减法运算",
                    value_type_desc(&l),
                    value_type_desc(&r)
                )),
            },
            BinOp::Mul => match (&l, &r) {
                (MirValue::Int(a), MirValue::Int(b)) => match a.checked_mul(*b) {
                    Some(v) => Ok(MirValue::Int(v)),
                    None => err("整数乘法溢出"),
                },
                (MirValue::Float(a), MirValue::Float(b)) => Ok(MirValue::Float(a * b)),
                (MirValue::Int(a), MirValue::Float(b)) => Ok(MirValue::Float(*a as f64 * b)),
                (MirValue::Float(a), MirValue::Int(b)) => Ok(MirValue::Float(a * *b as f64)),
                _ => err(format!(
                    "无法对类型 `{}` 与 `{}` 执行乘法运算",
                    value_type_desc(&l),
                    value_type_desc(&r)
                )),
            },
            BinOp::Div => match (&l, &r) {
                (MirValue::Int(a), MirValue::Int(b)) => {
                    if *b == 0 {
                        return err("除数不能为零");
                    }
                    match a.checked_div(*b) {
                        Some(v) => Ok(MirValue::Int(v)),
                        None => err("整数除法溢出"),
                    }
                }
                (MirValue::Float(a), MirValue::Float(b)) => Ok(MirValue::Float(a / b)),
                (MirValue::Int(a), MirValue::Float(b)) => Ok(MirValue::Float(*a as f64 / b)),
                (MirValue::Float(a), MirValue::Int(b)) => {
                    if *b == 0 {
                        return err("除数不能为零");
                    }
                    Ok(MirValue::Float(a / *b as f64))
                }
                _ => err(format!(
                    "无法对类型 `{}` 与 `{}` 执行除法运算",
                    value_type_desc(&l),
                    value_type_desc(&r)
                )),
            },
            BinOp::Rem => match (&l, &r) {
                (MirValue::Int(a), MirValue::Int(b)) => {
                    if *b == 0 {
                        return err("取余运算的除数不能为零");
                    }
                    match a.checked_rem(*b) {
                        Some(v) => Ok(MirValue::Int(v)),
                        None => err("整数取余溢出"),
                    }
                }
                (MirValue::Float(a), MirValue::Float(b)) => Ok(MirValue::Float(a % b)),
                _ => err(format!(
                    "无法对类型 `{}` 与 `{}` 执行取余运算",
                    value_type_desc(&l),
                    value_type_desc(&r)
                )),
            },
            BinOp::Eq => Ok(MirValue::Bool(values_equal(&l, &r))),
            BinOp::Ne => Ok(MirValue::Bool(!values_equal(&l, &r))),
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let ord = compare_values(&l, &r)?;
                let res = match op {
                    BinOp::Lt => ord.is_lt(),
                    BinOp::Le => ord.is_le(),
                    BinOp::Gt => ord.is_gt(),
                    BinOp::Ge => ord.is_ge(),
                    _ => false,
                };
                Ok(MirValue::Bool(res))
            }
            BinOp::And => Ok(MirValue::Bool(as_bool(&l)? && as_bool(&r)?)),
            BinOp::Or => Ok(MirValue::Bool(as_bool(&l)? || as_bool(&r)?)),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                let (MirValue::Int(a), MirValue::Int(b)) = (&l, &r) else {
                    return err(format!(
                        "位运算要求两侧均为整数，实际得到 `{}` 与 `{}`",
                        l, r
                    ));
                };
                let v = match op {
                    BinOp::BitAnd => a & b,
                    BinOp::BitOr => a | b,
                    BinOp::BitXor => a ^ b,
                    BinOp::Shl => {
                        if *b < 0 || *b >= 64 {
                            return err(format!("移位位数无效: {}", b));
                        }
                        a.wrapping_shl(*b as u32)
                    }
                    BinOp::Shr => {
                        if *b < 0 || *b >= 64 {
                            return err(format!("移位位数无效: {}", b));
                        }
                        a.wrapping_shr(*b as u32)
                    }
                    _ => 0,
                };
                Ok(MirValue::Int(v))
            }
        }
    }
}

fn format_template(template: &str, args: &[MirValue]) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    let mut arg_idx = 0usize;
    while let Some(c) = chars.next() {
        if c == '{' {
            if chars.peek() == Some(&'{') {
                chars.next();
                out.push('{');
                continue;
            }
            let mut spec = String::new();
            let mut closed = false;
            for c2 in chars.by_ref() {
                if c2 == '}' {
                    closed = true;
                    break;
                }
                spec.push(c2);
            }
            if !closed {
                return Err("格式化字符串中的 `{` 未闭合".to_string());
            }
            let debug = spec.trim().starts_with(':') && spec.contains('?');
            let arg = args.get(arg_idx).ok_or_else(|| {
                format!(
                    "格式化字符串需要更多参数：缺少第 {} 个占位符对应的参数",
                    arg_idx + 1
                )
            })?;
            arg_idx += 1;
            out.push_str(&format_mir_value(arg, debug));
        } else if c == '}' {
            if chars.peek() == Some(&'}') {
                chars.next();
                out.push('}');
            } else {
                return Err("格式化字符串中存在不匹配的 `}`".to_string());
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn format_mir_value(v: &MirValue, debug: bool) -> String {
    match v {
        MirValue::Str(s) if debug => format!("{:?}", s),
        MirValue::Char(c) if debug => format!("{:?}", c),
        _ => format!("{}", v),
    }
}

fn values_equal(a: &MirValue, b: &MirValue) -> bool {
    match (a, b) {
        (MirValue::Int(x), MirValue::Float(y)) => (*x as f64) == *y,
        (MirValue::Float(x), MirValue::Int(y)) => *x == (*y as f64),
        _ => a == b,
    }
}

fn compare_values(a: &MirValue, b: &MirValue) -> R<std::cmp::Ordering> {
    use std::cmp::Ordering;
    match (a, b) {
        (MirValue::Int(x), MirValue::Int(y)) => Ok(x.cmp(y)),
        (MirValue::Float(x), MirValue::Float(y)) => x
            .partial_cmp(y)
            .ok_or_else(|| Signal::Error("无法比较 NaN".to_string())),
        (MirValue::Int(x), MirValue::Float(y)) => (*x as f64)
            .partial_cmp(y)
            .ok_or_else(|| Signal::Error("无法比较 NaN".to_string())),
        (MirValue::Float(x), MirValue::Int(y)) => x
            .partial_cmp(&(*y as f64))
            .ok_or_else(|| Signal::Error("无法比较 NaN".to_string())),
        (MirValue::Char(x), MirValue::Char(y)) => Ok(x.cmp(y)),
        (MirValue::Str(x), MirValue::Str(y)) => Ok(x.cmp(y)),
        (MirValue::Bool(x), MirValue::Bool(y)) => Ok(x.cmp(y)),
        _ => {
            let _ = Ordering::Equal;
            err(format!(
                "无法比较类型 `{}` 与 `{}`",
                value_type_desc(a),
                value_type_desc(b)
            ))
        }
    }
}

fn value_type_desc(v: &MirValue) -> String {
    match v {
        MirValue::Unit => "空".to_string(),
        MirValue::Int(_) => "整数".to_string(),
        MirValue::Float(_) => "浮点数".to_string(),
        MirValue::Bool(_) => "布尔".to_string(),
        MirValue::Char(_) => "字符".to_string(),
        MirValue::Str(_) => "字串".to_string(),
        MirValue::Tuple(_) => "元组".to_string(),
        MirValue::Array(_) => "向量/数组".to_string(),
        MirValue::Struct { name, .. } => {
            if name == "__闭包" {
                "闭包".to_string()
            } else {
                name.clone()
            }
        }
        MirValue::Enum {
            enum_name, variant, ..
        } => {
            if !enum_name.is_empty() {
                enum_name.clone()
            } else if variant == "有" || variant == "无" {
                "选项".to_string()
            } else if variant == "成功" || variant == "失败" {
                "结果".to_string()
            } else {
                "枚举".to_string()
            }
        }
        MirValue::Range { .. } => "范围".to_string(),
        MirValue::Ref(_) => "引用".to_string(),
    }
}

impl<'a> Interp<'a> {
    fn try_place(&mut self, expr: &Expr) -> R<Option<Location>> {
        match &expr.kind {
            ExprKind::Path(p) if p.segments.len() == 1 => {
                let name = p.segments[0].ident.name.as_str();
                Ok(self.lookup_key(name).map(|key| Location {
                    root: key,
                    access: Vec::new(),
                }))
            }
            ExprKind::SelfVal => Ok(self.lookup_key("自身").map(|key| Location {
                root: key,
                access: Vec::new(),
            })),
            ExprKind::Field { receiver, field } => {
                let Some(base) = self.try_place(receiver)? else {
                    return Ok(None);
                };
                let base = self.materialize_loc(base)?;
                let mut access = base.access;
                access.push(Access::Field(field.name.clone()));
                Ok(Some(Location {
                    root: base.root,
                    access,
                }))
            }
            ExprKind::TupleIndex { receiver, index } => {
                let Some(base) = self.try_place(receiver)? else {
                    return Ok(None);
                };
                let base = self.materialize_loc(base)?;
                let mut access = base.access;
                access.push(Access::Tuple(*index));
                Ok(Some(Location {
                    root: base.root,
                    access,
                }))
            }
            ExprKind::Index { receiver, index } => {
                let Some(base) = self.try_place(receiver)? else {
                    return Ok(None);
                };
                let base = self.materialize_loc(base)?;
                let iv = self.eval_expr(index)?;
                let i = self.as_int(&iv)?;
                if i < 0 {
                    return err(format!("下标不能为负数: {}", i));
                }
                let mut access = base.access;
                access.push(Access::Index(i as usize));
                Ok(Some(Location {
                    root: base.root,
                    access,
                }))
            }
            ExprKind::Deref(inner) => {
                let v = self.eval_expr(inner)?;
                match v {
                    MirValue::Ref(k) => Ok(Some(Location {
                        root: k,
                        access: Vec::new(),
                    })),
                    other => err(format!("无法解引用非引用值 `{}`", other)),
                }
            }
            _ => Ok(None),
        }
    }

    fn eval_place_like(&mut self, expr: &Expr) -> R<MirValue> {
        if let Some(loc) = self.try_place(expr)? {
            return self.read_loc(&loc);
        }
        match &expr.kind {
            ExprKind::Field { receiver, field } => {
                let raw = self.eval_expr(receiver)?;
                let base = self.resolve_value(&raw)?;
                match base {
                    MirValue::Struct { name, fields } => match fields.get(&field.name) {
                        Some(v) => Ok(v.clone()),
                        None => err(format!(
                            "结构体 `{}` 不存在字段 `{}`",
                            name, field.name
                        )),
                    },
                    other => err(format!(
                        "无法在类型 `{}` 上访问字段 `{}`",
                        value_type_desc(&other),
                        field.name
                    )),
                }
            }
            ExprKind::TupleIndex { receiver, index } => {
                let raw = self.eval_expr(receiver)?;
                let base = self.resolve_value(&raw)?;
                match base {
                    MirValue::Tuple(vs) => match vs.get(*index) {
                        Some(v) => Ok(v.clone()),
                        None => err(format!(
                            "元组下标 `{}` 越界（元组长度为 {}）",
                            index,
                            vs.len()
                        )),
                    },
                    other => err(format!(
                        "无法在类型 `{}` 上使用元组下标 `{}`",
                        value_type_desc(&other),
                        index
                    )),
                }
            }
            ExprKind::Index { receiver, index } => {
                let raw = self.eval_expr(receiver)?;
                let base = self.resolve_value(&raw)?;
                let iraw = self.eval_expr(index)?;
                let idx = self.as_int(&iraw)?;
                match base {
                    MirValue::Array(vs) => {
                        if idx < 0 || idx as usize >= vs.len() {
                            return err(format!(
                                "下标越界：索引 {}，向量长度 {}",
                                idx,
                                vs.len()
                            ));
                        }
                        Ok(vs[idx as usize].clone())
                    }
                    MirValue::Str(s) => {
                        let chars: Vec<char> = s.chars().collect();
                        if idx < 0 || idx as usize >= chars.len() {
                            return err(format!(
                                "下标越界：索引 {}，字符长度 {}",
                                idx,
                                chars.len()
                            ));
                        }
                        Ok(MirValue::Char(chars[idx as usize]))
                    }
                    other => err(format!(
                        "无法对类型 `{}` 使用下标访问",
                        value_type_desc(&other)
                    )),
                }
            }
            ExprKind::Deref(inner) => {
                let raw = self.eval_expr(inner)?;
                self.deref_once(&raw)
            }
            _ => self.eval_expr(expr),
        }
    }

    fn materialize_loc(&mut self, mut loc: Location) -> R<Location> {
        for _ in 0..128 {
            let v = self.read_loc(&loc)?;
            if let MirValue::Ref(k) = v {
                loc = Location {
                    root: k,
                    access: Vec::new(),
                };
            } else {
                return Ok(loc);
            }
        }
        err("引用解引用层级过深（可能存在循环引用）")
    }

    fn read_loc(&self, loc: &Location) -> R<MirValue> {
        let mut cur = self.get_slot(&loc.root)?;
        for acc in &loc.access {
            cur = read_access(cur, acc)?;
        }
        Ok(cur)
    }

    fn write_loc(&mut self, loc: &Location, value: MirValue) -> R<()> {
        let mut root_val = self.get_slot(&loc.root)?;
        write_access(&mut root_val, &loc.access, value)?;
        self.set_slot(&loc.root, root_val)
    }

    fn eval_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        args_exprs: &[Expr],
    ) -> R<MirValue> {
        let raw_loc = match self.try_place(receiver)? {
            Some(l) => l,
            None => {
                let v = self.eval_expr(receiver)?;
                let key = self.alloc_slot(v);
                Location {
                    root: key,
                    access: Vec::new(),
                }
            }
        };
        let loc = self.materialize_loc(raw_loc)?;

        let mut args_raw = Vec::with_capacity(args_exprs.len());
        for a in args_exprs {
            args_raw.push(self.eval_expr(a)?);
        }
        let mut args_resolved = Vec::with_capacity(args_raw.len());
        for a in &args_raw {
            args_resolved.push(self.resolve_value(a)?);
        }

        let recv_val = self.read_loc(&loc)?;
        let recv_resolved = self.resolve_value(&recv_val)?;

        if let Some(tn) = value_type_name(&recv_resolved) {
            if let Some(m) = self.methods.get(&(tn, method.to_string())).copied() {
                return self.call_method_item(m, loc, recv_val, args_raw);
            }
        }
        self.eval_builtin_method(method, loc, recv_resolved, args_resolved)
    }
}

fn value_type_name(v: &MirValue) -> Option<String> {
    match v {
        MirValue::Struct { name, .. } if !name.starts_with("__") => Some(name.clone()),
        MirValue::Enum { enum_name, .. } if !enum_name.is_empty() => Some(enum_name.clone()),
        _ => None,
    }
}

fn read_access(value: MirValue, acc: &Access) -> R<MirValue> {
    match acc {
        Access::Field(name) => match value {
            MirValue::Struct { name: sname, fields } => match fields.get(name) {
                Some(v) => Ok(v.clone()),
                None => err(format!("结构体 `{}` 不存在字段 `{}`", sname, name)),
            },
            other => err(format!(
                "无法在类型 `{}` 上访问字段 `{}`",
                value_type_desc(&other),
                name
            )),
        },
        Access::Tuple(i) => match value {
            MirValue::Tuple(vs) => match vs.get(*i) {
                Some(v) => Ok(v.clone()),
                None => err(format!("元组下标 `{}` 越界（元组长度为 {}）", i, vs.len())),
            },
            other => err(format!(
                "无法在类型 `{}` 上使用元组下标 `{}`",
                value_type_desc(&other),
                i
            )),
        },
        Access::Index(i) => match value {
            MirValue::Array(vs) => match vs.get(*i) {
                Some(v) => Ok(v.clone()),
                None => err(format!(
                    "下标越界：索引 {}，向量长度 {}",
                    i,
                    vs.len()
                )),
            },
            MirValue::Str(s) => match s.chars().nth(*i) {
                Some(c) => Ok(MirValue::Char(c)),
                None => err(format!("下标越界：索引 {}，字符长度 {}", i, s.chars().count())),
            },
            other => err(format!(
                "无法对类型 `{}` 使用下标访问",
                value_type_desc(&other)
            )),
        },
    }
}

fn write_access(target: &mut MirValue, access: &[Access], new_val: MirValue) -> R<()> {
    if access.is_empty() {
        *target = new_val;
        return Ok(());
    }
    match &access[0] {
        Access::Field(name) => match target {
            MirValue::Struct {
                name: sname,
                fields,
            } => match fields.get_mut(name) {
                Some(slot) => write_access(slot, &access[1..], new_val),
                None => err(format!("结构体 `{}` 不存在字段 `{}`", sname, name)),
            },
            other => err(format!(
                "无法在类型 `{}` 上写入字段 `{}`",
                value_type_desc(other),
                name
            )),
        },
        Access::Tuple(i) => match target {
            MirValue::Tuple(vs) => {
                let len = vs.len();
                match vs.get_mut(*i) {
                    Some(slot) => write_access(slot, &access[1..], new_val),
                    None => err(format!("元组下标 `{}` 越界（元组长度为 {}）", i, len)),
                }
            }
            other => err(format!(
                "无法在类型 `{}` 上写入元组下标 `{}`",
                value_type_desc(other),
                i
            )),
        },
        Access::Index(i) => match target {
            MirValue::Array(vs) => {
                let len = vs.len();
                match vs.get_mut(*i) {
                    Some(slot) => write_access(slot, &access[1..], new_val),
                    None => err(format!("下标越界：索引 {}，向量长度 {}", i, len)),
                }
            }
            other => err(format!(
                "无法对类型 `{}` 进行下标赋值",
                value_type_desc(other)
            )),
        },
    }
}

impl<'a> Interp<'a> {
    fn eval_builtin_method(
        &mut self,
        method: &str,
        loc: Location,
        recv: MirValue,
        args: Vec<MirValue>,
    ) -> R<MirValue> {
        let mut val = recv;
        let mut writeback = false;
        let result: MirValue = match &mut val {
            MirValue::Str(s) => match method {
                "长度" => MirValue::Int(s.chars().count() as i64),
                "字节长度" => MirValue::Int(s.len() as i64),
                "字节长" => MirValue::Int(s.len() as i64),
                "按字节取" => {
                    let idx = match args.first() {
                        Some(MirValue::Int(i)) => *i,
                        Some(other) => {
                            return err(format!(
                                "方法 `按字节取` 的参数必须是整数，得到 `{}`",
                                other
                            ))
                        }
                        None => return err("方法 `按字节取` 需要 1 个参数"),
                    };
                    let byte = if idx < 0 {
                        -1
                    } else {
                        s.as_bytes()
                            .get(idx as usize)
                            .map(|&b| b as i64)
                            .unwrap_or(-1)
                    };
                    MirValue::Int(byte)
                }
                "切片" => {
                    if args.len() < 2 {
                        return err("方法 `切片` 需要 2 个参数（起, 止）");
                    }
                    let start = match &args[0] {
                        MirValue::Int(i) => *i,
                        other => {
                            return err(format!(
                                "方法 `切片` 的起始参数必须是整数，得到 `{}`",
                                other
                            ))
                        }
                    };
                    let end = match &args[1] {
                        MirValue::Int(i) => *i,
                        other => {
                            return err(format!(
                                "方法 `切片` 的结束参数必须是整数，得到 `{}`",
                                other
                            ))
                        }
                    };
                    let sliced = if start < 0 || end < 0 || start > end || end as usize > s.len() {
                        String::new()
                    } else {
                        s.get(start as usize..end as usize)
                            .unwrap_or("")
                            .to_string()
                    };
                    MirValue::Str(sliced)
                }
                "推入字节" => {
                    let byte = match args.first() {
                        Some(MirValue::Int(i)) => *i,
                        Some(other) => {
                            return err(format!(
                                "方法 `推入字节` 的参数必须是整数，得到 `{}`",
                                other
                            ))
                        }
                        None => return err("方法 `推入字节` 需要 1 个参数"),
                    };
                    if (0..=127).contains(&byte) {
                        s.push(byte as u8 as char);
                        writeback = true;
                    }
                    MirValue::Unit
                }
                "等于" => {
                    let other = match args.first() {
                        Some(MirValue::Str(x)) => x.clone(),
                        Some(other) => format!("{}", other),
                        None => return err("方法 `等于` 需要 1 个参数"),
                    };
                    MirValue::Bool(s == &other)
                }
                "克隆" => MirValue::Str(s.clone()),
                "追加" => {
                    let add = match args.first() {
                        Some(MirValue::Str(x)) => x.clone(),
                        Some(other) => format!("{}", other),
                        None => return err("方法 `追加` 需要 1 个参数"),
                    };
                    s.push_str(&add);
                    writeback = true;
                    MirValue::Unit
                }
                "包含" => {
                    let sub = match args.first() {
                        Some(MirValue::Str(x)) => x.clone(),
                        Some(other) => format!("{}", other),
                        None => return err("方法 `包含` 需要 1 个参数"),
                    };
                    MirValue::Bool(s.contains(&sub))
                }
                "为空" => MirValue::Bool(s.is_empty()),
                "转大写" => MirValue::Str(s.to_uppercase()),
                "转小写" => MirValue::Str(s.to_lowercase()),
                "清空" | "清除" => {
                    s.clear();
                    writeback = true;
                    MirValue::Unit
                }
                "分割" => {
                    let sep = match args.first() {
                        Some(MirValue::Str(x)) => x.clone(),
                        Some(other) => format!("{}", other),
                        None => return err("方法 `分割` 需要 1 个参数"),
                    };
                    let parts: Vec<MirValue> = if sep.is_empty() {
                        s.chars().map(|c| MirValue::Str(c.to_string())).collect()
                    } else {
                        s.split(&sep)
                            .map(|p| MirValue::Str(p.to_string()))
                            .collect()
                    };
                    MirValue::Array(parts)
                }
                "替换" => {
                    if args.len() < 2 {
                        return err("方法 `替换` 需要 2 个参数");
                    }
                    let from = match &args[0] {
                        MirValue::Str(x) => x.clone(),
                        other => format!("{}", other),
                    };
                    let to = match &args[1] {
                        MirValue::Str(x) => x.clone(),
                        other => format!("{}", other),
                    };
                    let new_s = s.replace(&from, &to);
                    *s = new_s;
                    writeback = true;
                    MirValue::Str(s.clone())
                }
                "转为整数" | "解析整数" => match s.trim().parse::<i64>() {
                    Ok(i) => ok_result(MirValue::Int(i)),
                    Err(_) => err_result(MirValue::Str(format!("无法解析为整数: {}", s))),
                },
                "转为浮点数" | "解析浮点数" => match s.trim().parse::<f64>() {
                    Ok(f) => ok_result(MirValue::Float(f)),
                    Err(_) => err_result(MirValue::Str(format!("无法解析为浮点数: {}", s))),
                },
                _ => return err(format!("类型 `字串` 上不存在方法 `{}`", method)),
            },
            MirValue::Array(vs) => match method {
                "推入" => {
                    let v = match args.first() {
                        Some(v) => v.clone(),
                        None => return err("方法 `推入` 需要 1 个参数"),
                    };
                    vs.push(v);
                    writeback = true;
                    MirValue::Unit
                }
                "弹出" => match vs.pop() {
                    Some(v) => {
                        writeback = true;
                        some_option(v)
                    }
                    None => none_option(),
                },
                "长度" => MirValue::Int(vs.len() as i64),
                "为空" => MirValue::Bool(vs.is_empty()),
                "获取" => {
                    let idx = match args.first() {
                        Some(v) => match v {
                            MirValue::Int(i) => *i,
                            other => return err(format!("`获取` 的索引必须是整数，得到 `{}`", other)),
                        },
                        None => return err("方法 `获取` 需要 1 个参数"),
                    };
                    if idx < 0 || idx as usize >= vs.len() {
                        none_option()
                    } else {
                        some_option(vs[idx as usize].clone())
                    }
                }
                "清空" => {
                    vs.clear();
                    writeback = true;
                    MirValue::Unit
                }
                "移除" => {
                    let idx = match args.first() {
                        Some(MirValue::Int(i)) => *i,
                        Some(other) => return err(format!("`移除` 的索引必须是整数，得到 `{}`", other)),
                        None => return err("方法 `移除` 需要 1 个参数"),
                    };
                    if idx < 0 || idx as usize >= vs.len() {
                        return err(format!(
                            "`移除` 下标越界：索引 {}，向量长度 {}",
                            idx,
                            vs.len()
                        ));
                    }
                    writeback = true;
                    vs.remove(idx as usize)
                }
                "插入" => {
                    if args.len() < 2 {
                        return err("方法 `插入` 需要 2 个参数（索引, 值）");
                    }
                    let idx = match &args[0] {
                        MirValue::Int(i) => *i,
                        other => return err(format!("`插入` 的索引必须是整数，得到 `{}`", other)),
                    };
                    if idx < 0 || idx as usize > vs.len() {
                        return err(format!(
                            "`插入` 下标越界：索引 {}，向量长度 {}",
                            idx,
                            vs.len()
                        ));
                    }
                    vs.insert(idx as usize, args[1].clone());
                    writeback = true;
                    MirValue::Unit
                }
                "包含" => {
                    let target = match args.first() {
                        Some(v) => v,
                        None => return err("方法 `包含` 需要 1 个参数"),
                    };
                    MirValue::Bool(vs.iter().any(|x| values_equal(x, target)))
                }
                "克隆" => MirValue::Array(vs.clone()),
                "反转" => {
                    vs.reverse();
                    writeback = true;
                    MirValue::Unit
                }
                "排序" => {
                    let all_int = vs.iter().all(|v| matches!(v, MirValue::Int(_)));
                    let all_float = vs.iter().all(|v| matches!(v, MirValue::Float(_)));
                    let all_str = vs.iter().all(|v| matches!(v, MirValue::Str(_)));
                    if all_int {
                        vs.sort_by(|a, b| match (a, b) {
                            (MirValue::Int(x), MirValue::Int(y)) => x.cmp(y),
                            _ => std::cmp::Ordering::Equal,
                        });
                    } else if all_float {
                        vs.sort_by(|a, b| match (a, b) {
                            (MirValue::Float(x), MirValue::Float(y)) => x
                                .partial_cmp(y)
                                .unwrap_or(std::cmp::Ordering::Equal),
                            _ => std::cmp::Ordering::Equal,
                        });
                    } else if all_str {
                        vs.sort_by(|a, b| match (a, b) {
                            (MirValue::Str(x), MirValue::Str(y)) => x.cmp(y),
                            _ => std::cmp::Ordering::Equal,
                        });
                    } else {
                        return err("`排序` 仅支持元素全部为整数、浮点数或字串的向量");
                    }
                    writeback = true;
                    MirValue::Unit
                }
                "首" => match vs.first() {
                    Some(v) => some_option(v.clone()),
                    None => none_option(),
                },
                "尾" => match vs.last() {
                    Some(v) => some_option(v.clone()),
                    None => none_option(),
                },
                "连接" => {
                    let sep = match args.first() {
                        Some(MirValue::Str(x)) => x.clone(),
                        Some(other) => format!("{}", other),
                        None => String::new(),
                    };
                    let parts: Vec<String> = vs.iter().map(|v| format!("{}", v)).collect();
                    MirValue::Str(parts.join(&sep))
                }
                _ => return err(format!("类型 `向量` 上不存在方法 `{}`", method)),
            },
            MirValue::Enum {
                enum_name,
                variant,
                fields,
            } => match method {
                "是有" => MirValue::Bool(variant == "有"),
                "是无" => MirValue::Bool(variant == "无"),
                "是成功" => MirValue::Bool(variant == "成功"),
                "是失败" => MirValue::Bool(variant == "失败"),
                "解包" => {
                    if variant == "有" || variant == "成功" {
                        fields.first().cloned().unwrap_or(MirValue::Unit)
                    } else {
                        return err(format!(
                            "尝试对 `{}` 调用 `解包()`，但它不包含值",
                            variant
                        ));
                    }
                }
                "解包或" => {
                    if variant == "有" || variant == "成功" {
                        fields.first().cloned().unwrap_or(MirValue::Unit)
                    } else {
                        args.first().cloned().unwrap_or(MirValue::Unit)
                    }
                }
                "解包错" => {
                    if variant == "失败" {
                        fields.first().cloned().unwrap_or(MirValue::Unit)
                    } else {
                        return err(format!(
                            "尝试对 `{}` 调用 `解包错()`，但它不是失败值",
                            variant
                        ));
                    }
                }
                "克隆" => MirValue::Enum {
                    enum_name: enum_name.clone(),
                    variant: variant.clone(),
                    fields: fields.clone(),
                },
                _ => {
                    let label = if !enum_name.is_empty() {
                        enum_name.clone()
                    } else if variant == "有" || variant == "无" {
                        "选项".to_string()
                    } else if variant == "成功" || variant == "失败" {
                        "结果".to_string()
                    } else {
                        "枚举".to_string()
                    };
                    return err(format!("类型 `{}` 上不存在方法 `{}`", label, method));
                }
            },
            MirValue::Int(i) => match method {
                "绝对值" => MirValue::Int(i.wrapping_abs()),
                "转为字串" | "转字串" => MirValue::Str(i.to_string()),
                "克隆" => MirValue::Int(*i),
                _ => return err(format!("类型 `整数` 上不存在方法 `{}`", method)),
            },
            MirValue::Float(f) => match method {
                "绝对值" => MirValue::Float(f.abs()),
                "转为整数" | "取整" => MirValue::Int(*f as i64),
                "转为字串" | "转字串" => MirValue::Str(format!("{}", f)),
                "克隆" => MirValue::Float(*f),
                _ => return err(format!("类型 `浮点数` 上不存在方法 `{}`", method)),
            },
            MirValue::Bool(b) => match method {
                "克隆" => MirValue::Bool(*b),
                "转为字串" | "转字串" => {
                    MirValue::Str(if *b { "真" } else { "假" }.to_string())
                }
                _ => return err(format!("类型 `布尔` 上不存在方法 `{}`", method)),
            },
            MirValue::Char(c) => match method {
                "克隆" => MirValue::Char(*c),
                "转为整数" => MirValue::Int(*c as i64),
                "转为字串" | "转字串" => MirValue::Str(c.to_string()),
                _ => return err(format!("类型 `字符` 上不存在方法 `{}`", method)),
            },
            MirValue::Tuple(vs) => match method {
                "克隆" => MirValue::Tuple(vs.clone()),
                "长度" => MirValue::Int(vs.len() as i64),
                _ => return err(format!("类型 `元组` 上不存在方法 `{}`", method)),
            },
            MirValue::Struct { name, fields } => {
                if method == "克隆" {
                    MirValue::Struct {
                        name: name.clone(),
                        fields: fields.clone(),
                    }
                } else {
                    let label = if name == "__闭包" { "闭包" } else { name.as_str() };
                    return err(format!("类型 `{}` 上不存在方法 `{}`", label, method));
                }
            }
            MirValue::Range {
                start,
                end,
                inclusive,
            } => match method {
                "克隆" => MirValue::Range {
                    start: *start,
                    end: *end,
                    inclusive: *inclusive,
                },
                "长度" => {
                    let n = if *inclusive {
                        (*end as i128 - *start as i128 + 1).max(0)
                    } else {
                        (*end as i128 - *start as i128).max(0)
                    };
                    MirValue::Int(n as i64)
                }
                _ => return err(format!("类型 `范围` 上不存在方法 `{}`", method)),
            },
            MirValue::Unit => match method {
                "克隆" => MirValue::Unit,
                _ => return err(format!("类型 `空` 上不存在方法 `{}`", method)),
            },
            MirValue::Ref(_) => {
                return err(format!("类型 `引用` 上不存在方法 `{}`", method));
            }
        };
        if writeback {
            self.write_loc(&loc, val)?;
        }
        Ok(result)
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) mod test_support {
    use crate::{interpret, lower_to_mir, ExecResult, MirModule};
    use xiuyu_ast::*;
    use xiuyu_hir::TypeckOutput;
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
                let mut seg = path(base, 0);
                seg.segments.last_mut().unwrap().generics = generics;
                return TypeExpr {
                    kind: TypeKind::Path(seg),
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
        stmt_let_pat(pat_ident(name, is_mut, pos), is_mut, init, pos)
    }

    pub fn stmt_let_pat(
        pattern: Pattern,
        is_mut: bool,
        init: Option<Expr>,
        pos: usize,
    ) -> Stmt {
        Stmt {
            kind: StmtKind::Let {
                pattern,
                is_mut,
                ty: None,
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

    pub fn build_module(items: Vec<Item>) -> MirModule {
        let p = program(items);
        lower_to_mir(&p, &TypeckOutput::default())
    }

    pub fn run_items(items: Vec<Item>) -> Result<ExecResult, String> {
        let m = build_module(items);
        interpret(&m)
    }

    pub fn run_items_with_args(
        items: Vec<Item>,
        args: Vec<String>,
    ) -> Result<ExecResult, String> {
        let m = build_module(items);
        super::interpret_with_args(&m, false, args)
    }

    pub fn run_ok(items: Vec<Item>) -> ExecResult {
        match run_items(items) {
            Ok(r) => r,
            Err(e) => panic!("程序运行失败: {}", e),
        }
    }

    pub fn run_stdout(items: Vec<Item>) -> String {
        run_ok(items).stdout
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use crate::MirValue;
    use xiuyu_ast::*;

    fn println_call(args: Vec<Expr>, pos: usize) -> Stmt {
        stmt_expr(macro_call("打印行", args, pos), pos)
    }

    #[test]
    fn test_arithmetic_and_function_call() {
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
        let main = main_item(block(
            vec![
                stmt_let(
                    "x",
                    false,
                    Some(call("加法", vec![int(2, 20), int(3, 21)], 22)),
                    23,
                ),
                stmt_let(
                    "y",
                    false,
                    Some(binary(
                        BinOp::Sub,
                        binary(
                            BinOp::Mul,
                            path_expr("x", 30),
                            int(4, 31),
                            32,
                        ),
                        int(1, 33),
                        34,
                    )),
                    35,
                ),
                stmt_expr(
                    if_expr(
                        binary(BinOp::Eq, path_expr("y", 40), int(19, 41), 42),
                        block(
                            vec![println_call(
                                vec![str_lit("{}", 50), path_expr("y", 51)],
                                52,
                            )],
                            None,
                            45,
                        ),
                        None,
                        46,
                    ),
                    47,
                ),
            ],
            None,
            60,
        ));
        let r = run_ok(vec![add, main]);
        assert_eq!(r.stdout, "19\n");
        assert_eq!(r.value, MirValue::Unit);
    }

    #[test]
    fn test_recursive_fibonacci_and_factorial() {
        let fib = fn_item(
            "斐波那契",
            vec![param_typed("n", false, "整64", 1)],
            Some("整64"),
            block(
                vec![
                    stmt_expr(
                        if_expr(
                            binary(BinOp::Le, path_expr("n", 10), int(1, 11), 12),
                            block(
                                vec![stmt_expr(
                                    ret(Some(path_expr("n", 13)), 14),
                                    15,
                                )],
                                None,
                                16,
                            ),
                            None,
                            17,
                        ),
                        18,
                    ),
                    stmt_expr(
                        ret(
                            Some(binary(
                                BinOp::Add,
                                call(
                                    "斐波那契",
                                    vec![binary(
                                        BinOp::Sub,
                                        path_expr("n", 20),
                                        int(1, 21),
                                        22,
                                    )],
                                    23,
                                ),
                                call(
                                    "斐波那契",
                                    vec![binary(
                                        BinOp::Sub,
                                        path_expr("n", 24),
                                        int(2, 25),
                                        26,
                                    )],
                                    27,
                                ),
                                28,
                            )),
                            29,
                        ),
                        30,
                    ),
                ],
                None,
                5,
            ),
            0,
        );
        let factorial = fn_item(
            "阶乘",
            vec![param_typed("n", false, "整64", 1)],
            Some("整64"),
            block(
                vec![
                    stmt_expr(
                        if_expr(
                            binary(BinOp::Le, path_expr("n", 10), int(1, 11), 12),
                            block(
                                vec![stmt_expr(ret(Some(int(1, 13)), 14), 15)],
                                None,
                                16,
                            ),
                            None,
                            17,
                        ),
                        18,
                    ),
                    stmt_expr(
                        ret(
                            Some(binary(
                                BinOp::Mul,
                                path_expr("n", 20),
                                call(
                                    "阶乘",
                                    vec![binary(
                                        BinOp::Sub,
                                        path_expr("n", 21),
                                        int(1, 22),
                                        23,
                                    )],
                                    24,
                                ),
                                25,
                            )),
                            26,
                        ),
                        27,
                    ),
                ],
                None,
                5,
            ),
            0,
        );
        let main = main_item(block(
            vec![
                println_call(
                    vec![
                        str_lit("{}", 40),
                        call("斐波那契", vec![int(10, 41)], 42),
                    ],
                    43,
                ),
                println_call(
                    vec![str_lit("{}", 44), call("阶乘", vec![int(5, 45)], 46)],
                    47,
                ),
            ],
            None,
            48,
        ));
        let r = run_ok(vec![fib, factorial, main]);
        assert_eq!(r.stdout, "55\n120\n");
    }

    #[test]
    fn test_struct_methods_mutate_self() {
        let new_method = fn_decl(
            "新建",
            vec![param_typed("名字", false, "字串", 1)],
            Some("问候者"),
            block(
                vec![stmt_expr(
                    ret(
                        Some(struct_lit(
                            "问候者",
                            vec![
                                ("问候次数", int(0, 2)),
                                ("名字", path_expr("名字", 3)),
                            ],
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
            block(
                vec![
                    stmt_expr(
                        assign(
                            Some(BinOp::Add),
                            field(self_expr(10), "问候次数", 11),
                            int(1, 12),
                            13,
                        ),
                        13,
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
                        19,
                    ),
                ],
                None,
                21,
            ),
            22,
        );
        let count_method = fn_decl(
            "次数",
            vec![param_self(true, false, 1)],
            Some("整64"),
            block(
                vec![stmt_expr(
                    ret(Some(field(self_expr(10), "问候次数", 11)), 12),
                    12,
                )],
                None,
                13,
            ),
            14,
        );
        let items = vec![
            struct_item(
                "问候者",
                vec![("问候次数", "整64"), ("名字", "字串")],
                1,
            ),
            impl_item(
                "问候者",
                vec![new_method, greet_method, count_method],
                2,
            ),
            main_item(block(
                vec![
                    stmt_let(
                        "g",
                        true,
                        Some(call(
                            "问候者::新建",
                            vec![call(
                                "字串::从",
                                vec![str_lit("锈语", 30)],
                                31,
                            )],
                            32,
                        )),
                        33,
                    ),
                    stmt_let(
                        "a",
                        false,
                        Some(method(path_expr("g", 40), "问候", vec![], 41)),
                        42,
                    ),
                    stmt_let(
                        "b",
                        false,
                        Some(method(path_expr("g", 43), "问候", vec![], 44)),
                        45,
                    ),
                    println_call(vec![str_lit("{}", 50), path_expr("a", 51)], 52),
                    println_call(vec![str_lit("{}", 53), path_expr("b", 54)], 55),
                    println_call(
                        vec![
                            str_lit("{}", 56),
                            method(path_expr("g", 57), "次数", vec![], 58),
                        ],
                        59,
                    ),
                ],
                None,
                60,
            )),
        ];
        let r = run_ok(items);
        assert_eq!(
            r.stdout,
            "你好，锈语（第 1 次）\n你好，锈语（第 2 次）\n2\n"
        );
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
                            pat_variant(
                                "形状::圆",
                                vec![pat_ident("半径", false, 11)],
                                12,
                            ),
                            None,
                            binary(
                                BinOp::Mul,
                                binary(
                                    BinOp::Mul,
                                    path_expr("半径", 13),
                                    path_expr("半径", 14),
                                    15,
                                ),
                                int(3, 16),
                                17,
                            ),
                            18,
                        ),
                        arm(
                            pat_variant(
                                "形状::矩形",
                                vec![
                                    pat_ident("宽", false, 19),
                                    pat_ident("高", false, 20),
                                ],
                                21,
                            ),
                            None,
                            binary(
                                BinOp::Mul,
                                path_expr("宽", 22),
                                path_expr("高", 23),
                                24,
                            ),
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
        let items = vec![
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
                    stmt_let(
                        "a",
                        false,
                        Some(call("形状::圆", vec![int(2, 40)], 41)),
                        42,
                    ),
                    stmt_let(
                        "b",
                        false,
                        Some(call(
                            "形状::矩形",
                            vec![int(3, 43), int(4, 44)],
                            45,
                        )),
                        46,
                    ),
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
        ];
        let r = run_ok(items);
        assert_eq!(r.stdout, "12 12 0\n");
    }

    #[test]
    fn test_option_result_methods_and_matching() {
        let items = vec![main_item(block(
            vec![
                stmt_let(
                    "x",
                    false,
                    Some(call("选项::有", vec![int(41, 10)], 11)),
                    12,
                ),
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
                stmt_let(
                    "r",
                    false,
                    Some(call("结果::成功", vec![int(7, 34)], 35)),
                    36,
                ),
                println_call(
                    vec![
                        str_lit("{}", 37),
                        method(path_expr("r", 38), "是成功", vec![], 39),
                    ],
                    40,
                ),
                stmt_expr(
                    match_expr(
                        path_expr("r", 41),
                        vec![
                            arm(
                                pat_variant("结果::成功", vec![pat_ident("v", false, 42)], 43),
                                None,
                                macro_call(
                                    "打印行",
                                    vec![str_lit("成功 {}", 44), path_expr("v", 45)],
                                    46,
                                ),
                                47,
                            ),
                            arm(
                                pat_variant("结果::失败", vec![pat_ident("e", false, 48)], 49),
                                None,
                                macro_call(
                                    "打印行",
                                    vec![str_lit("失败 {}", 50), path_expr("e", 51)],
                                    52,
                                ),
                                53,
                            ),
                        ],
                        54,
                    ),
                    55,
                ),
                stmt_expr(
                    match_expr(
                        path_expr("x", 56),
                        vec![
                            arm(
                                pat_variant("有", vec![pat_ident("v", false, 57)], 58),
                                Some(binary(
                                    BinOp::Gt,
                                    path_expr("v", 59),
                                    int(100, 60),
                                    61,
                                )),
                                macro_call(
                                    "打印行",
                                    vec![str_lit("大 {}", 62), path_expr("v", 63)],
                                    64,
                                ),
                                65,
                            ),
                            arm(
                                pat_variant("有", vec![pat_ident("v", false, 66)], 67),
                                None,
                                macro_call(
                                    "打印行",
                                    vec![str_lit("有 {}", 68), path_expr("v", 69)],
                                    70,
                                ),
                                71,
                            ),
                            arm(
                                pat_variant("无", vec![], 72),
                                None,
                                macro_call("打印行", vec![str_lit("空", 73)], 74),
                                75,
                            ),
                        ],
                        76,
                    ),
                    77,
                ),
                stmt_let(
                    "r2",
                    false,
                    Some(call(
                        "结果::失败",
                        vec![call("字串::从", vec![str_lit("坏了", 78)], 79)],
                        80,
                    )),
                    81,
                ),
                stmt_expr(
                    match_expr(
                        path_expr("r2", 82),
                        vec![
                            arm(
                                pat_variant("结果::成功", vec![pat_wild(83)], 84),
                                None,
                                macro_call("打印行", vec![str_lit("ok", 85)], 86),
                                87,
                            ),
                            arm(
                                pat_variant("结果::失败", vec![pat_ident("msg", false, 88)], 89),
                                None,
                                macro_call(
                                    "打印行",
                                    vec![str_lit("失败: {}", 90), path_expr("msg", 91)],
                                    92,
                                ),
                                93,
                            ),
                        ],
                        94,
                    ),
                    95,
                ),
            ],
            None,
            96,
        ))];
        let r = run_ok(items);
        assert_eq!(
            r.stdout,
            "真\n42\n真\n99\n真\n成功 7\n有 41\n失败: 坏了\n"
        );
    }

    #[test]
    fn test_vector_array_operations() {
        let items = vec![main_item(block(
            vec![
                stmt_let("v", true, Some(call("向量::新建", vec![], 10)), 11),
                stmt_expr(method(path_expr("v", 12), "推入", vec![int(10, 13)], 14), 14),
                stmt_expr(method(path_expr("v", 15), "推入", vec![int(20, 16)], 17), 17),
                stmt_expr(method(path_expr("v", 18), "推入", vec![int(30, 19)], 20), 20),
                println_call(
                    vec![str_lit("{}", 21), method(path_expr("v", 22), "长度", vec![], 23)],
                    24,
                ),
                println_call(
                    vec![str_lit("{}", 25), index(path_expr("v", 26), int(1, 27), 28)],
                    29,
                ),
                stmt_expr(
                    assign(
                        None,
                        index(path_expr("v", 30), int(1, 31), 32),
                        int(25, 33),
                        34,
                    ),
                    35,
                ),
                println_call(
                    vec![
                        str_lit("{}", 36),
                        method(
                            method(path_expr("v", 37), "获取", vec![int(1, 38)], 39),
                            "解包",
                            vec![],
                            40,
                        ),
                    ],
                    41,
                ),
                println_call(
                    vec![
                        str_lit("{}", 42),
                        method(
                            method(path_expr("v", 43), "弹出", vec![], 44),
                            "解包",
                            vec![],
                            45,
                        ),
                    ],
                    46,
                ),
                println_call(
                    vec![str_lit("{}", 47), method(path_expr("v", 48), "长度", vec![], 49)],
                    50,
                ),
                println_call(
                    vec![str_lit("{}", 51), method(path_expr("v", 52), "为空", vec![], 53)],
                    54,
                ),
                println_call(
                    vec![
                        str_lit("{}", 55),
                        method(
                            macro_call("向量", vec![int(1, 56), int(2, 57), int(3, 58)], 59),
                            "长度",
                            vec![],
                            60,
                        ),
                    ],
                    61,
                ),
                stmt_let(
                    "arr",
                    false,
                    Some(array(vec![int(4, 62), int(5, 63), int(6, 64)], 65)),
                    66,
                ),
                println_call(
                    vec![str_lit("{}", 67), index(path_expr("arr", 68), int(2, 69), 70)],
                    71,
                ),
                stmt_let(
                    "rep",
                    false,
                    Some(array_repeat(int(0, 72), int(4, 73), 74)),
                    75,
                ),
                println_call(
                    vec![
                        str_lit("{}", 76),
                        method(path_expr("rep", 77), "长度", vec![], 78),
                    ],
                    79,
                ),
            ],
            None,
            80,
        ))];
        let r = run_ok(items);
        assert_eq!(r.stdout, "3\n20\n25\n30\n2\n假\n3\n6\n4\n");
    }

    #[test]
    fn test_loops_ranges_break_continue() {
        let even_cond = binary(
            BinOp::Eq,
            binary(BinOp::Rem, path_expr("i", 20), int(2, 21), 22),
            int(0, 23),
            24,
        );
        let items = vec![main_item(block(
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
                                        block(
                                            vec![stmt_expr(cont(25), 26)],
                                            None,
                                            27,
                                        ),
                                        None,
                                        28,
                                    ),
                                    29,
                                ),
                                stmt_expr(
                                    assign(
                                        Some(BinOp::Add),
                                        path_expr("和", 30),
                                        path_expr("i", 31),
                                        32,
                                    ),
                                    33,
                                ),
                            ],
                            None,
                            16,
                        ),
                        17,
                    ),
                    18,
                ),
                println_call(vec![str_lit("{}", 34), path_expr("和", 35)], 36),
                stmt_let("n", true, Some(int(0, 37)), 38),
                stmt_expr(
                    while_expr(
                        binary(BinOp::Lt, path_expr("n", 39), int(3, 40), 41),
                        block(
                            vec![stmt_expr(
                                assign(
                                    Some(BinOp::Add),
                                    path_expr("n", 42),
                                    int(1, 43),
                                    44,
                                ),
                                45,
                            )],
                            None,
                            46,
                        ),
                        47,
                    ),
                    48,
                ),
                println_call(vec![str_lit("{}", 49), path_expr("n", 50)], 51),
                stmt_let("k", true, Some(int(0, 52)), 53),
                stmt_let(
                    "结果值",
                    false,
                    Some(loop_expr(
                        block(
                            vec![
                                stmt_expr(
                                    assign(
                                        Some(BinOp::Add),
                                        path_expr("k", 54),
                                        int(1, 55),
                                        56,
                                    ),
                                    57,
                                ),
                                stmt_expr(
                                    if_expr(
                                        binary(
                                            BinOp::Eq,
                                            path_expr("k", 58),
                                            int(5, 59),
                                            60,
                                        ),
                                        block(
                                            vec![stmt_expr(
                                                brk(
                                                    Some(binary(
                                                        BinOp::Mul,
                                                        path_expr("k", 61),
                                                        int(10, 62),
                                                        63,
                                                    )),
                                                    64,
                                                ),
                                                65,
                                            )],
                                            None,
                                            66,
                                        ),
                                        None,
                                        67,
                                    ),
                                    68,
                                ),
                            ],
                            None,
                            69,
                        ),
                        70,
                    )),
                    71,
                ),
                println_call(
                    vec![
                        str_lit("{} {}", 72),
                        path_expr("结果值", 73),
                        path_expr("k", 74),
                    ],
                    75,
                ),
                stmt_let("total", true, Some(int(0, 76)), 77),
                stmt_expr(
                    for_expr(
                        pat_ident("x", false, 78),
                        macro_call(
                            "向量",
                            vec![int(1, 79), int(2, 80), int(3, 81), int(4, 82)],
                            83,
                        ),
                        block(
                            vec![stmt_expr(
                                assign(
                                    Some(BinOp::Add),
                                    path_expr("total", 84),
                                    path_expr("x", 85),
                                    86,
                                ),
                                87,
                            )],
                            None,
                            88,
                        ),
                        89,
                    ),
                    90,
                ),
                println_call(vec![str_lit("{}", 91), path_expr("total", 92)], 93),
            ],
            None,
            94,
        ))];
        let r = run_ok(items);
        assert_eq!(r.stdout, "25\n3\n50 5\n10\n");
    }

    #[test]
    fn test_references_deref_and_mut_functions() {
        let inc = fn_item(
            "加一",
            vec![param_typed("x", false, "&可变 整64", 1)],
            None,
            block(
                vec![stmt_expr(
                    assign(
                        Some(BinOp::Add),
                        deref(path_expr("x", 10), 11),
                        int(1, 12),
                        13,
                    ),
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
                vec![stmt_expr(
                    ret(Some(deref(path_expr("x", 10), 11)), 12),
                    12,
                )],
                None,
                2,
            ),
            0,
        );
        let main = main_item(block(
            vec![
                stmt_let("a", true, Some(int(10, 20)), 21),
                stmt_let("r", false, Some(ref_expr(true, path_expr("a", 22), 23)), 24),
                stmt_expr(
                    assign(
                        Some(BinOp::Add),
                        deref(path_expr("r", 25), 26),
                        int(5, 27),
                        28,
                    ),
                    29,
                ),
                stmt_expr(
                    call(
                        "加一",
                        vec![ref_expr(true, path_expr("a", 30), 31)],
                        32,
                    ),
                    33,
                ),
                println_call(vec![str_lit("{}", 34), path_expr("a", 35)], 36),
                println_call(
                    vec![
                        str_lit("{}", 37),
                        call("读", vec![ref_expr(false, path_expr("a", 38), 39)], 40),
                    ],
                    41,
                ),
                stmt_let("p", false, Some(ref_expr(false, path_expr("a", 42), 43)), 44),
                println_call(
                    vec![str_lit("{}", 45), deref(path_expr("p", 46), 47)],
                    48,
                ),
            ],
            None,
            49,
        ));
        let r = run_ok(vec![inc, read, main]);
        assert_eq!(r.stdout, "16\n16\n16\n");
    }

    #[test]
    fn test_mut_ref_struct_field_method() {
        let translate = fn_item(
            "平移",
            vec![param_typed("p", false, "&可变 点", 1)],
            None,
            block(
                vec![stmt_expr(
                    assign(
                        Some(BinOp::Add),
                        field(path_expr("p", 10), "x", 11),
                        int(10, 12),
                        13,
                    ),
                    14,
                )],
                None,
                2,
            ),
            0,
        );
        let items = vec![
            struct_item("点", vec![("x", "整64"), ("y", "整64")], 1),
            translate,
            main_item(block(
                vec![
                    stmt_let(
                        "p",
                        true,
                        Some(struct_lit(
                            "点",
                            vec![("x", int(5, 20)), ("y", int(2, 21))],
                            22,
                        )),
                        23,
                    ),
                    stmt_expr(
                        call(
                            "平移",
                            vec![ref_expr(true, path_expr("p", 24), 25)],
                            26,
                        ),
                        27,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {}", 28),
                            field(path_expr("p", 29), "x", 30),
                            field(path_expr("p", 31), "y", 32),
                        ],
                        33,
                    ),
                ],
                None,
                34,
            )),
        ];
        let r = run_ok(items);
        assert_eq!(r.stdout, "15 2\n");
    }

    #[test]
    fn test_print_macros_and_formatting() {
        let items = vec![main_item(block(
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
            ],
            None,
            30,
        ))];
        let r = run_ok(items);
        assert_eq!(r.stdout, "你好，2 加 2 等于 4\n[锈语] 'x'\n{}\n");
    }

    #[test]
    fn test_asserts_and_panic() {
        let ok_items = vec![main_item(block(
            vec![
                stmt_expr(
                    macro_call(
                        "断言",
                        vec![binary(BinOp::Gt, int(2, 10), int(1, 11), 12)],
                        13,
                    ),
                    13,
                ),
                stmt_expr(
                    macro_call(
                        "断言相等",
                        vec![binary(BinOp::Add, int(1, 14), int(2, 15), 16), int(3, 17)],
                        18,
                    ),
                    18,
                ),
            ],
            None,
            19,
        ))];
        assert!(run_items(ok_items).is_ok());

        let fail_assert = vec![main_item(block(
            vec![stmt_expr(
                macro_call("断言", vec![boolean(false, 10)], 11),
                11,
            )],
            None,
            12,
        ))];
        let e = run_items(fail_assert).unwrap_err();
        assert!(e.contains("断言失败"), "错误信息: {}", e);

        let fail_eq = vec![main_item(block(
            vec![stmt_expr(
                macro_call("断言相等", vec![int(1, 10), int(2, 11)], 12),
                12,
            )],
            None,
            13,
        ))];
        let e = run_items(fail_eq).unwrap_err();
        assert!(e.contains("断言相等失败"), "错误信息: {}", e);

        let panic_prog = vec![main_item(block(
            vec![stmt_expr(
                macro_call("恐慌", vec![str_lit("炸了", 10)], 11),
                11,
            )],
            None,
            12,
        ))];
        let e = run_items(panic_prog).unwrap_err();
        assert!(e.contains("恐慌") && e.contains("炸了"), "错误信息: {}", e);
    }

    #[test]
    fn test_closures_capture_and_call() {
        let counter_closure = closure(
            false,
            vec![("x", None)],
            block_expr(
                block(
                    vec![stmt_expr(
                        assign(
                            Some(BinOp::Add),
                            path_expr("计数", 20),
                            int(1, 21),
                            22,
                        ),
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
        let items = vec![main_item(block(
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
                    vec![
                        str_lit("{}", 45),
                        call("双倍", vec![int(21, 46)], 47),
                    ],
                    48,
                ),
            ],
            None,
            50,
        ))];
        let r = run_ok(items);
        assert_eq!(r.stdout, "11 22 2\n42\n");
    }

    #[test]
    fn test_tuples_nested_structs_and_arrays() {
        let items = vec![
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
                                (
                                    "起",
                                    struct_lit(
                                        "点",
                                        vec![("x", int(0, 10)), ("y", int(0, 11))],
                                        12,
                                    ),
                                ),
                                (
                                    "终",
                                    struct_lit(
                                        "点",
                                        vec![("x", int(3, 13)), ("y", int(4, 14))],
                                        15,
                                    ),
                                ),
                            ],
                            16,
                        )),
                        17,
                    ),
                    stmt_expr(
                        assign(
                            None,
                            field(field(path_expr("线", 20), "终", 21), "x", 22),
                            int(10, 23),
                            24,
                        ),
                        25,
                    ),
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
                            vec![
                                int(1, 34),
                                call("字串::从", vec![str_lit("hi", 35)], 36),
                                boolean(true, 37),
                            ],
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
                    stmt_let(
                        "arr",
                        true,
                        Some(array(vec![int(1, 48), int(2, 49), int(3, 50)], 51)),
                        52,
                    ),
                    stmt_expr(
                        assign(
                            None,
                            index(path_expr("arr", 53), int(0, 54), 55),
                            int(9, 56),
                            57,
                        ),
                        58,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {}", 59),
                            index(path_expr("arr", 60), int(0, 61), 62),
                            method(path_expr("arr", 63), "长度", vec![], 64),
                        ],
                        65,
                    ),
                    stmt_let(
                        "rep",
                        false,
                        Some(array_repeat(int(0, 66), int(3, 67), 68)),
                        69,
                    ),
                    println_call(
                        vec![
                            str_lit("{}", 70),
                            method(path_expr("rep", 71), "长度", vec![], 72),
                        ],
                        73,
                    ),
                ],
                None,
                74,
            )),
        ];
        let r = run_ok(items);
        assert_eq!(r.stdout, "10 4\n1 hi 真\n9 3\n3\n");
    }

    #[test]
    fn test_string_methods() {
        let items = vec![main_item(block(
            vec![
                stmt_let(
                    "s",
                    true,
                    Some(call("字串::从", vec![str_lit("abc", 10)], 11)),
                    12,
                ),
                println_call(
                    vec![str_lit("{}", 13), method(path_expr("s", 14), "长度", vec![], 15)],
                    16,
                ),
                stmt_expr(
                    method(
                        path_expr("s", 17),
                        "追加",
                        vec![str_lit("def", 18)],
                        19,
                    ),
                    20,
                ),
                println_call(vec![str_lit("{}", 21), path_expr("s", 22)], 23),
                println_call(
                    vec![
                        str_lit("{}", 24),
                        method(path_expr("s", 25), "包含", vec![str_lit("cd", 26)], 27),
                    ],
                    28,
                ),
                println_call(
                    vec![
                        str_lit("{}", 29),
                        method(path_expr("s", 30), "转大写", vec![], 31),
                    ],
                    32,
                ),
                println_call(
                    vec![
                        str_lit("{}", 33),
                        method(path_expr("s", 34), "转小写", vec![], 35),
                    ],
                    36,
                ),
                stmt_let(
                    "t",
                    false,
                    Some(method(path_expr("s", 37), "克隆", vec![], 38)),
                    39,
                ),
                stmt_expr(
                    method(path_expr("s", 40), "追加", vec![str_lit("!", 41)], 42),
                    43,
                ),
                println_call(
                    vec![
                        str_lit("{} {}", 44),
                        path_expr("s", 45),
                        path_expr("t", 46),
                    ],
                    47,
                ),
                println_call(
                    vec![
                        str_lit("{}", 48),
                        method(call("字串::新建", vec![], 49), "为空", vec![], 50),
                    ],
                    51,
                ),
                println_call(
                    vec![
                        str_lit("{}", 52),
                        method(
                            call("字串::从", vec![str_lit("你好", 53)], 54),
                            "长度",
                            vec![],
                            55,
                        ),
                    ],
                    56,
                ),
            ],
            None,
            57,
        ))];
        let r = run_ok(items);
        assert_eq!(
            r.stdout,
            "3\nabcdef\n真\nABCDEF\nabcdef\nabcdef! abcdef\n真\n2\n"
        );
    }

    #[test]
    fn test_short_circuit_casts_and_operators() {
        let never_called = fn_item(
            "不应该调用",
            Vec::new(),
            Some("布尔"),
            block(
                vec![stmt_expr(
                    macro_call("恐慌", vec![str_lit("短路失败", 10)], 11),
                    11,
                )],
                None,
                12,
            ),
            0,
        );
        let items = vec![
            never_called,
            main_item(block(
                vec![
                    stmt_let(
                        "a",
                        false,
                        Some(binary(
                            BinOp::And,
                            boolean(false, 20),
                            call("不应该调用", vec![], 21),
                            22,
                        )),
                        23,
                    ),
                    stmt_let(
                        "b",
                        false,
                        Some(binary(
                            BinOp::Or,
                            boolean(true, 24),
                            call("不应该调用", vec![], 25),
                            26,
                        )),
                        27,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {}", 28),
                            path_expr("a", 29),
                            path_expr("b", 30),
                        ],
                        31,
                    ),
                    stmt_let(
                        "x",
                        false,
                        Some(binary(BinOp::Div, int(7, 32), int(2, 33), 34)),
                        35,
                    ),
                    stmt_let(
                        "y",
                        false,
                        Some(binary(BinOp::Rem, int(7, 36), int(3, 37), 38)),
                        39,
                    ),
                    stmt_let("f", true, Some(int(1, 40)), 41),
                    stmt_expr(
                        assign(Some(BinOp::Add), path_expr("f", 42), int(2, 43), 44),
                        45,
                    ),
                    stmt_expr(
                        assign(Some(BinOp::Sub), path_expr("f", 46), int(1, 47), 48),
                        49,
                    ),
                    stmt_expr(
                        assign(Some(BinOp::Mul), path_expr("f", 50), int(5, 51), 52),
                        53,
                    ),
                    stmt_expr(
                        assign(Some(BinOp::Div), path_expr("f", 54), int(2, 55), 56),
                        57,
                    ),
                    stmt_expr(
                        assign(Some(BinOp::Rem), path_expr("f", 58), int(6, 59), 60),
                        61,
                    ),
                    println_call(
                        vec![
                            str_lit("{} {} {}", 62),
                            path_expr("x", 63),
                            path_expr("y", 64),
                            path_expr("f", 65),
                        ],
                        66,
                    ),
                    stmt_let("转换", false, Some(cast(float(3.9, 67), "整64", 68)), 69),
                    stmt_let("反向", false, Some(cast(int(42, 70), "浮64", 71)), 72),
                    stmt_let("串", false, Some(cast(int(42, 73), "字串", 74)), 75),
                    println_call(
                        vec![
                            str_lit("{} {} {}", 76),
                            path_expr("转换", 77),
                            path_expr("反向", 78),
                            path_expr("串", 79),
                        ],
                        80,
                    ),
                    stmt_let(
                        "位",
                        false,
                        Some(binary(
                            BinOp::BitOr,
                            binary(BinOp::BitAnd, int(5, 81), int(3, 82), 83),
                            binary(BinOp::Shl, int(1, 84), int(4, 85), 86),
                            87,
                        )),
                        88,
                    ),
                    println_call(vec![str_lit("{}", 89), path_expr("位", 90)], 91),
                ],
                None,
                92,
            )),
        ];
        let r = run_ok(items);
        assert_eq!(r.stdout, "假 真\n3 1 5\n3 42 42\n17\n");
    }

    #[test]
    fn test_constants_and_statics() {
        let items = vec![
            const_item("基准", "整64", int(100, 10), 11),
            static_item("计数", "整64", int(1, 12), 13),
            main_item(block(
                vec![println_call(
                    vec![
                        str_lit("{}", 20),
                        binary(BinOp::Add, path_expr("基准", 21), path_expr("计数", 22), 23),
                    ],
                    24,
                )],
                None,
                25,
            )),
        ];
        let r = run_ok(items);
        assert_eq!(r.stdout, "101\n");
    }

    #[test]
    fn test_runtime_error_messages_are_chinese() {
        let unwrap_none = vec![main_item(block(
            vec![stmt_expr(
                method(path_expr("选项::无", 10), "解包", vec![], 11),
                12,
            )],
            None,
            13,
        ))];
        let e = run_items(unwrap_none).unwrap_err();
        assert!(e.contains("解包"), "错误信息: {}", e);

        let oob = vec![main_item(block(
            vec![
                stmt_let(
                    "v",
                    false,
                    Some(macro_call("向量", vec![int(1, 20), int(2, 21)], 22)),
                    23,
                ),
                println_call(
                    vec![str_lit("{}", 24), index(path_expr("v", 25), int(5, 26), 27)],
                    28,
                ),
            ],
            None,
            29,
        ))];
        let e = run_items(oob).unwrap_err();
        assert!(e.contains("下标越界"), "错误信息: {}", e);

        let unknown_method = vec![main_item(block(
            vec![
                stmt_let("s", false, Some(int(1, 29)), 30),
                stmt_expr(
                    method(path_expr("s", 31), "不存在", vec![], 32),
                    33,
                ),
            ],
            None,
            34,
        ))];
        let e = run_items(unknown_method).unwrap_err();
        assert!(e.contains("不存在方法"), "错误信息: {}", e);
    }

    #[test]
    fn test_string_byte_methods() {
        let items = vec![main_item(block(
            vec![
                stmt_let(
                    "s",
                    true,
                    Some(call("字串::从", vec![str_lit("a你", 1)], 2)),
                    3,
                ),
                println_call(
                    vec![
                        str_lit("{}", 4),
                        method(path_expr("s", 5), "字节长", vec![], 6),
                    ],
                    7,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {}", 8),
                        method(path_expr("s", 9), "按字节取", vec![int(0, 10)], 11),
                        method(path_expr("s", 12), "按字节取", vec![int(1, 13)], 14),
                        method(path_expr("s", 15), "按字节取", vec![int(4, 16)], 17),
                        method(path_expr("s", 18), "按字节取", vec![int(-1, 19)], 20),
                    ],
                    21,
                ),
                println_call(
                    vec![
                        str_lit("[{}][{}][{}][{}][{}]", 22),
                        method(path_expr("s", 23), "切片", vec![int(0, 24), int(1, 25)], 26),
                        method(path_expr("s", 27), "切片", vec![int(0, 28), int(4, 29)], 30),
                        method(path_expr("s", 31), "切片", vec![int(1, 32), int(2, 33)], 34),
                        method(path_expr("s", 35), "切片", vec![int(2, 36), int(1, 37)], 38),
                        method(path_expr("s", 39), "切片", vec![int(0, 40), int(5, 41)], 42),
                    ],
                    43,
                ),
                stmt_expr(
                    method(path_expr("s", 44), "推入字节", vec![int(66, 45)], 46),
                    47,
                ),
                stmt_expr(
                    method(path_expr("s", 48), "推入字节", vec![int(200, 49)], 50),
                    51,
                ),
                stmt_expr(
                    method(path_expr("s", 52), "推入字节", vec![int(-3, 53)], 54),
                    55,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {}", 56),
                        path_expr("s", 57),
                        method(path_expr("s", 58), "等于", vec![str_lit("a你B", 59)], 60),
                        method(path_expr("s", 61), "等于", vec![str_lit("a你", 62)], 63),
                    ],
                    64,
                ),
                stmt_expr(
                    method(path_expr("s", 65), "追加", vec![str_lit("!", 66)], 67),
                    68,
                ),
                println_call(
                    vec![
                        str_lit("{} {}", 69),
                        method(path_expr("s", 70), "包含", vec![str_lit("B!", 71)], 72),
                        method(path_expr("s", 73), "字节长", vec![], 74),
                    ],
                    75,
                ),
            ],
            None,
            76,
        ))];
        let r = run_ok(items);
        assert_eq!(
            r.stdout,
            "4\n97 228 -1 -1\n[a][a你][][][]\na你B 真 假\n真 6\n"
        );
    }

    #[test]
    fn test_global_conversions_and_exit() {
        let items = vec![main_item(block(
            vec![
                println_call(
                    vec![
                        str_lit("{} {} {}", 1),
                        call("整64转字串", vec![int(-123, 2)], 3),
                        call("整64转字串", vec![int(0, 4)], 5),
                        call("整64转字串", vec![int(9223372036854775807i128, 6)], 7),
                    ],
                    8,
                ),
                println_call(
                    vec![
                        str_lit("{} {} {} {} {}", 9),
                        call("字串转整64", vec![str_lit("42", 10)], 11),
                        call("字串转整64", vec![str_lit("-17", 12)], 13),
                        call("字串转整64", vec![str_lit("abc", 14)], 15),
                        call(
                            "字串转整64",
                            vec![str_lit("999999999999999999999999", 16)],
                            17,
                        ),
                        call("字串转整64", vec![str_lit("", 18)], 19),
                    ],
                    20,
                ),
                println_call(vec![str_lit("before", 21)], 22),
                stmt_expr(call("退出", vec![int(7, 23)], 24), 25),
                println_call(vec![str_lit("after", 26)], 27),
            ],
            None,
            28,
        ))];
        let r = run_ok(items);
        assert_eq!(r.exit_code, 7);
        assert_eq!(
            r.stdout,
            "-123 0 9223372036854775807\n42 -17 0 0 0\nbefore\n"
        );
    }

    #[test]
    fn test_exit_propagates_through_function_and_loop() {
        let stopper = fn_item(
            "停",
            vec![param_typed("码", false, "整64", 1)],
            Some("空"),
            block(
                vec![
                    stmt_expr(call("退出", vec![path_expr("码", 2)], 3), 4),
                    println_call(vec![str_lit("不可达", 5)], 6),
                ],
                None,
                7,
            ),
            8,
        );
        let items = vec![
            stopper,
            main_item(block(
                vec![
                    stmt_let("i", true, Some(int(0, 10)), 11),
                    stmt_expr(
                        while_expr(
                            binary(BinOp::Lt, path_expr("i", 12), int(5, 13), 14),
                            block(
                                vec![
                                    stmt_expr(call("停", vec![int(42, 15)], 16), 17),
                                    stmt_expr(
                                        assign(
                                            Some(BinOp::Add),
                                            path_expr("i", 18),
                                            int(1, 19),
                                            20,
                                        ),
                                        21,
                                    ),
                                ],
                                None,
                                22,
                            ),
                            23,
                        ),
                        24,
                    ),
                    println_call(vec![str_lit("循环结束", 25)], 26),
                ],
                None,
                27,
            )),
        ];
        let r = run_ok(items);
        assert_eq!(r.exit_code, 42);
        assert_eq!(r.stdout, "");
    }

    #[test]
    fn test_command_line_args_builtin() {
        let items = vec![main_item(block(
            vec![
                stmt_let(
                    "argv",
                    false,
                    Some(call("命令行参数", vec![], 1)),
                    2,
                ),
                println_call(
                    vec![
                        str_lit("{}", 3),
                        method(path_expr("argv", 4), "长度", vec![], 5),
                    ],
                    6,
                ),
                println_call(
                    vec![
                        str_lit("{}|{}", 7),
                        index(path_expr("argv", 8), int(0, 9), 10),
                        index(path_expr("argv", 11), int(2, 12), 13),
                    ],
                    14,
                ),
            ],
            None,
            15,
        ))];
        let r = run_items_with_args(
            items,
            vec![
                "程序名".to_string(),
                "甲".to_string(),
                "b c".to_string(),
            ],
        )
        .expect("运行失败");
        assert_eq!(r.exit_code, 0);
        assert_eq!(r.stdout, "3\n程序名|b c\n");
    }

    #[test]
    fn test_file_io_builtins() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = format!("{}_{}", std::process::id(), id);
        let path = std::env::temp_dir().join(format!("xiuyu_mir_io_{}.txt", base));
        let missing = std::env::temp_dir().join(format!("xiuyu_mir_missing_{}.txt", base));
        let bad_parent = std::env::temp_dir().join(format!("xiuyu_mir_bad_dir_{}", base));
        let bad = bad_parent.join("x.txt");
        let path_s = path.to_string_lossy().to_string();
        let missing_s = missing.to_string_lossy().to_string();
        let bad_s = bad.to_string_lossy().to_string();

        let items = vec![main_item(block(
            vec![
                stmt_let(
                    "w",
                    false,
                    Some(call(
                        "写文件",
                        vec![str_lit(&path_s, 1), str_lit("你好\n锈语", 2)],
                        3,
                    )),
                    4,
                ),
                println_call(
                    vec![
                        str_lit("{}", 5),
                        method(path_expr("w", 6), "是成功", vec![], 7),
                    ],
                    8,
                ),
                stmt_let(
                    "r",
                    false,
                    Some(call("读文件", vec![str_lit(&path_s, 9)], 10)),
                    11,
                ),
                println_call(
                    vec![
                        str_lit("{}", 12),
                        method(path_expr("r", 13), "是成功", vec![], 14),
                    ],
                    15,
                ),
                println_call(
                    vec![
                        str_lit("{}", 16),
                        method(path_expr("r", 17), "解包", vec![], 18),
                    ],
                    19,
                ),
                stmt_let(
                    "r2",
                    false,
                    Some(call("读文件", vec![str_lit(&missing_s, 20)], 21)),
                    22,
                ),
                println_call(
                    vec![
                        str_lit("{}", 23),
                        method(path_expr("r2", 24), "是失败", vec![], 25),
                    ],
                    26,
                ),
                stmt_let(
                    "w2",
                    false,
                    Some(call(
                        "写文件",
                        vec![str_lit(&bad_s, 27), str_lit("x", 28)],
                        29,
                    )),
                    30,
                ),
                println_call(
                    vec![
                        str_lit("{}", 31),
                        method(path_expr("w2", 32), "是失败", vec![], 33),
                    ],
                    34,
                ),
            ],
            None,
            35,
        ))];
        let result = run_items(items);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&bad_parent);
        let r = result.expect("文件读写程序运行失败");
        assert_eq!(r.exit_code, 0);
        assert_eq!(r.stdout, "真\n真\n你好\n锈语\n真\n真\n");
        assert!(!missing.exists());
        assert!(!bad.exists());
    }

    #[test]
    fn test_call_command_builtin() {
        let child_args = if cfg!(windows) {
            array(
                vec![
                    str_lit("/C", 10),
                    str_lit("exit", 11),
                    str_lit("3", 12),
                ],
                13,
            )
        } else {
            array(vec![str_lit("-c", 10), str_lit("exit 3", 11)], 12)
        };
        let shell_prog = if cfg!(windows) { "cmd" } else { "sh" };
        let items = vec![main_item(block(
            vec![
                stmt_let(
                    "r1",
                    false,
                    Some(call(
                        "调用命令",
                        vec![
                            str_lit("xiuyu_missing_program_xyz_12345", 1),
                            array(vec![], 2),
                        ],
                        3,
                    )),
                    4,
                ),
                println_call(vec![str_lit("{}", 5), path_expr("r1", 6)], 7),
                stmt_let(
                    "r2",
                    false,
                    Some(call(
                        "调用命令",
                        vec![str_lit(shell_prog, 8), child_args],
                        9,
                    )),
                    14,
                ),
                println_call(vec![str_lit("{}", 15), path_expr("r2", 16)], 17),
            ],
            None,
            18,
        ))];
        let r = run_ok(items);
        assert_eq!(r.exit_code, 0);
        assert_eq!(r.stdout, "-1\n3\n");
    }

    #[test]
    fn test_closure_and_while_with_nested_blocks() {
        let items = vec![main_item(block(
            vec![
                stmt_let("s", true, Some(int(0, 10)), 11),
                stmt_let(
                    "i",
                    true,
                    Some(int(0, 12)),
                    13,
                ),
                stmt_expr(
                    while_expr(
                        binary(BinOp::Lt, path_expr("i", 14), int(5, 15), 16),
                        block(
                            vec![
                                stmt_expr(
                                    assign(
                                        Some(BinOp::Add),
                                        path_expr("s", 17),
                                        path_expr("i", 18),
                                        19,
                                    ),
                                    20,
                                ),
                                stmt_expr(
                                    assign(
                                        Some(BinOp::Add),
                                        path_expr("i", 21),
                                        int(1, 22),
                                        23,
                                    ),
                                    24,
                                ),
                            ],
                            None,
                            25,
                        ),
                        26,
                    ),
                    27,
                ),
                println_call(
                    vec![
                        str_lit("{}", 28),
                        path_expr("s", 29),
                    ],
                    30,
                ),
            ],
            None,
            31,
        ))];
        let r = run_ok(items);
        assert_eq!(r.stdout, "10\n");
    }
}
