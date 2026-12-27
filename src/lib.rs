#![allow(clippy::result_large_err)]
#![recursion_limit = "256"]

pub mod ast;
pub mod backend;
pub mod cargo_graph;
pub mod check;
pub mod codegen;
pub mod diagnostic;
pub mod expand;
pub mod format;
pub mod fsutil;
pub mod guide;
pub mod ident;
pub mod inspect;
pub mod lexer;
pub mod manifest;
pub mod packages;
pub mod parser;
pub mod patch;
pub mod pipeline;
pub mod project;
pub mod shader;
pub mod source;
pub mod target;
pub mod typed;
pub mod types;
pub mod web;
