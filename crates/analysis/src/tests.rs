//! Tests over small multi-file projects written to a temporary directory. `$0` marks the cursor.

use std::{path::PathBuf, sync::Arc};

use crate::{
    navigation::{find_references, goto_definition},
    world::{Config, FileId, World},
    TextSize,
};

struct Fixture {
    world: World,
    dir: PathBuf,
    cursor: Option<(FileId, TextSize)>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(files: &[(&str, &str)]) -> Fixture {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "athena-analysis-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut changes = Vec::new();
    let mut cursor = None;
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let (text, off) = match text.find("$0") {
            Some(i) => (text.replace("$0", ""), Some(i)),
            None => (text.to_string(), None),
        };
        std::fs::write(&path, &text).unwrap();
        if let Some(o) = off {
            cursor = Some((path.clone(), TextSize::from(o as u32)));
        }
        changes.push((path, Arc::from(text), true));
    }
    let mut world = World::new(Config::default());
    world.set_files(changes);
    let cursor = cursor.map(|(p, o)| (world.file_id(&p).unwrap(), o));
    Fixture { world, dir, cursor }
}

/// The text of each definition found from the cursor, as `file:text`.
fn defs(f: &Fixture) -> Vec<String> {
    let (file, off) = f.cursor.unwrap();
    let (_, targets) = goto_definition(&f.world, file, off).unwrap();
    targets
        .iter()
        .map(|t| {
            let d = f.world.file(t.file).unwrap();
            format!("{}:{}", d.file_name(), &d.text[t.focus_range])
        })
        .collect()
}

fn def_line(f: &Fixture) -> Vec<u32> {
    let (file, off) = f.cursor.unwrap();
    let (_, targets) = goto_definition(&f.world, file, off).unwrap();
    targets
        .iter()
        .map(|t| {
            let d = f.world.file(t.file).unwrap();
            d.line_index.line_col(&d.text, t.focus_range.start()).line
        })
        .collect()
}

#[test]
fn global_through_load_and_module() {
    let f = fixture(&[
        (
            "pid.ath",
            "datatype Pid := (pid N)\nmodule PID {\ndeclare <: [Pid Pid] -> Boolean\n}\n",
        ),
        (
            "use.ath",
            "load \"pid\"\ndefine x := (forall p q . p PID.$0< q)\n",
        ),
    ]);
    assert_eq!(defs(&f), vec!["pid.ath:<"]);
}

#[test]
fn opened_module_and_module_prefix() {
    let f = fixture(&[
        (
            "a.ath",
            "module A {\n  define f := 1\n  module B { define g := f }\n}\n",
        ),
        ("b.ath", "load \"a\"\nopen A\ndefine h := B.$0g\n"),
    ]);
    assert_eq!(defs(&f), vec!["a.ath:g"]);
    let f = fixture(&[(
        "a.ath",
        "module A {\n  define f := 1\n  module B { define g := $0f }\n}\n",
    )]);
    assert_eq!(defs(&f), vec!["a.ath:f"]);
}

#[test]
fn extend_module_sees_module_names() {
    let f = fixture(&[
        ("a.ath", "module D {\n  define f := 1\n}\n"),
        (
            "b.ath",
            "load \"a\"\nextend-module D {\n  define g := $0f\n}\n",
        ),
    ]);
    assert_eq!(defs(&f), vec!["a.ath:f"]);
}

#[test]
fn locals() {
    let src = "conclude t := (forall m . m = m)\n  pick-any m:N\n    assume h := (m = m)\n      let {a := h; [b c] := [a a]}\n        (!claim $0h)\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(def_line(&f), vec![2]);

    let src = "define s := (forall x y . x = $0y)\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(defs(&f), vec!["t.ath:y"]);

    let src = "define r := let {a := 1; [b c] := [a 2]} (f $0c b)\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(defs(&f), vec!["t.ath:c"]);

    // A let binding is not visible in its own value.
    let src = "define a := 0\ndefine r := let {a := $0a} a\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(def_line(&f), vec![0]);

    let src = "define (double x) := (plus x $0x)\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(def_line(&f), vec![0]);

    let src = "define w := {\n  h1 := (!claim A);\n  (!both h1 $0h1)\n}\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(def_line(&f), vec![1]);
}

#[test]
fn patterns_distinguish_constructors_from_variables() {
    let src = "datatype Nat := zero | (succ Nat)\ndefine f := lambda (n) match n { zero => 0 | (succ m) => $0m }\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(def_line(&f), vec![1]);
    let src = "datatype Nat := zero | (succ Nat)\ndefine f := lambda (n) match n { $0zero => 0 | (succ m) => m }\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(defs(&f), vec!["t.ath:zero"]);
    let src = "datatype Nat := zero | (succ Nat)\ndefine f := lambda (n) match n { zero => 0 | ($0succ m) => m }\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(defs(&f), vec!["t.ath:succ"]);
}

#[test]
fn latest_redefinition_wins() {
    let src = "define goal := 1\ndefine goal := 2\ndefine x := $0goal\ndefine goal := 3\n";
    let f = fixture(&[("t.ath", src)]);
    assert_eq!(def_line(&f), vec![1]);
}

#[test]
fn load_closure_is_preferred() {
    let f = fixture(&[
        ("lib.ath", "define k := 1\n"),
        ("copy/lib.ath", "define k := 1\n"),
        ("main.ath", "load \"lib\"\ndefine x := $0k\n"),
    ]);
    assert_eq!(defs(&f).len(), 1);
}

#[test]
fn references_across_files() {
    let f = fixture(&[
        ("a.ath", "module A { define $0f := 1 }\n"),
        ("b.ath", "load \"a\"\nopen A\ndefine g := (f A.f)\n"),
        ("c.ath", "define f := 2\ndefine h := f\n"),
    ]);
    let (file, off) = f.cursor.unwrap();
    let refs = find_references(&f.world, file, off, true);
    let names: Vec<String> = refs
        .iter()
        .map(|r| {
            let d = f.world.file(r.file).unwrap();
            format!("{}:{}", d.file_name(), &d.text[r.range])
        })
        .collect();
    assert_eq!(names, vec!["a.ath:f", "b.ath:f", "b.ath:A.f"]);
}

#[test]
fn hover_shows_assumption_and_doc() {
    let src = "## The order.\n## @why Sorted clocks.\ndefine lt := 1\nconclude g := (A ==> A)\n  assume h := A\n    (!claim $0h)\ndefine y := lt\n";
    let f = fixture(&[("t.ath", src)]);
    let (file, off) = f.cursor.unwrap();
    let h = crate::hover::hover(&f.world, file, off).unwrap();
    assert!(h.markdown.contains("h := A"), "{}", h.markdown);
    let off = TextSize::from(src.replace("$0", "").rfind("lt").unwrap() as u32);
    let h = crate::hover::hover(&f.world, file, off).unwrap();
    assert!(
        h.markdown.contains("**why** Sorted clocks."),
        "{}",
        h.markdown
    );
    assert!(h.markdown.contains("define lt := 1"), "{}", h.markdown);
}

#[test]
fn rename_local_and_global() {
    let f = fixture(&[
        ("a.ath", "define $0f := 1\n"),
        ("b.ath", "load \"a\"\ndefine g := (f f)\n"),
    ]);
    let (file, off) = f.cursor.unwrap();
    let edits = crate::navigation::rename(&f.world, file, off, "ff").unwrap();
    assert_eq!(edits.len(), 3);
}

#[test]
fn completion_offers_locals_and_globals() {
    let f = fixture(&[
        ("a.ath", "module M { define alpha := 1 }\n"),
        (
            "b.ath",
            "load \"a\"\ndefine g := pick-any apple (!claim a$0)\n",
        ),
    ]);
    let (file, off) = f.cursor.unwrap();
    let items = crate::completion::completions(&f.world, file, off);
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"apple"), "{labels:?}");
    assert!(labels.contains(&"M.alpha"), "{labels:?}");
}

#[test]
fn semantic_tokens_classify() {
    let f = fixture(&[(
        "t.ath",
        "datatype Pid := (pid N)\ndeclare lt: [Pid Pid] -> Boolean\nassert ax := (forall p . lt p p)\n",
    )]);
    let file = f.world.all_files().next().unwrap().id;
    let toks = crate::semantic::semantic_tokens(&f.world, file);
    assert!(toks.len() >= 6, "{toks:?}");
}

/// The value Athena 1.6.1 printed for each of these files (checked 2026-12-17) is the module of
/// the definition the cursor must resolve to.
fn resolves_to_line(src: &str) -> u32 {
    let f = fixture(&[("t.ath", src)]);
    let lines = def_line(&f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    lines[0]
}

#[test]
fn open_after_top_level_definition_wins() {
    // Athena prints M.
    let src = "module M { define x := 1 }\ndefine x := 2\nopen M\ndefine u := $0x\n";
    assert_eq!(resolves_to_line(src), 0);
}

#[test]
fn top_level_definition_after_open_wins() {
    // Athena prints top.
    let src = "module M { define x := 1 }\nopen M\ndefine x := 2\ndefine u := $0x\n";
    assert_eq!(resolves_to_line(src), 2);
}

#[test]
fn later_open_wins() {
    // Athena prints A.
    let src =
        "module A { define x := 1 }\nmodule B { define x := 2 }\nopen B\nopen A\ndefine u := $0x\n";
    assert_eq!(resolves_to_line(src), 0);
}

#[test]
fn open_inside_module_stays_inside() {
    // Athena prints M inside K, top outside.
    let src = "module M { define x := 1 }\ndefine x := 2\nmodule K { open M\n define u := $0x }\n";
    assert_eq!(resolves_to_line(src), 0);
    let src = "module M { define x := 1 }\ndefine x := 2\nmodule K { open M }\ndefine u := $0x\n";
    assert_eq!(resolves_to_line(src), 1);
}

#[test]
fn open_copies_the_module_at_that_moment() {
    // Athena prints M, not M2.
    let src =
        "module M { define x := 1 }\nopen M\nextend-module M { define x := 2 }\ndefine u := $0x\n";
    assert_eq!(resolves_to_line(src), 0);
}

#[test]
fn open_inside_module_shadows_its_earlier_definitions() {
    // Athena prints M.
    let src = "module K { define x := 1 }\nmodule M { define x := 2 }\nextend-module K { open M\n define u := $0x }\n";
    assert_eq!(resolves_to_line(src), 1);
}

#[test]
fn module_scope_comes_before_top_level_open() {
    // Athena prints K.
    let src = "module M { define x := 1 }\nopen M\nmodule K { define x := 2 }\nextend-module K { define u := $0x }\n";
    assert_eq!(resolves_to_line(src), 2);
}

#[test]
fn open_persists_across_extension_blocks() {
    // Athena prints M.
    let src = "module M { define x := 1 }\nmodule K { define y := 1 }\nextend-module K { open M }\nextend-module K { define u := $0x }\n";
    assert_eq!(resolves_to_line(src), 0);
}

#[test]
fn order_follows_loads() {
    // b.ath opens M after loading a.ath, whose top-level x comes earlier.
    let f = fixture(&[
        ("m.ath", "module M { define x := 1 }\n"),
        ("a.ath", "define x := 2\n"),
        ("b.ath", "load \"m\"\nload \"a\"\nopen M\ndefine u := $0x\n"),
    ]);
    assert_eq!(defs(&f), vec!["m.ath:x"]);
    let f = fixture(&[
        ("m.ath", "module M { define x := 1 }\n"),
        ("a.ath", "define x := 2\n"),
        ("b.ath", "load \"m\"\nopen M\nload \"a\"\ndefine u := $0x\n"),
    ]);
    assert_eq!(defs(&f), vec!["a.ath:x"]);
}

#[test]
fn dependencies_trust_and_unused() {
    let f = fixture(&[
        ("base.ath", "declare f: [N] -> N\nassert f-def := (forall x . (f x) = x)\nassert ext := (forall x . x = x)\ndefine lonely := 3\n"),
        (
            "thm.ath",
            "load \"base\"\ndefine lemma1 := (forall x . (f x) = x)\nconclude lemma1\n  pick-any x (!chain [(f x) = x [f-def]])\ndefine $0main := (forall y . (f y) = y)\nconclude main\n  pick-any y (!chain [(f y) = y [lemma1] = y [ext]])\nconclude forced := ((f 1) = 1)\n  (!force ((f 1) = 1))\n",
        ),
    ]);
    let g = f.world.dep_graph();
    let (file, off) = f.cursor.unwrap();
    let main = match crate::navigation::defs_at(&f.world, file, off)[0] {
        crate::resolve::Def::Global(id) => id,
        _ => panic!(),
    };
    assert!(g.is_proved(&f.world, main));
    let mut listed = rustc_hash::FxHashMap::default();
    listed.insert("ext".to_string(), "A1".to_string());
    let t = crate::deps::trust(&f.world, &g, main, &listed);
    let names: Vec<String> = t
        .asserts
        .iter()
        .map(|(id, _, _)| f.world.symbol(*id).unwrap().qualified.clone())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(t.labels(), vec!["A1"]);
    assert!(t.force.is_empty());
    let forced = f.world.index.by_qualified.get("forced").unwrap()[0];
    assert_eq!(
        crate::deps::trust(&f.world, &g, forced, &listed)
            .force
            .len(),
        1
    );

    let unused: Vec<String> = crate::deps::unused(&f.world, &g)
        .into_iter()
        .map(|id| f.world.symbol(id).unwrap().qualified.clone())
        .collect();
    assert!(unused.contains(&"lonely".to_string()), "{unused:?}");
    assert!(unused.contains(&"main".to_string()), "{unused:?}");
    assert!(!unused.contains(&"lemma1".to_string()), "{unused:?}");
    assert!(!unused.contains(&"f-def".to_string()), "{unused:?}");
}
