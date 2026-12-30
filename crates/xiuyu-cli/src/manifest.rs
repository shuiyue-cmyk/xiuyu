//! `货仓.toml` 项目清单解析、项目脚手架与测试函数发现。

use std::path::{Path, PathBuf};

use xiuyu_ast::{Item, ItemKind, Program};

/// 项目清单文件名。
pub const MANIFEST_FILE: &str = "货仓.toml";
/// 默认入口文件（相对项目根目录）。
pub const DEFAULT_ENTRY: &str = "源码/主.xy";
/// 编译产物目录名。
pub const TARGET_DIR: &str = "目标";

/// 货仓项目清单（简易手写 TOML 解析的产物）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub entry: String,
}

/// 解析 `货仓.toml` 文本。
///
/// 支持：
/// - 注释行 `# ...` 与行内注释（引号内 `#` 不会被裁剪）；
/// - `[包]` / `[project]` 等分节标题（仅作分组，键仍平铺解析）；
/// - `名称` / `版本` / `入口`（亦兼容 `name` / `version` / `entry`）；
/// - 单引号或双引号包裹的字符串值，以及不带引号的裸值。
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut entry: Option<String> = None;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            continue;
        }
        let content = strip_comment(line).trim();
        if content.is_empty() {
            continue;
        }
        let Some(eq) = content.find('=') else {
            return Err(format!(
                "货仓.toml 第 {line_no} 行格式无效：期望 `键 = \"值\"`，实际为 `{line}`"
            ));
        };
        let key = content[..eq].trim();
        let value_raw = content[eq + 1..].trim();
        if value_raw.is_empty() {
            return Err(format!(
                "货仓.toml 第 {line_no} 行格式无效：键 `{key}` 缺少取值"
            ));
        }
        let value = unquote(value_raw);
        match key {
            "名称" | "name" => name = Some(value),
            "版本" | "version" => version = Some(value),
            "入口" | "entry" => entry = Some(value),
            _ => {}
        }
    }

    Ok(Manifest {
        name: name.unwrap_or_else(|| "未命名项目".to_string()),
        version: version.unwrap_or_else(|| "0.1.0".to_string()),
        entry: entry.unwrap_or_else(|| DEFAULT_ENTRY.to_string()),
    })
}

fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c == '#' {
                    return &line[..i];
                }
            }
        }
    }
    line
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        let first = bytes[0] as char;
        if (first == '"' || first == '\'') && s.ends_with(first) {
            return s[1..s.len() - 1].to_string();
        }
    }
    s.to_string()
}

/// 从项目根目录读取并解析 `货仓.toml`。
pub fn load_manifest(root: &Path) -> Result<Manifest, String> {
    let path = root.join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => format!(
            "当前目录下未找到 `{MANIFEST_FILE}`，请先运行 `huocang 新建 <项目名>` 创建货仓项目"
        ),
        _ => format!("无法读取 `{}`：{}", path.display(), err),
    })?;
    parse_manifest(&text)
}

/// 将清单中的入口路径解析为实际文件路径。
pub fn entry_path(root: &Path, manifest: &Manifest) -> PathBuf {
    let p = Path::new(&manifest.entry);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

/// 货仓项目默认入口源码模板：包含结构体、方法、`主` 函数与一个演示测试。
pub fn template_main_source() -> String {
    r#"// 欢迎使用锈语 (Xiuyu)！
// 本文件由货仓 (huocang) 自动生成，可直接运行：huocang 运行

结构 问候 {
    公开 对象: 字串,
    公开 次数: 整数,
}

实现 问候 {
    函数 新建(对象: 字串, 次数: 整数) -> 问候 {
        问候 { 对象: 对象, 次数: 次数 }
    }

    函数 致意(&自身) {
        让 可变 轮次 = 1;
        当 轮次 <= 自身.次数 {
            打印行!("你好，{}！这是第 {} 次问候。", 自身.对象, 轮次);
            轮次 = 轮次 + 1;
        }
    }
}

函数 主() {
    让 问候对象 = 问候::新建(字串::从("世界"), 3);
    问候对象.致意();
}

函数 测试_问候对象() {
    让 问候对象 = 问候::新建(字串::从("测试"), 2);
    断言相等!(问候对象.次数, 2);
}
"#
    .to_string()
}

fn escape_toml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn write_text(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| format!("无法写入 `{}`：{}", path.display(), e))
}

/// 在 `dir` 目录下创建新的货仓项目：`货仓.toml`、`源码/主.xy` 与 `.gitignore`。
pub fn create_project(dir: &Path, project_name: &str) -> Result<(), String> {
    let project_name = project_name.trim();
    if project_name.is_empty() {
        return Err("项目名不能为空".to_string());
    }
    if dir.exists() {
        let empty = std::fs::read_dir(dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(format!(
                "目录 `{}` 已存在且非空，无法创建新项目",
                dir.display()
            ));
        }
    }
    let src_dir = dir.join("源码");
    std::fs::create_dir_all(&src_dir)
        .map_err(|e| format!("无法创建项目目录 `{}`：{}", dir.display(), e))?;

    let manifest = format!(
        "# 货仓 (huocang) 项目清单\n[包]\n名称 = \"{}\"\n版本 = \"0.1.0\"\n入口 = \"{}\"\n",
        escape_toml(project_name),
        DEFAULT_ENTRY
    );
    write_text(&dir.join(MANIFEST_FILE), &manifest)?;
    write_text(&dir.join(DEFAULT_ENTRY), &template_main_source())?;
    write_text(&dir.join(".gitignore"), "/目标/\n*.pdb\n")?;
    Ok(())
}

/// 扫描程序中所有名为 `测试_*` 或 `test_*` 的无参函数（含内联模块中的函数）。
pub fn find_tests(program: &Program) -> Vec<String> {
    let mut names = Vec::new();
    collect_tests(&program.items, &mut names);
    names
}

fn collect_tests(items: &[Item], out: &mut Vec<String>) {
    for item in items {
        match &item.kind {
            ItemKind::Fn(f) => {
                let name = f.name.name.as_str();
                let is_test_name = name.starts_with("测试_") || name.starts_with("test_");
                if is_test_name && f.params.is_empty() && f.body.is_some() {
                    out.push(f.name.name.clone());
                }
            }
            ItemKind::Mod(m) => {
                if let Some(inner) = &m.items {
                    collect_tests(inner, out);
                }
            }
            _ => {}
        }
    }
}

/// 克隆程序并将指定测试函数重命名为入口函数 `主`，同时避开原有 `主` 的冲突，
/// 以便复用 MIR 解释器逐个运行测试。
pub fn program_for_test(program: &Program, test_name: &str) -> Program {
    let mut cloned = program.clone();
    rename_for_test(&mut cloned.items, test_name);
    cloned
}

fn rename_for_test(items: &mut [Item], test_name: &str) {
    for item in items.iter_mut() {
        match &mut item.kind {
            ItemKind::Fn(f) => {
                if f.name.name == test_name {
                    f.name.name = "主".to_string();
                } else if f.name.name == "主" {
                    f.name.name = "__原入口主函数__".to_string();
                }
            }
            ItemKind::Mod(m) => {
                if let Some(inner) = &mut m.items {
                    rename_for_test(inner, test_name);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiuyu_span::FileId;

    #[test]
    fn parses_manifest_with_section_and_comments() {
        let text = r#"
# 货仓清单
[包]
名称 = "演示项目" # 行内注释
版本 = "0.2.0"
入口 = "源码/主.xy"
# 未知字段会被忽略
作者 = "锈语开发者"
"#;
        let m = parse_manifest(text).unwrap();
        assert_eq!(m.name, "演示项目");
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.entry, "源码/主.xy");
    }

    #[test]
    fn parses_manifest_with_english_keys_and_defaults() {
        let m = parse_manifest("name = 'hello'\nversion = 1.2.3\nentry = src/main.xy\n").unwrap();
        assert_eq!(m.name, "hello");
        assert_eq!(m.version, "1.2.3");
        assert_eq!(m.entry, "src/main.xy");

        let defaults = parse_manifest("# 空清单\n").unwrap();
        assert_eq!(defaults.name, "未命名项目");
        assert_eq!(defaults.version, "0.1.0");
        assert_eq!(defaults.entry, DEFAULT_ENTRY);
    }

    #[test]
    fn rejects_malformed_manifest_lines() {
        let err = parse_manifest("[包]\n名称 \"缺失等号\"\n").unwrap_err();
        assert!(err.contains("第 2 行"));
        assert!(err.contains("格式无效"));

        let err2 = parse_manifest("名称 = \n").unwrap_err();
        assert!(err2.contains("缺少取值"));
    }

    #[test]
    fn template_source_parses_cleanly_and_is_formattable() {
        let src = template_main_source();
        let (program, diags) = xiuyu_parser::parse_source(FileId(0), &src);
        assert!(diags.is_empty(), "模板解析失败: {:?}", diags);
        let formatted = xiuyu_fmt::format_program(&program);
        let (_, diags2) = xiuyu_parser::parse_source(FileId(0), &formatted);
        assert!(diags2.is_empty(), "格式化模板解析失败: {:?}", diags2);
        assert_eq!(formatted, xiuyu_fmt::format_program(
            &xiuyu_parser::parse_source(FileId(0), &formatted).0
        ));
        assert!(formatted.contains("结构 问候"));
        assert!(formatted.contains("实现 问候"));
        assert!(formatted.contains("函数 主()"));
        assert!(formatted.contains("函数 测试_问候对象()"));
    }

    #[test]
    fn find_tests_matches_prefix_and_zero_params_only() {
        let src = r#"
函数 主() {}

函数 测试_加法() {}
函数 test_英文() {}
函数 测试_带参数(甲: 整数) {}
函数 测试_返回类型() -> 整数 { 1 }
函数 辅助函数() {}

模块 内部 {
    函数 test_模块内() {}
    函数 测试_带自身(&自身) {}
}
"#;
        let (program, diags) = xiuyu_parser::parse_source(FileId(0), src);
        assert!(diags.is_empty(), "{:?}", diags);
        let tests = find_tests(&program);
        assert_eq!(
            tests,
            vec!["测试_加法", "test_英文", "测试_返回类型", "test_模块内"]
        );
    }

    #[test]
    fn program_for_test_renames_target_and_avoids_main_clash() {
        let src = "函数 主() { 返回 1; } 函数 测试_甲() { 返回 2; }";
        let (program, _) = xiuyu_parser::parse_source(FileId(0), src);
        let p = program_for_test(&program, "测试_甲");
        let names: Vec<String> = p
            .items
            .iter()
            .filter_map(|it| match &it.kind {
                ItemKind::Fn(f) => Some(f.name.name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["__原入口主函数__", "主"]);
    }

    #[test]
    fn create_project_scaffolds_files() {
        let dir = std::env::temp_dir().join(format!(
            "xiuyu_huocang_scaffold_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        create_project(&dir, "演示项目").unwrap();
        assert!(dir.join(MANIFEST_FILE).exists());
        assert!(dir.join("源码").join("主.xy").exists());
        assert!(dir.join(".gitignore").exists());

        let manifest = load_manifest(&dir).unwrap();
        assert_eq!(manifest.name, "演示项目");
        assert_eq!(manifest.entry, "源码/主.xy");
        assert!(entry_path(&dir, &manifest).exists());

        // 非空目录再次创建应报错
        let err = create_project(&dir, "演示项目").unwrap_err();
        assert!(err.contains("已存在"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
