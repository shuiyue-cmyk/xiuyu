//! 锈语 (Xiuyu) 词法分析器。

pub mod token;
pub mod lexer;

pub use lexer::lex;
pub use token::{Token, TokenKind};
