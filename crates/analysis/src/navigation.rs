//! Go to definition, find references, document highlights and rename.

use syntax::{SyntaxKind::*, SyntaxNode, TextRange, TextSize};

use crate::{
    resolve::{occurrence_at, Def, Occurrence, Resolver},
    syntax_util::{ident_text, last_segment},
    world::{FileId, World},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavTarget {
    pub file: FileId,
    /// The whole definition.
    pub full_range: TextRange,
    /// The name inside it.
    pub focus_range: TextRange,
}

/// The definitions of the identifier (or `load` string) at `offset`, with the range of the
/// identifier under the cursor.
pub fn goto_definition(
    world: &World,
    file: FileId,
    offset: TextSize,
) -> Option<(TextRange, Vec<NavTarget>)> {
    let data = world.file(file)?;
    let occ = occurrence_at(data, offset)?;
    let origin = match &occ {
        Occurrence::Ident(t) | Occurrence::Load(_, t) => t.text_range(),
    };
    let r = Resolver::new(world, data);
    let defs = r.definition(&occ);
    let targets: Vec<NavTarget> = defs.iter().filter_map(|d| nav_target(world, d)).collect();
    Some((origin, targets))
}

pub fn nav_target(world: &World, def: &Def) -> Option<NavTarget> {
    match def {
        Def::Global(id) => {
            let s = world.symbol(*id)?;
            Some(NavTarget {
                file: id.file,
                full_range: s.range,
                focus_range: s.name_range,
            })
        }
        Def::Local(l) => Some(NavTarget {
            file: l.file,
            full_range: l.name_range,
            focus_range: l.name_range,
        }),
        Def::File(f) => Some(NavTarget {
            file: *f,
            full_range: TextRange::empty(0.into()),
            focus_range: TextRange::empty(0.into()),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub file: FileId,
    /// The whole identifier as written (possibly qualified).
    pub range: TextRange,
    /// The binding occurrence itself.
    pub is_definition: bool,
}

/// The definitions at `offset`, for features that act on "the symbol under the cursor".
pub fn defs_at(world: &World, file: FileId, offset: TextSize) -> Vec<Def> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let Some(occ) = occurrence_at(data, offset) else {
        return Vec::new();
    };
    if matches!(occ, Occurrence::Load(..)) {
        return Vec::new();
    }
    Resolver::new(world, data).definition(&occ)
}

pub fn find_references(
    world: &World,
    file: FileId,
    offset: TextSize,
    include_decl: bool,
) -> Vec<Reference> {
    let defs = defs_at(world, file, offset);
    let mut out = Vec::new();
    for d in &defs {
        out.extend(references_of(world, d, include_decl, None));
    }
    out.sort_by_key(|r| (r.file, r.range.start()));
    out.dedup();
    out
}

/// All uses of `def`. With `only_file`, the search stays in that file.
pub fn references_of(
    world: &World,
    def: &Def,
    include_decl: bool,
    only_file: Option<FileId>,
) -> Vec<Reference> {
    let (name, decl) = match def {
        Def::Global(id) => {
            let Some(s) = world.symbol(*id) else {
                return Vec::new();
            };
            (s.name.clone(), Some((id.file, s.name_range)))
        }
        Def::Local(l) => {
            let Some(data) = world.file(l.file) else {
                return Vec::new();
            };
            let text = &data.text[l.name_range];
            (text.to_string(), Some((l.file, l.name_range)))
        }
        Def::File(_) => return Vec::new(),
    };
    let last = last_segment(&name).to_string();
    let files: Vec<FileId> = match (def, only_file) {
        (_, Some(f)) => vec![f],
        (Def::Local(l), None) => vec![l.file],
        _ => {
            let mut v: Vec<FileId> = world
                .all_files()
                .filter(|f| f.text.contains(last.as_str()))
                .map(|f| f.id)
                .collect();
            v.sort();
            v
        }
    };
    let mut out = Vec::new();
    for fid in files {
        let Some(data) = world.file(fid) else {
            continue;
        };
        let r = Resolver::new(world, data);
        for node in data.root().descendants() {
            let kind = node.kind();
            if !matches!(kind, NAME | NAME_REF) {
                continue;
            }
            let Some(text) = ident_text(&node) else {
                continue;
            };
            if last_segment(&text) != last && text != name {
                continue;
            }
            let found = match kind {
                NAME_REF => r.resolve_name_ref(&node),
                _ => r.classify_name(&node),
            };
            if found.contains(def) {
                let is_definition = decl == Some((fid, node.text_range()));
                if is_definition && !include_decl {
                    continue;
                }
                out.push(Reference {
                    file: fid,
                    range: node.text_range(),
                    is_definition,
                });
            }
        }
    }
    out
}

/// The occurrences, in the current file, of the symbol under the cursor.
pub fn document_highlights(world: &World, file: FileId, offset: TextSize) -> Vec<Reference> {
    let defs = defs_at(world, file, offset);
    let mut out = Vec::new();
    for d in &defs {
        out.extend(references_of(world, d, true, Some(file)));
    }
    out.sort_by_key(|r| r.range.start());
    out.dedup();
    out
}

/// The range a rename would replace: the identifier, or its last segment when qualified.
pub fn prepare_rename(world: &World, file: FileId, offset: TextSize) -> Option<TextRange> {
    let data = world.file(file)?;
    let occ = occurrence_at(data, offset)?;
    let Occurrence::Ident(tok) = occ else {
        return None;
    };
    let defs = defs_at(world, file, offset);
    if defs.is_empty() || defs.iter().any(|d| matches!(d, Def::File(_))) {
        return None;
    }
    Some(last_segment_range(tok.text(), tok.text_range()))
}

pub fn rename(
    world: &World,
    file: FileId,
    offset: TextSize,
    new_name: &str,
) -> Result<Vec<(FileId, TextRange, String)>, String> {
    if new_name.is_empty()
        || new_name
            .chars()
            .any(|c| c.is_whitespace() || "()[]{};,\"#`'".contains(c))
    {
        return Err(format!("`{new_name}` is not a valid Athena identifier"));
    }
    let defs = defs_at(world, file, offset);
    if defs.is_empty() {
        return Err("no symbol to rename here".to_string());
    }
    let mut edits = Vec::new();
    for d in &defs {
        for r in references_of(world, d, true, None) {
            let Some(data) = world.file(r.file) else {
                continue;
            };
            let text = &data.text[r.range];
            edits.push((
                r.file,
                last_segment_range(text, r.range),
                new_name.to_string(),
            ));
        }
    }
    edits.sort_by_key(|(f, r, _)| (*f, r.start()));
    edits.dedup();
    Ok(edits)
}

fn last_segment_range(text: &str, range: TextRange) -> TextRange {
    let last = last_segment(text);
    let start = range.end() - TextSize::of(last);
    TextRange::new(start, range.end())
}

/// The name node at `offset`, if any (used by features that need the syntax around it).
pub fn name_node_at(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxNode> {
    root.token_at_offset(offset)
        .filter_map(|t| t.parent())
        .find(|p| matches!(p.kind(), NAME | NAME_REF))
}
