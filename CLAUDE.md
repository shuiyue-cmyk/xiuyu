# CLAUDE.md — Xiuyu (锈语) Swarm Worker Guidelines

## Environment (Windows / MSYS2 / Rust)
Always prepend Rust and GCC to PATH in shell commands:
```bash
export PATH="$HOME/.cargo/bin:/c/msys64/ucrt64/bin:$PATH"
```
Verify with `cargo --version` and `gcc --version`.

## Golden Rules for Swarm Workers
1. **Zero external dependencies**: Do NOT add third-party crates from crates.io to any `Cargo.toml`. Use pure Rust `std` and internal workspace crates (`xiuyu-*`) only.
2. **Respect Crate Ownership**: Only edit files inside the crate(s) / directories assigned in your task prompt. Do NOT modify shared contract types in `xiuyu-ast`, `xiuyu-span`, `xiuyu-lexer/src/token.rs`, `xiuyu-hir`, or `xiuyu-mir` unless explicitly assigned to you.
3. **Read `SPEC.md` first**: Follow exact Chinese keywords, built-in type names, built-in macros, and error codes (`锈0001`..`锈0599`).
4. **All diagnostics MUST be in idiomatic Simplified Chinese** with helpful notes/suggestions (Rustc-style).
5. **Write thorough unit tests** inside your crate (`#[cfg(test)] mod tests`) and verify `cargo test -p <your-crate>` passes with 0 failures and 0 warnings before finishing.
6. **ASCII/UTF-8 safety**: Source files contain UTF-8 Chinese identifiers and strings; always handle `char` indices and byte offsets cleanly (`Span` uses UTF-8 byte offsets into source text).
