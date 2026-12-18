//! Small helpers over the untyped syntax tree.

use syntax::{SyntaxKind, SyntaxKind::*, SyntaxNode, SyntaxToken, TextRange};

/// The identifier text of a `NAME` or `NAME_REF` node.
pub fn ident_text(node: &SyntaxNode) -> Option<String> {
    ident_token(node).map(|t| t.text().to_string())
}

pub fn ident_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == IDENT)
}

/// The last segment of a qualified name: `N.Less.irreflexive` gives `irreflexive`, `N.+` gives
/// `+`. A name that starts or ends with a dot is not split.
pub fn last_segment(name: &str) -> &str {
    match split_qualifier(name) {
        Some((_, last)) => last,
        None => name,
    }
}

/// Splits `A.B.c` into `("A.B", "c")`.
pub fn split_qualifier(name: &str) -> Option<(&str, &str)> {
    let i = name.rfind('.')?;
    if i == 0 || i + 1 == name.len() {
        return None;
    }
    // `..` or `...` are names of their own.
    if name[..i].ends_with('.') {
        return None;
    }
    Some((&name[..i], &name[i + 1..]))
}

pub fn qualify(module: Option<&str>, name: &str) -> String {
    match module {
        Some(m) if !m.is_empty() => format!("{m}.{name}"),
        _ => name.to_string(),
    }
}

/// Numbers are lexed as identifiers.
pub fn is_number(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    !s.is_empty()
        && s.chars().all(|c| c.is_ascii_digit() || c == '.')
        && s.chars().next().is_some_and(|c| c.is_ascii_digit())
}

pub fn child_nodes(node: &SyntaxNode) -> Vec<SyntaxNode> {
    node.children().collect()
}

pub fn first_child_of_kind(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxNode> {
    node.children().find(|c| c.kind() == kind)
}

pub fn has_token(node: &SyntaxNode, kind: SyntaxKind) -> bool {
    node.children_with_tokens()
        .any(|e| e.as_token().is_some_and(|t| t.kind() == kind))
}

pub fn is_module_node(kind: SyntaxKind) -> bool {
    matches!(kind, MODULE_DIR | EXTEND_MODULE_DIR)
}

/// The name a module node declares or extends, as written.
pub fn module_node_name(node: &SyntaxNode) -> Option<String> {
    match node.kind() {
        MODULE_DIR => first_child_of_kind(node, NAME).and_then(|n| ident_text(&n)),
        EXTEND_MODULE_DIR => first_child_of_kind(node, NAME_REF).and_then(|n| ident_text(&n)),
        _ => None,
    }
}

/// The qualified name of the module that contains `node`, if any.
pub fn module_path(node: &SyntaxNode) -> Option<String> {
    let mut names: Vec<String> = node
        .ancestors()
        .skip(1)
        .filter(|a| is_module_node(a.kind()))
        .filter_map(|a| module_node_name(&a))
        .collect();
    if names.is_empty() {
        return None;
    }
    names.reverse();
    Some(names.join("."))
}

/// All prefixes under which a name used inside module `path` is looked up, innermost first:
/// `A.B` gives `["A.B", "A", ""]`.
pub fn module_prefixes(path: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = path {
        let mut cur = p.to_string();
        loop {
            out.push(cur.clone());
            match cur.rfind('.') {
                Some(i) if i > 0 => cur.truncate(i),
                _ => break,
            }
        }
    }
    out.push(String::new());
    out
}

/// Whether a node kind is a deduction.
pub fn is_ded(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        CONCLUDE_DED
            | METHOD_CALL_DED
            | BANG_METHOD_CALL_DED
            | ASSUME_DED
            | NAMED_ASSUME_DED
            | PROOF_BY_CONTRA_DED
            | GENERALIZE_OVER_DED
            | PICK_ANY_DED
            | WITH_WITNESS_DED
            | PICK_WITNESS_DED
            | PICK_WITNESSES_DED
            | INDUCT_DED
            | CASES_DED
            | INFIX_CHECK_DED
            | PREFIX_CHECK_DED
            | INFIX_MATCH_DED
            | PREFIX_MATCH_DED
            | PREFIX_LET_DED
            | INFIX_LET_DED
            | PREFIX_LET_REC_DED
            | INFIX_LET_REC_DED
            | INFIX_TRY_DED
            | PREFIX_TRY_DED
            | BY_DED
            | INFER_BLOCK_DED
            | PREFIX_NAMED_ASSUME_DED
            | PREFIX_SINGLE_ASSUME_DED
            | PREFIX_ASSUME_LET_DED
            | SEQ_DED
    )
}

/// Collapses whitespace runs and cuts the text to `max_lines` lines.
pub fn snippet(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = lines
        .iter()
        .take(max_lines)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    if lines.len() > max_lines {
        out.push_str("\n  ...");
    }
    dedent(&out)
}

/// Removes the indentation common to all lines but the first (the first line starts at the
/// node, after the indentation of its line).
pub fn dedent(text: &str) -> String {
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return String::new();
    };
    let rest: Vec<&str> = lines.collect();
    let indent = rest
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut out = first.to_string();
    for l in rest {
        out.push('\n');
        if l.len() >= indent {
            out.push_str(&l[indent..]);
        } else {
            out.push_str(l.trim_start());
        }
    }
    out
}

/// Text of a node on one line, whitespace runs collapsed, cut at `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > max {
        let cut: String = collapsed.chars().take(max).collect();
        format!("{cut} ...")
    } else {
        collapsed
    }
}

/// The comment lines written right above a statement (no blank line in between), with the
/// comment markers removed.
pub fn doc_comment(stmt: &SyntaxNode) -> Option<String> {
    let mut lines = Vec::new();
    let mut el = stmt.prev_sibling_or_token();
    // Leading trivia may also sit inside the node, before its first token.
    while let Some(e) = el {
        match e.as_token() {
            Some(t) if t.kind() == WHITESPACE => {
                if t.text().matches('\n').count() > 1 {
                    break;
                }
            }
            Some(t) if t.kind() == COMMENT => {
                // A comment at the end of a line of code belongs to that code.
                let starts_line = match t.prev_token() {
                    None => true,
                    Some(p) => p.kind() == WHITESPACE && p.text().contains('\n'),
                };
                if !starts_line {
                    break;
                }
                lines.push(t.text().to_string());
            }
            _ => break,
        }
        el = e.prev_sibling_or_token();
    }
    if lines.is_empty() {
        return None;
    }
    lines.reverse();
    let cleaned: Vec<String> = lines
        .iter()
        .map(|l| {
            let s = l.trim_start_matches('#');
            let s = s.strip_prefix(' ').unwrap_or(s);
            s.trim_end().to_string()
        })
        // Ruler lines such as `# ------` or `#####` carry no text.
        .filter(|l| l.is_empty() || !l.chars().all(|c| "-=#* ".contains(c)))
        .collect();
    let text = cleaned.join("\n").trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// The ancestor of `node` (or `node` itself) that is a statement: a child of the source file or
/// of a module.
pub fn enclosing_statement(node: &SyntaxNode) -> Option<SyntaxNode> {
    node.ancestors().find(|a| {
        a.parent()
            .is_some_and(|p| p.kind() == SOURCE_FILE || is_module_node(p.kind()))
            && !matches!(a.kind(), NAME | NAME_REF)
    })
}

/// The node with exactly this range, climbing from the deepest element that covers it.
pub fn node_with_range(root: &SyntaxNode, range: TextRange) -> Option<SyntaxNode> {
    let el = root.covering_element(range);
    let start = match el {
        syntax::NodeOrToken::Node(n) => n,
        syntax::NodeOrToken::Token(t) => t.parent()?,
    };
    start.ancestors().find(|a| a.text_range() == range)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualified_names() {
        assert_eq!(last_segment("N.Less.irreflexive"), "irreflexive");
        assert_eq!(last_segment("N.+"), "+");
        assert_eq!(last_segment("."), ".");
        assert_eq!(last_segment("..."), "...");
        assert_eq!(last_segment("chain->"), "chain->");
        assert_eq!(split_qualifier("Set.in"), Some(("Set", "in")));
        assert!(is_number("100"));
        assert!(is_number("-3"));
        assert!(!is_number("-"));
        assert!(!is_number("x1"));
        assert_eq!(module_prefixes(Some("A.B")), vec!["A.B", "A", ""]);
    }
}
