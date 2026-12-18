//! Document outline and workspace symbol search.

use syntax::TextRange;

use crate::{
    symbols::SymbolKind,
    world::{FileId, SymbolId, World},
};

#[derive(Debug, Clone)]
pub struct OutlineItem {
    pub name: String,
    pub detail: String,
    pub kind: SymbolKind,
    pub range: TextRange,
    pub selection_range: TextRange,
    pub children: Vec<OutlineItem>,
}

pub fn document_symbols(world: &World, file: FileId) -> Vec<OutlineItem> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let syms = &data.symbols.symbols;
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); syms.len()];
    let mut roots = Vec::new();
    for (i, s) in syms.iter().enumerate() {
        match s.parent {
            Some(p) => children[p].push(i),
            None => roots.push(i),
        }
    }
    fn build(
        i: usize,
        world_syms: &[crate::symbols::Symbol],
        children: &[Vec<usize>],
    ) -> OutlineItem {
        let s = &world_syms[i];
        // The outline requires the selection range inside the full range.
        let range = s.range.cover(s.name_range);
        OutlineItem {
            name: s.name.clone(),
            detail: if s.detail.is_empty() {
                s.kind.describe().to_string()
            } else {
                format!("{} · {}", s.kind.describe(), s.detail)
            },
            kind: s.kind,
            range,
            selection_range: s.name_range,
            children: children[i]
                .iter()
                .map(|&c| build(c, world_syms, children))
                .collect(),
        }
    }
    roots.iter().map(|&i| build(i, syms, &children)).collect()
}

/// Symbols whose qualified name matches `query`: exact names first, then prefixes, then
/// substrings, then subsequences. Workspace files come before library files.
pub fn workspace_symbols(world: &World, query: &str, limit: usize) -> Vec<SymbolId> {
    let q = query.to_lowercase();
    let mut scored: Vec<(u8, bool, usize, SymbolId)> = Vec::new();
    for file in world.all_files() {
        for (i, s) in file.symbols.symbols.iter().enumerate() {
            if s.kind == SymbolKind::ModuleExtension {
                continue;
            }
            let name = s.name.to_lowercase();
            let qual = s.qualified.to_lowercase();
            let score = if q.is_empty() {
                4
            } else if name == q || qual == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if qual.contains(&q) {
                2
            } else if is_subsequence(&q, &qual) {
                3
            } else {
                continue;
            };
            scored.push((
                score,
                !file.in_workspace,
                s.qualified.len(),
                SymbolId {
                    file: file.id,
                    index: i as u32,
                },
            ));
        }
    }
    scored.sort();
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, _, id)| id).collect()
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}
