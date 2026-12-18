//! Completion of names (local binders, global symbols, keywords) and of `load` paths.

use std::path::Path;

use rustc_hash::FxHashSet;
use syntax::{SyntaxKind::*, TextRange, TextSize};

use crate::{
    resolve::{LocalKind, Resolver},
    symbols::SymbolKind,
    syntax_util::*,
    world::{FileId, SymbolId, World},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Local(LocalKind),
    Global(SymbolKind),
    Keyword,
    File,
}

#[derive(Debug, Clone)]
pub struct CompletionItem {
    pub label: String,
    pub kind: ItemKind,
    pub detail: String,
    /// For globals, the symbol, so documentation can be added.
    pub symbol: Option<SymbolId>,
    /// The text to insert, replacing `range`.
    pub insert: String,
    pub range: TextRange,
    /// Lower sorts first.
    pub rank: u8,
}

const KEYWORDS: &[&str] = &[
    "define",
    "declare",
    "assert",
    "assert*",
    "conclude",
    "module",
    "extend-module",
    "open",
    "load",
    "datatype",
    "datatypes",
    "structure",
    "structures",
    "domain",
    "domains",
    "define-sort",
    "primitive-method",
    "overload",
    "set-precedence",
    "left-assoc",
    "right-assoc",
    "private",
    "lambda",
    "method",
    "let",
    "letrec",
    "match",
    "check",
    "try",
    "assume",
    "pick-any",
    "pick-witness",
    "pick-witnesses",
    "with-witness",
    "suppose-absurd",
    "generalize-over",
    "by-induction",
    "datatype-cases",
    "on",
    "for",
    "from",
    "by",
    "begin",
    "end",
    "forall",
    "exists",
    "exists-unique",
];

fn is_ident_char(c: char) -> bool {
    !(c.is_whitespace() || "()[]{};,\"`#".contains(c))
}

pub fn completions(world: &World, file: FileId, offset: TextSize) -> Vec<CompletionItem> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let text = &data.text;
    let off = usize::from(offset).min(text.len());

    // Inside the string of a `load`.
    for l in &data.symbols.loads {
        let r = l.range;
        if r.start() < offset && offset <= r.end() && r.len() >= TextSize::from(2) {
            let inner = TextRange::new(r.start() + TextSize::from(1), r.end() - TextSize::from(1));
            return load_completions(world, &data.path, inner);
        }
    }

    let mut start = off;
    while start > 0 {
        let c = text[..start].chars().next_back().unwrap();
        if !is_ident_char(c) {
            break;
        }
        start -= c.len_utf8();
    }
    let prefix = &text[start..off];
    if prefix.starts_with('?') || prefix.starts_with('\'') {
        return Vec::new();
    }
    let range = TextRange::new(TextSize::from(start as u32), offset);
    let lower = prefix.to_lowercase();
    let matches = |label: &str| {
        lower.is_empty() || {
            let l = label.to_lowercase();
            l.starts_with(&lower) || last_segment(&l).starts_with(&lower) || l.contains(&lower)
        }
    };

    let root = data.root();
    let token = root
        .token_at_offset(TextSize::from(start as u32))
        .right_biased()
        .or_else(|| root.token_at_offset(offset).left_biased());
    let Some(token) = token else {
        return Vec::new();
    };
    let Some(node) = token.parent() else {
        return Vec::new();
    };
    // Comments and strings get no completion.
    if matches!(token.kind(), COMMENT | STRING) && token.text_range().start() < offset {
        return Vec::new();
    }

    let r = Resolver::new(world, data);
    let mut out = Vec::new();
    let mut seen = FxHashSet::default();

    for (name, local) in r.visible_locals(&node) {
        if matches(&name) && seen.insert(name.clone()) {
            out.push(CompletionItem {
                insert: name.clone(),
                label: name,
                kind: ItemKind::Local(local.kind),
                detail: local.kind.describe().to_string(),
                symbol: None,
                range,
                rank: 0,
            });
        }
    }

    // Globals from this file and the files it loads, under the shortest name that resolves.
    let module = module_path(&node);
    let prefixes = module_prefixes(module.as_deref());
    let opens = world.opens(file);
    let closure = world.closure(file);
    let mut ids: Vec<SymbolId> = Vec::new();
    for f in closure.iter().chain(std::iter::once(&file)) {
        if let Some(fd) = world.file(*f) {
            for i in 0..fd.symbols.symbols.len() {
                ids.push(SymbolId {
                    file: *f,
                    index: i as u32,
                });
            }
        }
    }
    ids.sort();
    ids.dedup();
    for id in ids {
        let Some(s) = world.symbol(id) else { continue };
        if s.kind == SymbolKind::ModuleExtension {
            continue;
        }
        let short = shortest_name(&s.qualified, &prefixes, &opens);
        if !matches(&short) {
            continue;
        }
        if !seen.insert(short.clone()) {
            continue;
        }
        out.push(CompletionItem {
            label: short.clone(),
            insert: short,
            kind: ItemKind::Global(s.kind),
            detail: if s.detail.is_empty() {
                s.kind.describe().to_string()
            } else {
                format!("{}: {}", s.kind.describe(), s.detail)
            },
            symbol: Some(id),
            range,
            rank: if id.file == file { 1 } else { 2 },
        });
    }

    for k in KEYWORDS {
        if matches(k) && seen.insert(k.to_string()) {
            out.push(CompletionItem {
                label: k.to_string(),
                insert: k.to_string(),
                kind: ItemKind::Keyword,
                detail: "keyword".to_string(),
                symbol: None,
                range,
                rank: 3,
            });
        }
    }
    out.sort_by(|a, b| {
        let ap = !a.label.to_lowercase().starts_with(&lower);
        let bp = !b.label.to_lowercase().starts_with(&lower);
        (ap, a.rank, a.label.len(), &a.label).cmp(&(bp, b.rank, b.label.len(), &b.label))
    });
    out.truncate(400);
    out
}

/// `A.B.f` used inside module `A` or after `open A.B` can be written `B.f` or `f`.
fn shortest_name(qualified: &str, prefixes: &[String], opens: &[String]) -> String {
    let mut best = qualified.to_string();
    for p in prefixes.iter().chain(opens.iter()) {
        if p.is_empty() {
            continue;
        }
        if let Some(rest) = qualified
            .strip_prefix(p.as_str())
            .and_then(|r| r.strip_prefix('.'))
        {
            if rest.len() < best.len() {
                best = rest.to_string();
            }
        }
    }
    best
}

fn load_completions(world: &World, from: &Path, range: TextRange) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let mut seen = FxHashSet::default();
    let base = from.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut dirs = vec![(base, 0u8)];
    for d in world.config.library_dirs() {
        dirs.push((d, 1));
    }
    for (dir, rank) in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let label = if p.is_dir() {
                format!("{name}/")
            } else if let Some(stem) = name.strip_suffix(".ath") {
                stem.to_string()
            } else {
                continue;
            };
            if seen.insert(label.clone()) {
                out.push(CompletionItem {
                    insert: label.clone(),
                    label,
                    kind: ItemKind::File,
                    detail: p.display().to_string(),
                    symbol: None,
                    range,
                    rank,
                });
            }
        }
    }
    out.sort_by(|a, b| (a.rank, &a.label).cmp(&(b.rank, &b.label)));
    out
}

pub struct SignatureHelp {
    pub label: String,
    /// Byte offsets of each parameter inside `label`.
    pub params: Vec<(u32, u32)>,
    pub active: usize,
    pub symbol: SymbolId,
}

/// For a cursor inside `(f a b ...)` where `f` is a declared or defined function, its signature
/// and the argument under the cursor.
pub fn signature_help(world: &World, file: FileId, offset: TextSize) -> Option<SignatureHelp> {
    let data = world.file(file)?;
    let root = data.root();
    let token = root.token_at_offset(offset).left_biased()?;
    let app = token.parent()?.ancestors().find(|a| {
        matches!(a.kind(), APPLICATION_EXPR | BANG_METHOD_CALL_DED)
            && a.text_range().start() < offset
            && offset < a.text_range().end()
    })?;
    let head = app.children().next()?;
    if head.kind() != IDENT_EXPR {
        return None;
    }
    let name_ref = first_child_of_kind(&head, NAME_REF)?;
    let r = Resolver::new(world, data);
    let id = r
        .resolve_name_ref(&name_ref)
        .into_iter()
        .find_map(|d| match d {
            crate::resolve::Def::Global(id) => Some(id),
            _ => None,
        })?;
    let s = world.symbol(id)?;
    let d = s.detail.trim();
    let (params, ret): (Vec<String>, String) = match s.kind {
        SymbolKind::Function => match (d.find('['), d.find(']')) {
            (Some(a), Some(b)) if a < b => (
                d[a + 1..b].split_whitespace().map(str::to_string).collect(),
                d[b + 1..]
                    .trim()
                    .trim_start_matches("->")
                    .trim()
                    .to_string(),
            ),
            _ => return None,
        },
        SymbolKind::Procedure | SymbolKind::Method => {
            // `(f x y)` for `define (f x y)`, `(x y)` for a lambda or method.
            let inner = d.trim_start_matches('(');
            let inner = inner.split(')').next().unwrap_or("");
            let mut words: Vec<String> = inner.split_whitespace().map(str::to_string).collect();
            if d.starts_with(&format!("({} ", s.name)) || d == format!("({})", s.name) {
                words.remove(0);
            }
            (words, String::new())
        }
        SymbolKind::Constructor => {
            // `(msg op:N c:C) -> Msg`
            let (ctor, sort) = d.split_once(" -> ").unwrap_or((d, ""));
            let inner = ctor.trim_start_matches('(').trim_end_matches(')');
            let mut words: Vec<String> = inner.split_whitespace().map(str::to_string).collect();
            if !words.is_empty() {
                words.remove(0);
            }
            (words, sort.to_string())
        }
        _ => return None,
    };
    let mut label = format!("({}", s.name);
    let mut offsets = Vec::new();
    for p in &params {
        label.push(' ');
        let a = label.len() as u32;
        label.push_str(p);
        offsets.push((a, label.len() as u32));
    }
    label.push(')');
    if !ret.is_empty() {
        label.push_str(" -> ");
        label.push_str(&ret);
    }
    let active = app
        .children()
        .skip(1)
        .take_while(|c| c.text_range().end() < offset)
        .count();
    Some(SignatureHelp {
        label,
        params: offsets,
        active,
        symbol: id,
    })
}
