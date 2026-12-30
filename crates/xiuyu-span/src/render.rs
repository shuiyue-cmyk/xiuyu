//! 诊断渲染模块（支持 ANSI 彩色与 CJK 宽字符对齐）。

use std::collections::BTreeMap;

use crate::{str_display_width, Diagnostic, FileId, Label, Severity, SourceFile, SourceMap};

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub color: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self { color: true }
    }
}

const RESET: &str = "\x1b[0m";
const BOLD_RED: &str = "\x1b[1;31m";
const BOLD_YELLOW: &str = "\x1b[1;33m";
const BOLD_CYAN: &str = "\x1b[1;36m";
const BOLD_GREEN: &str = "\x1b[1;32m";
const BLUE: &str = "\x1b[34m";
const CYAN: &str = "\x1b[36m";
const GREEN: &str = "\x1b[32m";

fn paint(opts: RenderOptions, ansi: &str, text: &str) -> String {
    if opts.color && !text.is_empty() {
        format!("{ansi}{text}{RESET}")
    } else {
        text.to_string()
    }
}

fn severity_color(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => BOLD_RED,
        Severity::Warning => BOLD_YELLOW,
        Severity::Note => BOLD_CYAN,
        Severity::Help => BOLD_GREEN,
    }
}

fn title_text(diag: &Diagnostic) -> String {
    match &diag.code {
        Some(code) => format!("{}[{}]: {}", diag.severity.zh_label(), code, diag.message),
        None => format!("{}: {}", diag.severity.zh_label(), diag.message),
    }
}

/// 该行在显示时的宽度（Tab 按 4 列、CJK 字符按 2 列计算）。
fn line_display_width(file: &SourceFile, line: usize) -> usize {
    str_display_width(file.line_text(line))
}

/// 将字节偏移换算成该行内的显示列宽（0-based）。
fn display_col(file: &SourceFile, line: usize, byte_offset: usize) -> usize {
    let line_text = file.line_text(line);
    let line_start = file
        .line_starts
        .get(line.saturating_sub(1))
        .copied()
        .unwrap_or(0);
    let mut rel = byte_offset.saturating_sub(line_start).min(line_text.len());
    while rel > 0 && !line_text.is_char_boundary(rel) {
        rel -= 1;
    }
    str_display_width(&line_text[..rel])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkerKind {
    Single,
    MultiStart,
    MultiMid,
    MultiEnd,
}

struct PreparedLabel {
    start_line: usize,
    end_line: usize,
    start_col: usize,
    end_col: usize,
}

struct LineMarker {
    col: usize,
    end_col: usize,
    kind: MarkerKind,
    is_primary: bool,
    message: String,
    order: usize,
}

fn prepare_label(label: &Label, file: &SourceFile) -> PreparedLabel {
    let (start_line, _) = file.line_col(label.span.start);
    // 注意：不使用 `end - 1`，因为它可能落在多字节 UTF-8 字符内部；
    // 若 span 恰好结束在下一行行首，则将结束行回退一行。
    let end_line = if label.span.end <= label.span.start {
        start_line
    } else {
        let (end_l, _) = file.line_col(label.span.end);
        let end_line_start = file
            .line_starts
            .get(end_l.saturating_sub(1))
            .copied()
            .unwrap_or(0);
        if end_l > start_line && label.span.end == end_line_start {
            end_l - 1
        } else {
            end_l
        }
    };

    let start_col = display_col(file, start_line, label.span.start).min(line_display_width(file, start_line));
    let end_col = display_col(file, end_line, label.span.end).min(line_display_width(file, end_line));
    let end_col = if end_line == start_line {
        end_col.max(start_col + 1)
    } else {
        end_col.max(1)
    };

    PreparedLabel {
        start_line,
        end_line,
        start_col,
        end_col,
    }
}

fn render_marker(opts: RenderOptions, marker: &LineMarker) -> String {
    let icon = if marker.is_primary { '^' } else { '-' };
    let icon_color = if marker.is_primary { BOLD_RED } else { BLUE };
    let mut line = String::new();

    match marker.kind {
        MarkerKind::Single => {
            let width = marker.end_col.saturating_sub(marker.col).max(1);
            line.push_str(&" ".repeat(marker.col));
            line.push_str(&paint(opts, icon_color, &icon.to_string().repeat(width)));
        }
        MarkerKind::MultiStart => {
            line.push_str(&" ".repeat(marker.col));
            line.push_str(&paint(opts, icon_color, "/"));
        }
        MarkerKind::MultiMid => {
            line.push_str(&" ".repeat(marker.col));
            line.push_str(&paint(opts, icon_color, "|"));
        }
        MarkerKind::MultiEnd => {
            if marker.end_col > marker.col + 1 {
                line.push_str(&" ".repeat(marker.col));
                line.push_str(&paint(opts, icon_color, "|"));
                let under = marker.end_col - marker.col - 2;
                if under > 0 {
                    line.push_str(&paint(opts, icon_color, &"_".repeat(under)));
                }
                line.push_str(&paint(opts, icon_color, &icon.to_string()));
            } else {
                line.push_str(&" ".repeat(marker.col));
                line.push_str(&paint(opts, icon_color, &icon.to_string()));
            }
        }
    }

    if !marker.message.is_empty() {
        line.push(' ');
        line.push_str(&marker.message);
    }
    line
}

fn render_file_group(
    file: &SourceFile,
    labels: &[(usize, &Label)],
    opts: RenderOptions,
    out: &mut String,
) -> usize {
    // 位置行：`  --> 文件名:行:列`
    let (line, col) = file.line_col(labels[0].1.span.start);
    out.push_str("  ");
    out.push_str(&paint(opts, BLUE, "-->"));
    out.push_str(&format!(" {}:{}:{}\n", file.name, line, col));

    let mut line_map: BTreeMap<usize, Vec<LineMarker>> = BTreeMap::new();
    for (order, label) in labels {
        let p = prepare_label(label, file);
        if p.start_line == p.end_line {
            line_map.entry(p.start_line).or_default().push(LineMarker {
                col: p.start_col,
                end_col: p.end_col,
                kind: MarkerKind::Single,
                is_primary: label.is_primary,
                message: label.message.clone(),
                order: *order,
            });
        } else {
            line_map.entry(p.start_line).or_default().push(LineMarker {
                col: p.start_col,
                end_col: p.start_col + 1,
                kind: MarkerKind::MultiStart,
                is_primary: label.is_primary,
                message: String::new(),
                order: *order,
            });
            for ln in (p.start_line + 1)..p.end_line {
                line_map.entry(ln).or_default().push(LineMarker {
                    col: p.start_col,
                    end_col: p.start_col + 1,
                    kind: MarkerKind::MultiMid,
                    is_primary: label.is_primary,
                    message: String::new(),
                    order: *order,
                });
            }
            line_map.entry(p.end_line).or_default().push(LineMarker {
                col: p.start_col,
                end_col: p.end_col,
                kind: MarkerKind::MultiEnd,
                is_primary: label.is_primary,
                message: label.message.clone(),
                order: *order,
            });
        }
    }

    let max_line = line_map.keys().next_back().copied().unwrap_or(1);
    let width = max_line.to_string().len().max(1);

    let border = format!("{}|", " ".repeat(width + 2));
    out.push_str(&paint(opts, BLUE, &border));
    out.push('\n');

    for (line_no, markers) in line_map.iter_mut() {
        let num = format!("{:>width$}", line_no, width = width);
        let text = file.line_text(*line_no).replace('\t', "    ");
        out.push_str(&format!(
            " {} {} {}\n",
            paint(opts, BLUE, &num),
            paint(opts, BLUE, "|"),
            text
        ));

        markers.sort_by_key(|m| (m.col, m.order));
        for m in markers.iter() {
            let marker_text = render_marker(opts, m);
            out.push_str(&format!(
                "{} {} {}\n",
                " ".repeat(width + 1),
                paint(opts, BLUE, "|"),
                marker_text
            ));
        }
    }

    width
}

/// 渲染单条诊断信息。
pub fn render_diagnostic(diag: &Diagnostic, sm: &SourceMap, opts: RenderOptions) -> String {
    let mut out = String::new();

    // 标题行：`错误[锈0382]: 使用了已被移动的值`
    let title = title_text(diag);
    out.push_str(&paint(opts, severity_color(diag.severity), &title));
    out.push('\n');

    // 按文件分组渲染源码片段（保持标签首次出现的文件名顺序）
    let mut groups: Vec<(FileId, Vec<(usize, &Label)>)> = Vec::new();
    for (idx, label) in diag.labels.iter().enumerate() {
        if sm.get(label.span.file).is_none() {
            continue;
        }
        if let Some((_, list)) = groups.iter_mut().find(|(fid, _)| *fid == label.span.file) {
            list.push((idx, label));
        } else {
            groups.push((label.span.file, vec![(idx, label)]));
        }
    }

    let mut last_width: Option<usize> = None;
    for (fid, labels) in &groups {
        if let Some(file) = sm.get(*fid) {
            let width = render_file_group(file, labels, opts, &mut out);
            last_width = Some(width);
        }
    }

    let has_tail = !diag.notes.is_empty() || diag.help.is_some();
    if has_tail {
        let indent = match last_width {
            Some(width) => {
                let border = format!("{}|", " ".repeat(width + 2));
                out.push_str(&paint(opts, BLUE, &border));
                out.push('\n');
                width + 2
            }
            None => 2,
        };

        for note in &diag.notes {
            let text = format!("= 提示: {}", note);
            out.push_str(&" ".repeat(indent));
            out.push_str(&paint(opts, CYAN, &text));
            out.push('\n');
        }
        if let Some(help) = &diag.help {
            let clean_help = help
                .strip_prefix("建议: ")
                .or_else(|| help.strip_prefix("建议："))
                .unwrap_or(help);
            let text = format!("= 建议: {}", clean_help);
            out.push_str(&" ".repeat(indent));
            out.push_str(&paint(opts, GREEN, &text));
            out.push('\n');
        }
    }

    out
}

/// 批量渲染诊断列表并附带中文统计摘要。
pub fn render_diagnostics(diags: &[Diagnostic], sm: &SourceMap, opts: RenderOptions) -> String {
    let mut out = String::new();
    for d in diags {
        out.push_str(&render_diagnostic(d, sm, opts));
    }

    let errors = diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    let warnings = diags
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .count();

    if errors > 0 {
        let text = if warnings > 0 {
            format!(
                "错误：由于上述 {} 个错误，编译中止（另有 {} 个警告）",
                errors, warnings
            )
        } else {
            format!("错误：由于上述 {} 个错误，编译中止", errors)
        };
        out.push_str(&paint(opts, BOLD_RED, &text));
        out.push('\n');
    } else if warnings > 0 {
        let text = format!("警告：共有 {} 个警告", warnings);
        out.push_str(&paint(opts, BOLD_YELLOW, &text));
        out.push('\n');
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{render_diagnostic, render_diagnostics, RenderOptions};
    use crate::{Diagnostic, FileId, Severity, SourceMap, Span};

    fn plain() -> RenderOptions {
        RenderOptions { color: false }
    }

    #[test]
    fn renders_simple_error_with_chinese_alignment() {
        let mut sm = SourceMap::new();
        let src = "函数 主() {\n    让 甲 = 1;\n    打印行!(\"{}\", 甲);\n}\n";
        let id = sm.add_file("测试.锈", src);
        let start = src.rfind('甲').unwrap();
        let span = Span::new(id, start, start + '甲'.len_utf8());
        let diag = Diagnostic::error("锈0382", "使用了已被移动的值")
            .with_primary(span, "值在此处被使用")
            .with_note("`甲` 的所有权已转移")
            .with_help("请先克隆该值，或改用引用 `&甲`");

        let out = render_diagnostic(&diag, &sm, plain());
        let expected = [
            "错误[锈0382]: 使用了已被移动的值",
            "  --> 测试.锈:3:16",
            "   |",
            " 3 |     打印行!(\"{}\", 甲);",
            "   |                   ^^ 值在此处被使用",
            "   |",
            "   = 提示: `甲` 的所有权已转移",
            "   = 建议: 请先克隆该值，或改用引用 `&甲`",
        ]
        .join("\n")
            + "\n";
        assert_eq!(out, expected);
        assert!(!out.contains("\x1b["));
    }

    #[test]
    fn renders_color_mode_with_ansi_sequences() {
        let mut sm = SourceMap::new();
        let src = "让 甲 = 1;\n";
        let id = sm.add_file("主.锈", src);
        let span = Span::new(id, 0, 3);
        let diag = Diagnostic::error("锈0382", "使用了已被移动的值")
            .with_primary(span, "此处")
            .with_note("提示内容")
            .with_help("建议内容");

        let out = render_diagnostic(&diag, &sm, RenderOptions { color: true });
        assert!(out.contains("\x1b[1;31m错误[锈0382]: 使用了已被移动的值\x1b[0m"));
        assert!(out.contains("\x1b[34m-->\x1b[0m"));
        assert!(out.contains("\x1b[1;31m^^\x1b[0m"));
        assert!(out.contains("\x1b[36m= 提示: 提示内容\x1b[0m"));
        assert!(out.contains("\x1b[32m= 建议: 建议内容\x1b[0m"));
    }

    #[test]
    fn renders_warning_color_and_no_code() {
        let mut sm = SourceMap::new();
        let id = sm.add_file("主.锈", "让 乙 = 2;\n");
        let diag = Diagnostic::warning("锈0400", "未使用的变量")
            .with_primary(Span::new(id, 4, 7), "从未被使用");
        let out = render_diagnostic(&diag, &sm, RenderOptions { color: true });
        assert!(out.contains("\x1b[1;33m警告[锈0400]: 未使用的变量\x1b[0m"));

        let diag_no_code = Diagnostic {
            severity: Severity::Warning,
            code: None,
            message: "缺少文档注释".to_string(),
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        };
        let out = render_diagnostic(&diag_no_code, &sm, plain());
        assert_eq!(out, "警告: 缺少文档注释\n");
    }

    #[test]
    fn renders_multiple_labels_on_same_line() {
        let mut sm = SourceMap::new();
        let src = "函数 主() {\n    让 结果 = 名字 + 1;\n}\n";
        let id = sm.add_file("测试.锈", src);
        let name_start = src.find("名字").unwrap();
        let one_start = src.find("= 名字 + 1;").unwrap() + "= 名字 + ".len();
        let diag = Diagnostic::error("锈0369", "不能对类型 `字串` 与 `整数` 执行 `+` 运算")
            .with_primary(
                Span::new(id, one_start, one_start + 1),
                "此处为 `整数`",
            )
            .with_secondary(
                Span::new(id, name_start, name_start + "名字".len()),
                "此处为 `字串`",
            );

        let out = render_diagnostic(&diag, &sm, plain());
        let expected = [
            "错误[锈0369]: 不能对类型 `字串` 与 `整数` 执行 `+` 运算",
            "  --> 测试.锈:2:17",
            "   |",
            " 2 |     让 结果 = 名字 + 1;",
            "   |               ---- 此处为 `字串`",
            "   |                      ^ 此处为 `整数`",
        ]
        .join("\n")
            + "\n";
        assert_eq!(out, expected);
    }

    #[test]
    fn renders_multiline_span() {
        let mut sm = SourceMap::new();
        let src = "函数 主() {\n    如果 真 {\n        返回 1;\n    }\n}\n";
        let id = sm.add_file("测试.锈", src);
        let start = src.find("如果").unwrap();
        let line3_start = src.find("        返回 1;").unwrap();
        let end = line3_start + "        返回".len();
        let diag = Diagnostic::error("锈0100", "条件分支缺少匹配的右花括号")
            .with_primary(Span::new(id, start, end), "此处开始的条件分支未闭合");

        let out = render_diagnostic(&diag, &sm, plain());
        let expected = [
            "错误[锈0100]: 条件分支缺少匹配的右花括号",
            "  --> 测试.锈:2:5",
            "   |",
            " 2 |     如果 真 {",
            "   |     /",
            " 3 |         返回 1;",
            "   |     |______^ 此处开始的条件分支未闭合",
        ]
        .join("\n")
            + "\n";
        assert_eq!(out, expected);
    }

    #[test]
    fn renders_tab_expansion_alignment() {
        let mut sm = SourceMap::new();
        let src = "\t甲 = 1;\n";
        let id = sm.add_file("制表符.锈", src);
        let start = src.find('甲').unwrap();
        let diag = Diagnostic::error("锈0200", "未定义的变量 `甲`")
            .with_primary(Span::new(id, start, start + 3), "未找到该变量");
        let out = render_diagnostic(&diag, &sm, plain());
        let expected = [
            "错误[锈0200]: 未定义的变量 `甲`",
            "  --> 制表符.锈:1:2",
            "   |",
            " 1 |     甲 = 1;",
            "   |     ^^ 未找到该变量",
        ]
        .join("\n")
            + "\n";
        assert_eq!(out, expected);
    }

    #[test]
    fn renders_double_digit_gutter() {
        let mut sm = SourceMap::new();
        let mut src = String::new();
        for i in 1..=10 {
            if i == 10 {
                src.push_str("返回 0;\n");
            } else {
                src.push_str(&format!("// 第{}行\n", i));
            }
        }
        let id = sm.add_file("长文件.锈", &src);
        let start = src.find("返回").unwrap();
        let diag = Diagnostic::warning("锈0400", "未使用的返回值")
            .with_primary(Span::new(id, start, start + "返回".len()), "此处");
        let out = render_diagnostic(&diag, &sm, plain());
        assert!(out.contains("  --> 长文件.锈:10:1\n"));
        assert!(out.contains("   |\n"));
        assert!(out.contains("10 | 返回 0;\n"));
        assert!(out.contains("   | ^^^^ 此处\n"));
    }

    #[test]
    fn handles_missing_source_file_gracefully() {
        let sm = SourceMap::new();
        let diag = Diagnostic::error("锈0001", "未闭合的字符串字面量")
            .with_primary(Span::new(FileId(7), 0, 5), "缺少引号")
            .with_note("请补全引号");
        let out = render_diagnostic(&diag, &sm, plain());
        assert_eq!(
            out,
            "错误[锈0001]: 未闭合的字符串字面量\n  = 提示: 请补全引号\n"
        );
    }

    #[test]
    fn diagnostic_without_labels_or_notes() {
        let sm = SourceMap::new();
        let diag = Diagnostic::error("锈0000", "未知错误");
        let out = render_diagnostic(&diag, &sm, plain());
        assert_eq!(out, "错误[锈0000]: 未知错误\n");
    }

    #[test]
    fn renders_multiple_files_in_one_diagnostic() {
        let mut sm = SourceMap::new();
        let id1 = sm.add_file("甲.锈", "函数 甲() {}\n");
        let id2 = sm.add_file("乙.锈", "函数 乙() {}\n");
        let diag = Diagnostic::error("锈0200", "重复定义的函数 `甲`")
            .with_primary(Span::new(id2, 7, 10), "此处重复定义")
            .with_secondary(Span::new(id1, 7, 10), "首次定义于此");
        let out = render_diagnostic(&diag, &sm, plain());
        let expected = [
            "错误[锈0200]: 重复定义的函数 `甲`",
            "  --> 乙.锈:1:4",
            "   |",
            " 1 | 函数 乙() {}",
            "   |      ^^ 此处重复定义",
            "  --> 甲.锈:1:4",
            "   |",
            " 1 | 函数 甲() {}",
            "   |      -- 首次定义于此",
        ]
        .join("\n")
            + "\n";
        assert_eq!(out, expected);
    }

    #[test]
    fn render_diagnostics_appends_summary() {
        let mut sm = SourceMap::new();
        let src = "让 甲 = 1;\n";
        let id = sm.add_file("主.锈", src);
        let span = Span::new(id, 4, 7);

        let err = Diagnostic::error("锈0382", "使用了已被移动的值")
            .with_primary(span, "此处使用");
        let warn = Diagnostic::warning("锈0400", "未使用的变量")
            .with_primary(span, "从未使用");

        let only_err = render_diagnostics(&[err.clone()], &sm, plain());
        assert!(only_err.ends_with("错误：由于上述 1 个错误，编译中止\n"));

        let mixed = render_diagnostics(&[err, warn], &sm, plain());
        assert!(mixed.ends_with("错误：由于上述 1 个错误，编译中止（另有 1 个警告）\n"));

        let warn_only = render_diagnostics(
            &[Diagnostic::warning("锈0400", "未使用的变量")],
            &sm,
            plain(),
        );
        assert!(warn_only.ends_with("警告：共有 1 个警告\n"));

        assert_eq!(render_diagnostics(&[], &sm, plain()), "");
    }
}
