//! Rust (`.rs`) -> 锈语 (`.xy`) 逆向转译器。
//!
//! 采用词法级安全扫描：完整保留字符串、字符字面量、原始字符串、行注释与块注释，
//! 仅转换标识符 token 级别的 Rust 关键字、内置类型、常用宏与内建方法。

fn map_keyword(word: &str) -> Option<&'static str> {
    match word {
        "fn" => Some("函数"),
        "let" => Some("让"),
        "mut" => Some("可变"),
        "const" => Some("常量"),
        "static" => Some("静态"),
        "struct" => Some("结构"),
        "enum" => Some("枚举"),
        "trait" => Some("特质"),
        "impl" => Some("实现"),
        "type" => Some("类型"),
        "mod" => Some("模块"),
        "use" => Some("使用"),
        "as" => Some("作为"),
        "pub" => Some("公开"),
        "if" => Some("如果"),
        "else" => Some("否则"),
        "match" => Some("匹配"),
        "loop" => Some("循环"),
        "while" => Some("当"),
        "in" => Some("在"),
        "return" => Some("返回"),
        "break" => Some("跳出"),
        "continue" => Some("继续"),
        "true" => Some("真"),
        "false" => Some("假"),
        "self" => Some("自身"),
        "Self" => Some("本型"),
        "unsafe" => Some("不安全"),
        "async" => Some("异步"),
        "await" => Some("等待"),
        "where" => Some("其中"),
        "move" => Some("移动"),
        "ref" => Some("引用"),
        _ => None,
    }
}

fn map_type(word: &str) -> Option<&'static str> {
    match word {
        "i8" => Some("整8"),
        "i16" => Some("整16"),
        "i32" => Some("整32"),
        "i64" => Some("整64"),
        "isize" => Some("整长"),
        "u8" => Some("无8"),
        "u16" => Some("无16"),
        "u32" => Some("无32"),
        "u64" => Some("无64"),
        "usize" => Some("无长"),
        "f32" => Some("浮32"),
        "f64" => Some("浮64"),
        "bool" => Some("布尔"),
        "char" => Some("字符"),
        "str" => Some("串片"),
        "String" => Some("字串"),
        "Vec" => Some("向量"),
        "Box" => Some("箱"),
        "Option" => Some("选项"),
        "Result" => Some("结果"),
        _ => None,
    }
}

fn map_variant(word: &str) -> Option<&'static str> {
    match word {
        "Some" => Some("有"),
        "None" => Some("无"),
        "Ok" => Some("成功"),
        "Err" => Some("失败"),
        _ => None,
    }
}

fn map_macro(word: &str) -> Option<&'static str> {
    match word {
        "println" => Some("打印行"),
        "print" => Some("打印"),
        "format" => Some("格式化"),
        "vec" => Some("向量"),
        "assert" => Some("断言"),
        "assert_eq" => Some("断言相等"),
        "panic" => Some("恐慌"),
        _ => None,
    }
}

fn map_method(word: &str) -> Option<&'static str> {
    match word {
        "len" => Some("长度"),
        "clone" => Some("克隆"),
        "push_str" => Some("追加"),
        "contains" => Some("包含"),
        "is_empty" => Some("为空"),
        "push" => Some("推入"),
        "pop" => Some("弹出"),
        "is_some" => Some("是有"),
        "is_none" => Some("是无"),
        "unwrap" => Some("解包"),
        "unwrap_or" => Some("解包或"),
        "is_ok" => Some("是成功"),
        "is_err" => Some("是失败"),
        "to_string" => Some("转为字串"),
        "to_uppercase" => Some("转大写"),
        "to_lowercase" => Some("转小写"),
        "clear" => Some("清空"),
        "reverse" => Some("反转"),
        "sort" => Some("排序"),
        "first" => Some("首"),
        "last" => Some("尾"),
        "get" => Some("获取"),
        "insert" => Some("插入"),
        "remove" => Some("移除"),
        _ => None,
    }
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn copy_normal_string(chars: &[char], i: &mut usize, out: &mut String) {
    // 假定 chars[*i] == '"'
    out.push(chars[*i]);
    *i += 1;
    while *i < chars.len() {
        let c = chars[*i];
        out.push(c);
        *i += 1;
        if c == '\\' && *i < chars.len() {
            out.push(chars[*i]);
            *i += 1;
        } else if c == '"' {
            break;
        }
    }
}

fn copy_char_literal(chars: &[char], i: &mut usize, out: &mut String) {
    // 假定 chars[*i] == '\''
    out.push(chars[*i]);
    *i += 1;
    while *i < chars.len() {
        let c = chars[*i];
        out.push(c);
        *i += 1;
        if c == '\\' && *i < chars.len() {
            out.push(chars[*i]);
            *i += 1;
        } else if c == '\'' {
            break;
        }
    }
}

fn copy_raw_string(chars: &[char], i: &mut usize, hashes: usize, out: &mut String) {
    // 开头的 `r###"` 已写入，`*i` 指向字符串内容。
    while *i < chars.len() {
        let c = chars[*i];
        out.push(c);
        *i += 1;
        if c == '"' {
            let mut matched = 0usize;
            while matched < hashes
                && *i + matched < chars.len()
                && chars[*i + matched] == '#'
            {
                matched += 1;
            }
            if matched == hashes {
                for _ in 0..hashes {
                    out.push('#');
                }
                *i += hashes;
                break;
            }
        }
    }
}

fn for_is_loop(chars: &[char], start: usize) -> bool {
    // 向后扫描到 `{`、`;`、`=` 或换行；若在此之前遇到单词 `in`，则为 for-in 循环。
    let mut j = start;
    while j < chars.len() {
        let c = chars[j];
        if c == '{' || c == ';' || c == '=' || c == '\n' {
            return false;
        }
        if is_ident_start(c) {
            let mut k = j;
            let mut w = String::new();
            while k < chars.len() && is_ident_continue(chars[k]) {
                w.push(chars[k]);
                k += 1;
            }
            if w == "in" {
                return true;
            }
            j = k;
        } else {
            j += 1;
        }
    }
    false
}

fn output_prev_segment_before_colons(out: &str) -> Option<String> {
    let trimmed = out.trim_end();
    if !trimmed.ends_with("::") {
        return None;
    }
    let before = &trimmed[..trimmed.len() - 2];
    let seg: String = before
        .chars()
        .rev()
        .take_while(|c| is_ident_continue(*c))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if seg.is_empty() {
        None
    } else {
        Some(seg)
    }
}

pub fn transpile_rs_to_xiuyu(rs_source: &str) -> String {
    let chars: Vec<char> = rs_source.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(rs_source.len());
    let mut i = 0usize;
    let mut after_dot = false;
    let mut pending_fn_main = false;

    while i < n {
        let c = chars[i];

        // 空白
        if c.is_whitespace() {
            out.push(c);
            i += 1;
            continue;
        }

        // 行注释
        if c == '/' && i + 1 < n && chars[i + 1] == '/' {
            while i < n && chars[i] != '\n' {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }

        // 块注释（支持嵌套）
        if c == '/' && i + 1 < n && chars[i + 1] == '*' {
            let mut depth = 0i32;
            loop {
                if i >= n {
                    break;
                }
                if i + 1 < n && chars[i] == '/' && chars[i + 1] == '*' {
                    depth += 1;
                    out.push('/');
                    out.push('*');
                    i += 2;
                } else if i + 1 < n && chars[i] == '*' && chars[i + 1] == '/' {
                    depth -= 1;
                    out.push('*');
                    out.push('/');
                    i += 2;
                    if depth <= 0 {
                        break;
                    }
                } else {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            continue;
        }

        // 属性 #[...] / #![...]
        if c == '#' {
            let mut j = i + 1;
            if j < n && chars[j] == '!' {
                j += 1;
            }
            if j < n && chars[j] == '[' {
                let mut depth = 0i32;
                let mut k = j;
                while k < n {
                    let ch = chars[k];
                    if ch == '"' {
                        k += 1;
                        while k < n {
                            if chars[k] == '\\' {
                                k += 2;
                                continue;
                            }
                            if chars[k] == '"' {
                                k += 1;
                                break;
                            }
                            k += 1;
                        }
                        continue;
                    }
                    if ch == '[' {
                        depth += 1;
                    } else if ch == ']' {
                        depth -= 1;
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    k += 1;
                }
                i = k;
                pending_fn_main = false;
                continue;
            }
        }

        // 原始字符串 r"..." / r#"..."# / br#"..."#
        if c == 'r' || (c == 'b' && i + 1 < n && chars[i + 1] == 'r') {
            let base = if c == 'b' { i + 1 } else { i };
            let mut j = base + 1;
            let mut hashes = 0usize;
            while j < n && chars[j] == '#' {
                hashes += 1;
                j += 1;
            }
            if j < n && chars[j] == '"' {
                for &ch in &chars[i..=j] {
                    out.push(ch);
                }
                i = j + 1;
                copy_raw_string(&chars, &mut i, hashes, &mut out);
                after_dot = false;
                pending_fn_main = false;
                continue;
            }
            if c == 'r' && hashes == 1 && j < n && is_ident_start(chars[j]) {
                // Rust 原始标识符 r#ident
                out.push('r');
                out.push('#');
                i = base + 2;
                while i < n && is_ident_continue(chars[i]) {
                    out.push(chars[i]);
                    i += 1;
                }
                after_dot = false;
                pending_fn_main = false;
                continue;
            }
        }

        // 字节字符串 b"..."
        if c == 'b' && i + 1 < n && chars[i + 1] == '"' {
            out.push('b');
            i += 1;
            copy_normal_string(&chars, &mut i, &mut out);
            after_dot = false;
            pending_fn_main = false;
            continue;
        }

        // 普通字符串
        if c == '"' {
            copy_normal_string(&chars, &mut i, &mut out);
            after_dot = false;
            pending_fn_main = false;
            continue;
        }

        // 字节字符 b'x'
        if c == 'b' && i + 1 < n && chars[i + 1] == '\'' {
            out.push('b');
            i += 1;
            copy_char_literal(&chars, &mut i, &mut out);
            after_dot = false;
            pending_fn_main = false;
            continue;
        }

        // 字符字面量 vs 生命周期
        if c == '\'' {
            let is_char = if i + 1 < n && chars[i + 1] == '\\' {
                true
            } else {
                i + 2 < n && chars[i + 2] == '\''
            };
            if is_char {
                copy_char_literal(&chars, &mut i, &mut out);
            } else {
                out.push('\'');
                i += 1;
                while i < n && is_ident_continue(chars[i]) {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            after_dot = false;
            pending_fn_main = false;
            continue;
        }

        // 数字字面量（原样保留，避免把小数点误判为成员访问）
        if c.is_ascii_digit() {
            while i < n {
                let ch = chars[i];
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    out.push(ch);
                    i += 1;
                } else if ch == '.'
                    && i + 1 < n
                    && chars[i + 1].is_ascii_digit()
                    && !(i + 1 < n && chars[i + 1] == '.')
                {
                    out.push('.');
                    i += 1;
                } else {
                    break;
                }
            }
            after_dot = false;
            pending_fn_main = false;
            continue;
        }

        // 标识符 / 关键字 / 宏 / 方法
        if is_ident_start(c) {
            let start = i;
            let mut word = String::new();
            while i < n && is_ident_continue(chars[i]) {
                word.push(chars[i]);
                i += 1;
            }

            // 宏调用检测：标识符后紧跟 `!`
            if i < n && chars[i] == '!' {
                if let Some(m) = map_macro(&word) {
                    out.push_str(m);
                    after_dot = false;
                    pending_fn_main = false;
                    continue;
                }
            }

            if after_dot && i < n && chars[i] == '(' {
                if let Some(m) = map_method(&word) {
                    out.push_str(m);
                    after_dot = false;
                    pending_fn_main = false;
                    continue;
                }
            }
            if after_dot && word == "await" {
                out.push_str("等待");
                after_dot = false;
                pending_fn_main = false;
                continue;
            }

            if pending_fn_main {
                if word == "main" {
                    out.push('主');
                    pending_fn_main = false;
                    after_dot = false;
                    continue;
                }
                if word == "new" {
                    out.push_str("新建");
                    pending_fn_main = false;
                    after_dot = false;
                    continue;
                }
            }
            pending_fn_main = false;

            if word == "fn" {
                out.push_str("函数");
                pending_fn_main = true;
                after_dot = false;
                continue;
            }

            if word == "for" {
                if for_is_loop(&chars, i) {
                    out.push_str("对于");
                } else {
                    out.push('为');
                }
                after_dot = false;
                continue;
            }

            if !after_dot {
                if (word == "from" || word == "new")
                    && (output_prev_segment_before_colons(&out).is_some()
                        || out.trim_end().ends_with("::"))
                    {
                        if word == "from" {
                            out.push('从');
                            after_dot = false;
                            continue;
                        }
                        if word == "new" {
                            out.push_str("新建");
                            after_dot = false;
                            continue;
                        }
                    }
                if let Some(m) = map_keyword(&word) {
                    out.push_str(m);
                    after_dot = false;
                    continue;
                }
                if let Some(m) = map_type(&word) {
                    out.push_str(m);
                    after_dot = false;
                    continue;
                }
                if let Some(m) = map_variant(&word) {
                    out.push_str(m);
                    after_dot = false;
                    continue;
                }
            }
            out.push_str(&word);
            after_dot = false;
            let _ = start;
            continue;
        }

        // 标点与其他字符
        if c == '.' {
            // 检查是否为范围运算符 `..` / `..=`
            if i + 1 < n && chars[i + 1] == '.' {
                out.push('.');
                out.push('.');
                i += 2;
                if i < n && chars[i] == '=' {
                    out.push('=');
                    i += 1;
                }
                after_dot = false;
                pending_fn_main = false;
                continue;
            }
            after_dot = true;
            out.push('.');
            i += 1;
            pending_fn_main = false;
            continue;
        }

        after_dot = false;
        pending_fn_main = false;
        out.push(c);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_keywords_types_macros_main() {
        let src = r#"fn main() {
    let mut x: i64 = 10;
    let s = String::from("hi");
    println!("x = {}", x);
    let v = vec![1, 2, 3];
    if x > 0 {
        print!("{}", s.len());
    }
}"#;
        let out = transpile_rs_to_xiuyu(src);
        assert!(out.contains("函数 主()"));
        assert!(out.contains("让 可变 x: 整64 = 10;"));
        assert!(out.contains("字串::从(\"hi\")"));
        assert!(out.contains("打印行!(\"x = {}\", x);"));
        assert!(out.contains("向量![1, 2, 3]"));
        assert!(out.contains("如果 x > 0"));
        assert!(out.contains("打印!(\"{}\", s.长度());"));
        assert!(!out.contains("fn main"));
        assert!(!out.contains("println!"));
        assert!(!out.contains("String::from"));
        assert!(!out.contains("let mut"));
    }

    #[test]
    fn test_impl_trait_for_and_loops_for_disambiguation() {
        let src = r#"impl Display for Point {
    fn fmt(&self) {
        for x in 0..10 {
            if x == 3 { break; } else { continue; }
        }
        for (a, b) in pairs {
            while a < b { loop { return; } }
        }
    }
}
trait Greet<T> where T: Clone {
    fn hello(&mut self, x: T) -> bool;
}"#;
        let out = transpile_rs_to_xiuyu(src);
        assert!(out.contains("实现 Display 为 Point"));
        assert!(out.contains("函数 fmt(&自身)"));
        assert!(out.contains("对于 x 在 0..10"));
        assert!(out.contains("对于 (a, b) 在 pairs"));
        assert!(out.contains("当 a < b"));
        assert!(out.contains("循环"));
        assert!(out.contains("特质 Greet<T> 其中 T: Clone"));
        assert!(out.contains("函数 hello(&可变 自身, x: T) -> 布尔;"));
        assert!(!out.contains(" for "));
    }

    #[test]
    fn test_strings_chars_comments_and_raw_strings_preserved() {
        let src = r##"// fn main() { let mut x = 1; }
/* 块注释 let fn impl for /* 嵌套 mut */ struct */
fn main() {
    let s = "fn main() { let mut x = 1; } println!(\"{}\", 1);";
    let c = 'a';
    let q = '\'';
    let r = r#"fn main let mut println!"#;
    let b = b"let";
    let n = 1..=5;
    let m = 1.5;
}"##;
        let out = transpile_rs_to_xiuyu(src);
        // 注释与字面量内容原样保留
        assert!(out.contains("// fn main() { let mut x = 1; }"));
        assert!(out.contains("/* 块注释 let fn impl for /* 嵌套 mut */ struct */"));
        assert!(out.contains(r#""fn main() { let mut x = 1; } println!(\"{}\", 1);""#));
        assert!(out.contains("'a'"));
        assert!(out.contains("'\\''"));
        assert!(out.contains(r##"r#"fn main let mut println!"#"##));
        assert!(out.contains("b\"let\""));
        // 外部代码仍被转换
        assert!(out.contains("函数 主()"));
        assert!(out.contains("让 s ="));
        assert!(out.contains("让 c ="));
        assert!(out.contains("让 r ="));
        assert!(out.contains("1..=5"));
        assert!(out.contains("1.5"));
    }

    #[test]
    fn test_options_results_and_methods_mapping() {
        let src = r#"fn demo(v: &mut Vec<i32>, s: &mut String) -> Result<i32, String> {
    let a: Option<i32> = Some(1);
    let b: Option<i32> = None;
    let r: Result<i32, String> = Ok(1);
    let e: Result<i32, String> = Err(String::from("bad"));
    if a.is_some() && b.is_none() {
        let x = a.unwrap_or(0);
        s.push_str("x");
        let _ = s.contains("x");
        v.push(x);
        let _ = v.pop();
        let _ = v.is_empty();
        let _ = s.clone();
        let _ = s.len();
    }
    if r.is_ok() && e.is_err() {
        return Ok(a.unwrap());
    }
    Err(String::new())
}"#;
        let out = transpile_rs_to_xiuyu(src);
        assert!(out.contains("函数 demo(v: &可变 向量<整32>, s: &可变 字串) -> 结果<整32, 字串>"));
        assert!(out.contains("让 a: 选项<整32> = 有(1);"));
        assert!(out.contains("让 b: 选项<整32> = 无;"));
        assert!(out.contains("让 r: 结果<整32, 字串> = 成功(1);"));
        assert!(out.contains("让 e: 结果<整32, 字串> = 失败(字串::从(\"bad\"));"));
        assert!(out.contains("a.是有() && b.是无()"));
        assert!(out.contains("a.解包或(0)"));
        assert!(out.contains("s.追加(\"x\")"));
        assert!(out.contains("s.包含(\"x\")"));
        assert!(out.contains("v.推入(x)"));
        assert!(out.contains("v.弹出()"));
        assert!(out.contains("v.为空()"));
        assert!(out.contains("s.克隆()"));
        assert!(out.contains("s.长度()"));
        assert!(out.contains("r.是成功() && e.是失败()"));
        assert!(out.contains("返回 成功(a.解包())"));
        assert!(out.contains("失败(字串::新建())"));
    }

    #[test]
    fn test_macros_keywords_attributes_and_self() {
        let src = r##"#![allow(dead_code)]
#[derive(Debug, Clone)]
struct Foo<T> {
    value: T,
}
impl Foo<i64> {
    pub fn new(v: i64) -> Self {
        Self { value: v }
    }
    async unsafe fn work(&self, x: &mut i64) -> i64 {
        let f = move |y| y + *x;
        let c = format!("{}", self.value);
        assert!(true);
        assert_eq!(1, 2);
        if false { panic!("boom"); }
        let t = r#"type"#;
        let a = self.value.await;
        let b = unsafe { 1 };
        a + f(1) + b + t.len() as i64
    }
}
const MAX: i32 = 10;
static mut COUNT: u32 = 0;
type Num = i64;
use std::fmt::Debug as D;
mod inner {
    pub fn f() {}
}
"##;
        let out = transpile_rs_to_xiuyu(src);
        assert!(!out.contains("#![allow"));
        assert!(!out.contains("#[derive"));
        assert!(out.contains("结构 Foo<T>"));
        assert!(out.contains("值".replace('值', "value").as_str()));
        assert!(out.contains("实现 Foo<整64>"));
        assert!(out.contains("公开 函数 新建(v: 整64) -> 本型"));
        assert!(out.contains("本型 { value: v }"));
        assert!(out.contains("异步 不安全 函数 work(&自身, x: &可变 整64) -> 整64"));
        assert!(out.contains("让 f = 移动 |y| y + *x;"));
        assert!(out.contains("格式化!(\"{}\", 自身.value)"));
        assert!(out.contains("断言!(真)"));
        assert!(out.contains("断言相等!(1, 2)"));
        assert!(out.contains("恐慌!(\"boom\")"));
        assert!(out.contains("真") && out.contains("假"));
        assert!(out.contains("自身.value.等待"));
        assert!(out.contains("不安全 { 1 }"));
        assert!(out.contains("常量 MAX: 整32 = 10;"));
        assert!(out.contains("静态 可变 COUNT: 无32 = 0;"));
        assert!(out.contains("类型 Num = 整64;"));
        assert!(out.contains("使用 std::fmt::Debug 作为 D;"));
        assert!(out.contains("模块 inner {"));
    }

    #[test]
    fn test_nested_blocks_and_punctuation_preserved() {
        let src = r#"fn main() {
    let x = if true { 1 } else { 2 };
    let y = match x { 1 => "a", _ => "b" };
    // 中文注释：let mut fn main 保持不变
    let 中文变量 = 42;
}"#;
        let out = transpile_rs_to_xiuyu(src);
        assert!(out.contains("函数 主()"));
        assert!(out.contains("如果 真 { 1 } 否则 { 2 }"));
        assert!(out.contains("匹配 x { 1 => \"a\", _ => \"b\" }"));
        assert!(out.contains("// 中文注释：let mut fn main 保持不变"));
        assert!(out.contains("让 中文变量 = 42;"));
    }

    #[test]
    fn test_raw_identifier_and_lifetime_not_broken() {
        let src = r#"fn lifetime<'a>(s: &'a str) -> &'a str {
    let x: i32 = 1;
    s
}"#;
        let out = transpile_rs_to_xiuyu(src);
        assert!(out.contains("函数 lifetime<'a>(s: &'a 串片) -> &'a 串片"));
        assert!(out.contains("让 x: 整32 = 1;"));
        assert!(out.contains("返回") == false);
    }
}
