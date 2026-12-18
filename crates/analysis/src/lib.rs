//! Analysis of Athena files for the language server.
//!
//! The analysis works directly on the lossless syntax tree of the `syntax` crate. Binding
//! occurrences are `NAME` nodes and uses are `NAME_REF` nodes, so name resolution is a walk up the
//! tree followed by a lookup in a workspace-wide index of global symbols (see `resolve`).

pub mod completion;
pub mod context;
pub mod deps;
pub mod editing;
pub mod hover;
pub mod line_index;
pub mod navigation;
pub mod outline;
pub mod project;
pub mod resolve;
pub mod semantic;
pub mod symbols;
pub mod syntax_util;
pub mod world;

pub use syntax::{TextRange, TextSize};
pub use world::{Config, FileData, FileId, SymbolId, World};

#[cfg(test)]
mod tests;
