//! Which global definition uses which.
//!
//! Every top-level statement belongs to the definitions it introduces. A statement that proves a
//! sentence defined elsewhere (`conclude T`, `datatype-cases T {...}`, `by-induction T {...}`,
//! the style `define T := ...` followed by its proof) belongs to `T`. The uses of a statement are
//! the global symbols its names resolve to. Uses of `force` and of external provers are recorded
//! as marks, since they change how far a theorem can be trusted.

use rustc_hash::{FxHashMap, FxHashSet};
use syntax::{SyntaxKind::*, SyntaxNode, TextRange};

use crate::{
    resolve::{Def, Resolver},
    symbols::SymbolKind,
    syntax_util::{ident_text, is_module_node},
    world::{FileId, SymbolId, World},
};

/// Names of methods that call an external prover, whose answer Athena does not check.
pub const ATP_METHODS: &[&str] = &["vprove-from", "vprove", "prove", "prove-from"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    Force,
    Atp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub owner: SymbolId,
    pub target: SymbolId,
    pub file: FileId,
    pub range: TextRange,
}

#[derive(Debug, Default)]
pub struct FileDeps {
    pub edges: Vec<Edge>,
    pub marks: Vec<(SymbolId, Mark, FileId, TextRange)>,
    /// Statements that prove a sentence defined by another statement.
    pub proofs: Vec<(SymbolId, FileId, TextRange)>,
}

/// The top-level statements of a file, inside modules too.
pub fn statements(root: &SyntaxNode) -> Vec<SyntaxNode> {
    let mut out = Vec::new();
    fn go(n: &SyntaxNode, out: &mut Vec<SyntaxNode>) {
        for c in n.children() {
            if matches!(c.kind(), NAME | NAME_REF) {
                continue;
            }
            if is_module_node(c.kind()) {
                go(&c, out);
            } else {
                out.push(c);
            }
        }
    }
    go(root, &mut out);
    out
}

/// The sentence a proof statement proves, when it names it: `conclude T`, `datatype-cases T`,
/// `by-induction T`.
pub fn proved_name(stmt: &SyntaxNode) -> Option<SyntaxNode> {
    if !matches!(stmt.kind(), CONCLUDE_DED | INDUCT_DED | CASES_DED) {
        return None;
    }
    if stmt.children().any(|c| c.kind() == NAME) {
        return None;
    }
    let goal = stmt.children().next()?;
    if goal.kind() != IDENT_EXPR {
        return None;
    }
    goal.children().find(|c| c.kind() == NAME_REF)
}

pub fn file_deps(world: &World, file: FileId) -> FileDeps {
    let mut out = FileDeps::default();
    let Some(data) = world.file(file) else {
        return out;
    };
    let r = Resolver::new(world, data);
    let mut by_stmt: FxHashMap<TextRange, Vec<SymbolId>> = FxHashMap::default();
    for (i, s) in data.symbols.symbols.iter().enumerate() {
        if matches!(s.kind, SymbolKind::Module | SymbolKind::ModuleExtension) {
            continue;
        }
        by_stmt.entry(s.stmt_range).or_default().push(SymbolId {
            file,
            index: i as u32,
        });
    }
    for stmt in statements(&data.root()) {
        let mut owners = by_stmt.get(&stmt.text_range()).cloned().unwrap_or_default();
        if owners.is_empty() {
            if let Some(n) = proved_name(&stmt) {
                for d in r.resolve_name_ref(&n) {
                    if let Def::Global(id) = d {
                        owners.push(id);
                        out.proofs.push((id, file, stmt.text_range()));
                    }
                }
            }
        }
        if owners.is_empty() {
            continue;
        }
        for node in stmt.descendants() {
            let found = match node.kind() {
                NAME_REF => {
                    if let Some(t) = ident_text(&node) {
                        let mark = if t == "force" {
                            Some(Mark::Force)
                        } else if ATP_METHODS.contains(&t.as_str()) {
                            Some(Mark::Atp)
                        } else {
                            None
                        };
                        if let Some(m) = mark {
                            // Only the built-in method, called as `(!force P)`. A method of a file
                            // that wraps it carries the mark itself.
                            let defined = !r.resolve_name_ref(&node).is_empty();
                            let called = node
                                .parent()
                                .and_then(|e| e.parent())
                                .is_some_and(|c| c.kind() == BANG_METHOD_CALL_DED);
                            if called && !defined {
                                for o in &owners {
                                    out.marks.push((*o, m, file, node.text_range()));
                                }
                            }
                        }
                    }
                    r.resolve_name_ref(&node)
                }
                NAME => r
                    .classify_name(&node)
                    .into_iter()
                    .filter(|d| match d {
                        // A name that is the definition itself is not a use.
                        Def::Global(id) => {
                            !(id.file == file
                                && world
                                    .symbol(*id)
                                    .is_some_and(|s| s.name_range == node.text_range()))
                        }
                        _ => false,
                    })
                    .collect(),
                _ => continue,
            };
            for d in found {
                if let Def::Global(target) = d {
                    for o in &owners {
                        if *o != target {
                            out.edges.push(Edge {
                                owner: *o,
                                target,
                                file,
                                range: node.text_range(),
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

/// The uses of the whole world, in both directions.
#[derive(Debug, Default)]
pub struct DepGraph {
    pub outgoing: FxHashMap<SymbolId, Vec<Edge>>,
    pub incoming: FxHashMap<SymbolId, Vec<Edge>>,
    pub marks: FxHashMap<SymbolId, Vec<(Mark, FileId, TextRange)>>,
    pub proofs: FxHashMap<SymbolId, Vec<(FileId, TextRange)>>,
}

impl DepGraph {
    pub fn build(parts: &[std::sync::Arc<FileDeps>]) -> DepGraph {
        let mut g = DepGraph::default();
        for p in parts {
            for e in &p.edges {
                g.outgoing.entry(e.owner).or_default().push(*e);
                g.incoming.entry(e.target).or_default().push(*e);
            }
            for (o, m, f, r) in &p.marks {
                g.marks.entry(*o).or_default().push((*m, *f, *r));
            }
            for (o, f, r) in &p.proofs {
                g.proofs.entry(*o).or_default().push((*f, *r));
            }
        }
        g
    }

    /// Whether `id` is proved: a named `conclude`, or a sentence with a proof statement.
    pub fn is_proved(&self, world: &World, id: SymbolId) -> bool {
        world.symbol_kind(id) == Some(SymbolKind::Theorem) || self.proofs.contains_key(&id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssertClass {
    /// Named in the project's list of assumptions, with its label (`A1`, ...).
    Listed,
    /// `datatype-axioms`, `structure-axioms` or `selector-axioms` of a sort.
    DatatypeAxioms,
    Other,
}

#[derive(Debug, Default)]
pub struct Trust {
    /// The asserts reached, with their class and, for listed ones, the label.
    pub asserts: Vec<(SymbolId, AssertClass, Option<String>)>,
    pub force: Vec<(SymbolId, FileId, TextRange)>,
    pub atp: Vec<(SymbolId, FileId, TextRange)>,
    /// Definitions reached, the root included.
    pub reached: usize,
}

impl Trust {
    pub fn count(&self, class: AssertClass) -> usize {
        self.asserts.iter().filter(|(_, c, _)| *c == class).count()
    }

    pub fn labels(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .asserts
            .iter()
            .filter_map(|(_, _, l)| l.clone())
            .collect();
        v.sort_by_key(|a| natural_key(a));
        v.dedup();
        v
    }

    /// One line, for a lens or a hover.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        let labels = self.labels();
        if !labels.is_empty() {
            parts.push(format!("assumptions {}", labels.join(", ")));
        }
        let other = self.count(AssertClass::Other);
        if other > 0 {
            parts.push(format!("{other} other asserts"));
        }
        let dt = self.count(AssertClass::DatatypeAxioms);
        if dt > 0 {
            parts.push(format!("{dt} datatype axioms"));
        }
        if !self.force.is_empty() {
            parts.push(format!("force ×{}", self.force.len()));
        }
        if !self.atp.is_empty() {
            parts.push(format!("external prover ×{}", self.atp.len()));
        }
        if self.force.is_empty() && self.atp.is_empty() {
            parts.push("no force, no external prover".to_string());
        }
        parts.join(" · ")
    }
}

fn natural_key(s: &str) -> (String, u32) {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    let letters: String = s.chars().filter(|c| !c.is_ascii_digit()).collect();
    (letters, digits.parse().unwrap_or(0))
}

/// Everything `root` rests on, following uses from definition to definition. An assert ends a
/// path, and so does a definition of the Athena library: its methods (`chain`, `equality`, ...)
/// are the trusted base, and some of them are implemented with `force` or a prover in branches
/// a given proof does not take. `listed` maps qualified names of asserts to the label of the
/// project's list of assumptions.
pub fn trust(
    world: &World,
    g: &DepGraph,
    root: SymbolId,
    listed: &FxHashMap<String, String>,
) -> Trust {
    let mut t = Trust::default();
    let mut seen = FxHashSet::default();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        t.reached += 1;
        let Some(sym) = world.symbol(id) else {
            continue;
        };
        if sym.kind == SymbolKind::Axiom {
            let label = listed.get(&sym.qualified).cloned();
            let class = if label.is_some() {
                AssertClass::Listed
            } else if is_datatype_axioms(world, id) {
                AssertClass::DatatypeAxioms
            } else {
                AssertClass::Other
            };
            t.asserts.push((id, class, label));
            continue;
        }
        if world.file(id.file).is_some_and(|f| !f.in_workspace) {
            continue;
        }
        for (m, f, r) in g.marks.get(&id).into_iter().flatten() {
            match m {
                Mark::Force => t.force.push((id, *f, *r)),
                Mark::Atp => t.atp.push((id, *f, *r)),
            }
        }
        for e in g.outgoing.get(&id).into_iter().flatten() {
            if !seen.contains(&e.target) {
                stack.push(e.target);
            }
        }
    }
    t.asserts.sort_by_key(|(id, c, _)| (*c as u8, *id));
    t
}

fn is_datatype_axioms(world: &World, id: SymbolId) -> bool {
    let Some(f) = world.file(id.file) else {
        return false;
    };
    let s = f.symbol(id.index);
    let text = &f.text[s.stmt_range];
    ["datatype-axioms", "structure-axioms", "selector-axioms"]
        .iter()
        .any(|k| text.contains(k))
}

/// Definitions of workspace files that nothing else uses. Proofs of a sentence do not count as
/// uses of it.
pub fn unused(world: &World, g: &DepGraph) -> Vec<SymbolId> {
    let mut out = Vec::new();
    for f in world.all_files().filter(|f| f.in_workspace) {
        for (i, s) in f.symbols.symbols.iter().enumerate() {
            if matches!(
                s.kind,
                SymbolKind::Module | SymbolKind::ModuleExtension | SymbolKind::Overload
            ) {
                continue;
            }
            let id = SymbolId {
                file: f.id,
                index: i as u32,
            };
            let used = g
                .incoming
                .get(&id)
                .is_some_and(|es| es.iter().any(|e| e.owner != id));
            if !used {
                out.push(id);
            }
        }
    }
    out.sort();
    out
}
