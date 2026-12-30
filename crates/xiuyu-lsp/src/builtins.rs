//! 锈语内置语言元素的中文文档、Rust 对照与自动补全元数据。
//!
//! 包含全部 36 个关键字、23 个内置类型名（含 `整数` / `浮点` 别名）与 7 个内置宏。

/// 关键字文档条目。
pub struct KeywordDoc {
    /// 锈语关键字写法（补全标签）。
    pub name: &'static str,
    /// 对应 Rust 关键字/写法。
    pub rust: &'static str,
    /// 中文一句话说明。
    pub summary: &'static str,
    /// 锈语示例代码。
    pub example: &'static str,
}

/// 内置类型文档条目。
pub struct TypeDoc {
    /// 补全标签（用户实际输入的类型名）。
    pub name: &'static str,
    /// 带泛型参数的展示写法（如 `选项<T>`）。
    pub display: &'static str,
    /// 对应 Rust 类型。
    pub rust: &'static str,
    /// 是否具有 Copy 语义（中文说明）。
    pub copy: &'static str,
    /// 中文一句话说明。
    pub summary: &'static str,
    /// 锈语示例代码。
    pub example: &'static str,
}

/// 内置宏文档条目。
pub struct MacroDoc {
    /// 带 `!` 的宏名（补全标签，如 `打印行!`）。
    pub name: &'static str,
    /// 对应 Rust 宏。
    pub rust: &'static str,
    /// 调用语法。
    pub syntax: &'static str,
    /// 中文一句话说明。
    pub summary: &'static str,
    /// 锈语示例代码。
    pub example: &'static str,
}

/// 全部 36 个锈语关键字（按 SPEC.md 第 2 节顺序）。
pub const KEYWORDS: &[KeywordDoc] = &[
    KeywordDoc {
        name: "函数",
        rust: "fn",
        summary: "声明函数；程序的入口为 `函数 主()`（自动映射到原生 `main`）。",
        example: "函数 加(甲: 整64, 乙: 整64) -> 整64 {\n    甲 + 乙\n}",
    },
    KeywordDoc {
        name: "让",
        rust: "let",
        summary: "引入变量绑定，默认不可变；配合 `可变` 声明可变变量。",
        example: "让 问候 = \"你好，锈语\";\n让 可变 计数: 整64 = 0;",
    },
    KeywordDoc {
        name: "可变",
        rust: "mut",
        summary: "声明可变绑定，或修饰可变引用 `&可变 T`、可变借用 `&可变 值`。",
        example: "让 可变 计数: 整64 = 0;\n计数 = 计数 + 1;",
    },
    KeywordDoc {
        name: "常量",
        rust: "const",
        summary: "声明编译期常量，其值必须在编译期即可确定。",
        example: "常量 最大连接数: 整64 = 100;",
    },
    KeywordDoc {
        name: "静态",
        rust: "static",
        summary: "声明静态项，在整个程序生命周期内存在。",
        example: "静态 版本号: 整64 = 1;",
    },
    KeywordDoc {
        name: "结构",
        rust: "struct",
        summary: "声明结构体，可包含具名字段。",
        example: "结构 点 {\n    x: 浮64,\n    y: 浮64,\n}",
    },
    KeywordDoc {
        name: "枚举",
        rust: "enum",
        summary: "声明枚举（代数数据类型），变体可为单元、元组或结构体形式。",
        example: "枚举 形状 {\n    圆形(浮64),\n    矩形 { 宽: 浮64, 高: 浮64 },\n    空,\n}",
    },
    KeywordDoc {
        name: "特质",
        rust: "trait",
        summary: "声明特质（Trait），定义一组可被类型实现的方法签名。",
        example: "特质 可问候 {\n    函数 问候(&自身) -> 字串;\n}",
    },
    KeywordDoc {
        name: "实现",
        rust: "impl",
        summary: "声明实现块，为类型添加方法或实现特质。",
        example: "实现 点 {\n    函数 原点() -> 本型 {\n        本型 { x: 0.0, y: 0.0 }\n    }\n}",
    },
    KeywordDoc {
        name: "为",
        rust: "for (impl)",
        summary: "在 `实现 特质 为 类型` 中引出被实现特质的类型。",
        example: "实现 可问候 为 问候者 {\n    函数 问候(&自身) -> 字串 {\n        格式化!(\"你好，{}！\", 自身.名字)\n    }\n}",
    },
    KeywordDoc {
        name: "类型",
        rust: "type",
        summary: "声明类型别名。",
        example: "类型 编号 = 无64;",
    },
    KeywordDoc {
        name: "模块",
        rust: "mod",
        summary: "声明模块，用于组织与隔离代码。",
        example: "模块 工具 {\n    公开 函数 平方(数: 整64) -> 整64 {\n        数 * 数\n    }\n}",
    },
    KeywordDoc {
        name: "使用",
        rust: "use",
        summary: "导入其他模块中的项，支持 `作为` 别名与 `::*` 通配导入。",
        example: "使用 工具::平方;\n使用 工具::平方 作为 求平方;",
    },
    KeywordDoc {
        name: "作为",
        rust: "as",
        summary: "类型强转，或为 `使用` 导入的项设置别名。",
        example: "让 码 = 'A' 作为 整64;\n使用 工具::平方 作为 求平方;",
    },
    KeywordDoc {
        name: "公开",
        rust: "pub",
        summary: "将项标记为公开可见。",
        example: "公开 函数 主() {\n    打印行!(\"你好，锈语！\");\n}",
    },
    KeywordDoc {
        name: "如果",
        rust: "if",
        summary: "条件分支表达式，条件必须为 `布尔` 类型。",
        example: "如果 温度 > 30 {\n    打印行!(\"炎热\");\n} 否则 {\n    打印行!(\"舒适\");\n}",
    },
    KeywordDoc {
        name: "否则",
        rust: "else",
        summary: "`如果` 表达式的否则分支，可接另一个 `如果` 或 `如果 让`。",
        example: "如果 条件 {\n    甲()\n} 否则 {\n    乙()\n}",
    },
    KeywordDoc {
        name: "匹配",
        rust: "match",
        summary: "模式匹配表达式，对枚举、字面量、元组、结构体等模式做穷尽检查。",
        example: "匹配 选项 {\n    有(值) => 值,\n    无 => 0,\n}",
    },
    KeywordDoc {
        name: "循环",
        rust: "loop",
        summary: "无限循环，通常配合 `跳出` 与 `返回` 使用。",
        example: "循环 {\n    如果 完成 {\n        跳出;\n    }\n}",
    },
    KeywordDoc {
        name: "当",
        rust: "while",
        summary: "条件循环：条件为真时重复执行循环体。",
        example: "当 计数 < 10 {\n    计数 += 1;\n}",
    },
    KeywordDoc {
        name: "对于",
        rust: "for",
        summary: "迭代循环：遍历范围、数组、切片或 `向量<T>`。",
        example: "对于 序号 在 0..10 {\n    打印行!(\"{}\", 序号);\n}",
    },
    KeywordDoc {
        name: "在",
        rust: "in",
        summary: "在 `对于 ... 在 ...` 中引出被迭代的集合或范围。",
        example: "对于 元素 在 列表 {\n    打印行!(\"{}\", 元素);\n}",
    },
    KeywordDoc {
        name: "返回",
        rust: "return",
        summary: "从函数中提前返回一个值（也可省略分号作为块尾表达式）。",
        example: "函数 平方(数: 整64) -> 整64 {\n    返回 数 * 数;\n}",
    },
    KeywordDoc {
        name: "跳出",
        rust: "break",
        summary: "跳出当前循环，可携带循环表达式的值。",
        example: "循环 {\n    跳出;\n}",
    },
    KeywordDoc {
        name: "继续",
        rust: "continue",
        summary: "跳过本轮循环的剩余部分，直接进入下一轮。",
        example: "对于 序号 在 0..10 {\n    如果 序号 % 2 == 0 { 继续; }\n    打印行!(\"{}\", 序号);\n}",
    },
    KeywordDoc {
        name: "真",
        rust: "true",
        summary: "布尔真值。",
        example: "让 就绪: 布尔 = 真;",
    },
    KeywordDoc {
        name: "假",
        rust: "false",
        summary: "布尔假值。",
        example: "让 就绪: 布尔 = 假;",
    },
    KeywordDoc {
        name: "自身",
        rust: "self",
        summary: "方法接收者实例，配合 `&自身`、`&可变 自身` 使用。",
        example: "实现 点 {\n    函数 横坐标(&自身) -> 浮64 {\n        自身.x\n    }\n}",
    },
    KeywordDoc {
        name: "本型",
        rust: "Self",
        summary: "指代当前 `实现` 块或 `特质` 中的类型。",
        example: "实现 点 {\n    函数 原点() -> 本型 {\n        本型 { x: 0.0, y: 0.0 }\n    }\n}",
    },
    KeywordDoc {
        name: "不安全",
        rust: "unsafe",
        summary: "标记不安全函数，或进入不安全代码块。",
        example: "不安全 函数 读取指针(地址: 整长) -> 整64 {\n    0\n}",
    },
    KeywordDoc {
        name: "异步",
        rust: "async",
        summary: "声明异步函数。",
        example: "异步 函数 获取数据() -> 字串 {\n    字串::从(\"数据\")\n}",
    },
    KeywordDoc {
        name: "等待",
        rust: "await",
        summary: "等待异步表达式完成并取出结果（后缀写法：`表达式 等待`）。",
        example: "异步 函数 主任务() {\n    让 数据 = 获取数据() 等待;\n    打印行!(\"{}\", 数据);\n}",
    },
    KeywordDoc {
        name: "其中",
        rust: "where",
        summary: "为泛型参数指定约束（where 子句）。",
        example: "函数 最大值<T>(甲: T, 乙: T) -> T 其中 T: 有序 {\n    如果 甲 > 乙 { 甲 } 否则 { 乙 }\n}",
    },
    KeywordDoc {
        name: "移动",
        rust: "move",
        summary: "声明移动闭包，将捕获变量的所有权移入闭包。",
        example: "让 基准 = 10;\n让 闭包 = 移动 |甲: 整64| -> 整64 { 甲 + 基准 };",
    },
    KeywordDoc {
        name: "引用",
        rust: "ref",
        summary: "在模式匹配中以引用方式绑定变量。",
        example: "匹配 选项 {\n    有(引用 值) => 打印行!(\"{}\", 值),\n    无 => {},\n}",
    },
    KeywordDoc {
        name: "空",
        rust: "()",
        summary: "单元类型 / 单元值，写作 `空` 或 `()`。",
        example: "函数 无操作() -> 空 {\n    空\n}",
    },
];

/// 全部内置类型（按 SPEC.md 第 3 节）。
pub const TYPES: &[TypeDoc] = &[
    TypeDoc {
        name: "整8",
        display: "整8",
        rust: "i8",
        copy: "是",
        summary: "8 位有符号整数。",
        example: "让 小整数: 整8 = 127;",
    },
    TypeDoc {
        name: "整16",
        display: "整16",
        rust: "i16",
        copy: "是",
        summary: "16 位有符号整数。",
        example: "让 端口: 整16 = 8080;",
    },
    TypeDoc {
        name: "整32",
        display: "整32",
        rust: "i32",
        copy: "是",
        summary: "32 位有符号整数。",
        example: "让 数量: 整32 = 42;",
    },
    TypeDoc {
        name: "整64",
        display: "整64",
        rust: "i64",
        copy: "是",
        summary: "64 位有符号整数，锈语中最常用的整数类型。",
        example: "让 计数: 整64 = 42;",
    },
    TypeDoc {
        name: "整长",
        display: "整长",
        rust: "isize",
        copy: "是",
        summary: "有符号指针宽度整数，对应 Rust 的 `isize`。",
        example: "让 偏移量: 整长 = -1;",
    },
    TypeDoc {
        name: "整数",
        display: "整数",
        rust: "i64",
        copy: "是",
        summary: "有符号 64 位整数的惯用别名，等价于 `整64`。",
        example: "让 年龄: 整数 = 18;",
    },
    TypeDoc {
        name: "无8",
        display: "无8",
        rust: "u8",
        copy: "是",
        summary: "8 位无符号整数。",
        example: "让 字节: 无8 = 255;",
    },
    TypeDoc {
        name: "无16",
        display: "无16",
        rust: "u16",
        copy: "是",
        summary: "16 位无符号整数。",
        example: "让 编号: 无16 = 1024;",
    },
    TypeDoc {
        name: "无32",
        display: "无32",
        rust: "u32",
        copy: "是",
        summary: "32 位无符号整数。",
        example: "让 掩码: 无32 = 0xFF;",
    },
    TypeDoc {
        name: "无64",
        display: "无64",
        rust: "u64",
        copy: "是",
        summary: "64 位无符号整数。",
        example: "让 大数: 无64 = 1_000_000;",
    },
    TypeDoc {
        name: "无长",
        display: "无长",
        rust: "usize",
        copy: "是",
        summary: "无符号指针宽度整数，对应 Rust 的 `usize`，常用于长度与下标。",
        example: "让 长度: 无长 = 5;",
    },
    TypeDoc {
        name: "浮32",
        display: "浮32",
        rust: "f32",
        copy: "是",
        summary: "32 位单精度浮点数。",
        example: "让 比例: 浮32 = 0.5;",
    },
    TypeDoc {
        name: "浮64",
        display: "浮64",
        rust: "f64",
        copy: "是",
        summary: "64 位双精度浮点数，锈语中最常用的浮点类型。",
        example: "让 圆周率: 浮64 = 3.14159;",
    },
    TypeDoc {
        name: "浮点",
        display: "浮点",
        rust: "f64",
        copy: "是",
        summary: "64 位双精度浮点数的惯用别名，等价于 `浮64`。",
        example: "让 温度: 浮点 = 36.5;",
    },
    TypeDoc {
        name: "布尔",
        display: "布尔",
        rust: "bool",
        copy: "是",
        summary: "布尔类型，只有两个值：`真` 与 `假`。",
        example: "让 就绪: 布尔 = 真;",
    },
    TypeDoc {
        name: "字符",
        display: "字符",
        rust: "char",
        copy: "是",
        summary: "Unicode 标量值字符，使用单引号书写，如 `'锈'`。",
        example: "让 字: 字符 = '锈';",
    },
    TypeDoc {
        name: "空",
        display: "空 / ()",
        rust: "()",
        copy: "是",
        summary: "单元类型，只有一个值 `空`（也可写作 `()`）。",
        example: "函数 无操作() -> 空 {\n    空\n}",
    },
    TypeDoc {
        name: "字串",
        display: "字串",
        rust: "String",
        copy: "否（Move 语义）",
        summary: "堆分配的 UTF-8 字符串，拥有所有权，按移动语义传递；可用 `字串::从(\"...\")` 构造。",
        example: "让 问候: 字串 = 字串::从(\"你好，锈语\");",
    },
    TypeDoc {
        name: "串片",
        display: "串片",
        rust: "str",
        copy: "是（`&串片` 为 Copy）",
        summary: "字符串切片，`&串片` 对应 Rust 的 `&str`；字符串字面量的类型即为 `&串片`。",
        example: "函数 打印名字(名字: &串片) -> 空 {\n    打印行!(\"{}\", 名字);\n}",
    },
    TypeDoc {
        name: "选项",
        display: "选项<T>",
        rust: "Option<T>",
        copy: "取决于 T",
        summary: "可选值：`选项::有(值)` 表示存在，`选项::无`（或 `无`）表示不存在。",
        example: "让 可能: 选项<整64> = 选项::有(42);",
    },
    TypeDoc {
        name: "结果",
        display: "结果<T, E>",
        rust: "Result<T, E>",
        copy: "取决于 T 与 E",
        summary: "可失败的结果：`结果::成功(值)` 表示成功，`结果::失败(错误)` 表示失败。",
        example: "让 输出: 结果<整64, 字串> = 结果::成功(1);",
    },
    TypeDoc {
        name: "向量",
        display: "向量<T>",
        rust: "Vec<T>",
        copy: "否（Move 语义）",
        summary: "可增长的动态数组，可用 `向量::新建()` 或 `向量![...]` 构造。",
        example: "让 可变 列表: 向量<整64> = 向量::新建();\n列表.推入(1);",
    },
    TypeDoc {
        name: "箱",
        display: "箱<T>",
        rust: "Box<T>",
        copy: "否（Move 语义）",
        summary: "堆上独占所有权的智能指针，用于递归类型与堆分配。",
        example: "函数 取值(盒: 箱<整64>) -> 整64 {\n    *盒\n}",
    },
];

/// 全部内置宏（按 SPEC.md 第 4 节）。
pub const MACROS: &[MacroDoc] = &[
    MacroDoc {
        name: "打印!",
        rust: "print!",
        syntax: "打印!(格式串, 参数...)",
        summary: "无换行格式化打印到标准输出。",
        example: "打印!(\"值 = {}\", 42);",
    },
    MacroDoc {
        name: "打印行!",
        rust: "println!",
        syntax: "打印行!(格式串, 参数...)",
        summary: "格式化打印并换行，最常用的输出宏。",
        example: "打印行!(\"你好，{}！\", 名字);",
    },
    MacroDoc {
        name: "格式化!",
        rust: "format!",
        syntax: "格式化!(格式串, 参数...)",
        summary: "按格式串生成并返回一个新的 `字串`。",
        example: "让 文本 = 格式化!(\"{} + {} = {}\", 1, 2, 3);",
    },
    MacroDoc {
        name: "向量!",
        rust: "vec!",
        syntax: "向量![元素1, 元素2, ...]",
        summary: "构造一个包含给定元素的 `向量<T>`。",
        example: "让 列表 = 向量![1, 2, 3];",
    },
    MacroDoc {
        name: "断言!",
        rust: "assert!",
        syntax: "断言!(条件)",
        summary: "运行时断言：条件为 `假` 时触发恐慌。",
        example: "断言!(计数 > 0);",
    },
    MacroDoc {
        name: "断言相等!",
        rust: "assert_eq!",
        syntax: "断言相等!(左值, 右值)",
        summary: "运行时断言两侧相等：不相等时触发恐慌并报告两侧的值。",
        example: "断言相等!(结果, 42);",
    },
    MacroDoc {
        name: "恐慌!",
        rust: "panic!",
        syntax: "恐慌!(消息, 参数...)",
        summary: "立即触发恐慌并终止程序。",
        example: "恐慌!(\"不可恢复的错误：{}\", 原因);",
    },
];

/// 按名称查找关键字文档。
pub fn find_keyword(name: &str) -> Option<&'static KeywordDoc> {
    KEYWORDS.iter().find(|k| k.name == name)
}

/// 按类型名查找内置类型文档。
pub fn find_type(name: &str) -> Option<&'static TypeDoc> {
    TYPES.iter().find(|t| t.name == name)
}

/// 按带 `!` 的宏名查找内置宏文档。
pub fn find_macro(name_with_bang: &str) -> Option<&'static MacroDoc> {
    MACROS.iter().find(|m| m.name == name_with_bang)
}

/// 生成关键字的 Markdown 悬停/补全文档。
pub fn keyword_markdown(doc: &KeywordDoc) -> String {
    format!(
        "**`{}`**（关键字 · 对应 Rust：`{}`）\n\n{}\n\n```xiuyu\n{}\n```",
        doc.name, doc.rust, doc.summary, doc.example
    )
}

/// 生成内置类型的 Markdown 悬停/补全文档。
pub fn type_markdown(doc: &TypeDoc) -> String {
    format!(
        "**`{}`**（内置类型 · 对应 Rust：`{}` · Copy：{}）\n\n{}\n\n```xiuyu\n{}\n```",
        doc.display, doc.rust, doc.copy, doc.summary, doc.example
    )
}

/// 生成内置宏的 Markdown 悬停/补全文档。
pub fn macro_markdown(doc: &MacroDoc) -> String {
    format!(
        "**`{}`**（内置宏 · 对应 Rust：`{}`）\n\n{}\n\n语法：`{}`\n\n```xiuyu\n{}\n```",
        doc.name, doc.rust, doc.summary, doc.syntax, doc.example
    )
}

/// 关键字补全项的 `detail` 文本。
pub fn keyword_detail(doc: &KeywordDoc) -> String {
    format!("关键字 · 对应 Rust `{}`", doc.rust)
}

/// 内置类型补全项的 `detail` 文本。
pub fn type_detail(doc: &TypeDoc) -> String {
    format!("内置类型 {} · 对应 Rust `{}`", doc.display, doc.rust)
}

/// 内置宏补全项的 `detail` 文本。
pub fn macro_detail(doc: &MacroDoc) -> String {
    format!("内置宏 · 对应 Rust `{}`", doc.rust)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_keyword_table_is_complete() {
        assert_eq!(KEYWORDS.len(), 36, "SPEC 共定义 36 个锈语关键字");
        let expected = [
            "函数", "让", "可变", "常量", "静态", "结构", "枚举", "特质", "实现", "为", "类型",
            "模块", "使用", "作为", "公开", "如果", "否则", "匹配", "循环", "当", "对于", "在",
            "返回", "跳出", "继续", "真", "假", "自身", "本型", "不安全", "异步", "等待", "其中",
            "移动", "引用", "空",
        ];
        assert_eq!(expected.len(), 36);
        for name in expected {
            let doc = find_keyword(name).unwrap_or_else(|| panic!("缺少关键字文档：{name}"));
            assert!(!doc.rust.is_empty());
            assert!(!doc.summary.is_empty());
            let md = keyword_markdown(doc);
            assert!(md.contains(&format!("`{}`", doc.rust)), "悬停文档应包含 Rust 对应：{md}");
            assert!(md.contains("```xiuyu"), "悬停文档应包含锈语示例：{md}");
        }
        assert!(find_keyword("fn").is_none());
    }

    #[test]
    fn test_type_and_macro_tables() {
        for name in ["整64", "字串", "向量", "选项", "结果", "箱", "布尔", "整数", "浮点"] {
            let doc = find_type(name).unwrap_or_else(|| panic!("缺少类型文档：{name}"));
            let md = type_markdown(doc);
            assert!(md.contains("内置类型"), "{md}");
            assert!(md.contains(doc.rust), "{md}");
            assert!(md.contains("```xiuyu"), "{md}");
        }
        for name in ["打印!", "打印行!", "格式化!", "向量!", "断言!", "断言相等!", "恐慌!"] {
            let doc = find_macro(name).unwrap_or_else(|| panic!("缺少宏文档：{name}"));
            let md = macro_markdown(doc);
            assert!(md.contains("内置宏"), "{md}");
            assert!(md.contains(doc.rust), "{md}");
            assert!(md.contains(doc.syntax), "{md}");
        }
        assert_eq!(MACROS.len(), 7);
        assert!(find_macro("打印行").is_none(), "宏名必须带 `!`");
    }
}
