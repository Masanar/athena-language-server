use std::{
    env,
    path::{Path, PathBuf},
    time::Instant,
};

use clap::Parser;
use syntax::SyntaxKind;
use xshell::cmd;

#[derive(clap::Parser)]
enum Cli {
    RegressionTest {
        path: PathBuf,
    },
    FindDeadSyntaxKinds,
    DumpSyntaxTree {
        path: PathBuf,
    },
    /// Loads every `.ath` file under a directory, resolves every identifier and reports the
    /// names left unresolved and the time taken. ATHENA_HOME locates the library.
    Analyze {
        path: PathBuf,
        /// The project root, against which `--assumptions` and `--contract` are read.
        #[arg(long)]
        project: Option<PathBuf>,
        /// The list of assumptions, relative to the project root.
        #[arg(long)]
        assumptions: Option<String>,
        /// The contract tables, relative to the project root.
        #[arg(long)]
        contract: Option<String>,
    },
}
#[derive(clap::Args)]
struct RegressionTestArgs {}

#[derive(serde::Deserialize)]
struct JsonPath {
    text: String,
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", content = "data")]
#[serde(rename_all = "camelCase")]
enum RipgrepResult {
    Match { path: JsonPath },
    Begin {},
    End {},
    Summary {},
}

fn project_root() -> PathBuf {
    Path::new(
        &env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_owned()),
    )
    .ancestors()
    .nth(2)
    .unwrap()
    .to_path_buf()
}

fn bisect(input: &str) -> Option<&str> {
    let mut start = 0;
    let mut end = input.len();

    let failed = |inp: &str| std::panic::catch_unwind(|| syntax::SourceFile::parse(inp)).is_err();

    while start < end && (end - start > 100) {
        let mut mid = (start + end) / 2;
        while input.as_bytes()[mid] != b'\n' && &input.as_bytes()[mid..mid + 2] != b"\r\n" {
            mid += 1;
        }
        let (left, right) = input.split_at(mid);
        let left_fail = failed(left);
        let right_fail = failed(right);

        if left_fail {
            end = mid;
        } else if right_fail {
            start = mid;
        } else {
            return None;
        }
    }

    Some(&input[start..end])
}

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;

    let cli = Cli::parse();

    match cli {
        Cli::RegressionTest { path } => {
            let mut g = path.to_string_lossy().to_string();
            let mut pass = 0;
            let mut fail = 0;
            let mut panic = 0;
            g.push_str("/**/*.ath");
            for pth in glob::glob(&g)? {
                let path = pth?;

                let contents = std::fs::read_to_string(&path)?;

                let parsed = std::panic::catch_unwind(|| syntax::SourceFile::parse(&contents));

                let parsed = match parsed {
                    Ok(parsed) => parsed,
                    Err(e) => {
                        panic += 1;
                        println!("test PANIC: {:?} -- {e:?}", path);
                        if let Some(bi) = bisect(&contents) {
                            println!("Bisected to: {}", bi);
                        }
                        continue;
                    }
                };

                if parsed.errors().is_empty() {
                    pass += 1;
                    println!("ok: {:?}", path);
                } else {
                    fail += 1;
                    println!("test fail: {:?}", path);
                    println!("{}", parsed.debug_dump());
                }

                println!("regression test: {:?}", path);
            }
            eprintln!("{pass} pass, {fail} fail, {panic} panic / {}", pass + fail)
        }
        Cli::FindDeadSyntaxKinds => {
            let sh = xshell::Shell::new()?;
            sh.change_dir(project_root());
            let mut dead = Vec::new();
            for i in 0..(SyntaxKind::__LAST as u16) {
                let kind = SyntaxKind::from(i);
                let kind_dbg = if !kind.is_node() && !kind.is_trivia() {
                    continue;
                } else {
                    format!("{kind:?}")
                };
                let output = cmd!(sh, "rg --json {kind_dbg} crates")
                    .ignore_status()
                    .read()?;
                let mut other_match = false;
                for line in output.lines() {
                    let line: RipgrepResult = serde_json::from_str(line)?;
                    if let RipgrepResult::Match { path } = line {
                        if !path.text.contains("generated")
                            && path.text.ends_with(".rs")
                            && !kind.is_keyword()
                        {
                            other_match = true;
                            break;
                        }
                    }
                }
                if !other_match {
                    dead.push(kind);
                }
            }
            println!("{:?}", dead);
        }
        Cli::Analyze {
            path,
            project,
            assumptions,
            contract,
        } => analyze(
            &path,
            project.as_deref(),
            assumptions.as_deref(),
            contract.as_deref(),
        ),
        Cli::DumpSyntaxTree { path } => {
            let contents = std::fs::read_to_string(path)?;
            let start = Instant::now();
            let parsed = syntax::SourceFile::parse(&contents);
            let elapsed = start.elapsed();
            eprintln!("Parsed in {:?}", elapsed);
            println!("{}", parsed.debug_dump());
            // for p in parsed.tree().stmts() {
            //     match p {
            //         syntax::ast::Stmt::DirStmt(dir) => {
            //             println!("{:#?}", dir);
            //             dir.dir().unwrap();
            //         }
            //         _ => {}
            //     }
            // }
            // println!("{}", parsed.debug_dump());
        }
    }

    Ok(())
}

fn ath_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !matches!(name.as_str(), ".git" | "_build" | "node_modules" | "target") {
                ath_files(&p, out);
            }
        } else if name.ends_with(".ath") {
            out.push(p);
        }
    }
}

fn analyze(dir: &Path, project: Option<&Path>, assumptions: Option<&str>, contract: Option<&str>) {
    use analysis::{syntax_util::ident_text, World};
    use std::{collections::HashMap, sync::Arc};

    let config = analysis::Config {
        athena_home: env::var_os("ATHENA_HOME").map(PathBuf::from),
    };
    let mut files = Vec::new();
    ath_files(dir, &mut files);
    let start = Instant::now();
    let changes = files
        .iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(p).ok()?;
            Some((analysis::world::normalize(p), Arc::<str>::from(text), true))
        })
        .collect();
    let mut world = World::new(config);
    world.set_files(changes);
    println!(
        "indexed {} files ({} in the directory) in {:?}",
        world.files.len(),
        files.len(),
        start.elapsed()
    );

    let start = Instant::now();
    let mut total = 0usize;
    let mut unresolved: HashMap<String, usize> = HashMap::new();
    let mut examples: HashMap<String, Vec<String>> = HashMap::new();
    let mut ambiguous = 0usize;
    for f in world.all_files().filter(|f| f.in_workspace) {
        let r = analysis::resolve::Resolver::new(&world, f);
        for node in f.root().descendants() {
            if node.kind() != SyntaxKind::NAME_REF {
                continue;
            }
            let Some(t) = ident_text(&node) else { continue };
            if t == "." || analysis::syntax_util::is_number(&t) {
                continue;
            }
            total += 1;
            let d = r.resolve_name_ref(&node);
            if d.is_empty() {
                let lc = f.line_index.line_col(&f.text, node.text_range().start());
                let ex = examples.entry(t.clone()).or_default();
                if ex.len() < 2 {
                    ex.push(format!("{}:{}", f.path.display(), lc.line + 1));
                }
                *unresolved.entry(t).or_default() += 1;
            } else if d.len() > 1 {
                ambiguous += 1;
            }
        }
    }
    // How often the load order changes the answer of the earlier rule (enclosing modules, then
    // top level, then opened modules in alphabetical order, the last definition per file).
    let start_cmp = Instant::now();
    let mut global_uses = 0usize;
    let mut changed = 0usize;
    let mut changed_kinds: HashMap<(String, String, String), (usize, String)> = HashMap::new();
    let describe = |ids: &[analysis::SymbolId]| -> String {
        ids.iter()
            .map(|id| {
                let f = world.file(id.file).unwrap();
                let s = world.symbol(*id).unwrap();
                let lc = f.line_index.line_col(&f.text, s.name_range.start());
                format!("{} ({}:{})", s.qualified, f.file_name(), lc.line + 1)
            })
            .collect::<Vec<_>>()
            .join(" / ")
    };
    for f in world.all_files().filter(|f| f.in_workspace) {
        let r = analysis::resolve::Resolver::new(&world, f);
        for node in f.root().descendants() {
            if node.kind() != SyntaxKind::NAME_REF {
                continue;
            }
            let Some(t) = ident_text(&node) else { continue };
            if t == "." || analysis::syntax_util::is_number(&t) {
                continue;
            }
            let d = r.resolve_name_ref(&node);
            if !d
                .iter()
                .all(|d| matches!(d, analysis::resolve::Def::Global(_)))
                || d.is_empty()
            {
                continue;
            }
            global_uses += 1;
            let new = r.resolve_global(&t, &node);
            let old = r.resolve_global_legacy(&t, &node);
            if new != old {
                changed += 1;
                let lc = f.line_index.line_col(&f.text, node.text_range().start());
                let e = changed_kinds
                    .entry((t.clone(), describe(&old), describe(&new)))
                    .or_insert((0, format!("{}:{}", f.path.display(), lc.line + 1)));
                e.0 += 1;
            }
        }
    }
    println!(
        "load order: {changed} of {global_uses} uses of global names resolve differently from the earlier rule ({:?})",
        start_cmp.elapsed()
    );
    let mut kinds: Vec<_> = changed_kinds.into_iter().collect();
    kinds.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    for ((t, old, new), (n, at)) in kinds {
        println!("  {n:5} `{t}` first at {at}\n        before: {old}\n        now:    {new}");
    }

    if let Some(root) = project {
        world.set_project(analysis::project::Project::load(
            root,
            assumptions,
            contract,
            &[],
        ));
    }
    let t = Instant::now();
    let g = world.dep_graph();
    let edges: usize = g.outgoing.values().map(Vec::len).sum();
    println!(
        "dependency graph: {edges} uses between definitions in {:?}",
        t.elapsed()
    );
    let t = Instant::now();
    let mut proved = Vec::new();
    for f in world.all_files().filter(|f| f.in_workspace) {
        for i in 0..f.symbols.symbols.len() {
            let id = analysis::SymbolId {
                file: f.id,
                index: i as u32,
            };
            if g.is_proved(&world, id) {
                proved.push(id);
            }
        }
    }
    let mut summaries: HashMap<String, usize> = HashMap::new();
    let mut forced = Vec::new();
    for &id in &proved {
        let tr = analysis::deps::trust(&world, &g, id, &world.project.assumptions);
        let labels = tr.labels().join(",");
        *summaries
            .entry(format!(
                "labels [{labels}] force {} prover {}",
                !tr.force.is_empty(),
                !tr.atp.is_empty()
            ))
            .or_default() += 1;
        if !tr.force.is_empty() || !tr.atp.is_empty() {
            forced.push(world.symbol(id).unwrap().qualified.clone());
        }
    }
    println!(
        "trust of {} proved sentences in {:?} ({} listed assumptions known):",
        proved.len(),
        t.elapsed(),
        world.project.assumptions.len()
    );
    let mut s: Vec<_> = summaries.into_iter().collect();
    s.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in s {
        println!("  {n:5} {k}");
    }
    println!(
        "  using force or an external prover: {} sentences",
        forced.len()
    );
    if let Some(&id) = proved.iter().find(|&&id| {
        let tr = analysis::deps::trust(&world, &g, id, &world.project.assumptions);
        !tr.force.is_empty() || !tr.atp.is_empty()
    }) {
        let tr = analysis::deps::trust(&world, &g, id, &world.project.assumptions);
        println!("  example {}:", world.symbol(id).unwrap().qualified);
        for (o, f, r) in tr.force.iter().chain(tr.atp.iter()).take(8) {
            let fd = world.file(*f).unwrap();
            let lc = fd.line_index.line_col(&fd.text, r.start());
            println!(
                "    {} in {} ({}:{})",
                &fd.text[*r],
                world.symbol(*o).unwrap().qualified,
                fd.file_name(),
                lc.line + 1
            );
        }
    }
    let unused = analysis::deps::unused(&world, &g);
    println!("unused definitions: {}", unused.len());
    let mut exported = 0;
    let mut located = 0;
    let mut total_cp = 0;
    for f in world.all_files().filter(|f| f.in_workspace) {
        for s in &f.symbols.symbols {
            let stem = f.path.file_stem().unwrap().to_string_lossy().to_string();
            if let Some((_, cps)) = world.project.counterparts(&s.qualified, &stem) {
                exported += 1;
                total_cp += cps.len();
                located += cps.iter().filter(|c| c.location.is_some()).count();
            }
        }
    }
    println!(
        "contract: {exported} definitions with counterparts, {located} of {total_cp} counterparts located"
    );

    let missing: usize = unresolved.values().sum();
    println!(
        "resolved {} of {} identifier uses ({} with several definitions) in {:?}",
        total - missing,
        total,
        ambiguous,
        start.elapsed()
    );
    let mut v: Vec<_> = unresolved.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("most frequent unresolved names:");
    for (name, n) in v.iter().take(60) {
        println!("  {n:6} {name:<20} {}", examples[name].join("  "));
    }
}
