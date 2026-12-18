//! Documents of the project that are not Athena code but name Athena definitions. Both are
//! optional and configured per project (no default path):
//!
//! - a list of assumptions, where each assumption is a backticked qualified name (or the first
//!   word of an indented code line) under a `## ` section whose heading mentions assumptions,
//!   labelled by the nearest `**A<n>` before it;
//! - a contract, markdown tables whose header names the forms (MOSH, Maude, Athena, Elixir) and
//!   whose cells hold backticked names.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use rustc_hash::FxHashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Form {
    Mosh,
    Maude,
    Athena,
    Elixir,
}

impl Form {
    pub fn name(self) -> &'static str {
        match self {
            Form::Mosh => "MOSH",
            Form::Maude => "Maude",
            Form::Athena => "Athena",
            Form::Elixir => "Elixir",
        }
    }
}

/// A file and a zero based line.
type Place = (PathBuf, u32);

#[derive(Debug, Clone)]
pub struct ContractRow {
    /// Zero based line in the contract file.
    pub line: u32,
    pub cells: Vec<(Form, Vec<String>)>,
}

#[derive(Debug, Clone)]
pub struct Counterpart {
    pub form: Form,
    pub name: String,
    /// The file and zero based line where the name is declared, when found.
    pub location: Option<(PathBuf, u32)>,
}

#[derive(Debug, Default)]
pub struct Project {
    pub root: Option<PathBuf>,
    pub assumptions_file: Option<PathBuf>,
    /// Qualified name of an assert to its label (`A1`, ...).
    pub assumptions: FxHashMap<String, String>,
    pub contract_file: Option<PathBuf>,
    pub contract: Vec<ContractRow>,
    /// Searches already made: (form, name and hint) to the file and line found.
    found: Mutex<FxHashMap<(Form, String), Option<Place>>>,
    files: Mutex<Option<Vec<PathBuf>>>,
    /// Folder names the search for counterparts skips, besides the usual build folders.
    skip: Vec<String>,
}

impl Project {
    /// Reads the documents given, relative to `root`. A document not given, or missing, leaves
    /// its part empty, which turns its features off. `skip` names folders the search for
    /// counterparts does not enter.
    pub fn load(
        root: &Path,
        assumptions: Option<&str>,
        contract: Option<&str>,
        skip: &[String],
    ) -> Project {
        let mut p = Project {
            root: Some(root.to_path_buf()),
            skip: skip.to_vec(),
            ..Project::default()
        };
        if let Some(a) = assumptions
            .filter(|s| !s.trim().is_empty())
            .map(|s| root.join(s))
        {
            if let Ok(text) = std::fs::read_to_string(&a) {
                p.assumptions = parse_assumptions(&text);
                p.assumptions_file = Some(a);
            }
        }
        if let Some(c) = contract
            .filter(|s| !s.trim().is_empty())
            .map(|s| root.join(s))
        {
            if let Ok(text) = std::fs::read_to_string(&c) {
                p.contract = parse_contract(&text);
                p.contract_file = Some(c);
            }
        }
        p
    }

    /// The counterparts of the Athena definition `qualified`, with the contract row they come
    /// from. `hint` is the stem of the Athena file that defines it: when several files declare
    /// the same name, the one with that stem (`pid.ath`, `pid.mosh`, `pid.maude`) wins.
    pub fn counterparts(&self, qualified: &str, hint: &str) -> Option<(u32, Vec<Counterpart>)> {
        for row in &self.contract {
            let Some((_, athena)) = row.cells.iter().find(|(f, _)| *f == Form::Athena) else {
                continue;
            };
            let Some(k) = athena.iter().position(|t| head_name(t) == qualified) else {
                continue;
            };
            let mut out = Vec::new();
            let maude_names: Vec<String> = row
                .cells
                .iter()
                .find(|(f, _)| *f == Form::Maude)
                .map(|(_, ts)| pick(ts, athena.len(), k))
                .unwrap_or_default();
            for (form, tokens) in &row.cells {
                if *form == Form::Athena {
                    continue;
                }
                for t in pick(tokens, athena.len(), k) {
                    let location = match form {
                        Form::Mosh => {
                            // A MOSH operator is declared like the Maude one; a lemma by its name.
                            let mut cands = vec![head_name(&t).to_string()];
                            cands.extend(maude_names.iter().cloned());
                            cands.iter().find_map(|n| self.locate(Form::Mosh, n, hint))
                        }
                        _ => self.locate(*form, &t, hint),
                    };
                    out.push(Counterpart {
                        form: *form,
                        name: t,
                        location,
                    });
                }
            }
            return Some((row.line, out));
        }
        None
    }

    fn source_files(&self) -> Vec<PathBuf> {
        let mut guard = match self.files.lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        if let Some(f) = guard.as_ref() {
            return f.clone();
        }
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            walk(root, &mut out, 0, &self.skip);
        }
        *guard = Some(out.clone());
        out
    }

    fn locate(&self, form: Form, name: &str, hint: &str) -> Option<(PathBuf, u32)> {
        let key = (form, format!("{name}\u{0}{hint}"));
        if let Some(v) = self.found.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return v;
        }
        let v = self.search(form, name, hint);
        if let Ok(mut m) = self.found.lock() {
            m.insert(key, v.clone());
        }
        v
    }

    fn search(&self, form: Form, name: &str, hint: &str) -> Option<(PathBuf, u32)> {
        let ext = match form {
            Form::Mosh => "mosh",
            Form::Maude => "maude",
            Form::Elixir => "ex",
            Form::Athena => return None,
        };
        let mut files: Vec<PathBuf> = self
            .source_files()
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == ext))
            .collect();
        // Stems compare without `-` and `_` (`vector_clock.ath`, `vector-clock.maude`).
        let norm = |s: &str| s.replace(['-', '_'], "");
        let hint = norm(hint);
        files.sort_by_key(|p| {
            let stem = p
                .file_stem()
                .map(|s| norm(&s.to_string_lossy()))
                .unwrap_or_default();
            (stem != hint, p.clone())
        });
        match form {
            Form::Elixir => {
                // `VectorClock.tick/2`: the module `...VectorClock`, then `def tick`.
                let name = name.split('/').next().unwrap_or(name);
                let (module, fun) = match name.rfind('.') {
                    Some(i) => (&name[..i], Some(&name[i + 1..])),
                    None => (name, None),
                };
                for f in files {
                    let Ok(text) = std::fs::read_to_string(&f) else {
                        continue;
                    };
                    let Some(mline) = text.lines().position(|l| {
                        l.trim_start()
                            .strip_prefix("defmodule ")
                            .and_then(|r| r.split_whitespace().next())
                            .is_some_and(|m| m == module || m.ends_with(&format!(".{module}")))
                    }) else {
                        continue;
                    };
                    let Some(fun) = fun else {
                        return Some((f, mline as u32));
                    };
                    let def = text.lines().enumerate().skip(mline).find(|(_, l)| {
                        let l = l.trim_start();
                        ["def ", "defp ", "defmacro "].iter().any(|kw| {
                            l.strip_prefix(kw).is_some_and(|r| {
                                r.starts_with(fun)
                                    && r[fun.len()..]
                                        .chars()
                                        .next()
                                        .is_none_or(|c| c == '(' || c == ',' || c.is_whitespace())
                            })
                        })
                    });
                    return Some((f, def.map(|(i, _)| i as u32).unwrap_or(mline as u32)));
                }
                None
            }
            _ => {
                // `op name : ...`, `ops a name b : ...`, `lemma name : ...`, `sort name .`
                let name = head_name(name);
                for f in files {
                    let Ok(text) = std::fs::read_to_string(&f) else {
                        continue;
                    };
                    for (i, l) in text.lines().enumerate() {
                        let words: Vec<&str> = l.split_whitespace().collect();
                        let Some(kw) = words.first() else { continue };
                        let declared: &[&str] = match *kw {
                            "op" | "ops" | "lemma" | "sort" | "sorts" | "eq" => {
                                let end = words
                                    .iter()
                                    .position(|w| *w == ":" || *w == ".")
                                    .unwrap_or(words.len());
                                if *kw == "eq" {
                                    continue;
                                }
                                &words[1..end]
                            }
                            "fmod" | "mod" | "module" | "theory" | "fth" | "th" => {
                                &words[1..words.len().min(2)]
                            }
                            _ => continue,
                        };
                        if declared.contains(&name) {
                            return Some((f, i as u32));
                        }
                    }
                }
                None
            }
        }
    }
}

/// Folders that hold build output or dependencies, never searched.
const BUILD_DIRS: &[&str] = &[".git", "_build", "deps", "node_modules", "target"];

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize, skip: &[String]) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !BUILD_DIRS.contains(&name.as_str()) && !skip.contains(&name) {
                walk(&p, out, depth + 1, skip);
            }
        } else if name.ends_with(".mosh") || name.ends_with(".maude") || name.ends_with(".ex") {
            out.push(p);
        }
    }
}

/// When two cells list the same number of names, the k-th corresponds to the k-th.
fn pick(tokens: &[String], athena_len: usize, k: usize) -> Vec<String> {
    if tokens.len() == athena_len {
        tokens.get(k).cloned().into_iter().collect()
    } else {
        tokens.to_vec()
    }
}

/// The name in a cell token: `(DOT.dot p n)` gives `DOT.dot`, `tick(v, p)` gives `tick`.
pub fn head_name(token: &str) -> &str {
    let t = token.trim().trim_start_matches('(');
    let t = t.split_whitespace().next().unwrap_or(t);
    let t = match t.find('(') {
        Some(i) if i > 0 => &t[..i],
        _ => t,
    };
    t.trim_end_matches(')')
}

fn backticked(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(a) = rest.find('`') {
        let after = &rest[a + 1..];
        let Some(b) = after.find('`') else { break };
        out.push(after[..b].to_string());
        rest = &after[b + 1..];
    }
    out
}

pub fn parse_assumptions(text: &str) -> FxHashMap<String, String> {
    let mut out = FxHashMap::default();
    let mut in_section = false;
    let mut label = String::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            let h = h.to_lowercase();
            in_section = h.contains("assumption") && !h.contains("not assumption");
            label = line[3..].trim().to_string();
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(i) = line.find("**A") {
            let digits: String = line[i + 3..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                label = format!("A{digits}");
            }
        }
        let mut tokens = backticked(line);
        // An indented code line names an axiom by its first word (`    Cfg.cg-assoc  (...)`).
        if line.starts_with("    ") {
            if let Some(w) = line.split_whitespace().next() {
                tokens.push(w.to_string());
            }
        }
        for t in tokens {
            if !t.is_empty() && !t.contains(char::is_whitespace) {
                out.entry(t).or_insert_with(|| label.clone());
            }
        }
    }
    out
}

fn split_cells(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = line.trim().trim_start_matches('|').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        cells.push(cur);
    }
    cells
}

pub fn parse_contract(text: &str) -> Vec<ContractRow> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < lines.len() {
        let is_table = lines[i].trim_start().starts_with('|')
            && lines[i + 1].trim_start().starts_with("| ---");
        if !is_table {
            i += 1;
            continue;
        }
        let forms: Vec<Option<Form>> = split_cells(lines[i])
            .iter()
            .map(|h| {
                let h = h.to_lowercase();
                if h.contains("athena") {
                    Some(Form::Athena)
                } else if h.contains("maude") {
                    Some(Form::Maude)
                } else if h.contains("elixir") {
                    Some(Form::Elixir)
                } else if h.contains("mosh") {
                    Some(Form::Mosh)
                } else {
                    None
                }
            })
            .collect();
        i += 2;
        let useful = forms.contains(&Some(Form::Athena)) && forms.iter().flatten().count() > 1;
        while i < lines.len() && lines[i].trim_start().starts_with('|') {
            if useful {
                let cells = split_cells(lines[i]);
                let row: Vec<(Form, Vec<String>)> = cells
                    .iter()
                    .zip(&forms)
                    .filter_map(|(c, f)| f.map(|f| (f, backticked(c))))
                    .collect();
                out.push(ContractRow {
                    line: i as u32,
                    cells: row,
                });
            }
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assumptions_and_contract() {
        let a = "# T\n## Assumptions that are not definitions\n**A1. Ext.** `Set.set-identity`:\n| `Set.in-def` | x |\n**A3. M.**\n    Cfg.cg-comm   (s1 cg s2) = (s2 cg s1)\n## Definitions (not assumptions)\n`PID.lt-def`\n";
        let m = parse_assumptions(a);
        assert_eq!(m.get("Set.set-identity").map(String::as_str), Some("A1"));
        assert_eq!(m.get("Set.in-def").map(String::as_str), Some("A1"));
        assert!(!m.contains_key("PID.lt-def"));
        assert_eq!(m.get("Cfg.cg-comm").map(String::as_str), Some("A3"));

        let c = "| MOSH | Maude | Athena | Elixir |\n| --- | --- | --- | --- |\n| `p < q` on `Pid` | `_<_` | `PID.<` | `Pid.lt?/2` |\n| `\\|H\\|` | `\\|_\\|` | `Set.card` | `MapSet.size/1` |\n\n| MOSH lemma | Athena theorem |\n| --- | --- |\n| `a`, `b` | `M.a`, `M.b` |\n";
        let rows = parse_contract(c);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].cells[1].1, vec!["|_|".to_string()]);
        let p = Project {
            contract: rows,
            ..Project::default()
        };
        let (_, cs) = p.counterparts("M.b", "").unwrap();
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].name, "b");
        assert_eq!(head_name("(DOT.dot p n)"), "DOT.dot");
        assert_eq!(head_name("tick(v, p)"), "tick");
    }
}
