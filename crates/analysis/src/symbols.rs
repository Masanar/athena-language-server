//! The definitions of a file that are visible to other files: modules, sorts, constructors,
//! selectors, function symbols, and the names given by `define`, `assert`, `conclude`,
//! `primitive-method` and `overload`. Also the `load` and `open` directives of the file.

use syntax::{SyntaxKind::*, SyntaxNode, TextRange};

use crate::syntax_util::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Module,
    /// An `extend-module` block. It is listed in the outline but is not a definition.
    ModuleExtension,
    Domain,
    Datatype,
    Structure,
    SortAlias,
    Constructor,
    Selector,
    Function,
    Constant,
    Procedure,
    Method,
    Value,
    Axiom,
    Theorem,
    Overload,
}

impl SymbolKind {
    pub fn describe(self) -> &'static str {
        match self {
            SymbolKind::Module => "module",
            SymbolKind::ModuleExtension => "module extension",
            SymbolKind::Domain => "domain",
            SymbolKind::Datatype => "datatype",
            SymbolKind::Structure => "structure",
            SymbolKind::SortAlias => "sort alias",
            SymbolKind::Constructor => "constructor",
            SymbolKind::Selector => "selector",
            SymbolKind::Function => "function symbol",
            SymbolKind::Constant => "constant symbol",
            SymbolKind::Procedure => "procedure",
            SymbolKind::Method => "method",
            SymbolKind::Value => "definition",
            SymbolKind::Axiom => "axiom",
            SymbolKind::Theorem => "theorem",
            SymbolKind::Overload => "overload",
        }
    }

    /// Symbols that a pattern can match on, so a pattern name that resolves to one of them is a
    /// reference and not a new variable.
    pub fn is_term_symbol(self) -> bool {
        matches!(
            self,
            SymbolKind::Constructor | SymbolKind::Constant | SymbolKind::Function
        )
    }

    pub fn is_sort(self) -> bool {
        matches!(
            self,
            SymbolKind::Domain
                | SymbolKind::Datatype
                | SymbolKind::Structure
                | SymbolKind::SortAlias
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// The name as written at the definition.
    pub name: String,
    /// The name prefixed with the enclosing modules.
    pub qualified: String,
    pub kind: SymbolKind,
    pub name_range: TextRange,
    /// The range of the definition itself (the constructor, the module, the directive).
    pub range: TextRange,
    /// The range of the statement that contains the definition.
    pub stmt_range: TextRange,
    /// Index of the enclosing module or datatype symbol, for the outline.
    pub parent: Option<usize>,
    /// A one line summary: a signature, a sort, or the start of the defining text.
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Load {
    /// The string as written, without quotes.
    pub path: String,
    /// The range of the string literal.
    pub range: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub name: String,
    /// The module in which the `open` is written.
    pub module: Option<String>,
    /// The range of the `open` directive.
    pub range: TextRange,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FileSymbols {
    pub symbols: Vec<Symbol>,
    pub loads: Vec<Load>,
    pub opens: Vec<Open>,
}

pub fn collect(root: &SyntaxNode) -> FileSymbols {
    let mut c = Collector {
        out: FileSymbols::default(),
    };
    c.stmts(root, None, None);
    c.out
}

struct Collector {
    out: FileSymbols,
}

impl Collector {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        name_node: &SyntaxNode,
        module: Option<&str>,
        kind: SymbolKind,
        range: TextRange,
        stmt: &SyntaxNode,
        parent: Option<usize>,
        detail: String,
    ) -> Option<usize> {
        let name = ident_text(name_node)?;
        self.out.symbols.push(Symbol {
            qualified: qualify(module, &name),
            name,
            kind,
            name_range: name_node.text_range(),
            range,
            stmt_range: stmt.text_range(),
            parent,
            detail,
        });
        Some(self.out.symbols.len() - 1)
    }

    fn stmts(&mut self, container: &SyntaxNode, module: Option<&str>, parent: Option<usize>) {
        for stmt in container.children() {
            if matches!(stmt.kind(), NAME | NAME_REF) {
                continue;
            }
            self.stmt(&stmt, module, parent);
        }
    }

    fn stmt(&mut self, s: &SyntaxNode, module: Option<&str>, parent: Option<usize>) {
        match s.kind() {
            MODULE_DIR | EXTEND_MODULE_DIR => {
                let kind = if s.kind() == MODULE_DIR {
                    SymbolKind::Module
                } else {
                    SymbolKind::ModuleExtension
                };
                let name_node = s.children().find(|c| matches!(c.kind(), NAME | NAME_REF));
                let Some(name_node) = name_node else { return };
                let Some(name) = ident_text(&name_node) else {
                    return;
                };
                let qualified = qualify(module, &name);
                let idx = self.push(
                    &name_node,
                    module,
                    kind,
                    s.text_range(),
                    s,
                    parent,
                    String::new(),
                );
                self.stmts(s, Some(&qualified), idx);
            }
            DOMAIN_DIR | DOMAINS_DIR => {
                for decl in s.children() {
                    let name = match decl.kind() {
                        IDENT_SORT_DECL => first_child_of_kind(&decl, NAME),
                        COMPOUND_SORT_DECL => decl
                            .children()
                            .find(|c| c.kind() == IDENT_SORT_DECL)
                            .and_then(|c| first_child_of_kind(&c, NAME)),
                        _ => None,
                    };
                    if let Some(n) = name {
                        let detail = one_line(&decl.text().to_string(), 80);
                        self.push(
                            &n,
                            module,
                            SymbolKind::Domain,
                            decl.text_range(),
                            s,
                            parent,
                            detail,
                        );
                    }
                }
            }
            DEFINE_SORT_DIR => {
                if let Some(n) = first_child_of_kind(s, NAME) {
                    let detail = s
                        .children()
                        .last()
                        .map(|b| one_line(&b.text().to_string(), 80))
                        .unwrap_or_default();
                    self.push(
                        &n,
                        module,
                        SymbolKind::SortAlias,
                        s.text_range(),
                        s,
                        parent,
                        detail,
                    );
                }
            }
            DATATYPE_STMT | DATATYPES_STMT | STRUCTURE_STMT | STRUCTURES_STMT => {
                let kind = if matches!(s.kind(), DATATYPE_STMT | DATATYPES_STMT) {
                    SymbolKind::Datatype
                } else {
                    SymbolKind::Structure
                };
                for def in s.children().filter(|c| c.kind() == STRUCTURE_DEF) {
                    self.structure_def(&def, s, module, parent, kind);
                }
            }
            INFIX_DECLARE_DIR
            | PREFIX_DECLARE_DIR
            | INFIX_CONSTANT_DECLARE
            | PREFIX_CONSTANT_DECLARE
            | CONSTANT_DECLARE_DIR => {
                let kind = if matches!(s.kind(), INFIX_DECLARE_DIR | PREFIX_DECLARE_DIR) {
                    SymbolKind::Function
                } else {
                    SymbolKind::Constant
                };
                let detail = declare_signature(s);
                for n in declared_names(s) {
                    self.push(&n, module, kind, s.text_range(), s, parent, detail.clone());
                }
            }
            INFIX_DEFINE_DIR | PREFIX_DEFINE => self.define(s, s, module, parent),
            PREFIX_DEFINE_BLOCKS => {
                for b in s.children().filter(|c| c.kind() == PREFIX_DEFINE_BLOCK) {
                    self.define(&b, s, module, parent);
                }
            }
            INFIX_ASSERT_DIR | PREFIX_ASSERT_DIR | ASSERT_CLOSED_DIR => {
                if let Some(n) = first_child_of_kind(s, NAME) {
                    let body: Vec<String> = s
                        .children()
                        .filter(|c| c.kind() != NAME)
                        .map(|c| c.text().to_string())
                        .collect();
                    let detail = one_line(&body.join(", "), 100);
                    self.push(
                        &n,
                        module,
                        SymbolKind::Axiom,
                        s.text_range(),
                        s,
                        parent,
                        detail,
                    );
                }
            }
            CONCLUDE_DED => {
                if let Some(n) = first_child_of_kind(s, NAME) {
                    let goal = s
                        .children()
                        .find(|c| c.kind() != NAME)
                        .map(|g| one_line(&g.text().to_string(), 100))
                        .unwrap_or_default();
                    self.push(
                        &n,
                        module,
                        SymbolKind::Theorem,
                        s.text_range(),
                        s,
                        parent,
                        goal,
                    );
                }
            }
            INFIX_RULE_DIR | PREFIX_RULE_DIR => {
                if let Some(n) = first_child_of_kind(s, NAME) {
                    let params = params_text(s, true);
                    self.push(
                        &n,
                        module,
                        SymbolKind::Method,
                        s.text_range(),
                        s,
                        parent,
                        params,
                    );
                }
            }
            OVERLOAD_SINGLE => self.overload(s, s, module, parent),
            OVERLOAD_MULTI => {
                for pair in s.children().filter(|c| c.kind() == PHRASE_PAIR) {
                    self.overload(&pair, s, module, parent);
                }
            }
            // `(load-file "f.ath")` at statement level loads like `load` (the library uses it).
            APPLICATION_EXPR => {
                let mut parts = s.children();
                let head = parts.next().filter(|h| h.kind() == IDENT_EXPR);
                let is_load_file = head
                    .and_then(|h| first_child_of_kind(&h, NAME_REF))
                    .and_then(|n| ident_text(&n))
                    .is_some_and(|t| t == "load-file");
                if is_load_file {
                    let string = parts
                        .next()
                        .into_iter()
                        .flat_map(|a| a.descendants_with_tokens())
                        .filter_map(|e| e.into_token())
                        .find(|t| t.kind() == STRING);
                    if let Some(t) = string {
                        self.out.loads.push(Load {
                            path: t.text().trim_matches('"').to_string(),
                            range: t.text_range(),
                        });
                    }
                }
            }
            LOAD_DIR => {
                if let Some(t) = s
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind() == STRING)
                {
                    let raw = t.text();
                    let path = raw.trim_matches('"').to_string();
                    self.out.loads.push(Load {
                        path,
                        range: t.text_range(),
                    });
                }
            }
            OPEN_DIR => {
                for n in s.children().filter(|c| c.kind() == NAME_REF) {
                    if let Some(name) = ident_text(&n) {
                        self.out.opens.push(Open {
                            name,
                            module: module.map(str::to_string),
                            range: s.text_range(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn structure_def(
        &mut self,
        def: &SyntaxNode,
        stmt: &SyntaxNode,
        module: Option<&str>,
        parent: Option<usize>,
        kind: SymbolKind,
    ) {
        let Some(name_def) = first_child_of_kind(def, STRUCTURE_NAME_DEF) else {
            return;
        };
        let Some(sort_name) = name_def.descendants().find(|d| d.kind() == NAME) else {
            return;
        };
        let detail = one_line(&name_def.text().to_string(), 80);
        let dt = self.push(
            &sort_name,
            module,
            kind,
            def.text_range(),
            stmt,
            parent,
            detail,
        );
        let sort_text = one_line(&name_def.text().to_string(), 80);
        for ctor in def.children() {
            match ctor.kind() {
                CONSTANT_CONSTRUCTOR => {
                    if let Some(n) = first_child_of_kind(&ctor, NAME) {
                        self.push(
                            &n,
                            module,
                            SymbolKind::Constructor,
                            ctor.text_range(),
                            stmt,
                            dt,
                            sort_text.clone(),
                        );
                    }
                }
                COMPOUND_CONSTRUCTOR => {
                    let Some(n) = first_child_of_kind(&ctor, NAME) else {
                        continue;
                    };
                    let detail = format!(
                        "{} -> {}",
                        one_line(&ctor.text().to_string(), 80),
                        sort_text
                    );
                    let c = self.push(
                        &n,
                        module,
                        SymbolKind::Constructor,
                        ctor.text_range(),
                        stmt,
                        dt,
                        detail,
                    );
                    for field in ctor
                        .children()
                        .filter(|f| f.kind() == MAYBE_TAGGED_FIELD_SORT)
                    {
                        if let Some(sel) = first_child_of_kind(&field, NAME) {
                            let field_sort = field
                                .children()
                                .find(|f| f.kind() != NAME)
                                .map(|f| one_line(&f.text().to_string(), 60))
                                .unwrap_or_default();
                            self.push(
                                &sel,
                                module,
                                SymbolKind::Selector,
                                field.text_range(),
                                stmt,
                                c,
                                format!("[{sort_text}] -> {field_sort}"),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn define(
        &mut self,
        def: &SyntaxNode,
        stmt: &SyntaxNode,
        module: Option<&str>,
        parent: Option<usize>,
    ) {
        let body = def.children().last();
        let body_kind = body.as_ref().map(|b| b.kind());
        let detail = body
            .as_ref()
            .map(|b| one_line(&b.text().to_string(), 100))
            .unwrap_or_default();
        for c in def.children() {
            match c.kind() {
                NAME => {
                    let kind = match body_kind {
                        Some(LAMBDA_EXPR) => SymbolKind::Procedure,
                        Some(METHOD_EXPR) => SymbolKind::Method,
                        _ => SymbolKind::Value,
                    };
                    let detail = match (&body, kind) {
                        (Some(b), SymbolKind::Procedure | SymbolKind::Method) => {
                            params_text(b, false)
                        }
                        _ => detail.clone(),
                    };
                    self.push(&c, module, kind, def.text_range(), stmt, parent, detail);
                    return;
                }
                DEFINE_PROC => {
                    let kind = if body_kind.is_some_and(is_ded) {
                        SymbolKind::Method
                    } else {
                        SymbolKind::Procedure
                    };
                    if let Some(n) = first_child_of_kind(&c, NAME) {
                        let detail = one_line(&c.text().to_string(), 100);
                        self.push(&n, module, kind, def.text_range(), stmt, parent, detail);
                    }
                    return;
                }
                LIST_PAT | DEFINE_NAMED_PATTERN => {
                    for n in c.descendants().filter(|d| d.kind() == NAME) {
                        self.push(
                            &n,
                            module,
                            SymbolKind::Value,
                            def.text_range(),
                            stmt,
                            parent,
                            detail.clone(),
                        );
                    }
                    return;
                }
                _ => {}
            }
        }
    }

    fn overload(
        &mut self,
        node: &SyntaxNode,
        stmt: &SyntaxNode,
        module: Option<&str>,
        parent: Option<usize>,
    ) {
        let mut phrases = node.children();
        let (Some(first), second) = (phrases.next(), phrases.next()) else {
            return;
        };
        if first.kind() != IDENT_EXPR {
            return;
        }
        let Some(n) = first_child_of_kind(&first, NAME_REF) else {
            return;
        };
        let detail = second
            .map(|s| format!("overloaded with {}", one_line(&s.text().to_string(), 60)))
            .unwrap_or_default();
        self.push(
            &n,
            module,
            SymbolKind::Overload,
            node.text_range(),
            stmt,
            parent,
            detail,
        );
    }
}

/// The things of a file that matter to the order in which Athena binds names, in the order it
/// reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Symbol(usize),
    Open(usize),
    Load(usize),
}

impl FileSymbols {
    pub fn items(&self) -> Vec<(syntax::TextSize, Item)> {
        let mut v: Vec<(syntax::TextSize, Item)> = Vec::new();
        v.extend(
            self.symbols
                .iter()
                .enumerate()
                .map(|(i, s)| (s.name_range.start(), Item::Symbol(i))),
        );
        v.extend(
            self.opens
                .iter()
                .enumerate()
                .map(|(i, o)| (o.range.start(), Item::Open(i))),
        );
        v.extend(
            self.loads
                .iter()
                .enumerate()
                .map(|(i, l)| (l.range.start(), Item::Load(i))),
        );
        v.sort_by_key(|(o, _)| *o);
        v
    }

    /// What the items are, without positions: equal signatures give equal timelines.
    pub fn item_signature(&self) -> Vec<(u8, &str, SymbolKind)> {
        self.items()
            .into_iter()
            .map(|(_, it)| match it {
                Item::Symbol(i) => (0, self.symbols[i].qualified.as_str(), self.symbols[i].kind),
                Item::Open(i) => (1, self.opens[i].name.as_str(), SymbolKind::Module),
                Item::Load(i) => (2, self.loads[i].path.as_str(), SymbolKind::Module),
            })
            .collect()
    }
}

/// The `NAME` nodes a `declare` introduces (not the names inside its attributes).
pub fn declared_names(s: &SyntaxNode) -> Vec<SyntaxNode> {
    let mut out = Vec::new();
    for c in s.children() {
        match c.kind() {
            NAME => out.push(c),
            PREFIX_SINGLE_SYMBOL | PREFIX_MULTI_SYMBOLS => {
                out.extend(c.children().filter(|n| n.kind() == NAME))
            }
            _ => {}
        }
    }
    out
}

/// The signature part of a `declare`: what follows the names.
fn declare_signature(s: &SyntaxNode) -> String {
    let text = s.text().to_string();
    let start = u32::from(s.text_range().start());
    let names_end = declared_names(s)
        .last()
        .map(|n| u32::from(n.text_range().end()) - start)
        .unwrap_or(0) as usize;
    let rest = &text[names_end.min(text.len())..];
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':').unwrap_or(rest);
    let rest = rest
        .trim_end()
        .strip_suffix(')')
        .filter(|_| text.starts_with('('))
        .unwrap_or(rest);
    one_line(rest, 100)
}

/// The parameter list of a lambda, method or rule, as written.
fn params_text(node: &SyntaxNode, skip_first_name: bool) -> String {
    let mut names = Vec::new();
    let mut skipped = !skip_first_name;
    for c in node.children() {
        match c.kind() {
            NAME | TYPED_PARAM | OP_ANNOTATED_PARAM | WILDCARD => {
                if !skipped {
                    skipped = true;
                    continue;
                }
                names.push(one_line(&c.text().to_string(), 40));
            }
            _ => {}
        }
    }
    format!("({})", names.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syms(text: &str) -> Vec<(String, SymbolKind)> {
        let parse = syntax::SourceFile::parse(text);
        collect(&parse.syntax_node())
            .symbols
            .into_iter()
            .map(|s| (s.qualified, s.kind))
            .collect()
    }

    #[test]
    fn collects_definitions() {
        use SymbolKind::*;
        let got = syms(
            r#"
module M {
  declare f, g: (S) [S N] -> Boolean [100]
  define [m n] := [?m:N ?n:N]
  define (double x) := (N.+ x x)
  define inj := (forall m . m = m)
  conclude inj-thm := (forall m . m = m)
    pick-any m (!reflex m)
  module Inner { assert* ax := [(f 1)] }
}
datatype (Msg C) := (msg op:N c:C) | nomsg
extend-module M { define later := 1 }
(declare (a b) Boolean)
overload + N.+
"#,
        );
        let want = vec![
            ("M", Module),
            ("M.f", Function),
            ("M.g", Function),
            ("M.m", Value),
            ("M.n", Value),
            ("M.double", Procedure),
            ("M.inj", Value),
            ("M.inj-thm", Theorem),
            ("M.Inner", Module),
            ("M.Inner.ax", Axiom),
            ("Msg", Datatype),
            ("msg", Constructor),
            ("op", Selector),
            ("c", Selector),
            ("nomsg", Constructor),
            ("M", ModuleExtension),
            ("M.later", Value),
            ("a", Constant),
            ("b", Constant),
            ("+", Overload),
        ];
        let want: Vec<(String, SymbolKind)> =
            want.into_iter().map(|(a, b)| (a.to_string(), b)).collect();
        assert_eq!(got, want);
    }
}
