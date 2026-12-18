//! Features that depend on the syntax of one file: diagnostics, folding, selection ranges and
//! the links of `load` directives.

use syntax::{SyntaxKind::*, TextRange, TextSize};

use crate::world::{FileId, World};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub range: TextRange,
    pub severity: Severity,
    pub message: String,
}

pub fn diagnostics(world: &World, file: FileId) -> Vec<Diagnostic> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let len = TextSize::of(&*data.text);
    // Several errors at one place are one problem: keep the first message.
    let mut last_at: Option<TextSize> = None;
    for (range, msg) in &data.errors {
        if last_at == Some(range.start()) {
            continue;
        }
        last_at = Some(range.start());
        let mut range = *range;
        if range.is_empty() {
            // Show the error on the character that follows, so it is visible.
            let end = (range.start() + TextSize::from(1)).min(len);
            range = TextRange::new(range.start().min(end), end);
        }
        out.push(Diagnostic {
            range,
            severity: Severity::Error,
            message: format!("syntax: {msg}"),
        });
    }
    for (i, l) in data.symbols.loads.iter().enumerate() {
        if world.load_target(file, i).is_none() {
            let lib = if world.config.athena_home.is_some() {
                "or in the Athena library"
            } else {
                "(the Athena library is not searched: set `athena.home` or ATHENA_HOME)"
            };
            out.push(Diagnostic {
                range: l.range,
                severity: Severity::Warning,
                message: format!("cannot find `{}` next to this file {lib}", l.path),
            });
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fold {
    pub start_line: u32,
    pub end_line: u32,
    pub is_comment: bool,
}

pub fn folding_ranges(world: &World, file: FileId) -> Vec<Fold> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let text = &data.text;
    let li = &data.line_index;
    let mut by_start: rustc_hash::FxHashMap<u32, u32> = Default::default();
    for node in data.root().descendants() {
        if matches!(node.kind(), SOURCE_FILE | NAME | NAME_REF | IDENT_EXPR) {
            continue;
        }
        // Trivia at the end of a node does not belong to the fold.
        let range = node.text_range();
        let start = li.line_col(text, range.start()).line;
        let last_tok = node
            .last_token()
            .and_then(|t| {
                std::iter::successors(Some(t), |t| t.prev_token()).find(|t| !t.kind().is_trivia())
            })
            .map(|t| t.text_range().end())
            .unwrap_or(range.end());
        let end = li.line_col(text, last_tok).line;
        if end > start {
            let e = by_start.entry(start).or_insert(end);
            *e = (*e).max(end);
        }
    }
    let mut out: Vec<Fold> = by_start
        .into_iter()
        .map(|(s, e)| Fold {
            start_line: s,
            end_line: e,
            is_comment: false,
        })
        .collect();
    // Runs of comment lines.
    let mut run: Option<(u32, u32)> = None;
    for tok in data
        .root()
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tok.kind() != COMMENT {
            continue;
        }
        let line = li.line_col(text, tok.text_range().start()).line;
        run = match run {
            Some((s, e)) if line == e + 1 => Some((s, line)),
            Some((s, e)) => {
                if e > s {
                    out.push(Fold {
                        start_line: s,
                        end_line: e,
                        is_comment: true,
                    });
                }
                Some((line, line))
            }
            None => Some((line, line)),
        };
    }
    if let Some((s, e)) = run {
        if e > s {
            out.push(Fold {
                start_line: s,
                end_line: e,
                is_comment: true,
            });
        }
    }
    out.sort_by_key(|f| (f.start_line, f.end_line));
    out
}

/// For each offset, the ranges of the enclosing syntax, innermost first.
pub fn selection_ranges(world: &World, file: FileId, offsets: &[TextSize]) -> Vec<Vec<TextRange>> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let root = data.root();
    offsets
        .iter()
        .map(|&off| {
            let mut out: Vec<TextRange> = Vec::new();
            let tok = root
                .token_at_offset(off)
                .right_biased()
                .or_else(|| root.token_at_offset(off).left_biased());
            let Some(tok) = tok else {
                return vec![TextRange::empty(off)];
            };
            out.push(tok.text_range());
            if let Some(p) = tok.parent() {
                for a in p.ancestors() {
                    let r = a.text_range();
                    if out.last() != Some(&r) {
                        out.push(r);
                    }
                }
            }
            out
        })
        .collect()
}

pub struct Link {
    pub range: TextRange,
    pub target: FileId,
}

pub fn document_links(world: &World, file: FileId) -> Vec<Link> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    data.symbols
        .loads
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            world.load_target(file, i).map(|t| Link {
                range: l.range,
                target: t,
            })
        })
        .collect()
}
