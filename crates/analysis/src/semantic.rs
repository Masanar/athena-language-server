//! Semantic highlighting: every identifier is classified by what it resolves to.

use syntax::{SyntaxKind::*, TextRange};

use crate::{
    resolve::{Def, LocalKind, Resolver},
    symbols::SymbolKind,
    syntax_util::{ident_text, is_number},
    world::{FileId, World},
};

/// Token types, in the order of the legend the server announces.
pub const TOKEN_TYPES: &[&str] = &[
    "namespace",
    "type",
    "typeParameter",
    "enumMember",
    "property",
    "function",
    "method",
    "variable",
    "parameter",
    "theorem",
    "axiom",
    "hypothesis",
    "number",
];

pub const TOKEN_MODIFIERS: &[&str] = &["declaration", "readonly", "defaultLibrary"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub range: TextRange,
    pub ty: u32,
    pub modifiers: u32,
}

fn ty(name: &str) -> u32 {
    TOKEN_TYPES.iter().position(|t| *t == name).unwrap() as u32
}

const DECLARATION: u32 = 1;
const READONLY: u32 = 2;
const DEFAULT_LIBRARY: u32 = 4;

fn global_type(kind: SymbolKind) -> (u32, u32) {
    match kind {
        SymbolKind::Module | SymbolKind::ModuleExtension => (ty("namespace"), 0),
        SymbolKind::Domain
        | SymbolKind::Datatype
        | SymbolKind::Structure
        | SymbolKind::SortAlias => (ty("type"), 0),
        SymbolKind::Constructor | SymbolKind::Constant => (ty("enumMember"), 0),
        SymbolKind::Selector => (ty("property"), 0),
        SymbolKind::Function | SymbolKind::Procedure | SymbolKind::Overload => (ty("function"), 0),
        SymbolKind::Method => (ty("method"), 0),
        SymbolKind::Value => (ty("variable"), READONLY),
        SymbolKind::Axiom => (ty("axiom"), READONLY),
        SymbolKind::Theorem => (ty("theorem"), READONLY),
    }
}

fn local_type(kind: LocalKind) -> u32 {
    match kind {
        LocalKind::Parameter => ty("parameter"),
        LocalKind::Assumption | LocalKind::StepName => ty("hypothesis"),
        LocalKind::SortVariable => ty("typeParameter"),
        _ => ty("variable"),
    }
}

pub fn semantic_tokens(world: &World, file: FileId) -> Vec<Token> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let r = Resolver::new(world, data);
    let mut out = Vec::new();
    for node in data.root().descendants() {
        let kind = node.kind();
        if !matches!(kind, NAME | NAME_REF) {
            continue;
        }
        let Some(text) = ident_text(&node) else {
            continue;
        };
        let range = node.text_range();
        if is_number(&text) {
            out.push(Token {
                range,
                ty: ty("number"),
                modifiers: 0,
            });
            continue;
        }
        let defs = match kind {
            NAME_REF => r.resolve_name_ref(&node),
            _ => r.classify_name(&node),
        };
        let Some(def) = defs.first() else { continue };
        let tok = match def {
            Def::Global(id) => {
                let Some(s) = world.symbol(*id) else { continue };
                let (t, mut m) = global_type(s.kind);
                if id.file == file && s.name_range == range {
                    m |= DECLARATION;
                }
                if world.file(id.file).is_some_and(|f| !f.in_workspace) {
                    m |= DEFAULT_LIBRARY;
                }
                Token {
                    range,
                    ty: t,
                    modifiers: m,
                }
            }
            Def::Local(l) => Token {
                range,
                ty: local_type(l.kind),
                modifiers: if l.name_range == range {
                    DECLARATION
                } else {
                    0
                },
            },
            Def::File(_) => continue,
        };
        out.push(tok);
    }
    out.sort_by_key(|t| t.range.start());
    out
}
