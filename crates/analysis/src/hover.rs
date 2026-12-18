//! Hover text: for a global symbol its defining text, kind, place and documentation comment;
//! for a local name its binder and what it is bound to.

use syntax::{SyntaxKind::*, SyntaxNode, TextRange, TextSize};

use crate::{
    resolve::{occurrence_at, Def, Local, LocalKind, Occurrence, Resolver},
    symbols::SymbolKind,
    syntax_util::*,
    world::{FileData, SymbolId, World},
};

pub struct Hover {
    pub range: TextRange,
    pub markdown: String,
}

pub fn hover(world: &World, file: crate::FileId, offset: TextSize) -> Option<Hover> {
    let data = world.file(file)?;
    let occ = occurrence_at(data, offset)?;
    let r = Resolver::new(world, data);
    match &occ {
        Occurrence::Load(i, tok) => {
            let load = &data.symbols.loads[*i];
            let md = match world.load_target(file, *i).and_then(|f| world.file(f)) {
                Some(target) => format!(
                    "`load \"{}\"` reads\n\n`{}`",
                    load.path,
                    target.path.display()
                ),
                None => format!(
                    "`load \"{}\"`: no such file next to this file or in the Athena library{}",
                    load.path,
                    if world.config.athena_home.is_none() {
                        " (ATHENA_HOME is not known, set `athena.home`)"
                    } else {
                        ""
                    }
                ),
            };
            Some(Hover {
                range: tok.text_range(),
                markdown: md,
            })
        }
        Occurrence::Ident(tok) => {
            let defs = r.definition(&occ);
            let text = tok.text().to_string();
            let markdown = match defs.first() {
                None => {
                    if is_number(&text) || text == "." {
                        return None;
                    }
                    format!("`{text}`\n\n*built in, or not defined in any file this file loads*")
                }
                Some(Def::Global(id)) => {
                    let mut md = global_hover(world, *id);
                    if defs.len() > 1 {
                        md.push_str(&format!(
                            "\n\n---\n*{} more definitions: use Go to Definition to list them*",
                            defs.len() - 1
                        ));
                    }
                    md
                }
                Some(Def::Local(l)) => local_hover(world, l)?,
                Some(Def::File(_)) => return None,
            };
            Some(Hover {
                range: tok.text_range(),
                markdown,
            })
        }
    }
}

pub fn global_hover(world: &World, id: SymbolId) -> String {
    let Some(file) = world.file(id.file) else {
        return String::new();
    };
    let sym = file.symbol(id.index);
    let root = file.root();
    let stmt = node_with_range(&root, sym.stmt_range);
    let code = match sym.kind {
        SymbolKind::Theorem => {
            format!("conclude {} :=\n  {}", sym.name, sym.detail)
        }
        SymbolKind::Module | SymbolKind::ModuleExtension => {
            let kw = if sym.kind == SymbolKind::Module {
                "module"
            } else {
                "extend-module"
            };
            format!("{kw} {}", sym.qualified)
        }
        SymbolKind::Constructor | SymbolKind::Selector => {
            let def = stmt
                .as_ref()
                .map(|s| snippet(&s.text().to_string(), 12))
                .unwrap_or_default();
            let piece = node_with_range(&root, sym.range)
                .map(|n| one_line(&n.text().to_string(), 100))
                .unwrap_or_default();
            if sym.kind == SymbolKind::Selector {
                format!("{piece}    # selector: {}\n\n{def}", sym.detail)
            } else {
                format!("{piece}\n\n{def}")
            }
        }
        SymbolKind::Procedure | SymbolKind::Method | SymbolKind::Value | SymbolKind::Axiom => {
            let n = node_with_range(&root, sym.range).or(stmt.clone());
            n.map(|n| snippet(&n.text().to_string(), 14))
                .unwrap_or_default()
        }
        _ => stmt
            .as_ref()
            .map(|s| snippet(&s.text().to_string(), 14))
            .unwrap_or_default(),
    };
    let mut md = format!("```athena\n{code}\n```\n");
    let place = location_text(world, file, sym.name_range.start());
    md.push_str(&format!(
        "*{}* `{}` · {place}",
        sym.kind.describe(),
        sym.qualified
    ));
    if let Some(g) = world.dep_graph_if_ready() {
        if g.is_proved(world, id) {
            let t = crate::deps::trust(world, &g, id, &world.project.assumptions);
            md.push_str(&format!("\n\n**Rests on** {}", t.summary()));
        }
    }
    let stem = file
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    if let Some((line, cps)) = world.project.counterparts(&sym.qualified, &stem) {
        md.push_str(&counterparts_md(world, line, &cps));
    }
    let doc = stmt.as_ref().and_then(doc_comment);
    if let Some(doc) = doc {
        md.push_str("\n\n---\n\n");
        md.push_str(&render_doc(&doc));
    }
    md
}

fn file_link(path: &std::path::Path, line: u32) -> String {
    format!("file://{}#L{}", path.display(), line + 1)
}

fn counterparts_md(world: &World, line: u32, cps: &[crate::project::Counterpart]) -> String {
    let mut parts = Vec::new();
    for c in cps {
        let name = c.name.replace('|', "\\|");
        match &c.location {
            Some((p, l)) => parts.push(format!(
                "{} [`{name}`]({})",
                c.form.name(),
                file_link(p, *l)
            )),
            None => parts.push(format!("{} `{name}`", c.form.name())),
        }
    }
    let source = match &world.project.contract_file {
        Some(p) => format!(
            " ([{}]({}))",
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            file_link(p, line)
        ),
        None => String::new(),
    };
    format!("\n\n**Counterparts**{source}: {}", parts.join(" · "))
}

fn local_hover(world: &World, l: &Local) -> Option<String> {
    let file = world.file(l.file)?;
    let root = file.root();
    let name = root
        .covering_element(l.name_range)
        .ancestors()
        .find(|a| matches!(a.kind(), NAME | NAME_REF))?;
    let name_text = ident_text(&name)?;
    let code = binder_text(&name, &name_text, l.kind);
    let place = location_text(world, file, l.name_range.start());
    Some(format!(
        "```athena\n{code}\n```\n*{}* · {place}",
        l.kind.describe()
    ))
}

/// The binder with what it is bound to, such as `h := (A & B)` for an assumption.
fn binder_text(name: &SyntaxNode, name_text: &str, kind: LocalKind) -> String {
    let Some(parent) = name.parent() else {
        return name_text.to_string();
    };
    let binder = match parent.kind() {
        TYPED_PARAM | OP_ANNOTATED_PARAM => parent.clone(),
        _ => name.clone(),
    };
    let binder_str = one_line(&binder.text().to_string(), 80);
    let owner = if matches!(parent.kind(), TYPED_PARAM | OP_ANNOTATED_PARAM) {
        parent.parent()
    } else {
        Some(parent.clone())
    };
    let Some(owner) = owner else {
        return binder_str;
    };
    match owner.kind() {
        ASSUME_PART | LET_REC_PART => {
            let value = owner.children().filter(|c| c != &binder).last();
            match value {
                Some(v) => format!("{name_text} := {}", snippet(&v.text().to_string(), 10)),
                None => binder_str,
            }
        }
        PREFIX_NAMED_ASSUME_DED => {
            let value = owner.children().find(|c| c.kind() != NAME);
            match value {
                Some(v) => format!(
                    "assume {name_text} := {}",
                    snippet(&v.text().to_string(), 10)
                ),
                None => binder_str,
            }
        }
        PICK_ANY_DED => format!("pick-any {binder_str}"),
        PICK_WITNESS_DED | PICK_WITNESSES_DED => {
            let phrase = owner
                .children()
                .find(|c| c.kind() != NAME)
                .map(|p| snippet(&p.text().to_string(), 8))
                .unwrap_or_default();
            if kind == LocalKind::Witness {
                format!("{binder_str}    # witness for\n{phrase}")
            } else {
                format!("{binder_str}    # the instance of\n{phrase}")
            }
        }
        MAYBE_WILDCARD_OP_ANNOTATED_PARAM => {
            let step = owner.parent();
            let body = step
                .as_ref()
                .and_then(|s| s.children().last())
                .map(|b| snippet(&b.text().to_string(), 10))
                .unwrap_or_default();
            format!("{name_text} := {body}")
        }
        IDENT_PAT | NAMED_PAT | COMPOUND_PAT | LIST_PAT => {
            // A pattern variable: show the binding it belongs to.
            let holder = owner.ancestors().find(|a| {
                matches!(
                    a.kind(),
                    LET_PART
                        | PREFIX_BINDING
                        | MATCH_ARM
                        | MATCH_DED_ARM
                        | RESTRICTED_MATCH_DED
                        | MATCH_CLAUSE
                        | MATCH_DED_CLAUSE
                )
            });
            match holder {
                Some(h) if matches!(h.kind(), LET_PART | PREFIX_BINDING) => {
                    let pat = h
                        .children()
                        .next()
                        .map(|p| one_line(&p.text().to_string(), 60))
                        .unwrap_or_default();
                    let value = h
                        .children()
                        .nth(1)
                        .map(|v| snippet(&v.text().to_string(), 10))
                        .unwrap_or_default();
                    format!("{pat} := {value}")
                }
                Some(h) => {
                    let pat = h
                        .children()
                        .next()
                        .map(|p| one_line(&p.text().to_string(), 80))
                        .unwrap_or_default();
                    format!("{name_text}    # bound by the pattern\n{pat}")
                }
                None => binder_str,
            }
        }
        IDENT_EXPR => {
            // A quantified variable.
            let app = owner.parent();
            let head = app
                .as_ref()
                .and_then(|a| a.children().next())
                .map(|h| h.text().to_string())
                .unwrap_or_default();
            format!("{head} {} . ...", one_line(&owner.text().to_string(), 60))
        }
        _ => binder_str,
    }
}

fn location_text(world: &World, file: &FileData, offset: TextSize) -> String {
    let lc = file.line_index.line_col(&file.text, offset);
    let rel = world
        .config
        .athena_home
        .as_ref()
        .and_then(|h| file.path.strip_prefix(h).ok())
        .map(|p| format!("$ATHENA_HOME/{}", p.display()))
        .unwrap_or_else(|| file.file_name());
    format!("{rel}:{}", lc.line + 1)
}

/// Renders a comment as markdown. The `@why`, `@how`, `@results` tags of athdoc comments become
/// bold labels, and each line keeps its line break.
pub fn render_doc(doc: &str) -> String {
    let mut out = Vec::new();
    for line in doc.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix('@') {
            let (tag, body) = rest.split_once(' ').unwrap_or((rest, ""));
            out.push(format!("**{tag}** {body}"));
        } else {
            out.push(line.to_string());
        }
    }
    out.join("  \n")
}
