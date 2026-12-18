//! Name resolution on the syntax tree.
//!
//! An identifier is first looked up among the binders of the constructs that enclose it
//! (parameters, `pick-any`, `assume`, `let`, patterns, quantifiers, named steps), from the
//! innermost outwards. If none binds it, it is looked up among the global symbols: first with the
//! prefixes of the enclosing modules, then with the modules opened, preferring files reachable
//! through `load` from the current file.

use std::{cell::RefCell, sync::Arc};

use rustc_hash::FxHashMap;
use syntax::{SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxToken, TextRange, TextSize};

use crate::{
    symbols::SymbolKind,
    syntax_util::*,
    world::{FileData, FileId, SymbolId, Timeline, World},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalKind {
    Parameter,
    Universal,
    Witness,
    Assumption,
    LetBinding,
    RecBinding,
    PatternVariable,
    Quantified,
    StepName,
    SortVariable,
}

impl LocalKind {
    pub fn describe(self) -> &'static str {
        match self {
            LocalKind::Parameter => "parameter",
            LocalKind::Universal => "universally generalized variable (pick-any)",
            LocalKind::Witness => "witness",
            LocalKind::Assumption => "assumption",
            LocalKind::LetBinding => "let binding",
            LocalKind::RecBinding => "letrec binding",
            LocalKind::PatternVariable => "pattern variable",
            LocalKind::Quantified => "quantified variable",
            LocalKind::StepName => "named step",
            LocalKind::SortVariable => "sort variable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Local {
    pub file: FileId,
    /// The range of the binding occurrence.
    pub name_range: TextRange,
    pub kind: LocalKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Def {
    Global(SymbolId),
    Local(Local),
    File(FileId),
}

/// What sits under the cursor.
#[derive(Debug, Clone)]
pub enum Occurrence {
    /// A `NAME` (binding position) or `NAME_REF` (use) with its identifier token.
    Ident(SyntaxToken),
    /// The string of the `load` with this index.
    Load(usize, SyntaxToken),
}

pub fn occurrence_at(file: &FileData, offset: TextSize) -> Option<Occurrence> {
    let root = file.root();
    if offset > root.text_range().end() {
        return None;
    }
    let tokens = root.token_at_offset(offset);
    let pick = |t: &SyntaxToken| -> Option<Occurrence> {
        match t.kind() {
            IDENT
                if t.parent()
                    .is_some_and(|p| matches!(p.kind(), NAME | NAME_REF)) =>
            {
                Some(Occurrence::Ident(t.clone()))
            }
            STRING => file
                .symbols
                .loads
                .iter()
                .position(|l| l.range == t.text_range())
                .map(|i| Occurrence::Load(i, t.clone())),
            _ => None,
        }
    };
    // Prefer the token on the right (the cursor is usually before a character), then the left.
    let mut toks: Vec<SyntaxToken> = tokens.collect();
    toks.reverse();
    toks.iter().find_map(pick)
}

pub struct Resolver<'w> {
    pub world: &'w World,
    pub file: &'w FileData,
    /// Global candidates by (name, enclosing module).
    cache: RefCell<FxHashMap<CacheKey, Vec<SymbolId>>>,
    timeline: std::cell::OnceCell<Arc<Timeline>>,
    item_offsets: std::cell::OnceCell<Vec<TextSize>>,
}

type CacheKey = (String, Option<String>);

const QUANTIFIERS: &[&str] = &["forall", "exists", "exists-unique", "forall*", "exists*"];

impl<'w> Resolver<'w> {
    pub fn new(world: &'w World, file: &'w FileData) -> Resolver<'w> {
        Resolver {
            world,
            file,
            cache: RefCell::default(),
            timeline: std::cell::OnceCell::new(),
            item_offsets: std::cell::OnceCell::new(),
        }
    }

    /// The definitions an occurrence refers to. A binding occurrence refers to itself.
    pub fn definition(&self, occ: &Occurrence) -> Vec<Def> {
        match occ {
            Occurrence::Load(i, _) => self
                .world
                .load_target(self.file.id, *i)
                .map(Def::File)
                .into_iter()
                .collect(),
            Occurrence::Ident(tok) => {
                let Some(node) = tok.parent() else {
                    return Vec::new();
                };
                match node.kind() {
                    NAME_REF => self.resolve_name_ref(&node),
                    NAME => self.classify_name(&node),
                    _ => Vec::new(),
                }
            }
        }
    }

    pub fn resolve_name_ref(&self, node: &SyntaxNode) -> Vec<Def> {
        let Some(text) = ident_text(node) else {
            return Vec::new();
        };
        if text == "." || is_number(&text) {
            return Vec::new();
        }
        if self.is_quantifier_binder(node) {
            return vec![Def::Local(Local {
                file: self.file.id,
                name_range: node.text_range(),
                kind: LocalKind::Quantified,
            })];
        }
        if let Some(local) = self.resolve_local(node, &text) {
            return vec![Def::Local(local)];
        }
        self.resolve_global(&text, node)
            .into_iter()
            .map(Def::Global)
            .collect()
    }

    /// A `NAME` is a definition, unless it is a pattern name that refers to a constructor or a
    /// constant.
    pub fn classify_name(&self, node: &SyntaxNode) -> Vec<Def> {
        let range = node.text_range();
        if let Some(i) = self
            .file
            .symbols
            .symbols
            .iter()
            .position(|s| s.name_range == range)
        {
            return vec![Def::Global(SymbolId {
                file: self.file.id,
                index: i as u32,
            })];
        }
        let Some(text) = ident_text(node) else {
            return Vec::new();
        };
        if node.parent().is_some_and(|p| p.kind() == DECLARE_ATTR) {
            return Vec::new();
        }
        if is_pattern_name(node) {
            let refers = is_compound_head(node) || self.is_term_symbol(&text, node);
            if refers {
                return self
                    .resolve_global(&text, node)
                    .into_iter()
                    .map(Def::Global)
                    .collect();
            }
        }
        match self.binder_kind(node) {
            Some(kind) => vec![Def::Local(Local {
                file: self.file.id,
                name_range: range,
                kind,
            })],
            None => Vec::new(),
        }
    }

    fn is_term_symbol(&self, text: &str, at: &SyntaxNode) -> bool {
        self.resolve_global(text, at).iter().any(|&id| {
            self.world
                .symbol_kind(id)
                .is_some_and(|k| k.is_term_symbol())
        })
    }

    /// The kind of local binder a `NAME` is, judged from where it sits.
    fn binder_kind(&self, name: &SyntaxNode) -> Option<LocalKind> {
        if is_pattern_name(name) {
            for a in name.ancestors().skip(1) {
                match a.kind() {
                    LET_PART | PREFIX_BINDING => {
                        return Some(
                            if a.parent().is_some_and(|p| {
                                matches!(p.kind(), PREFIX_LET_REC_EXPR | PREFIX_LET_REC_DED)
                            }) {
                                LocalKind::RecBinding
                            } else if a
                                .parent()
                                .is_some_and(|p| p.kind() == PREFIX_ASSUME_LET_DED)
                            {
                                LocalKind::Assumption
                            } else {
                                LocalKind::LetBinding
                            },
                        )
                    }
                    MATCH_ARM | MATCH_DED_ARM | RESTRICTED_MATCH_DED | MATCH_CLAUSE
                    | MATCH_DED_CLAUSE => return Some(LocalKind::PatternVariable),
                    _ => {}
                }
            }
            return Some(LocalKind::PatternVariable);
        }
        let mut p = name.parent()?;
        if matches!(p.kind(), TYPED_PARAM | OP_ANNOTATED_PARAM) {
            p = p.parent()?;
        }
        Some(match p.kind() {
            LAMBDA_EXPR | METHOD_EXPR | DEFINE_PROC | INFIX_RULE_DIR | PREFIX_RULE_DIR => {
                LocalKind::Parameter
            }
            PICK_ANY_DED => LocalKind::Universal,
            PICK_WITNESS_DED | PICK_WITNESSES_DED => {
                if name_after_for(&p, name) {
                    LocalKind::Assumption
                } else {
                    LocalKind::Witness
                }
            }
            ASSUME_PART | PREFIX_NAMED_ASSUME_DED => LocalKind::Assumption,
            LET_REC_PART => LocalKind::RecBinding,
            IDENT_SORT_DECL => LocalKind::SortVariable,
            MAYBE_WILDCARD_OP_ANNOTATED_PARAM | CONCLUDE_DED => LocalKind::StepName,
            NAMED_PAT => LocalKind::PatternVariable,
            _ => return None,
        })
    }

    fn is_quantifier_binder(&self, name_ref: &SyntaxNode) -> bool {
        let Some(expr) = name_ref.parent().filter(|p| p.kind() == IDENT_EXPR) else {
            return false;
        };
        let Some(app) = expr.parent().filter(|p| p.kind() == APPLICATION_EXPR) else {
            return false;
        };
        let Some((binders, _)) = quantifier_parts(&app) else {
            return false;
        };
        binders.iter().any(|b| b == &expr)
    }

    fn resolve_local(&self, node: &SyntaxNode, text: &str) -> Option<Local> {
        let mut child = node.clone();
        for anc in node.ancestors().skip(1) {
            if anc.kind() == SOURCE_FILE || is_module_node(anc.kind()) {
                break;
            }
            let binders = self.scope_binders(&anc, &child);
            if let Some((b, kind)) = binders
                .iter()
                .rev()
                .find(|(b, _)| ident_text(b).as_deref() == Some(text))
            {
                return Some(Local {
                    file: self.file.id,
                    name_range: b.text_range(),
                    kind: *kind,
                });
            }
            child = anc;
        }
        None
    }

    /// All local binders visible at `node`, innermost scope first.
    pub fn visible_locals(&self, node: &SyntaxNode) -> Vec<(String, Local)> {
        let mut out = Vec::new();
        let mut child = node.clone();
        for anc in node.ancestors().skip(1) {
            if anc.kind() == SOURCE_FILE || is_module_node(anc.kind()) {
                break;
            }
            for (b, kind) in self.scope_binders(&anc, &child).into_iter().rev() {
                if let Some(t) = ident_text(&b) {
                    out.push((
                        t,
                        Local {
                            file: self.file.id,
                            name_range: b.text_range(),
                            kind,
                        },
                    ));
                }
            }
            child = anc;
        }
        out
    }

    /// The binders `anc` makes visible to its child `child`, in binding order (later ones
    /// shadow earlier ones).
    fn scope_binders(&self, anc: &SyntaxNode, child: &SyntaxNode) -> Vec<(SyntaxNode, LocalKind)> {
        let nodes = child_nodes(anc);
        let is_last = nodes.last() == Some(child);
        let mut out = Vec::new();
        match anc.kind() {
            LAMBDA_EXPR | METHOD_EXPR => {
                if is_last {
                    params(anc, false, LocalKind::Parameter, &mut out);
                }
            }
            INFIX_DEFINE_DIR | PREFIX_DEFINE | PREFIX_DEFINE_BLOCK => {
                if let Some(proc_) = first_child_of_kind(anc, DEFINE_PROC) {
                    if &proc_ != child {
                        params(&proc_, true, LocalKind::Parameter, &mut out);
                    }
                }
            }
            INFIX_RULE_DIR | PREFIX_RULE_DIR => {
                if is_last {
                    params(anc, true, LocalKind::Parameter, &mut out);
                }
            }
            PICK_ANY_DED => {
                if is_last {
                    params(anc, false, LocalKind::Universal, &mut out);
                }
            }
            PICK_WITNESS_DED | PICK_WITNESSES_DED => {
                if is_last {
                    for n in anc.children().filter(|c| c.kind() == NAME) {
                        let kind = if name_after_for(anc, &n) {
                            LocalKind::Assumption
                        } else {
                            LocalKind::Witness
                        };
                        out.push((n, kind));
                    }
                }
            }
            NAMED_ASSUME_DED => {
                for part in &nodes {
                    if part == child {
                        break;
                    }
                    if part.kind() == ASSUME_PART {
                        if let Some(n) = first_child_of_kind(part, NAME) {
                            out.push((n, LocalKind::Assumption));
                        }
                    }
                }
            }
            PREFIX_NAMED_ASSUME_DED => {
                if is_last {
                    if let Some(n) = first_child_of_kind(anc, NAME) {
                        out.push((n, LocalKind::Assumption));
                    }
                }
            }
            PREFIX_ASSUME_LET_DED => {
                if is_last {
                    if let Some(b) = first_child_of_kind(anc, PREFIX_BINDING) {
                        if let Some(pat) = b.children().next() {
                            for n in self.pattern_binders(&pat) {
                                out.push((n, LocalKind::Assumption));
                            }
                        }
                    }
                }
            }
            INFIX_LET_DED | LET_EXPR | PREFIX_LET_EXPR | PREFIX_LET_DED => {
                for part in &nodes {
                    if part == child {
                        break;
                    }
                    if matches!(part.kind(), LET_PART | PREFIX_BINDING) {
                        if let Some(pat) = part.children().next() {
                            for n in self.pattern_binders(&pat) {
                                out.push((n, LocalKind::LetBinding));
                            }
                        }
                    }
                }
            }
            LET_REC_EXPR | INFIX_LET_REC_DED | PREFIX_LET_REC_EXPR | PREFIX_LET_REC_DED => {
                for part in &nodes {
                    match part.kind() {
                        LET_REC_PART => {
                            if let Some(n) = first_child_of_kind(part, NAME) {
                                out.push((n, LocalKind::RecBinding));
                            }
                        }
                        PREFIX_BINDING => {
                            if let Some(pat) = part.children().next() {
                                for n in self.pattern_binders(&pat) {
                                    out.push((n, LocalKind::RecBinding));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            MATCH_ARM | MATCH_DED_ARM | RESTRICTED_MATCH_DED | MATCH_CLAUSE | MATCH_DED_CLAUSE => {
                if let Some(pat) = nodes.first() {
                    if pat != child {
                        for n in self.pattern_binders(pat) {
                            out.push((n, LocalKind::PatternVariable));
                        }
                    }
                }
            }
            INFER_BLOCK_DED => {
                for step in &nodes {
                    if step == child {
                        break;
                    }
                    if let Some(n) = step_name(step) {
                        out.push((n, LocalKind::StepName));
                    }
                }
            }
            APPLICATION_EXPR => {
                if let Some((binders, dot)) = quantifier_parts(anc) {
                    if child.text_range().start() >= dot.text_range().end() {
                        for b in binders {
                            if let Some(n) = first_child_of_kind(&b, NAME_REF) {
                                out.push((n, LocalKind::Quantified));
                            }
                        }
                    }
                }
            }
            INFIX_DECLARE_DIR | PREFIX_DECLARE_DIR => {
                for vars in anc
                    .children()
                    .filter(|c| matches!(c.kind(), SORT_VARS_DECL | PREFIX_SORT_VARS_DECL))
                {
                    for d in vars.children().filter(|c| c.kind() == IDENT_SORT_DECL) {
                        if let Some(n) = first_child_of_kind(&d, NAME) {
                            out.push((n, LocalKind::SortVariable));
                        }
                    }
                }
            }
            STRUCTURE_DEF => {
                if let Some(name_def) = first_child_of_kind(anc, STRUCTURE_NAME_DEF) {
                    if &name_def != child {
                        let names: Vec<SyntaxNode> = name_def
                            .descendants()
                            .filter(|d| d.kind() == NAME)
                            .skip(1)
                            .collect();
                        for n in names {
                            out.push((n, LocalKind::SortVariable));
                        }
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// The variables a pattern binds: its names, except constructor heads and names of
    /// constructors or constants.
    fn pattern_binders(&self, pat: &SyntaxNode) -> Vec<SyntaxNode> {
        pat.descendants()
            .filter(|d| d.kind() == NAME)
            .filter(|n| {
                if !is_pattern_name(n) || is_compound_head(n) {
                    return false;
                }
                match ident_text(n) {
                    Some(t) => !self.is_term_symbol(&t, n),
                    None => false,
                }
            })
            .collect()
    }

    /// The global symbols `text` names when used at `at`.
    /// The global symbol `text` names when used at `at`. Within each scope, innermost module
    /// first, the binding made last before the use wins, as Athena executes the file: a
    /// definition, or an `open` that brings in the definitions its module had at that moment.
    /// Names that this order cannot place fall back to `resolve_global_legacy`.
    pub fn resolve_global(&self, text: &str, at: &SyntaxNode) -> Vec<SymbolId> {
        // Built-ins such as `=` or `mp` are defined in no file: nothing to look for.
        if !self.world.index.by_last.contains_key(last_segment(text)) {
            return Vec::new();
        }
        if let Some(id) = self.resolve_in_order(text, at) {
            return vec![id];
        }
        self.resolve_global_legacy(text, at)
    }

    fn timeline(&self) -> &Arc<Timeline> {
        self.timeline
            .get_or_init(|| self.world.timeline(self.file.id))
    }

    fn resolve_in_order(&self, text: &str, at: &SyntaxNode) -> Option<SymbolId> {
        let tl = self.timeline();
        let offsets = self.item_offsets.get_or_init(|| {
            self.file
                .symbols
                .items()
                .into_iter()
                .map(|(o, _)| o)
                .collect()
        });
        let now = tl.time_at(offsets, at.text_range().start())?;
        let index = &self.world.index;
        // The definition of `name` made last at or before `before`.
        let latest = |name: &str, before: u32| -> Option<(u32, SymbolId)> {
            index
                .by_qualified
                .get(name)?
                .iter()
                .filter(|id| self.world.symbol_kind(**id) != Some(SymbolKind::ModuleExtension))
                .filter_map(|id| tl.sym_time.get(id).map(|&t| (t, *id)))
                .filter(|(t, _)| *t <= before)
                .max_by_key(|(t, _)| *t)
        };
        let module = module_path(at);
        for scope in module_prefixes(module.as_deref()) {
            let mut best = latest(&qualify(Some(&scope), text), now);
            // The latest `open` that provides the name wins over earlier ones. A later `open` of
            // the same module sees at least what an earlier one saw, so only the last `open` of
            // each module counts.
            let events = tl.opens.get(&scope).map(Vec::as_slice).unwrap_or(&[]);
            let upto = events.partition_point(|e| e.time <= now);
            let mut seen: Vec<&str> = Vec::new();
            for ev in events[..upto].iter().rev() {
                if best.is_some_and(|(t, _)| t >= ev.time) {
                    break;
                }
                if seen.contains(&ev.target.as_str()) {
                    continue;
                }
                seen.push(&ev.target);
                // `open` copies the bindings the module has at that moment.
                if let Some((_, id)) = latest(&qualify(Some(&ev.target), text), ev.time - 1) {
                    best = Some((ev.time, id));
                    break;
                }
            }
            if let Some((_, id)) = best {
                return Some(id);
            }
        }
        None
    }

    /// The resolution used before the load order was modelled, and still used for names the
    /// order cannot place (no definition before the use in the files this file loads).
    pub fn resolve_global_legacy(&self, text: &str, at: &SyntaxNode) -> Vec<SymbolId> {
        let module = module_path(at);
        let key = (text.to_string(), module.clone());
        let cached = self.cache.borrow().get(&key).cloned();
        let candidates = if let Some(c) = cached {
            c
        } else {
            let c = self.global_candidates(text, module.as_deref());
            self.cache.borrow_mut().insert(key, c.clone());
            c
        };
        self.pick(candidates, at.text_range().start())
    }

    fn global_candidates(&self, text: &str, module: Option<&str>) -> Vec<SymbolId> {
        let index = &self.world.index;
        let mut names: Vec<String> = module_prefixes(module)
            .iter()
            .map(|p| qualify(Some(p), text))
            .collect();
        for o in self.world.opens(self.file.id).iter() {
            names.push(qualify(Some(o), text));
        }
        let mut seen = rustc_hash::FxHashSet::default();
        names.retain(|n| seen.insert(n.clone()));

        let closure = self.world.closure(self.file.id);
        let visible = |id: &SymbolId| id.file == self.file.id || closure.contains(&id.file);
        let not_extension =
            |id: &SymbolId| self.world.symbol_kind(*id) != Some(SymbolKind::ModuleExtension);

        for (restrict, allow_ext) in [(true, false), (false, false), (true, true), (false, true)] {
            for n in &names {
                if let Some(ids) = index.by_qualified.get(n) {
                    let found: Vec<SymbolId> = ids
                        .iter()
                        .filter(|id| !restrict || visible(id))
                        .filter(|id| allow_ext || not_extension(id))
                        .copied()
                        .collect();
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
        }
        // A partly qualified name, such as `Less.irreflexive` for `N.Less.irreflexive`.
        if let Some(ids) = index.by_last.get(last_segment(text)) {
            let suffix = format!(".{text}");
            let matching: Vec<SymbolId> = ids
                .iter()
                .filter(|id| {
                    self.world
                        .symbol(**id)
                        .is_some_and(|s| s.qualified.ends_with(&suffix))
                })
                .filter(|id| not_extension(id))
                .copied()
                .collect();
            let in_closure: Vec<SymbolId> =
                matching.iter().filter(|id| visible(id)).copied().collect();
            if !in_closure.is_empty() {
                return in_closure;
            }
            return matching;
        }
        Vec::new()
    }

    /// Among several definitions of one name, keeps the one in effect: in the current file the
    /// last one before the use, in another file its last one.
    fn pick(&self, ids: Vec<SymbolId>, at: TextSize) -> Vec<SymbolId> {
        if ids.len() <= 1 {
            return ids;
        }
        let here: Vec<SymbolId> = ids
            .iter()
            .filter(|i| i.file == self.file.id)
            .copied()
            .collect();
        if !here.is_empty() {
            let mut before = here.iter().copied().filter(|i| {
                self.world
                    .symbol(*i)
                    .is_some_and(|s| s.name_range.start() <= at)
            });
            if let Some(last) = before.next_back() {
                return vec![last];
            }
            return vec![here[0]];
        }
        let mut by_file: FxHashMap<FileId, SymbolId> = FxHashMap::default();
        for id in ids {
            by_file.insert(id.file, id);
        }
        let mut out: Vec<SymbolId> = by_file.into_values().collect();
        out.sort();
        out
    }
}

fn params(
    node: &SyntaxNode,
    skip_first: bool,
    kind: LocalKind,
    out: &mut Vec<(SyntaxNode, LocalKind)>,
) {
    let mut first = skip_first;
    for c in node.children() {
        let name = match c.kind() {
            NAME => Some(c.clone()),
            TYPED_PARAM | OP_ANNOTATED_PARAM => first_child_of_kind(&c, NAME),
            WILDCARD => None,
            _ => continue,
        };
        if first {
            first = false;
            continue;
        }
        if let Some(n) = name {
            out.push((n, kind));
        }
    }
}

fn step_name(step: &SyntaxNode) -> Option<SyntaxNode> {
    let p = first_child_of_kind(step, MAYBE_WILDCARD_OP_ANNOTATED_PARAM)?;
    first_child_of_kind(&p, NAME).or_else(|| {
        first_child_of_kind(&p, OP_ANNOTATED_PARAM).and_then(|o| first_child_of_kind(&o, NAME))
    })
}

/// For `(forall x y:S . body)`, the binder expressions and the dot.
fn quantifier_parts(app: &SyntaxNode) -> Option<(Vec<SyntaxNode>, SyntaxNode)> {
    let mut nodes = app.children();
    let head = nodes.next()?;
    if head.kind() != IDENT_EXPR {
        return None;
    }
    let head_text = first_child_of_kind(&head, NAME_REF).and_then(|n| ident_text(&n))?;
    if !QUANTIFIERS.contains(&head_text.as_str()) {
        return None;
    }
    let mut binders = Vec::new();
    for n in nodes {
        if n.kind() != IDENT_EXPR {
            // `?x:S` binders are term variables, not identifiers.
            if n.kind() == TERM_VAR_EXPR {
                continue;
            }
            return None;
        }
        let t = first_child_of_kind(&n, NAME_REF).and_then(|r| ident_text(&r))?;
        if t == "." {
            return Some((binders, n));
        }
        binders.push(n);
    }
    None
}

fn name_after_for(anc: &SyntaxNode, name: &SyntaxNode) -> bool {
    anc.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == FOR_KW)
        .is_some_and(|f| f.text_range().end() <= name.text_range().start())
        || {
            // Without `for`, the theorem name follows the phrase.
            let names: Vec<SyntaxNode> = anc.children().filter(|c| c.kind() == NAME).collect();
            let has_for = anc
                .children_with_tokens()
                .any(|e| e.as_token().is_some_and(|t| t.kind() == FOR_KW));
            !has_for
                && names.len() > 1
                && names.last() == Some(name)
                && anc.kind() == PICK_WITNESS_DED
        }
}

pub fn is_pattern_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        IDENT_PAT
            | ANNOTATED_IDENT_PAT
            | VAR_PAT
            | NAMED_PAT
            | LIST_OF_PAT
            | SPLIT_PAT
            | LIST_PAT
            | COMPOUND_PAT
            | WHERE_PAT
            | SOME_THING_PAT
            | OR_PAT
    )
}

/// A name written in a pattern.
pub fn is_pattern_name(name: &SyntaxNode) -> bool {
    let Some(p) = name.parent() else { return false };
    match p.kind() {
        IDENT_PAT | NAMED_PAT => true,
        TYPED_PARAM => p
            .parent()
            .is_some_and(|g| matches!(g.kind(), IDENT_PAT | ANNOTATED_IDENT_PAT)),
        _ => false,
    }
}

/// The constructor in a compound pattern such as `(S m)`.
pub fn is_compound_head(name: &SyntaxNode) -> bool {
    let Some(pat) = name.parent().filter(|p| p.kind() == IDENT_PAT) else {
        return false;
    };
    let Some(compound) = pat.parent().filter(|p| p.kind() == COMPOUND_PAT) else {
        return false;
    };
    compound.children().next().as_ref() == Some(&pat)
}
