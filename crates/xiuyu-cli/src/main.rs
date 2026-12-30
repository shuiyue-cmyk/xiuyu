//! 锈语 (xiuyu) 命令行编译器入口。
//!
//! 支持中文与英文双语子命令：运行/run、编译/build、检查/check、转译/transpile、
//! 格式化/fmt、交互/repl、版本/--version、帮助/--help。

mod pipeline;

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use pipeline::{
    build_native, check_source, color_enabled, diagnostic_counts, has_errors, load_source, paint,
    parse_backend, render_diagnostics_text, run_program,
};
use xiuyu_ast::{Item, ItemKind, Program, Visibility};
use xiuyu_codegen::BackendKind;
use xiuyu_hir::{Type, TypeckOutput};
use xiuyu_span::{Diagnostic, FileId, SourceMap};

const ANSI_RED: &str = "\x1b[1;31m";
const ANSI_GREEN: &str = "\x1b[1;32m";
const ANSI_YELLOW: &str = "\x1b[1;33m";
const ANSI_CYAN: &str = "\x1b[1;36m";
const ANSI_DIM: &str = "\x1b[2m";

/// 安全输出宏：忽略管道关闭导致的写入错误，避免 `| head` 等场景下 panic。
macro_rules! print_out {
    ($($arg:tt)*) => {
        $crate::pipeline::print_stdout(&format!($($arg)*))
    };
}

macro_rules! print_outln {
    () => {
        $crate::pipeline::print_stdout("\n")
    };
    ($($arg:tt)*) => {
        $crate::pipeline::print_stdout(&format!("{}\n", format!($($arg)*)))
    };
}

macro_rules! print_err {
    ($($arg:tt)*) => {
        $crate::pipeline::print_stderr(&format!($($arg)*))
    };
}

macro_rules! print_errln {
    () => {
        $crate::pipeline::print_stderr("\n")
    };
    ($($arg:tt)*) => {
        $crate::pipeline::print_stderr(&format!("{}\n", format!($($arg)*)))
    };
}

fn cli_color(args: &[String]) -> bool {
    color_enabled(args.iter().any(|a| a == "--no-color"))
}

fn version_text() -> String {
    format!(
        "锈语 (xiuyu) 版本 {}\n简体中文系统级编程语言 · 自研前端与三后端（MIR 解释器 / C99 / Rust）\n",
        env!("CARGO_PKG_VERSION")
    )
}

fn help_text(color: bool) -> String {
    let title = paint(
        color,
        "\x1b[1;36m",
        &format!("锈语 (xiuyu) 编译器 v{} — 简体中文系统级编程语言", env!("CARGO_PKG_VERSION")),
    );
    let head = |s: &str| paint(color, "\x1b[1;33m", s);
    let cmd = |s: &str| paint(color, ANSI_GREEN, s);
    let dim = |s: &str| paint(color, ANSI_DIM, s);
    format!(
        r#"{title}

{usage_head}
    {xiuyu} <子命令> [选项]

{cmd_head}
    {run} {run_desc}
        --backend mir|c|rust   选择执行后端（默认 mir，毫秒级解释执行）
        --no-color             关闭 ANSI 彩色诊断输出

    {build} {build_desc}
        -o, --output <输出>    指定输出可执行文件路径（Windows 自动补全 .exe）
        --backend c|rust       选择原生代码生成后端（默认 c）
        --emit-c / --emit-rs   仅生成 C99 / Rust 源码：默认打印到标准输出，配合 -o 写出文件

    {check} {check_desc}
        --mir                  同时输出 MIR 降级结果
        --ast                  同时输出格式化 AST 摘要

    {transpile} {transpile_desc}
        --to rust|c|xiuyu      指定目标语言（.xy/.锈 默认 rust；.rs 默认 xiuyu）
        -o, --output <输出>    写入指定文件（默认打印到标准输出）

    {fmt} {fmt_desc}
        -w, --write            原地覆写源文件
        --check                仅检查是否已符合规范格式（未格式化时退出码非 0）

    {repl} {repl_desc}
    {version} {version_desc}
    {help} {help_desc}

{opt_head}
    --no-color                 所有子命令均支持，关闭 ANSI 彩色输出

{example_head}
    {e1}
    {e2}
    {e3}
    {e4}
    {e5}
    {e6}
"#,
        title = title,
        usage_head = head("用法："),
        cmd_head = head("子命令："),
        opt_head = head("通用选项："),
        example_head = head("示例："),
        xiuyu = cmd("xiuyu"),
        run = cmd("运行, run <文件.xy>"),
        run_desc = "编译并立即运行程序",
        build = cmd("编译, build <文件.xy>"),
        build_desc = "编译为独立原生可执行文件",
        check = cmd("检查, check <文件.xy>"),
        check_desc = "执行完整词法/语法/类型/借用检查",
        transpile = cmd("转译, transpile <文件>"),
        transpile_desc = "在锈语、Rust、C 之间转译",
        fmt = cmd("格式化, fmt <文件.xy>"),
        fmt_desc = "按统一风格（4 空格缩进、半角标点）格式化源码",
        repl = cmd("交互, repl"),
        repl_desc = "启动交互式中文 REPL（:帮助 / :清空 / :退出）",
        version = cmd("版本, version, --version, -V"),
        version_desc = "显示版本信息",
        help = cmd("帮助, help, --help, -h"),
        help_desc = "显示本帮助信息",
        e1 = dim("xiuyu 运行 示例.xy"),
        e2 = dim("xiuyu 运行 示例.xy --backend c"),
        e3 = dim("xiuyu 编译 示例.xy -o 示例"),
        e4 = dim("xiuyu 检查 示例.xy --mir --ast"),
        e5 = dim("xiuyu 转译 旧代码.rs -o 新代码.xy"),
        e6 = dim("xiuyu 格式化 示例.xy --write"),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run_cli(&args);
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    std::process::exit(code);
}

/// 将写在子命令之前的 `--no-color` 移到子命令之后，便于各子命令统一解析。
fn normalize_leading_no_color(args: &[String]) -> Vec<String> {
    let mut idx = 0;
    while idx < args.len() && args[idx] == "--no-color" {
        idx += 1;
    }
    if idx == 0 {
        return args.to_vec();
    }
    let mut out: Vec<String> = args[idx..].to_vec();
    out.extend(args[..idx].iter().cloned());
    out
}

fn run_cli(raw_args: &[String]) -> i32 {
    let normalized = normalize_leading_no_color(raw_args);
    let args = normalized.as_slice();
    let Some(sub) = args.first() else {
        print_out!("{}", help_text(cli_color(raw_args)));
        return 0;
    };
    if sub == "--no-color" {
        print_out!("{}", help_text(false));
        return 0;
    }
    let rest = &args[1..];
    let result = match sub.as_str() {
        "运行" | "run" => cmd_run(rest),
        "编译" | "build" => cmd_build(rest),
        "检查" | "check" => cmd_check(rest),
        "转译" | "transpile" => cmd_transpile(rest),
        "格式化" | "fmt" | "format" => cmd_fmt(rest),
        "交互" | "repl" => cmd_repl(rest),
        "版本" | "version" | "--version" | "-V" => {
            print_out!("{}", version_text());
            Ok(0)
        }
        "帮助" | "help" | "--help" | "-h" => {
            print_out!("{}", help_text(cli_color(args)));
            Ok(0)
        }
        other => Err(format!(
            "未知子命令 `{other}`。运行 `xiuyu 帮助` 查看可用命令"
        )),
    };
    match result {
        Ok(code) => code,
        Err(msg) => {
            print_errln!("{}", paint(cli_color(args), ANSI_RED, &format!("错误：{msg}")));
            1
        }
    }
}

// ── 参数解析辅助 ────────────────────────────────────────────────────

/// 拆分 `--flag=value` / `--flag value` / `-o value` 形式的取值参数。
fn split_flag_value(arg: &str) -> Option<(&str, &str)> {
    let (flag, value) = arg.split_once('=')?;
    if flag.starts_with('-') {
        Some((flag, value))
    } else {
        None
    }
}

fn take_next(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("选项 `{flag}` 缺少参数值"))
}

fn push_file_arg(file: &mut Option<String>, value: String) -> Result<(), String> {
    if file.is_some() {
        return Err(format!("多余的参数 `{value}`（一次只能处理一个文件）"));
    }
    *file = Some(value);
    Ok(())
}

fn parse_missing_file(usage: &str) -> String {
    format!("缺少输入文件。用法：{usage}")
}

// ── xiuyu 运行 ──────────────────────────────────────────────────────

fn cmd_run(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "xiuyu 运行 <文件.xy> [--backend mir|c|rust] [--no-color]";
    let mut file: Option<String> = None;
    let mut backend_raw: Option<String> = None;
    let mut no_color = false;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--no-color" {
            no_color = true;
        } else if let Some((flag, value)) = split_flag_value(a) {
            match flag {
                "--backend" | "-b" => backend_raw = Some(value.to_string()),
                _ => return Err(format!("未知选项 `{a}`。用法：{USAGE}")),
            }
        } else if a == "--backend" || a == "-b" {
            backend_raw = Some(take_next(args, &mut i, a)?);
        } else if a.starts_with('-') {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        } else {
            push_file_arg(&mut file, a.clone())?;
        }
        i += 1;
    }

    let backend = match &backend_raw {
        None => BackendKind::Mir,
        Some(raw) => parse_backend(raw)
            .ok_or_else(|| format!("不支持的执行后端 `{raw}`（可选：mir、c、rust）"))?,
    };
    let file = file.ok_or_else(|| parse_missing_file(USAGE))?;
    let path = PathBuf::from(&file);
    let source = load_source(&path)?;
    let color = color_enabled(no_color);

    let mut sm = SourceMap::new();
    let fid = sm.add_file(path.display().to_string(), source.clone());
    let checked = check_source(fid, &source);
    if has_errors(&checked.diagnostics) {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
        return Ok(1);
    }
    if !checked.diagnostics.is_empty() {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
    }

    Ok(run_program(&checked.program, &checked.typed, backend, color))
}

// ── xiuyu 编译 ──────────────────────────────────────────────────────

fn default_output_path(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| "输出".into());
    PathBuf::from(stem)
}

fn cmd_build(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "xiuyu 编译 <文件.xy> [-o <输出>] [--backend c|rust] [--emit-c | --emit-rs] [--no-color]";
    let mut file: Option<String> = None;
    let mut output: Option<String> = None;
    let mut backend_raw: Option<String> = None;
    let mut emit_c = false;
    let mut emit_rs = false;
    let mut no_color = false;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--no-color" {
            no_color = true;
        } else if a == "--emit-c" {
            emit_c = true;
        } else if a == "--emit-rs" {
            emit_rs = true;
        } else if let Some((flag, value)) = split_flag_value(a) {
            match flag {
                "--backend" | "-b" => backend_raw = Some(value.to_string()),
                "-o" | "--output" => output = Some(value.to_string()),
                _ => return Err(format!("未知选项 `{a}`。用法：{USAGE}")),
            }
        } else if a == "--backend" || a == "-b" || a == "-o" || a == "--output" {
            let value = take_next(args, &mut i, a)?;
            if a == "-o" || a == "--output" {
                output = Some(value);
            } else {
                backend_raw = Some(value);
            }
        } else if a.starts_with('-') {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        } else {
            push_file_arg(&mut file, a.clone())?;
        }
        i += 1;
    }

    if emit_c && emit_rs {
        return Err("`--emit-c` 与 `--emit-rs` 不能同时使用".to_string());
    }
    let compile_backend = match &backend_raw {
        None => BackendKind::C99,
        Some(raw) => parse_backend(raw)
            .ok_or_else(|| format!("不支持的编译后端 `{raw}`（可选：c、rust）"))?,
    };
    if !(emit_c || emit_rs) && compile_backend == BackendKind::Mir {
        return Err(
            "`编译` 仅支持 C99（c）与 Rust（rust）后端，不能使用 mir 后端".to_string(),
        );
    }
    let file = file.ok_or_else(|| parse_missing_file(USAGE))?;
    let path = PathBuf::from(&file);
    let source = load_source(&path)?;
    let color = color_enabled(no_color);

    let mut sm = SourceMap::new();
    let fid = sm.add_file(path.display().to_string(), source.clone());
    let checked = check_source(fid, &source);
    if has_errors(&checked.diagnostics) {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
        return Ok(1);
    }
    if !checked.diagnostics.is_empty() {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
    }

    // 仅生成源码模式：`--emit-c` / `--emit-rs`
    if emit_c || emit_rs {
        let backend = if emit_c {
            BackendKind::C99
        } else {
            BackendKind::Rust
        };
        let generated = match backend {
            BackendKind::C99 => xiuyu_codegen::emit_c99(&checked.program, &checked.typed),
            BackendKind::Rust => xiuyu_codegen::emit_rust(&checked.program, &checked.typed),
            BackendKind::Mir => unreachable!(),
        };
        let generated = match generated {
            Ok(src) => src,
            Err(msg) => {
                print_errln!(
                    "{}",
                    paint(color, ANSI_RED, &format!("代码生成失败：{msg}"))
                );
                return Ok(1);
            }
        };
        match &output {
            Some(out) => {
                let out_path = PathBuf::from(out);
                if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("无法创建目录 `{}`：{e}", parent.display()))?;
                }
                std::fs::write(&out_path, &generated)
                    .map_err(|e| format!("无法写入 `{}`：{e}", out_path.display()))?;
                print_outln!(
                    "{}",
                    paint(
                        color,
                        ANSI_GREEN,
                        &format!("✓ 已生成源码：{}", out_path.display())
                    )
                );
            }
            None => {
                print_out!("{generated}");
                if !generated.ends_with('\n') {
                    print_outln!();
                }
            }
        }
        return Ok(0);
    }

    let out_path = match &output {
        Some(out) => PathBuf::from(out),
        None => default_output_path(&path),
    };
    match build_native(
        &checked.program,
        &checked.typed,
        compile_backend,
        &out_path,
    ) {
        Ok(final_path) => {
            print_outln!(
                "{}",
                paint(
                    color,
                    ANSI_GREEN,
                    &format!("✓ 编译成功：{}", final_path.display())
                )
            );
            Ok(0)
        }
        Err(msg) => {
            print_errln!("{}", paint(color, ANSI_RED, &format!("编译失败：{msg}")));
            Ok(1)
        }
    }
}

// ── xiuyu 检查 ──────────────────────────────────────────────────────

fn format_ast_summary(program: &Program) -> String {
    let mut lines = Vec::new();
    lines.push(format!("AST 摘要（共 {} 个顶层项）：", program.items.len()));
    collect_ast_lines(&program.items, 1, &mut lines);
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn collect_ast_lines(items: &[Item], depth: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    for item in items {
        let vis = if matches!(item.vis, Visibility::Public) {
            "公开 "
        } else {
            ""
        };
        match &item.kind {
            ItemKind::Fn(f) => {
                let mut line = format!("{pad}{vis}函数 {}", f.name.name);
                line.push_str(&format!("（{} 个参数）", f.params.len()));
                if let Some(ret) = &f.ret_ty {
                    line.push_str(&format!(" -> {}", type_hint(ret)));
                }
                if f.body.is_none() {
                    line.push_str("（声明）");
                }
                out.push(line);
            }
            ItemKind::Struct(s) => {
                if s.fields.is_empty() {
                    out.push(format!("{pad}{vis}结构 {}（单元结构）", s.name.name));
                } else {
                    let names: Vec<&str> =
                        s.fields.iter().map(|f| f.name.name.as_str()).collect();
                    out.push(format!(
                        "{pad}{vis}结构 {}（{} 个字段：{}）",
                        s.name.name,
                        s.fields.len(),
                        names.join(", ")
                    ));
                }
            }
            ItemKind::Enum(e) => {
                let names: Vec<&str> =
                    e.variants.iter().map(|v| v.name.name.as_str()).collect();
                out.push(format!(
                    "{pad}{vis}枚举 {}（{} 个变体：{}）",
                    e.name.name,
                    e.variants.len(),
                    names.join(", ")
                ));
            }
            ItemKind::Trait(t) => {
                out.push(format!(
                    "{pad}{vis}特质 {}（{} 个方法）",
                    t.name.name,
                    t.methods.len()
                ));
            }
            ItemKind::Impl(imp) => {
                let target = type_hint(&imp.target_ty);
                let trait_part = match &imp.trait_path {
                    Some(tp) => format!("{} 为 ", tp.full_name()),
                    None => String::new(),
                };
                out.push(format!(
                    "{pad}{vis}实现 {trait_part}{target}（{} 个方法）",
                    imp.methods.len()
                ));
            }
            ItemKind::TypeAlias(a) => {
                out.push(format!("{pad}{vis}类型 {} = {}", a.name.name, type_hint(&a.ty)));
            }
            ItemKind::Const(c) => {
                let kw = if c.is_static { "静态" } else { "常量" };
                let mut_kw = if c.is_mut { "可变 " } else { "" };
                out.push(format!(
                    "{pad}{vis}{kw} {mut_kw}{}: {}",
                    c.name.name,
                    type_hint(&c.ty)
                ));
            }
            ItemKind::Mod(m) => match &m.items {
                None => out.push(format!("{pad}{vis}模块 {}（外部模块）", m.name.name)),
                Some(inner) => {
                    out.push(format!(
                        "{pad}{vis}模块 {}（{} 项）",
                        m.name.name,
                        inner.len()
                    ));
                    collect_ast_lines(inner, depth + 1, out);
                }
            },
            ItemKind::Use(u) => {
                let mut path = u.path.full_name();
                if u.glob {
                    path.push_str("::*");
                }
                if let Some(alias) = &u.alias {
                    path.push_str(&format!(" 作为 {}", alias.name));
                }
                out.push(format!("{pad}{vis}使用 {path}"));
            }
        }
    }
}

fn type_hint(ty: &xiuyu_ast::TypeExpr) -> String {
    use xiuyu_ast::TypeKind;
    match &ty.kind {
        TypeKind::Path(p) => p.full_name(),
        TypeKind::Ref {
            lifetime,
            is_mut,
            inner,
        } => {
            let lt = lifetime
                .as_ref()
                .map(|l| format!("'{l} "))
                .unwrap_or_default();
            let mutability = if *is_mut { "可变 " } else { "" };
            format!("&{lt}{mutability}{}", type_hint(inner))
        }
        TypeKind::Tuple(items) => {
            let parts: Vec<String> = items.iter().map(type_hint).collect();
            if parts.len() == 1 {
                format!("({},)", parts[0])
            } else {
                format!("({})", parts.join(", "))
            }
        }
        TypeKind::Array { elem, len } => format!("[{}; {}]", type_hint(elem), len),
        TypeKind::Slice(elem) => format!("[{}]", type_hint(elem)),
        TypeKind::FnPtr { params, ret } => {
            let ps: Vec<String> = params.iter().map(type_hint).collect();
            match ret {
                Some(r) => format!("函数({}) -> {}", ps.join(", "), type_hint(r)),
                None => format!("函数({})", ps.join(", ")),
            }
        }
        TypeKind::Unit => "()".to_string(),
        TypeKind::SelfType => "本型".to_string(),
        TypeKind::Infer => "_".to_string(),
    }
}

fn cmd_check(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "xiuyu 检查 <文件.xy> [--mir] [--ast] [--no-color]";
    let mut file: Option<String> = None;
    let mut show_mir = false;
    let mut show_ast = false;
    let mut no_color = false;

    for a in args {
        if a == "--no-color" {
            no_color = true;
        } else if a == "--mir" {
            show_mir = true;
        } else if a == "--ast" {
            show_ast = true;
        } else if a.starts_with('-') {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        } else {
            push_file_arg(&mut file, a.clone())?;
        }
    }

    let file = file.ok_or_else(|| parse_missing_file(USAGE))?;
    let path = PathBuf::from(&file);
    let source = load_source(&path)?;
    let color = color_enabled(no_color);

    let mut sm = SourceMap::new();
    let fid = sm.add_file(path.display().to_string(), source.clone());
    let checked = check_source(fid, &source);
    if has_errors(&checked.diagnostics) {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
        return Ok(1);
    }
    if !checked.diagnostics.is_empty() {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
    }

    let (errors, _warnings) = diagnostic_counts(&checked.diagnostics);
    print_outln!(
        "{}",
        paint(
            color,
            ANSI_GREEN,
            &format!("✓ 检查通过：{file}（{errors} 个错误）")
        )
    );

    if show_ast {
        print_out!("{}", format_ast_summary(&checked.program));
    }
    if show_mir {
        let module = xiuyu_mir::lower_to_mir(&checked.program, &checked.typed);
        print_out!("{}", module.mir_dump);
        if !module.mir_dump.ends_with('\n') {
            print_outln!();
        }
    }
    Ok(0)
}

// ── xiuyu 转译 ──────────────────────────────────────────────────────

fn normalize_transpile_target(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" | "rustc" => Some("rust"),
        "c" | "c99" | "c语言" => Some("c"),
        "xiuyu" | "xy" | "锈" | "锈语" => Some("xiuyu"),
        _ => None,
    }
}

fn cmd_transpile(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "xiuyu 转译 <文件> [--to rust|c|xiuyu] [-o <输出>] [--no-color]";
    let mut file: Option<String> = None;
    let mut to_raw: Option<String> = None;
    let mut output: Option<String> = None;
    let mut no_color = false;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--no-color" {
            no_color = true;
        } else if let Some((flag, value)) = split_flag_value(a) {
            match flag {
                "--to" | "-t" => to_raw = Some(value.to_string()),
                "-o" | "--output" => output = Some(value.to_string()),
                _ => return Err(format!("未知选项 `{a}`。用法：{USAGE}")),
            }
        } else if a == "--to" || a == "-t" || a == "-o" || a == "--output" {
            let value = take_next(args, &mut i, a)?;
            if a == "--to" || a == "-t" {
                to_raw = Some(value);
            } else {
                output = Some(value);
            }
        } else if a.starts_with('-') {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        } else {
            push_file_arg(&mut file, a.clone())?;
        }
        i += 1;
    }

    let file = file.ok_or_else(|| parse_missing_file(USAGE))?;
    let path = PathBuf::from(&file);
    let source = load_source(&path)?;
    let color = color_enabled(no_color);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_rust = ext == "rs";
    let is_xiuyu = ext == "xy" || ext == "锈";

    let target = match &to_raw {
        Some(raw) => normalize_transpile_target(raw)
            .ok_or_else(|| format!("不支持的目标语言 `{raw}`（可选：rust、c、xiuyu）"))?,
        None => {
            if is_rust {
                "xiuyu"
            } else if is_xiuyu {
                "rust"
            } else {
                return Err(format!(
                    "无法根据文件后缀 `{file}` 推断转译方向，请使用 `--to rust|c|xiuyu` 显式指定"
                ));
            }
        }
    };

    if is_rust && target != "xiuyu" {
        return Err(format!(
            "`.rs` 文件仅支持转译为锈语（`--to xiuyu`），不支持目标 `{target}`"
        ));
    }

    let rendered: String = match target {
        "xiuyu" => {
            if is_rust {
                xiuyu_codegen::transpile_rs_to_xiuyu(&source)
            } else {
                let mut sm = SourceMap::new();
                let fid = sm.add_file(path.display().to_string(), source.clone());
                match xiuyu_fmt::format_source_with_diagnostics(fid, &source) {
                    Ok(formatted) => formatted,
                    Err(diags) => {
                        print_err!("{}", render_diagnostics_text(&diags, &sm, color));
                        return Ok(1);
                    }
                }
            }
        }
        "rust" | "c" => {
            let mut sm = SourceMap::new();
            let fid = sm.add_file(path.display().to_string(), source.clone());
            let checked = check_source(fid, &source);
            if has_errors(&checked.diagnostics) {
                print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
                return Ok(1);
            }
            let result = if target == "rust" {
                xiuyu_codegen::emit_rust(&checked.program, &checked.typed)
            } else {
                xiuyu_codegen::emit_c99(&checked.program, &checked.typed)
            };
            match result {
                Ok(code) => code,
                Err(msg) => {
                    print_errln!("{}", paint(color, ANSI_RED, &format!("转译失败：{msg}")));
                    return Ok(1);
                }
            }
        }
        _ => unreachable!("目标语言已在前面校验"),
    };

    match &output {
        Some(out) => {
            let out_path = PathBuf::from(out);
            if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("无法创建目录 `{}`：{e}", parent.display()))?;
            }
            std::fs::write(&out_path, &rendered)
                .map_err(|e| format!("无法写入 `{}`：{e}", out_path.display()))?;
            print_outln!(
                "{}",
                paint(
                    color,
                    ANSI_GREEN,
                    &format!("✓ 转译完成，已写入：{}", out_path.display())
                )
            );
        }
        None => {
            print_out!("{rendered}");
            if !rendered.ends_with('\n') {
                print_outln!();
            }
        }
    }
    Ok(0)
}

// ── xiuyu 格式化 ────────────────────────────────────────────────────

fn cmd_fmt(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "xiuyu 格式化 <文件.xy> [--write | -w] [--check] [--no-color]";
    let mut file: Option<String> = None;
    let mut write = false;
    let mut check = false;
    let mut no_color = false;

    for a in args {
        if a == "--no-color" {
            no_color = true;
        } else if a == "--write" || a == "-w" {
            write = true;
        } else if a == "--check" {
            check = true;
        } else if a.starts_with('-') {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        } else {
            push_file_arg(&mut file, a.clone())?;
        }
    }

    let file = file.ok_or_else(|| parse_missing_file(USAGE))?;
    let path = PathBuf::from(&file);
    let source = load_source(&path)?;
    let color = color_enabled(no_color);

    let mut sm = SourceMap::new();
    let fid = sm.add_file(path.display().to_string(), source.clone());
    let formatted = match xiuyu_fmt::format_source_with_diagnostics(fid, &source) {
        Ok(formatted) => formatted,
        Err(diags) => {
            print_err!("{}", render_diagnostics_text(&diags, &sm, color));
            return Ok(1);
        }
    };

    if check {
        if formatted == source {
            print_outln!(
                "{}",
                paint(
                    color,
                    ANSI_GREEN,
                    &format!("✓ {file} 已符合规范格式")
                )
            );
            return Ok(0);
        }
        print_outln!(
            "{}",
            paint(
                color,
                ANSI_YELLOW,
                &format!("✗ {file} 尚未格式化（可运行 `xiuyu 格式化 --write {file}` 自动修复）")
            )
        );
        return Ok(1);
    }

    if write {
        if formatted != source {
            std::fs::write(&path, &formatted)
                .map_err(|e| format!("无法写入 `{}`：{e}", path.display()))?;
            print_outln!(
                "{}",
                paint(color, ANSI_GREEN, &format!("✓ 已格式化：{file}"))
            );
        } else {
            print_outln!(
                "{}",
                paint(
                    color,
                    ANSI_GREEN,
                    &format!("✓ 已格式化：{file}（无需更改）")
                )
            );
        }
        return Ok(0);
    }

    print_out!("{formatted}");
    Ok(0)
}

// ── xiuyu 交互式解释器 (REPL) ───────────────────────────────────────

const REPL_HELP: &str = "\
可用命令：
  :帮助    显示本帮助信息（别名：:help）
  :清空    清空会话中已定义的顶层项与变量（别名：:clear）
  :退出    退出交互解释器（别名：:quit、:q）

使用方法：
  直接输入表达式即可求值并打印结果，例如：
    1 + 2
    \"你好\" + \"，世界\"
  输入以分号结尾的语句或 `让` 语句可保存到会话上下文，例如：
    让 可变 计数 = 10;
    计数 = 计数 + 1;
    计数
  输入 `函数`、`结构`、`枚举`、`实现` 等顶层项可持久定义，例如：
    函数 平方(x: 整64) -> 整64 { x * x }
    平方(7)
";

struct Repl {
    /// 用户定义的顶层项源码片段。
    items: Vec<String>,
    /// 已执行的顶层语句（每次求值时按顺序重放以保持状态）。
    stmts: Vec<String>,
    /// 仅重放历史语句时产生的标准输出，用于剥离重复输出。
    baseline_stdout: String,
    color: bool,
}

struct ReplReply {
    text: String,
    quit: bool,
}

impl ReplReply {
    fn quiet() -> Self {
        Self {
            text: String::new(),
            quit: false,
        }
    }

    fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            quit: false,
        }
    }
}

fn is_item_input(input: &str) -> bool {
    let mut words = input.split_whitespace();
    let mut first = words.next().unwrap_or("");
    if first == "公开" {
        first = words.next().unwrap_or("");
    }
    while first == "异步" || first == "不安全" {
        first = words.next().unwrap_or("");
    }
    matches!(
        first,
        "函数" | "结构" | "枚举" | "特质" | "实现" | "类型" | "常量" | "静态" | "模块" | "使用"
    )
}

fn starts_with_let(input: &str) -> bool {
    input.starts_with("让")
        && input
            .chars()
            .nth(1)
            .is_none_or(|c| c.is_whitespace())
}

fn is_statement_input(input: &str) -> bool {
    starts_with_let(input) || input.ends_with(';') || input.ends_with('；')
}

fn run_mir_captured(
    program: &Program,
    typed: &TypeckOutput,
) -> Result<xiuyu_mir::ExecResult, String> {
    let module = xiuyu_mir::lower_to_mir(program, typed);
    xiuyu_mir::interpret_with_output(&module, false)
}

fn strip_baseline<'a>(full: &'a str, baseline: &str) -> &'a str {
    if !baseline.is_empty() {
        if let Some(rest) = full.strip_prefix(baseline) {
            return rest;
        }
    }
    full
}

impl Repl {
    fn new(color: bool) -> Self {
        Self {
            items: Vec::new(),
            stmts: Vec::new(),
            baseline_stdout: String::new(),
            color,
        }
    }

    /// 将 `self.items`、`self.stmts` 与额外语句拼装成完整程序源码。
    fn build_program_text(&self, extra_lines: &[String]) -> String {
        let mut src = String::new();
        for item in &self.items {
            src.push_str(item);
            src.push_str("\n\n");
        }
        src.push_str("函数 主() {\n");
        for line in &self.stmts {
            src.push_str("    ");
            src.push_str(line);
            src.push('\n');
        }
        for line in extra_lines {
            src.push_str("    ");
            src.push_str(line);
            src.push('\n');
        }
        src.push_str("}\n");
        src
    }

    /// 构造把表达式包进 `打印行!("{}", ...)` 的程序源码，并返回表达式在源码中的字节区间。
    fn build_expr_program_text(&self, expr: &str) -> (String, usize, usize) {
        let mut src = String::new();
        for item in &self.items {
            src.push_str(item);
            src.push_str("\n\n");
        }
        src.push_str("函数 主() {\n");
        for line in &self.stmts {
            src.push_str("    ");
            src.push_str(line);
            src.push('\n');
        }
        src.push_str("    打印行!(\"{}\", ");
        let start = src.len();
        src.push_str(expr);
        let end = src.len();
        src.push_str(");\n}\n");
        (src, start, end)
    }

    fn render_diags(&self, diags: &[Diagnostic], source: &str) -> String {
        let mut sm = SourceMap::new();
        let _ = sm.add_file("<交互>", source.to_string());
        render_diagnostics_text(diags, &sm, self.color)
    }

    fn refresh_baseline(&mut self) {
        let src = self.build_program_text(&[]);
        let checked = check_source(FileId(0), &src);
        self.baseline_stdout = if has_errors(&checked.diagnostics) {
            String::new()
        } else {
            run_mir_captured(&checked.program, &checked.typed)
                .map(|r| r.stdout)
                .unwrap_or_default()
        };
    }

    fn handle_line(&mut self, raw: &str) -> ReplReply {
        let input = raw.trim();
        if input.is_empty() || input.starts_with("//") || input.starts_with("/*") {
            return ReplReply::quiet();
        }
        if let Some(cmd) = input.strip_prefix(':') {
            return self.handle_command(cmd.trim());
        }
        if is_item_input(input) {
            return self.define_item(input);
        }
        if is_statement_input(input) {
            self.eval_statement(input)
        } else {
            self.eval_expression(input)
        }
    }

    fn handle_command(&mut self, cmd: &str) -> ReplReply {
        match cmd {
            "帮助" | "help" | "h" | "?" => ReplReply::text(REPL_HELP),
            "清空" | "clear" | "重置" => {
                self.items.clear();
                self.stmts.clear();
                self.baseline_stdout.clear();
                ReplReply::text(format!(
                    "{}\n",
                    paint(self.color, ANSI_GREEN, "✓ 已清空会话上下文")
                ))
            }
            "退出" | "quit" | "exit" | "q" => ReplReply {
                text: format!("{}\n", paint(self.color, ANSI_CYAN, "再见！")),
                quit: true,
            },
            other => ReplReply::text(format!(
                "未知命令 `:{other}`，输入 `:帮助` 查看可用命令\n"
            )),
        }
    }

    fn define_item(&mut self, input: &str) -> ReplReply {
        let mut candidate = self.items.clone();
        candidate.push(input.to_string());
        let mut src = String::new();
        for item in &candidate {
            src.push_str(item);
            src.push_str("\n\n");
        }
        let checked = check_source(FileId(0), &src);
        if has_errors(&checked.diagnostics) {
            return ReplReply::text(self.render_diags(&checked.diagnostics, &src));
        }
        self.items = candidate;
        self.refresh_baseline();
        ReplReply::text(format!(
            "{}\n",
            paint(self.color, ANSI_GREEN, "✓ 已加入会话上下文")
        ))
    }

    fn eval_statement(&mut self, input: &str) -> ReplReply {
        // 宽容处理：交互输入 `让 x = 1` 时自动补全分号。
        let stmt = if starts_with_let(input) && !input.ends_with([';', '；']) {
            format!("{input};")
        } else {
            input.to_string()
        };
        let src = self.build_program_text(std::slice::from_ref(&stmt));
        let checked = check_source(FileId(0), &src);
        if has_errors(&checked.diagnostics) {
            return ReplReply::text(self.render_diags(&checked.diagnostics, &src));
        }
        match run_mir_captured(&checked.program, &checked.typed) {
            Ok(result) => {
                let new_out = strip_baseline(&result.stdout, &self.baseline_stdout).to_string();
                self.stmts.push(stmt);
                self.refresh_baseline();
                ReplReply::text(new_out)
            }
            Err(msg) => ReplReply::text(format!(
                "{}\n",
                paint(self.color, ANSI_RED, &format!("运行错误：{msg}"))
            )),
        }
    }

    fn eval_expression(&mut self, input: &str) -> ReplReply {
        let (src, expr_start, expr_end) = self.build_expr_program_text(input);
        let checked = check_source(FileId(0), &src);
        if has_errors(&checked.diagnostics) {
            return ReplReply::text(self.render_diags(&checked.diagnostics, &src));
        }
        let expr_ty = checked.typed.expr_types.get(&(expr_start, expr_end)).cloned();
        let is_unit = matches!(expr_ty, Some(Type::Unit));

        // 若表达式求值为单元类型 `()`，直接作为语句执行，避免打印多余的 `()`。
        let final_checked = if is_unit {
            let stmt = format!("{input};");
            let src2 = self.build_program_text(std::slice::from_ref(&stmt));
            let checked2 = check_source(FileId(0), &src2);
            if has_errors(&checked2.diagnostics) {
                return ReplReply::text(self.render_diags(&checked2.diagnostics, &src2));
            }
            checked2
        } else {
            checked
        };

        match run_mir_captured(&final_checked.program, &final_checked.typed) {
            Ok(result) => {
                let new_out = strip_baseline(&result.stdout, &self.baseline_stdout).to_string();
                let stmt = format!("{};", input.trim_end_matches([';', '；']));
                self.stmts.push(stmt);
                self.refresh_baseline();
                ReplReply::text(new_out)
            }
            Err(msg) => ReplReply::text(format!(
                "{}\n",
                paint(self.color, ANSI_RED, &format!("运行错误：{msg}"))
            )),
        }
    }
}

/// 判断输入是否仍有未闭合的括号（用于 REPL 续行）。
fn needs_continuation(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let mut depth: i32 = 0;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '/' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                // 行注释：跳到行尾
                i += 2;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                // 块注释：跳到 `*/`
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i = (i + 2).min(chars.len());
                continue;
            }
            '"' | '“' => {
                let closing = if c == '“' { '”' } else { '"' };
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\\' {
                        i += 2;
                        continue;
                    }
                    if chars[i] == closing {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            '\'' => {
                // 字符字面量 `'{'` / `'\n'` 或生命周期 `'a`：均不影响括号配对。
                if i + 1 < chars.len() && chars[i + 1] == '\\' {
                    i = (i + 4).min(chars.len());
                } else if i + 2 < chars.len() && chars[i + 2] == '\'' {
                    i += 3;
                } else {
                    i += 2;
                    while i < chars.len() && (chars[i] == '_' || chars[i].is_alphanumeric()) {
                        i += 1;
                    }
                }
                continue;
            }
            '{' | '｛' | '(' | '（' | '[' | '【' => depth += 1,
            '}' | '｝' | ')' | '）' | ']' | '】' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth > 0
}

fn cmd_repl(args: &[String]) -> Result<i32, String> {
    let mut no_color = false;
    for a in args {
        if a == "--no-color" {
            no_color = true;
        } else {
            return Err(format!("未知选项 `{a}`。用法：xiuyu 交互 [--no-color]"));
        }
    }
    let color = color_enabled(no_color);
    let mut repl = Repl::new(color);

    print_outln!(
        "{}",
        paint(
            color,
            ANSI_CYAN,
            &format!(
                "锈语 (Xiuyu) 交互式解释器 v{}",
                env!("CARGO_PKG_VERSION")
            )
        )
    );
    print_outln!("输入表达式或语句即可求值；输入 :帮助 查看命令，:退出 离开。");

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    loop {
        print_out!("锈语> ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取标准输入失败：{e}"))?;
        if n == 0 {
            print_outln!();
            break;
        }
        let mut buf = line.trim_end_matches(['\r', '\n']).to_string();
        while needs_continuation(&buf) {
            print_out!("...> ");
            let _ = io::stdout().flush();
            let mut more = String::new();
            let m = reader
                .read_line(&mut more)
                .map_err(|e| format!("读取标准输入失败：{e}"))?;
            if m == 0 {
                break;
            }
            buf.push('\n');
            buf.push_str(more.trim_end_matches(['\r', '\n']));
        }
        let reply = repl.handle_line(&buf);
        if !reply.text.is_empty() {
            print_out!("{}", reply.text);
            if !reply.text.ends_with('\n') {
                print_outln!();
            }
            let _ = io::stdout().flush();
        }
        if reply.quit {
            break;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "xiuyu_cli_{tag}_{}_{}_{}",
            std::process::id(),
            nanos,
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn version_and_help_are_chinese() {
        let version = version_text();
        assert!(version.contains("锈语"));
        assert!(version.contains("xiuyu"));
        assert!(version.contains(env!("CARGO_PKG_VERSION")));
        assert!(version.contains("版本"));

        let help = help_text(false);
        for needle in [
            "运行", "编译", "检查", "转译", "格式化", "交互", "版本", "帮助", "--backend",
            "--emit-c", "--check", "--to", "--no-color", ":退出",
        ] {
            assert!(help.contains(needle), "帮助信息缺少 `{needle}`:\n{help}");
        }
        assert!(!help.contains("\x1b["));
        let colored = help_text(true);
        assert!(colored.contains("\x1b["));
    }

    #[test]
    fn check_source_runs_full_frontend_and_summary() {
        let src = r#"
结构 点 { x: 整数, y: 整数 }

实现 点 {
    函数 和(&自身) -> 整数 { 自身.x + 自身.y }
}

函数 主() {
    让 p = 点 { x: 1, y: 2 };
    打印行!("{}", p.和());
}
"#;
        let checked = check_source(FileId(0), src);
        assert!(
            !has_errors(&checked.diagnostics),
            "诊断: {:?}",
            checked.diagnostics
        );
        let summary = format_ast_summary(&checked.program);
        assert!(summary.contains("AST 摘要"));
        assert!(summary.contains("结构 点（2 个字段：x, y）"));
        assert!(summary.contains("实现 点（1 个方法）"));
        assert!(summary.contains("函数 主（0 个参数）"));
    }

    #[test]
    fn check_command_fails_on_borrow_error_and_succeeds_on_valid_file() {
        let dir = temp_dir("check");
        let bad = dir.join("坏.xy");
        std::fs::write(
            &bad,
            "函数 主() {\n    让 甲 = 字串::从(\"你好\");\n    让 乙 = 甲;\n    让 丙 = 甲;\n}\n",
        )
        .unwrap();
        let code = cmd_check(&s(&[bad.to_str().unwrap(), "--no-color"])).unwrap();
        assert_eq!(code, 1);

        let good = dir.join("好.xy");
        std::fs::write(&good, "函数 主() {\n    打印行!(\"你好\");\n}\n").unwrap();
        let code = cmd_check(&s(&[good.to_str().unwrap(), "--no-color", "--mir", "--ast"]))
            .unwrap();
        assert_eq!(code, 0);
        // 缺少文件应为 Err
        let err = cmd_check(&s(&["不存在_abc.xy"])).unwrap_err();
        assert!(err.contains("无法读取文件"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_command_executes_mir_and_propagates_errors() {
        let dir = temp_dir("run");
        let good = dir.join("主.xy");
        std::fs::write(&good, "函数 主() {\n    打印行!(\"你好，锈语！\");\n}\n").unwrap();
        assert_eq!(cmd_run(&s(&[good.to_str().unwrap(), "--no-color"])).unwrap(), 0);
        assert_eq!(
            cmd_run(&s(&[good.to_str().unwrap(), "--backend", "mir", "--no-color"])).unwrap(),
            0
        );

        let bad = dir.join("类型错.xy");
        std::fs::write(&bad, "函数 主() {\n    让 x: 整数 = \"字串\";\n}\n").unwrap();
        assert_eq!(cmd_run(&s(&[bad.to_str().unwrap(), "--no-color"])).unwrap(), 1);

        let runtime = dir.join("恐慌.xy");
        std::fs::write(&runtime, "函数 主() {\n    恐慌!(\"炸了\");\n}\n").unwrap();
        assert_eq!(cmd_run(&s(&[runtime.to_str().unwrap(), "--no-color"])).unwrap(), 1);

        let bad_backend = cmd_run(&s(&[good.to_str().unwrap(), "--backend", "未知"])).unwrap_err();
        assert!(bad_backend.contains("不支持"));
        let unknown_opt = cmd_run(&s(&[good.to_str().unwrap(), "--乱写"])).unwrap_err();
        assert!(unknown_opt.contains("未知选项"));
        let missing = cmd_run(&s(&[])).unwrap_err();
        assert!(missing.contains("缺少输入文件"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_command_rejects_borrow_errors() {
        let dir = temp_dir("run_borrow");
        let file = dir.join("借用.xy");
        std::fs::write(
            &file,
            "函数 主() {\n    让 可变 x = 1;\n    让 r = &可变 x;\n    让 s = &可变 x;\n    打印行!(\"{}\", *r + *s);\n}\n",
        )
        .unwrap();
        let code = cmd_run(&s(&[file.to_str().unwrap(), "--no-color"])).unwrap();
        assert_eq!(code, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fmt_command_formats_writes_and_checks_idempotently() {
        let dir = temp_dir("fmt");
        let file = dir.join("乱.xy");
        let messy = "函数 主( ){\n让 甲=1;打印行!(\"你好，{}！\",甲) ;\n}\n";
        std::fs::write(&file, messy).unwrap();

        // --check 在未格式化时退出码非 0
        assert_eq!(
            cmd_fmt(&s(&[file.to_str().unwrap(), "--check", "--no-color"])).unwrap(),
            1
        );
        // --write 原地覆写
        assert_eq!(
            cmd_fmt(&s(&[file.to_str().unwrap(), "--write", "--no-color"])).unwrap(),
            0
        );
        let formatted = std::fs::read_to_string(&file).unwrap();
        let expected = "函数 主() {\n    让 甲 = 1;\n    打印行!(\"你好，{}！\", 甲);\n}\n";
        assert_eq!(formatted, expected);
        // 再次 --check 通过
        assert_eq!(
            cmd_fmt(&s(&[file.to_str().unwrap(), "-w", "--check", "--no-color"])).unwrap(),
            0
        );
        // 幂等：对格式化后的文件再次格式化结果不变
        let again = xiuyu_fmt::format_source(&formatted).unwrap();
        assert_eq!(again, formatted);

        // 语法错误返回 1
        let broken = dir.join("坏.xy");
        std::fs::write(&broken, "函数 主( {").unwrap();
        assert_eq!(
            cmd_fmt(&s(&[broken.to_str().unwrap(), "--no-color"])).unwrap(),
            1
        );
        assert!(cmd_fmt(&s(&[broken.to_str().unwrap(), "--乱"])).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transpile_xy_to_xiuyu_formats_and_infers_rust_direction() {
        let dir = temp_dir("transpile");
        let file = dir.join("源.xy");
        std::fs::write(&file, "函数 主( ){\n让 甲=1;\n}\n").unwrap();
        // 显式 --to xiuyu：规范格式化
        let out = dir.join("格式化.xy");
        let code = cmd_transpile(&s(&[
            file.to_str().unwrap(),
            "--to",
            "xiuyu",
            "-o",
            out.to_str().unwrap(),
            "--no-color",
        ]))
        .unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            std::fs::read_to_string(&out).unwrap(),
            "函数 主() {\n    让 甲 = 1;\n}\n"
        );

        // 后缀无法推断且未指定 --to 时报错
        let unknown = dir.join("文件.txt");
        std::fs::write(&unknown, "随便写写").unwrap();
        let err = cmd_transpile(&s(&[unknown.to_str().unwrap()])).unwrap_err();
        assert!(err.contains("无法根据文件后缀"));

        // `.xy` 默认方向为 rust；当前代码生成后端可能尚未就绪，但方向推断必须生效：
        // 若后端已实现则返回 0，否则返回 1 并输出中文错误，但不得因“无法推断”而报错。
        let res = cmd_transpile(&s(&[file.to_str().unwrap(), "--no-color"])).unwrap();
        assert!(res == 0 || res == 1);

        let bad_to = cmd_transpile(&s(&[file.to_str().unwrap(), "--to", "汇编"])).unwrap_err();
        assert!(bad_to.contains("不支持的目标语言"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repl_evaluates_expressions_statements_and_items() {
        let mut repl = Repl::new(false);
        let mut run = |line: &str| repl.handle_line(line).text;

        assert!(run("1 + 2").contains('3'));
        assert!(run("\"你好\" + \"，锈语\"").contains("你好，锈语"));

        assert_eq!(run("让 可变 计数 = 10;"), "");
        assert!(run("计数 = 计数 + 5;").is_empty());
        assert!(run("计数").contains("15"));

        // `让` 语句可省略分号；赋值/块状表达式也能正确求值
        assert_eq!(run("让 无分号 = 7"), "");
        assert!(run("无分号 + 1").contains('8'));
        assert!(run("计数 = 20").is_empty());
        assert!(run("计数").contains("20"));

        assert!(run("函数 平方(x: 整64) -> 整64 { x * x }").contains("已加入会话上下文"));
        assert!(run("平方(7)").contains("49"));

        // 结构体 + 方法
        assert!(run("结构 点 { x: 整数, y: 整数 }").contains("已加入会话上下文"));
        assert!(run("实现 点 { 函数 和(&自身) -> 整数 { 自身.x + 自身.y } }")
            .contains("已加入会话上下文"));
        assert!(run("点 { x: 3, y: 4 }.和()").contains('7'));

        // 错误输入应返回中文诊断且不破坏上下文
        let err = run("未知变量 + 1");
        assert!(err.contains("错误") || err.contains("未定义"));
        assert!(run("计数").contains("20"));

        // 单元类型表达式不打印多余的 `()`
        assert_eq!(run("打印行!(\"嗨\")"), "嗨\n");

        // 字符字面量中的花括号不影响求值
        assert_eq!(run("让 字符 = '{';"), "");
        assert!(run("字符").contains('{'));

        // 注释行被忽略
        assert!(repl.handle_line("// 这是一行注释").text.is_empty());

        // 命令
        let help = repl.handle_line(":帮助");
        assert!(help.text.contains(":退出"));
        assert!(!help.quit);
        let quit = repl.handle_line(":退出");
        assert!(quit.quit);
        let cleared = repl.handle_line(":清空");
        assert!(cleared.text.contains("已清空"));
        assert!(repl.items.is_empty() && repl.stmts.is_empty());
    }

    #[test]
    fn repl_multiline_continuation_detection() {
        assert!(needs_continuation("函数 加(a: 整64) -> 整64 {"));
        assert!(!needs_continuation("函数 加(a: 整64) -> 整64 { a + b }"));
        assert!(!needs_continuation("打印行!(\"{\")"));
        assert!(!needs_continuation("1 + 2 // {"));
        assert!(!needs_continuation("1 + 2 /* { */"));
        assert!(needs_continuation("让 x = (1 +"));
        // 字符字面量与生命周期中的花括号不应触发续行
        assert!(!needs_continuation("让 c = '{';"));
        assert!(!needs_continuation("让 c = '\\'';"));
        assert!(!needs_continuation("函数 f<'a>(x: &'a 整数) {}"));
        assert!(!needs_continuation("let s = \"}\";"));
    }

    #[test]
    fn run_cli_dispatches_help_version_and_unknown_commands() {
        assert_eq!(run_cli(&s(&["版本"])), 0);
        assert_eq!(run_cli(&s(&["--version"])), 0);
        assert_eq!(run_cli(&s(&["-V"])), 0);
        assert_eq!(run_cli(&s(&["帮助", "--no-color"])), 0);
        assert_eq!(run_cli(&s(&["--help", "--no-color"])), 0);
        assert_eq!(run_cli(&s(&[])), 0);
        assert_eq!(run_cli(&s(&["--no-color"])), 0);
        assert_eq!(run_cli(&s(&["--no-color", "版本"])), 0);
        assert_eq!(run_cli(&s(&["不存在的子命令"])), 1);
    }

    #[test]
    fn build_command_validates_arguments_before_codegen() {
        let dir = temp_dir("build");
        let file = dir.join("主.xy");
        std::fs::write(&file, "函数 主() {}\n").unwrap();

        // mir 不能用于编译
        let err = cmd_build(&s(&[file.to_str().unwrap(), "--backend", "mir"])).unwrap_err();
        assert!(err.contains("mir"));
        // 冲突的 emit 选项
        let err = cmd_build(&s(&[file.to_str().unwrap(), "--emit-c", "--emit-rs"])).unwrap_err();
        assert!(err.contains("不能同时使用"));
        // 类型错误阻断构建
        let bad = dir.join("坏.xy");
        std::fs::write(&bad, "函数 主() { 让 x: 整数 = \"甲\"; }\n").unwrap();
        assert_eq!(
            cmd_build(&s(&[bad.to_str().unwrap(), "--no-color"])).unwrap(),
            1
        );
        // 未知选项
        assert!(cmd_build(&s(&[file.to_str().unwrap(), "--乱写"])).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
