//! 锈语 (Xiuyu) LSP 语言服务器入口。
//!
//! 通过标准输入/输出使用 JSON-RPC 2.0（`Content-Length` 帧）与编辑器通信，
//! 提供实时全中文诊断、自动补全、悬停提示与文档格式化。

mod builtins;
mod json;
mod protocol;
mod server;

#[cfg(test)]
mod tests;

use std::io::{self, BufReader, BufWriter};

fn main() {
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("xiuyu-lsp v{}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut server = server::LanguageServer::new();
    match server.run(&mut reader, &mut writer) {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("xiuyu-lsp：与客户端的 stdio 通信失败：{err}");
            std::process::exit(1);
        }
    }
}
