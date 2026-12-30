//! 货仓 (huocang) —— 锈语项目管理与构建工具。
//!
//! 支持中英文双语子命令：新建/new、运行/run、编译/build、检查/check、测试/test、
//! 版本/--version、帮助/--help。

mod manifest;
mod pipeline;

use std::io::Write;
use std::path::{Path, PathBuf};

use manifest::{
    create_project, entry_path, find_tests, load_manifest, program_for_test, TARGET_DIR,
};
use pipeline::{
    build_native, check_source, color_enabled, diagnostic_counts, has_errors, load_source, paint,
    parse_backend, render_diagnostics_text, run_program,
};
use xiuyu_codegen::BackendKind;
use xiuyu_span::SourceMap;

const ANSI_RED: &str = "\x1b[1;31m";
const ANSI_GREEN: &str = "\x1b[1;32m";
const ANSI_CYAN: &str = "\x1b[1;36m";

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

fn huocang_color(args: &[String]) -> bool {
    color_enabled(args.iter().any(|a| a == "--no-color"))
}

fn version_text() -> String {
    format!(
        "货仓 (huocang) 版本 {} — 锈语 (Xiuyu) 项目管理与构建工具\n",
        env!("CARGO_PKG_VERSION")
    )
}

fn help_text(color: bool) -> String {
    let title = paint(
        color,
        ANSI_CYAN,
        &format!(
            "货仓 (huocang) v{} — 锈语项目管理与构建工具",
            env!("CARGO_PKG_VERSION")
        ),
    );
    let head = |s: &str| paint(color, "\x1b[1;33m", s);
    let cmd = |s: &str| paint(color, ANSI_GREEN, s);
    format!(
        r#"{title}

{usage}
    {huocang} <子命令> [选项]

{commands}
    {new_cmd} {new_desc}
    {run_cmd} {run_desc}
        --backend mir|c|rust        选择执行后端（默认 mir 解释器）
    {build_cmd} {build_desc}
        --backend c|rust            选择代码生成后端（默认 c）
        -o, --output <输出>         指定输出路径（默认 目标/<名称>）
    {check_cmd} {check_desc}
    {test_cmd} {test_desc}
    {version_cmd} {version_desc}
    {help_cmd} {help_desc}

{options}
    --no-color                      关闭 ANSI 彩色输出

{example}
    {e1}
    {e2}
    {e3}
    {e4}
"#,
        title = title,
        usage = head("用法："),
        commands = head("子命令："),
        options = head("通用选项："),
        example = head("示例："),
        huocang = cmd("huocang"),
        new_cmd = cmd("新建, new <项目名>"),
        new_desc = "创建新项目（货仓.toml、源码/主.xy、.gitignore）",
        run_cmd = cmd("运行, run"),
        run_desc = "编译并立即运行当前项目入口",
        build_cmd = cmd("编译, build"),
        build_desc = "将项目入口编译为 目标/<名称> 下的原生可执行文件",
        check_cmd = cmd("检查, check"),
        check_desc = "对项目入口执行完整词法/语法/类型/借用检查",
        test_cmd = cmd("测试, test"),
        test_desc = "运行入口文件中所有 `测试_*` / `test_*` 无参函数并输出中文测试报告",
        version_cmd = cmd("版本, version, --version, -V"),
        version_desc = "显示版本信息",
        help_cmd = cmd("帮助, help, --help, -h"),
        help_desc = "显示本帮助信息",
        e1 = cmd("huocang 新建 我的项目"),
        e2 = cmd("huocang 运行"),
        e3 = cmd("huocang 编译 --backend c"),
        e4 = cmd("huocang 测试"),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run_cli(&args);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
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
        print_out!("{}", help_text(huocang_color(raw_args)));
        return 0;
    };
    if sub == "--no-color" {
        print_out!("{}", help_text(false));
        return 0;
    }
    let rest = &args[1..];
    let result = match sub.as_str() {
        "新建" | "new" => cmd_new(rest),
        "运行" | "run" => cmd_run(rest),
        "编译" | "build" => cmd_build(rest),
        "检查" | "check" => cmd_check(rest),
        "测试" | "test" => cmd_test(rest),
        "版本" | "version" | "--version" | "-V" => {
            print_out!("{}", version_text());
            Ok(0)
        }
        "帮助" | "help" | "--help" | "-h" => {
            print_out!("{}", help_text(huocang_color(args)));
            Ok(0)
        }
        other => Err(format!(
            "未知子命令 `{other}`。运行 `huocang 帮助` 查看可用命令"
        )),
    };
    match result {
        Ok(code) => code,
        Err(msg) => {
            print_errln!(
                "{}",
                paint(huocang_color(args), ANSI_RED, &format!("错误：{msg}"))
            );
            1
        }
    }
}

fn split_flag_value(arg: &str) -> Option<(&str, &str)> {
    let (flag, value) = arg.split_once('=')?;
    if flag.starts_with('-') {
        Some((flag, value))
    } else {
        None
    }
}

fn current_root() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|e| format!("无法获取当前工作目录：{e}"))
}

// ── 新建 ───────────────────────────────────────────────────────────

fn cmd_new(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "huocang 新建 <项目名>";
    let mut name: Option<String> = None;
    let mut no_color = false;
    for a in args {
        if a == "--no-color" {
            no_color = true;
        } else if a.starts_with('-') {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        } else if name.is_none() {
            name = Some(a.clone());
        } else {
            return Err(format!("多余的参数 `{a}`。用法：{USAGE}"));
        }
    }
    let name = name.ok_or_else(|| format!("缺少项目名。用法：{USAGE}"))?;
    let dir = PathBuf::from(&name);
    let project_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("无效的项目名 `{name}`"))?;
    if project_name.is_empty() {
        return Err(format!("无效的项目名 `{name}`"));
    }
    create_project(&dir, &project_name)?;
    let color = color_enabled(no_color);
    print_outln!(
        "{}",
        paint(
            color,
            ANSI_GREEN,
            &format!("✓ 已创建货仓项目 `{project_name}`：{}", dir.display())
        )
    );
    print_outln!("   货仓.toml    项目清单（名称 / 版本 / 入口）");
    print_outln!("   源码/主.xy   入口源码（结构体与方法示例，含演示测试）");
    print_outln!("   .gitignore   忽略 /目标/ 编译产物");
    print_outln!("下一步：");
    print_outln!("   cd {}", dir.display());
    print_outln!("   huocang 运行");
    print_outln!("   huocang 测试");
    Ok(0)
}

// ── 项目公共装载 ───────────────────────────────────────────────────

/// 读取清单与入口文件，执行完整前端检查。
/// Err 为致命错误（清单/文件读取）；Ok(Err(exit_code)) 表示诊断已输出。
fn load_and_check(
    root: &Path,
    color: bool,
) -> Result<Result<pipeline::CheckedProgram, i32>, String> {
    let manifest = load_manifest(root)?;
    let entry = entry_path(root, &manifest);
    if !entry.exists() {
        return Err(format!(
            "找不到项目入口文件 `{}`（清单入口：{}）",
            entry.display(),
            manifest.entry
        ));
    }
    let source = load_source(&entry)?;
    let mut sm = SourceMap::new();
    let fid = sm.add_file(entry.display().to_string(), source.clone());
    let checked = check_source(fid, &source);
    if has_errors(&checked.diagnostics) {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
        return Ok(Err(1));
    }
    if !checked.diagnostics.is_empty() {
        print_err!("{}", render_diagnostics_text(&checked.diagnostics, &sm, color));
    }
    Ok(Ok(checked))
}

// ── 运行 ───────────────────────────────────────────────────────────

fn run_project(root: &Path, backend_raw: Option<&str>, color: bool) -> Result<i32, String> {
    let backend = match backend_raw {
        None => BackendKind::Mir,
        Some(raw) => parse_backend(raw)
            .ok_or_else(|| format!("不支持的执行后端 `{raw}`（可选：mir、c、rust）"))?,
    };
    let checked = match load_and_check(root, color)? {
        Ok(checked) => checked,
        Err(code) => return Ok(code),
    };
    Ok(run_program(&checked.program, &checked.typed, backend, color))
}

fn cmd_run(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "huocang 运行 [--backend mir|c|rust] [--no-color]";
    let mut backend_raw: Option<String> = None;
    let mut no_color = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--no-color" {
            no_color = true;
        } else if let Some((flag, value)) = split_flag_value(a) {
            if flag == "--backend" || flag == "-b" {
                backend_raw = Some(value.to_string());
            } else {
                return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
            }
        } else if a == "--backend" || a == "-b" {
            i += 1;
            let value = args
                .get(i)
                .cloned()
                .ok_or_else(|| format!("选项 `{a}` 缺少参数值"))?;
            backend_raw = Some(value);
        } else {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        }
        i += 1;
    }
    let root = current_root()?;
    let color = color_enabled(no_color);
    run_project(&root, backend_raw.as_deref(), color)
}

// ── 编译 ───────────────────────────────────────────────────────────

fn build_project(
    root: &Path,
    backend_raw: Option<&str>,
    output: Option<&str>,
    color: bool,
) -> Result<i32, String> {
    let backend = match backend_raw {
        None => BackendKind::C99,
        Some(raw) => parse_backend(raw)
            .ok_or_else(|| format!("不支持的编译后端 `{raw}`（可选：c、rust）"))?,
    };
    if backend == BackendKind::Mir {
        return Err(
            "`huocang 编译` 仅支持 C99（c）与 Rust（rust）后端，不能使用 mir 后端".to_string(),
        );
    }
    let checked = match load_and_check(root, color)? {
        Ok(checked) => checked,
        Err(code) => return Ok(code),
    };
    let manifest = load_manifest(root)?;
    let out_path = match output {
        Some(out) => PathBuf::from(out),
        None => root.join(TARGET_DIR).join(&manifest.name),
    };
    match build_native(&checked.program, &checked.typed, backend, &out_path) {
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

fn cmd_build(args: &[String]) -> Result<i32, String> {
    const USAGE: &str = "huocang 编译 [--backend c|rust] [-o <输出>] [--no-color]";
    let mut backend_raw: Option<String> = None;
    let mut output: Option<String> = None;
    let mut no_color = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--no-color" {
            no_color = true;
        } else if let Some((flag, value)) = split_flag_value(a) {
            match flag {
                "--backend" | "-b" => backend_raw = Some(value.to_string()),
                "-o" | "--output" => output = Some(value.to_string()),
                _ => return Err(format!("未知选项 `{a}`。用法：{USAGE}")),
            }
        } else if a == "--backend" || a == "-b" || a == "-o" || a == "--output" {
            i += 1;
            let value = args
                .get(i)
                .cloned()
                .ok_or_else(|| format!("选项 `{a}` 缺少参数值"))?;
            if a == "-o" || a == "--output" {
                output = Some(value);
            } else {
                backend_raw = Some(value);
            }
        } else {
            return Err(format!("未知选项 `{a}`。用法：{USAGE}"));
        }
        i += 1;
    }
    let root = current_root()?;
    let color = color_enabled(no_color);
    build_project(&root, backend_raw.as_deref(), output.as_deref(), color)
}

// ── 检查 ───────────────────────────────────────────────────────────

fn check_project(root: &Path, color: bool) -> Result<i32, String> {
    let manifest = load_manifest(root)?;
    let checked = match load_and_check(root, color)? {
        Ok(checked) => checked,
        Err(code) => return Ok(code),
    };
    let (errors, _warnings) = diagnostic_counts(&checked.diagnostics);
    print_outln!(
        "{}",
        paint(
            color,
            ANSI_GREEN,
            &format!("✓ 检查通过：{}（{} 个错误）", manifest.entry, errors)
        )
    );
    Ok(0)
}

fn cmd_check(args: &[String]) -> Result<i32, String> {
    let mut no_color = false;
    for a in args {
        if a == "--no-color" {
            no_color = true;
        } else {
            return Err(format!("未知选项 `{a}`。用法：huocang 检查 [--no-color]"));
        }
    }
    let root = current_root()?;
    let color = color_enabled(no_color);
    check_project(&root, color)
}

// ── 测试 ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct TestEntry {
    name: String,
    passed: bool,
    detail: Option<String>,
    stdout: String,
}

/// 测试运行报告（供 `huocang 测试` 渲染）。
#[derive(Debug, Clone, Default)]
struct TestReport {
    entries: Vec<TestEntry>,
    passed: usize,
    failed: usize,
}

impl TestReport {
    fn total(&self) -> usize {
        self.entries.len()
    }

    fn exit_code(&self) -> i32 {
        if self.failed == 0 {
            0
        } else {
            1
        }
    }

    fn render(&self, color: bool) -> String {
        let mut out = String::new();
        out.push_str(&format!("运行 {} 个测试\n", self.total()));
        if self.entries.is_empty() {
            out.push_str("\n未发现测试函数（请在入口源码中定义以 `测试_` 或 `test_` 开头的无参函数）\n\n");
        } else {
            out.push('\n');
            for entry in &self.entries {
                let status = if entry.passed {
                    paint(color, ANSI_GREEN, "通过")
                } else {
                    paint(color, ANSI_RED, "失败")
                };
                out.push_str(&format!("测试 {} ... {}\n", entry.name, status));
                if let Some(detail) = &entry.detail {
                    out.push_str(&format!("    {}\n", detail));
                }
                if !entry.passed && !entry.stdout.is_empty() {
                    for line in entry.stdout.lines() {
                        out.push_str(&format!("    | {}\n", line));
                    }
                }
            }
            out.push('\n');
        }
        let (label, ansi) = if self.failed == 0 {
            ("通过", ANSI_GREEN)
        } else {
            ("失败", ANSI_RED)
        };
        let summary = format!(
            "测试结果：{}。{} 个通过；{} 个失败；0 个忽略",
            label, self.passed, self.failed
        );
        out.push_str(&paint(color, ansi, &summary));
        out.push('\n');
        out
    }
}

/// 扫描入口文件并以 MIR 解释器逐个运行测试函数。
///
/// 成功时返回 [`TestReport`]；清单/文件/前端诊断错误以已渲染的中文字符串返回。
fn run_project_tests(root: &Path, color: bool) -> Result<TestReport, String> {
    let manifest = load_manifest(root)
        .map_err(|e| format!("{}\n", paint(color, ANSI_RED, &format!("错误：{e}"))))?;
    let entry = entry_path(root, &manifest);
    if !entry.exists() {
        return Err(format!(
            "{}\n",
            paint(
                color,
                ANSI_RED,
                &format!("错误：找不到项目入口文件 `{}`", entry.display())
            )
        ));
    }
    let source = load_source(&entry)
        .map_err(|e| format!("{}\n", paint(color, ANSI_RED, &format!("错误：{e}"))))?;

    let mut sm = SourceMap::new();
    let fid = sm.add_file(entry.display().to_string(), source.clone());
    let checked = check_source(fid, &source);
    if has_errors(&checked.diagnostics) {
        return Err(render_diagnostics_text(&checked.diagnostics, &sm, color));
    }

    let tests = find_tests(&checked.program);
    let mut report = TestReport::default();
    for name in tests {
        let program = program_for_test(&checked.program, &name);
        let typed = xiuyu_typeck::check_program(&program);
        let module = xiuyu_mir::lower_to_mir(&program, &typed);
        match xiuyu_mir::interpret_with_output(&module, false) {
            Ok(result) if result.exit_code == 0 => {
                report.passed += 1;
                report.entries.push(TestEntry {
                    name,
                    passed: true,
                    detail: None,
                    stdout: result.stdout,
                });
            }
            Ok(result) => {
                report.failed += 1;
                report.entries.push(TestEntry {
                    name,
                    passed: false,
                    detail: Some(format!("测试以非零退出码 {} 结束", result.exit_code)),
                    stdout: result.stdout,
                });
            }
            Err(msg) => {
                report.failed += 1;
                report.entries.push(TestEntry {
                    name,
                    passed: false,
                    detail: Some(msg),
                    stdout: String::new(),
                });
            }
        }
    }
    Ok(report)
}

fn run_test_command(root: &Path, color: bool) -> Result<i32, String> {
    match run_project_tests(root, color) {
        Ok(report) => {
            print_out!("{}", report.render(color));
            Ok(report.exit_code())
        }
        Err(rendered) => {
            print_err!("{}", rendered);
            Ok(1)
        }
    }
}

fn cmd_test(args: &[String]) -> Result<i32, String> {
    let mut no_color = false;
    for a in args {
        if a == "--no-color" {
            no_color = true;
        } else {
            return Err(format!("未知选项 `{a}`。用法：huocang 测试 [--no-color]"));
        }
    }
    let root = current_root()?;
    let color = color_enabled(no_color);
    run_test_command(&root, color)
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
            "xiuyu_huocang_{tag}_{}_{}_{}",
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

    fn make_project(tag: &str, main_source: &str) -> PathBuf {
        let parent = temp_dir(tag);
        let project = parent.join("演示");
        create_project(&project, "演示").unwrap();
        std::fs::write(project.join("源码").join("主.xy"), main_source).unwrap();
        project
    }

    #[test]
    fn help_and_version_are_chinese() {
        let version = version_text();
        assert!(version.contains("货仓"));
        assert!(version.contains("huocang"));
        assert!(version.contains(env!("CARGO_PKG_VERSION")));
        let help = help_text(false);
        for needle in ["新建", "运行", "编译", "检查", "测试", "版本", "帮助", "--backend"] {
            assert!(help.contains(needle), "帮助缺少 `{needle}`:\n{help}");
        }
        assert!(!help.contains("\x1b["));
        assert_eq!(run_cli(&s(&["版本"])), 0);
        assert_eq!(run_cli(&s(&["帮助", "--no-color"])), 0);
        assert_eq!(run_cli(&s(&["--no-color"])), 0);
        assert_eq!(run_cli(&s(&["--no-color", "版本"])), 0);
        assert_eq!(run_cli(&s(&["未知命令"])), 1);
    }

    #[test]
    fn new_command_creates_complete_project() {
        let parent = temp_dir("new");
        let project = parent.join("你好项目");
        let code = cmd_new(&s(&[project.to_str().unwrap(), "--no-color"])).unwrap();
        assert_eq!(code, 0);
        assert!(project.join("货仓.toml").exists());
        assert!(project.join("源码").join("主.xy").exists());
        assert!(project.join(".gitignore").exists());

        let manifest = load_manifest(&project).unwrap();
        assert_eq!(manifest.name, "你好项目");
        assert_eq!(manifest.entry, "源码/主.xy");

        // 缺少项目名
        assert!(cmd_new(&s(&[])).is_err());
        // 非空目录重复创建
        assert!(cmd_new(&s(&[project.to_str().unwrap(), "--no-color"])).is_err());
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn scaffolded_project_checks_runs_and_passes_tests() {
        let parent = temp_dir("scaffold");
        let project = parent.join("问候");
        create_project(&project, "问候").unwrap();

        // 检查通过
        assert_eq!(check_project(&project, false).unwrap(), 0);
        // MIR 运行成功
        assert_eq!(run_project(&project, None, false).unwrap(), 0);
        // 测试发现并运行通过
        let report = run_project_tests(&project, false).unwrap();
        assert_eq!(report.total(), 1, "报告: {}", report.render(false));
        assert_eq!(report.passed, 1);
        assert_eq!(report.failed, 0);
        assert_eq!(report.exit_code(), 0);
        let text = report.render(false);
        assert!(text.contains("运行 1 个测试"));
        assert!(text.contains("测试 测试_问候对象 ... 通过"));
        assert!(text.contains("测试结果：通过。1 个通过；0 个失败；0 个忽略"));
        assert!(!text.contains("\x1b["));

        let colored = report.render(true);
        assert!(colored.contains("测试结果：通过。1 个通过；0 个失败；0 个忽略"));
        // 渲染带颜色时摘要文本仍包含中文关键词
        assert!(colored.contains("通过"));

        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn test_command_reports_pass_and_failure_details() {
        let src = r#"
函数 主() { 断言!(真); }

函数 测试_通过() { 断言!(真); }

函数 test_英文名() { 断言相等!(1 + 1, 2); }

函数 测试_失败() { 断言相等!(1, 2); }

函数 测试_带参数(x: 整数) { 断言!(假); }

函数 辅助函数() { 恐慌!("不应被当作测试运行"); }
"#;
        let project = make_project("tests", src);
        let report = run_project_tests(&project, false).unwrap();
        assert_eq!(report.total(), 3);
        assert_eq!(report.passed, 2);
        assert_eq!(report.failed, 1);
        assert_eq!(report.exit_code(), 1);

        let text = report.render(false);
        assert!(text.contains("运行 3 个测试"), "{text}");
        assert!(text.contains("测试 测试_通过 ... 通过"), "{text}");
        assert!(text.contains("测试 test_英文名 ... 通过"), "{text}");
        assert!(text.contains("测试 测试_失败 ... 失败"), "{text}");
        assert!(text.contains("断言相等失败"), "{text}");
        assert!(text.contains("测试结果：失败。2 个通过；1 个失败；0 个忽略"), "{text}");
        assert!(!text.contains("辅助函数"), "{text}");
        assert!(!text.contains("带参数"), "{text}");

        // 命令入口返回非零退出码
        assert_eq!(run_test_command(&project, false).unwrap(), 1);
        let _ = std::fs::remove_dir_all(project.parent().unwrap());
    }

    #[test]
    fn test_command_with_no_tests_reports_zero() {
        let project = make_project("notests", "函数 主() { 返回; }\n");
        let report = run_project_tests(&project, false).unwrap();
        assert_eq!(report.total(), 0);
        assert_eq!(report.exit_code(), 0);
        let text = report.render(false);
        assert!(text.contains("运行 0 个测试"));
        assert!(text.contains("未发现测试函数"));
        let _ = std::fs::remove_dir_all(project.parent().unwrap());
    }

    #[test]
    fn test_and_check_reject_frontend_errors() {
        let src = "函数 主() {\n    让 甲 = 字串::从(\"你好\");\n    让 乙 = 甲;\n    让 丙 = 甲;\n}\n\n函数 测试_甲() {}\n";
        let project = make_project("borrow", src);
        assert_eq!(check_project(&project, false).unwrap(), 1);
        assert_eq!(run_project(&project, None, false).unwrap(), 1);
        let err = run_project_tests(&project, false).unwrap_err();
        assert!(err.contains("错误[锈0382]"), "实际: {err}");
        assert_eq!(run_test_command(&project, false).unwrap(), 1);
        let _ = std::fs::remove_dir_all(project.parent().unwrap());
    }

    #[test]
    fn run_project_handles_runtime_panic() {
        let project = make_project("panic", "函数 主() { 恐慌!(\"出错了\"); }\n");
        assert_eq!(run_project(&project, None, false).unwrap(), 1);
        assert!(run_project(&project, Some("未知后端"), false).is_err());
        let _ = std::fs::remove_dir_all(project.parent().unwrap());
    }

    #[test]
    fn commands_report_missing_manifest_and_bad_entry() {
        let empty = temp_dir("empty");
        for res in [
            check_project(&empty, false),
            run_project(&empty, None, false),
            build_project(&empty, None, None, false),
            run_project_tests(&empty, false).map(|r| r.exit_code()),
        ] {
            let err = res.unwrap_err();
            assert!(err.contains("货仓.toml"), "实际: {err}");
        }

        // 清单存在但入口缺失
        let root = temp_dir("no_entry");
        std::fs::write(
            root.join("货仓.toml"),
            "[包]\n名称 = \"缺入口\"\n版本 = \"0.1.0\"\n入口 = \"源码/主.xy\"\n",
        )
        .unwrap();
        let err = check_project(&root, false).unwrap_err();
        assert!(err.contains("找不到项目入口文件"), "实际: {err}");
        let err2 = run_project_tests(&root, false).unwrap_err();
        assert!(err2.contains("找不到项目入口文件"), "实际: {err2}");

        let _ = std::fs::remove_dir_all(&empty);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_project_rejects_mir_and_type_errors() {
        let project = make_project("build", "函数 主() { 返回; }\n");
        let err = build_project(&project, Some("mir"), None, false).unwrap_err();
        assert!(err.contains("mir"), "实际: {err}");

        std::fs::write(
            project.join("源码").join("主.xy"),
            "函数 主() { 让 x: 整数 = \"字串\"; }\n",
        )
        .unwrap();
        // 类型错误在代码生成之前被阻断
        assert_eq!(
            build_project(&project, None, None, false).unwrap(),
            1
        );
        // 无效后端名
        let err = build_project(&project, Some("汇编"), None, false).unwrap_err();
        assert!(err.contains("不支持的编译后端"));
        let _ = std::fs::remove_dir_all(project.parent().unwrap());
    }

    #[test]
    fn command_arg_validation() {
        assert!(cmd_run(&s(&["--乱写"])).is_err());
        assert!(cmd_build(&s(&["--乱写"])).is_err());
        assert!(cmd_check(&s(&["--乱写"])).is_err());
        assert!(cmd_test(&s(&["--乱写"])).is_err());
        assert!(cmd_run(&s(&["--backend"])).is_err());
        assert!(cmd_build(&s(&["-o"])).is_err());

        // 颜色辅助函数
        assert!(!huocang_color(&s(&["--no-color"])));
        let painted = paint(false, ANSI_CYAN, "提示");
        assert_eq!(painted, "提示");
        assert!(paint(true, ANSI_CYAN, "提示").contains("\x1b[1;36m"));
    }
}
