//! The proof context at a position, read from the text: the goals of the enclosing `conclude`,
//! `by-induction` and `datatype-cases`, the current case, and the hypotheses, variables and named
//! steps in scope. Nothing is evaluated, so the goals of `chain` steps are not shown.

use syntax::{SyntaxKind::*, SyntaxNode, TextRange, TextSize};

use crate::{
    deps::proved_name,
    resolve::{Def, Resolver},
    syntax_util::*,
    world::{FileId, World},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Goal,
    Case,
    Hypothesis,
    Variable,
    Binding,
    Step,
}

impl EntryKind {
    pub fn name(self) -> &'static str {
        match self {
            EntryKind::Goal => "goal",
            EntryKind::Case => "case",
            EntryKind::Hypothesis => "hypothesis",
            EntryKind::Variable => "variable",
            EntryKind::Binding => "binding",
            EntryKind::Step => "step",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub kind: EntryKind,
    /// The name, when the construct gives one (`h` of `assume h := ...`).
    pub name: Option<String>,
    /// How it is introduced: `assume`, `pick-any`, `by-induction`, ...
    pub via: &'static str,
    pub text: String,
    pub file: FileId,
    pub range: TextRange,
}

/// The entries, outermost first.
pub fn proof_context(world: &World, file: FileId, offset: TextSize) -> Vec<Entry> {
    let Some(data) = world.file(file) else {
        return Vec::new();
    };
    let root = data.root();
    let tok = root
        .token_at_offset(offset)
        .left_biased()
        .or_else(|| root.token_at_offset(offset).right_biased());
    let Some(tok) = tok else { return Vec::new() };
    let Some(start) = tok.parent() else {
        return Vec::new();
    };
    let r = Resolver::new(world, data);
    let mut out: Vec<Entry> = Vec::new();
    let entry = |kind, name: Option<String>, via, node: &SyntaxNode, text: String| Entry {
        kind,
        name,
        via,
        text,
        file,
        range: node.text_range(),
    };
    let show = |n: &SyntaxNode| snippet(&n.text().to_string(), 8);

    let mut child = start.clone();
    for anc in start.ancestors().skip(1) {
        let nodes = child_nodes(&anc);
        let is_last = nodes.last() == Some(&child);
        let mut here: Vec<Entry> = Vec::new();
        match anc.kind() {
            CONCLUDE_DED => {
                let name = first_child_of_kind(&anc, NAME).and_then(|n| ident_text(&n));
                if let Some(goal) = anc.children().find(|c| c.kind() != NAME) {
                    if goal != child {
                        let text = goal_text(&r, &goal);
                        here.push(entry(EntryKind::Goal, name, "conclude", &goal, text));
                    }
                }
            }
            INDUCT_DED | CASES_DED => {
                if let Some(goal) = nodes.first() {
                    if goal != &child {
                        let via = if anc.kind() == INDUCT_DED {
                            "by-induction"
                        } else {
                            "datatype-cases"
                        };
                        let name = proved_name(&anc).and_then(|n| ident_text(&n));
                        let text = goal_text(&r, goal);
                        here.push(entry(EntryKind::Goal, name, via, goal, text));
                        if child.kind() == RESTRICTED_MATCH_DED {
                            if let Some(pat) = child.children().next() {
                                here.push(entry(EntryKind::Case, None, via, &pat, show(&pat)));
                            }
                        }
                    }
                }
            }
            PICK_ANY_DED if is_last => {
                for p in anc
                    .children()
                    .filter(|c| matches!(c.kind(), NAME | TYPED_PARAM))
                {
                    let name = ident_text(&p)
                        .or_else(|| first_child_of_kind(&p, NAME).and_then(|n| ident_text(&n)));
                    here.push(entry(EntryKind::Variable, name, "pick-any", &p, show(&p)));
                }
            }
            PICK_WITNESS_DED | PICK_WITNESSES_DED if is_last => {
                let phrase = anc.children().find(|c| c.kind() != NAME);
                for n in anc.children().filter(|c| c.kind() == NAME) {
                    let text = match &phrase {
                        Some(p) if n.text_range().start() < p.text_range().start() => {
                            format!(
                                "{}    # witness for {}",
                                n.text(),
                                one_line(&p.text().to_string(), 80)
                            )
                        }
                        Some(p) => format!(
                            "{}    # instance of {}",
                            n.text(),
                            one_line(&p.text().to_string(), 80)
                        ),
                        None => n.text().to_string(),
                    };
                    here.push(entry(
                        EntryKind::Variable,
                        ident_text(&n),
                        "pick-witness",
                        &n,
                        text,
                    ));
                }
            }
            WITH_WITNESS_DED | GENERALIZE_OVER_DED if is_last => {
                if let Some(v) = nodes.first() {
                    let via = if anc.kind() == WITH_WITNESS_DED {
                        "with-witness"
                    } else {
                        "generalize-over"
                    };
                    here.push(entry(EntryKind::Variable, None, via, v, show(v)));
                }
            }
            NAMED_ASSUME_DED => {
                for part in nodes.iter().take_while(|p| *p != &child) {
                    if part.kind() == ASSUME_PART {
                        let name = first_child_of_kind(part, NAME).and_then(|n| ident_text(&n));
                        if let Some(v) = part.children().filter(|c| c.kind() != NAME).last() {
                            here.push(entry(EntryKind::Hypothesis, name, "assume", &v, show(&v)));
                        }
                    }
                }
            }
            ASSUME_DED | PREFIX_SINGLE_ASSUME_DED | PREFIX_NAMED_ASSUME_DED if is_last => {
                let name = first_child_of_kind(&anc, NAME).and_then(|n| ident_text(&n));
                if let Some(p) = anc.children().find(|c| c.kind() != NAME) {
                    here.push(entry(EntryKind::Hypothesis, name, "assume", &p, show(&p)));
                }
            }
            PROOF_BY_CONTRA_DED if is_last => {
                if let Some(p) = nodes.first() {
                    here.push(entry(
                        EntryKind::Hypothesis,
                        None,
                        "suppose-absurd",
                        p,
                        show(p),
                    ));
                }
            }
            INFIX_LET_DED | LET_EXPR | PREFIX_LET_EXPR | PREFIX_LET_DED => {
                for part in nodes.iter().take_while(|p| *p != &child) {
                    if matches!(part.kind(), LET_PART | PREFIX_BINDING) {
                        let pat = part.children().next();
                        let name = pat.as_ref().map(|p| one_line(&p.text().to_string(), 60));
                        if let Some(v) = part.children().nth(1) {
                            if name.as_deref() != Some("_") {
                                here.push(entry(EntryKind::Binding, name, "let", &v, show(&v)));
                            }
                        }
                    }
                }
            }
            INFER_BLOCK_DED => {
                for step in nodes.iter().take_while(|p| *p != &child) {
                    let Some(p) = first_child_of_kind(step, MAYBE_WILDCARD_OP_ANNOTATED_PARAM)
                    else {
                        continue;
                    };
                    let Some(n) = first_child_of_kind(&p, NAME) else {
                        continue;
                    };
                    if let Some(body) = step.children().last() {
                        here.push(entry(
                            EntryKind::Step,
                            ident_text(&n),
                            "step",
                            &body,
                            show(&body),
                        ));
                    }
                }
            }
            MATCH_ARM | MATCH_DED_ARM | MATCH_CLAUSE | MATCH_DED_CLAUSE => {
                if let Some(pat) = nodes.first() {
                    if pat != &child {
                        here.push(entry(EntryKind::Case, None, "match", pat, show(pat)));
                    }
                }
            }
            _ => {}
        }
        // Collected innermost first; the result is outermost first.
        here.reverse();
        out.extend(here);
        if anc.kind() == SOURCE_FILE {
            break;
        }
        child = anc;
    }
    out.reverse();
    out
}

/// The text of a goal. A name that refers to a defined sentence shows the sentence.
fn goal_text(r: &Resolver, goal: &SyntaxNode) -> String {
    if goal.kind() == IDENT_EXPR {
        if let Some(n) = first_child_of_kind(goal, NAME_REF) {
            for d in r.resolve_name_ref(&n) {
                if let Def::Global(id) = d {
                    let Some(f) = r.world.file(id.file) else {
                        continue;
                    };
                    let s = f.symbol(id.index);
                    let root = f.root();
                    if let Some(def) = node_with_range(&root, s.range) {
                        if let Some(body) = def.children().last() {
                            if body.kind() != NAME {
                                return format!(
                                    "{} := {}",
                                    s.qualified,
                                    snippet(&body.text().to_string(), 12)
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    snippet(&goal.text().to_string(), 12)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Config;
    use std::sync::Arc;

    #[test]
    fn collects_goal_hypotheses_and_variables() {
        let text = "define T := (forall m . m = m)\nconclude T\n  pick-any m:N\n    assume h := (m = m)\n      let {a := h}\n        (!claim a)\n";
        let dir = std::env::temp_dir().join(format!("athena-ctx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.ath");
        std::fs::write(&path, text).unwrap();
        let mut w = World::new(Config::default());
        w.set_files(vec![(path.clone(), Arc::from(text), true)]);
        let id = w.file_id(&path).unwrap();
        let off = TextSize::from(text.find("(!claim a)").unwrap() as u32 + 3);
        let es = proof_context(&w, id, off);
        let kinds: Vec<(EntryKind, Option<String>)> =
            es.iter().map(|e| (e.kind, e.name.clone())).collect();
        assert_eq!(
            kinds,
            vec![
                (EntryKind::Goal, None),
                (EntryKind::Variable, Some("m".into())),
                (EntryKind::Hypothesis, Some("h".into())),
                (EntryKind::Binding, Some("a".into())),
            ]
        );
        assert!(
            es[0].text.contains("T := (forall m . m = m)"),
            "{}",
            es[0].text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
