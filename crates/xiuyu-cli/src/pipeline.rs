//! 共享编译流水线：前端检查（词法/语法/类型/借用）、后端执行与原生构建。
//!
//! 本模块同时被 `xiuyu` 与 `huocang` 两个二进制复用，所有函数均在两个入口中使用。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use xiuyu_ast::Program;
use xiuyu_codegen::BackendKind;
use xiuyu_hir::TypeckOutput;
use xiuyu_span::{render_diagnostics, Diagnostic, FileId, RenderOptions, Severity, SourceMap};

const ANSI_RED: &str = "\x1b[1;31m";
const ANSI_RESET: &str = "\x1b[0m";

/// 根据是否启用颜色，用 ANSI 转义序列包裹文本。
pub fn paint(color: bool, ansi: &str, text: &str) -> String {
    if color && !text.is_empty() {
        format!("{ansi}{text}{ANSI_RESET}")
    } else {
        text.to_string()
    }
}

/// 向标准输出写入文本并忽略管道关闭等写入错误（避免 `| head` 场景下 panic）。
pub fn print_stdout(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

/// 向标准错误写入文本并忽略写入错误。
pub fn print_stderr(text: &str) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(text.as_bytes());
    let _ = err.flush();
}

/// 判断是否启用彩色输出（`--no-color` 标志与 `NO_COLOR` 环境变量均会关闭颜色）。
pub fn color_enabled(no_color_flag: bool) -> bool {
    if no_color_flag {
        return false;
    }
    match std::env::var("NO_COLOR") {
        Ok(v) => v.is_empty(),
        Err(_) => true,
    }
}

/// 前端检查的结果集合。
pub struct CheckedProgram {
    pub program: Program,
    pub typed: TypeckOutput,
    pub diagnostics: Vec<Diagnostic>,
}

/// 诊断列表中是否包含 Error 级诊断。
pub fn has_errors(diags: &[Diagnostic]) -> bool {
    diags.iter().any(|d| d.severity == Severity::Error)
}

/// 统计诊断数量：`(错误数, 警告数)`。
pub fn diagnostic_counts(diags: &[Diagnostic]) -> (usize, usize) {
    let errors = diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    let warnings = diags
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .count();
    (errors, warnings)
}

/// 使用 Rustc 风格渲染器批量渲染诊断（含中文统计摘要）。
pub fn render_diagnostics_text(diags: &[Diagnostic], sm: &SourceMap, color: bool) -> String {
    render_diagnostics(diags, sm, RenderOptions { color })
}

/// 读取 UTF-8 源文件，失败时返回友好的中文错误信息。
pub fn load_source(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(source) => Ok(source),
        Err(err) => {
            let reason = match err.kind() {
                std::io::ErrorKind::NotFound => "文件不存在".to_string(),
                std::io::ErrorKind::PermissionDenied => "没有读取权限".to_string(),
                std::io::ErrorKind::InvalidData => "文件不是有效的 UTF-8 编码".to_string(),
                _ => err.to_string(),
            };
            Err(format!("无法读取文件 `{}`：{}", path.display(), reason))
        }
    }
}

/// 解析后端名称（支持中英文别名）。
pub fn parse_backend(raw: &str) -> Option<BackendKind> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "mir" | "解释" | "解释器" | "interp" => Some(BackendKind::Mir),
        "c" | "c99" | "cc" | "c语言" => Some(BackendKind::C99),
        "rust" | "rs" | "rustc" => Some(BackendKind::Rust),
        _ => None,
    }
}

/// 完整执行前端流水线：
/// 1. 词法 + 语法分析；若存在错误则直接返回（后续阶段无可靠 AST）。
/// 2. HIR 名称解析 + 类型检查。
/// 3. 仅当类型检查无误时执行所有权/借用检查。
pub fn check_source(file: FileId, source: &str) -> CheckedProgram {
    let (program, parse_diags) = xiuyu_parser::parse_source(file, source);
    check_parsed(program, parse_diags)
}

/// 将文件模块展开到同一作用域，各文件保留独立的跨度和诊断位置。
pub fn check_file(path: &Path, source: &str, sm: &mut SourceMap) -> Result<CheckedProgram, String> {
    fn expand(
        path: &Path,
        source: &str,
        sm: &mut SourceMap,
        stack: &mut Vec<PathBuf>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Program, String> {
        let file = sm.add_file(path.display().to_string(), source);
        let (mut program, errors) = xiuyu_parser::parse_source(file, source);
        let failed = has_errors(&errors);
        diagnostics.extend(errors);
        if failed {
            return Ok(program);
        }
        stack.push(path.canonicalize().unwrap_or_else(|_| path.to_owned()));
        let mut items = Vec::new();
        for item in program.items {
            if let xiuyu_ast::ItemKind::Mod(module) = &item.kind {
                if module.items.is_none() {
                    let child = path.with_file_name(format!("{}.xy", module.name.name));
                    if stack.len() >= 64 {
                        return Err(format!("模块嵌套过深：{}", child.display()));
                    }
                    if child.canonicalize().is_ok_and(|p| stack.contains(&p)) {
                        return Err(format!("模块循环引用：{} → {}", path.display(), child.display()));
                    }
                    let text = load_source(&child)?;
                    items.extend(expand(&child, &text, sm, stack, diagnostics)?.items);
                    continue;
                }
            }
            items.push(item);
        }
        stack.pop();
        program.items = items;
        Ok(program)
    }

    if !source.contains("模块") {
        let file = sm.add_file(path.display().to_string(), source);
        return Ok(check_source(file, source));
    }
    let mut diagnostics = Vec::new();
    let program = expand(path, source, sm, &mut Vec::new(), &mut diagnostics)?;
    Ok(check_parsed(program, diagnostics))
}

fn check_parsed(program: Program, parse_diags: Vec<Diagnostic>) -> CheckedProgram {
    if has_errors(&parse_diags) {
        return CheckedProgram {
            program,
            typed: TypeckOutput::default(),
            diagnostics: parse_diags,
        };
    }

    let typed = xiuyu_typeck::check_program(&program);
    let mut diagnostics = parse_diags;
    diagnostics.extend(typed.diagnostics.iter().cloned());

    if !has_errors(&diagnostics) {
        let borrow_diags = xiuyu_borrowck::check_borrows(&program, &typed);
        diagnostics.extend(borrow_diags);
    }

    CheckedProgram {
        program,
        typed,
        diagnostics,
    }
}

fn temp_exe_path(prefix: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = format!("{prefix}_{}_{}_{}", std::process::id(), nanos, seq);
    let name = if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem
    };
    std::env::temp_dir().join(name)
}

/// 在 Windows 上确保可执行文件路径以 `.exe` 结尾。
fn ensure_exe_suffix(out: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let has_exe = out
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !has_exe {
            let mut s = out.as_os_str().to_os_string();
            s.push(".exe");
            return PathBuf::from(s);
        }
    }
    out.to_path_buf()
}

/// 使用指定后端编译为原生可执行文件，返回最终输出路径（Windows 自动补 `.exe`）。
pub fn build_native(
    program: &Program,
    typed: &TypeckOutput,
    backend: BackendKind,
    out: &Path,
) -> Result<PathBuf, String> {
    if backend == BackendKind::Mir {
        return Err(
            "`编译` 不支持 MIR 解释器后端，请使用 `--backend c` 或 `--backend rust`".to_string(),
        );
    }
    let final_out = ensure_exe_suffix(out);
    if let Some(parent) = final_out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建输出目录 `{}`：{}", parent.display(), e))?;
    }
    match backend {
        BackendKind::C99 => {
            let source = xiuyu_codegen::emit_c99(program, typed)?;
            xiuyu_codegen::compile_c99_to_binary(&source, &final_out)?;
        }
        BackendKind::Rust => {
            let source = xiuyu_codegen::emit_rust(program, typed)?;
            xiuyu_codegen::compile_rust_to_binary(&source, &final_out)?;
        }
        BackendKind::Mir => unreachable!("上方已拒绝 MIR 后端"),
    }
    Ok(final_out)
}

/// 运行已通过前端检查的程序，返回进程退出码。
///
/// - `Mir`：调用 `lower_to_mir` + `interpret_with_output(&mir, true)` 实时输出；
/// - `C99` / `Rust`：生成源码、编译到临时可执行文件并执行，透传 stdout/stderr/退出码。
pub fn run_program(
    program: &Program,
    typed: &TypeckOutput,
    backend: BackendKind,
    color: bool,
) -> i32 {
    match backend {
        BackendKind::Mir => {
            let module = xiuyu_mir::lower_to_mir(program, typed);
            match xiuyu_mir::interpret_with_output(&module, true) {
                Ok(result) => result.exit_code,
                Err(msg) => {
                    print_stderr(&format!(
                        "{}\n",
                        paint(color, ANSI_RED, &format!("运行错误：{}", msg))
                    ));
                    1
                }
            }
        }
        BackendKind::C99 | BackendKind::Rust => {
            let exe = temp_exe_path("xiuyu_run");
            let built = match backend {
                BackendKind::C99 => xiuyu_codegen::emit_c99(program, typed)
                    .and_then(|src| xiuyu_codegen::compile_c99_to_binary(&src, &exe)),
                BackendKind::Rust => xiuyu_codegen::emit_rust(program, typed)
                    .and_then(|src| xiuyu_codegen::compile_rust_to_binary(&src, &exe)),
                BackendKind::Mir => unreachable!(),
            };
            if let Err(msg) = built {
                let _ = std::fs::remove_file(&exe);
                print_stderr(&format!(
                    "{}\n",
                    paint(color, ANSI_RED, &format!("编译失败：{}", msg))
                ));
                return 1;
            }
            let status = Command::new(&exe).status();
            let _ = std::fs::remove_file(&exe);
            match status {
                Ok(st) => st.code().unwrap_or(1),
                Err(err) => {
                    print_stderr(&format!(
                        "{}\n",
                        paint(
                            color,
                            ANSI_RED,
                            &format!("无法启动生成的可执行文件 `{}`：{}", exe.display(), err)
                        )
                    ));
                    1
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_modules_keep_spans_and_reject_cycles() {
        let dir = temp_exe_path("xy_mod");
        std::fs::create_dir(&dir).unwrap();
        let entry = dir.join("主.xy");
        let child = dir.join("辅助.xy");
        let source = "模块 辅助; 函数 主() { 打印行!(\"{}\", 答案()); }";
        std::fs::write(&entry, source).unwrap();
        std::fs::write(&child, "函数 答案() -> 整64 { 42 }").unwrap();
        let mut map = SourceMap::new();
        let result = check_file(&entry, source, &mut map).unwrap();
        assert!(!has_errors(&result.diagnostics));
        assert_eq!(result.program.items[0].span.file, FileId(1));
        std::fs::write(&child, "模块 主;").unwrap();
        let err = check_file(&entry, source, &mut map).err().unwrap();
        assert!(err.contains("循环引用"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn check_source_accepts_valid_program() {
        let src = r#"
结构 点 { x: 整数, y: 整数 }

函数 主() {
    让 p = 点 { x: 1, y: 2 };
    打印行!("{}", p.x + p.y);
}
"#;
        let checked = check_source(FileId(0), src);
        assert!(
            !has_errors(&checked.diagnostics),
            "不应有错误: {:?}",
            checked.diagnostics
        );
        assert_eq!(diagnostic_counts(&checked.diagnostics), (0, 0));
        assert!(checked.typed.hir.functions.contains_key("主"));
        assert!(checked.typed.hir.structs.contains_key("点"));
    }

    #[test]
    fn check_source_reports_lex_and_parse_errors() {
        let checked = check_source(FileId(0), "函数 主( {");
        assert!(has_errors(&checked.diagnostics));
        assert!(checked
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Error));
        assert!(checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref().is_some_and(|c| c.starts_with("锈01"))));

        let lex_bad = check_source(FileId(0), "函数 主() { 让 x = \"未闭合; }");
        assert!(has_errors(&lex_bad.diagnostics));
    }

    #[test]
    fn check_source_reports_type_errors() {
        let src = r#"
函数 主() {
    让 x: 整数 = "你好";
}
"#;
        let checked = check_source(FileId(0), src);
        assert!(has_errors(&checked.diagnostics));
        let diag = checked
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap();
        let code = diag.code.clone().unwrap_or_default();
        assert!(code.starts_with("锈03"), "实际错误码: {code}");
        assert!(
            diag.message.contains("类型") || diag.message.contains("期望"),
            "错误信息应为中文类型错误: {}",
            diag.message
        );
    }

    #[test]
    fn check_source_reports_borrow_errors() {
        let src = r#"
函数 主() {
    让 甲 = 字串::从("你好");
    让 乙 = 甲;
    让 丙 = 甲;
}
"#;
        let checked = check_source(FileId(0), src);
        assert!(has_errors(&checked.diagnostics));
        let codes: Vec<String> = checked
            .diagnostics
            .iter()
            .filter_map(|d| d.code.clone())
            .collect();
        assert!(
            codes.iter().any(|c| c == "锈0382"),
            "应报告移动后使用错误 锈0382，实际: {:?}",
            codes
        );
        // 渲染输出应为全中文且带错误码
        let mut sm = SourceMap::new();
        sm.add_file("测试.xy", src);
        let rendered = render_diagnostics_text(&checked.diagnostics, &sm, false);
        assert!(rendered.contains("错误[锈0382]"));
        assert!(!rendered.contains("\x1b["));
    }

    #[test]
    fn check_source_accepts_mutable_borrow_pattern() {
        let src = r#"
函数 主() {
    让 可变 x = 1;
    让 r = &可变 x;
    *r = 2;
    打印行!("{}", x);
}
"#;
        let checked = check_source(FileId(0), src);
        assert!(
            !has_errors(&checked.diagnostics),
            "不应有错误: {:?}",
            checked.diagnostics
        );
    }

    #[test]
    fn parse_backend_aliases() {
        assert_eq!(parse_backend("mir"), Some(BackendKind::Mir));
        assert_eq!(parse_backend("解释"), Some(BackendKind::Mir));
        assert_eq!(parse_backend("c"), Some(BackendKind::C99));
        assert_eq!(parse_backend("C99"), Some(BackendKind::C99));
        assert_eq!(parse_backend("rust"), Some(BackendKind::Rust));
        assert_eq!(parse_backend("RS"), Some(BackendKind::Rust));
        assert_eq!(parse_backend("未知"), None);
    }

    #[test]
    fn paint_respects_color_flag() {
        assert_eq!(paint(false, "\x1b[1;32m", "好"), "好");
        assert_eq!(paint(true, "\x1b[1;32m", "好"), "\x1b[1;32m好\x1b[0m");
        assert_eq!(paint(true, "\x1b[1;32m", ""), "");
    }

    #[test]
    fn build_native_rejects_mir_backend() {
        let (program, _) = xiuyu_parser::parse_source(FileId(0), "函数 主() {}");
        let typed = TypeckOutput::default();
        let err = build_native(&program, &typed, BackendKind::Mir, Path::new("输出")).unwrap_err();
        assert!(err.contains("MIR"));
    }

    #[test]
    fn run_program_runs_mir_and_returns_zero() {
        let src = "函数 主() { 返回; }";
        let checked = check_source(FileId(0), src);
        assert!(!has_errors(&checked.diagnostics));
        let code = run_program(&checked.program, &checked.typed, BackendKind::Mir, false);
        assert_eq!(code, 0);
    }

    #[test]
    fn load_source_reports_missing_file_in_chinese() {
        let err = load_source(Path::new("绝对不存在的文件_12345.xy")).unwrap_err();
        assert!(err.contains("无法读取文件"));
        assert!(err.contains("文件不存在"));
    }
}
