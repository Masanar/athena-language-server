//! The state of all known files: their text, syntax tree and symbols, the index of all global
//! symbols, and the graph of `load` directives.
//!
//! A `World` is cheap to clone. The server keeps one, applies changes to it, and hands clones
//! to the threads that answer requests.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rustc_hash::{FxHashMap, FxHashSet};
use syntax::{GreenNode, SyntaxNode, TextRange};

use crate::{
    line_index::LineIndex,
    symbols::{self, FileSymbols, Symbol, SymbolKind},
    syntax_util::{last_segment, qualify},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

/// A global symbol: the file and the index in its symbol list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolId {
    pub file: FileId,
    pub index: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The Athena installation (`ATHENA_HOME`), used to resolve library loads.
    pub athena_home: Option<PathBuf>,
}

impl Config {
    /// Directories searched, in order, for a `load` that is not found next to the file.
    pub fn library_dirs(&self) -> Vec<PathBuf> {
        let Some(home) = &self.athena_home else {
            return Vec::new();
        };
        vec![home.join("lib/basic"), home.join("lib/main"), home.clone()]
    }

    /// Files Athena loads at start up, whose definitions are visible everywhere. The list is
    /// the one Athena 1.6.1 prints at start up ("Loading basic libraries...").
    pub fn prelude(&self) -> Vec<PathBuf> {
        let Some(home) = &self.athena_home else {
            return Vec::new();
        };
        [
            "util",
            "list",
            "graph-draw",
            "rsarray",
            "maps",
            "rewriting",
            "prop-tab",
            "tableaux",
            "msr",
            "pairs",
            "options",
            "dt-model-checker",
            "dt-streams",
            "streams",
            "st",
        ]
        .iter()
        .map(|n| home.join("lib/basic").join(format!("{n}.ath")))
        .filter(|p| p.is_file())
        .collect()
    }
}

#[derive(Debug)]
pub struct FileData {
    pub id: FileId,
    pub path: PathBuf,
    pub text: Arc<str>,
    green: GreenNode,
    pub errors: Vec<(TextRange, String)>,
    pub line_index: LineIndex,
    pub symbols: FileSymbols,
    /// Whether the file belongs to an open workspace folder (and not only to the library).
    pub in_workspace: bool,
}

impl FileData {
    pub fn new(id: FileId, path: PathBuf, text: Arc<str>, in_workspace: bool) -> FileData {
        // The parser is not expected to panic, but a file must never take the server down.
        let parsed = std::panic::catch_unwind(|| syntax::SourceFile::parse(&text));
        let (green, errors) = match parsed {
            Ok(p) => {
                let errors = p
                    .errors()
                    .iter()
                    .map(|e| (e.range(), e.to_string()))
                    .collect();
                (p.syntax_node().green().into_owned(), errors)
            }
            Err(_) => {
                let empty = syntax::SourceFile::parse("");
                (
                    empty.syntax_node().green().into_owned(),
                    vec![(
                        TextRange::empty(0.into()),
                        "internal error: the parser failed on this file".to_string(),
                    )],
                )
            }
        };
        let root = SyntaxNode::new_root(green.clone());
        let symbols = symbols::collect(&root);
        FileData {
            id,
            line_index: LineIndex::new(&text),
            path,
            text,
            green,
            errors,
            symbols,
            in_workspace,
        }
    }

    pub fn root(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    pub fn symbol(&self, index: u32) -> &Symbol {
        &self.symbols.symbols[index as usize]
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

#[derive(Debug, Default)]
pub struct Index {
    pub by_qualified: FxHashMap<String, Vec<SymbolId>>,
    pub by_last: FxHashMap<String, Vec<SymbolId>>,
}

#[derive(Debug, Default)]
pub struct LoadGraph {
    /// For each file, the target of each of its `load`s (aligned with `FileSymbols::loads`).
    pub targets: FxHashMap<FileId, Vec<Option<FileId>>>,
    /// The files a file loads, directly or not, plus the prelude.
    pub closure: FxHashMap<FileId, Arc<FxHashSet<FileId>>>,
    /// The modules opened in a file or in any file it loads, as qualified names.
    pub opens: FxHashMap<FileId, Arc<Vec<String>>>,
}

/// An `open` as Athena executes it, at a point of a timeline.
#[derive(Debug, Clone)]
pub struct OpenEvent {
    pub time: u32,
    /// The module whose scope the `open` changes (`""` for the top level).
    pub scope: String,
    /// The module opened: `scope.M` (or an enclosing prefix) when such a module exists at that
    /// time, else `M` as written.
    pub target: String,
}

/// The order in which Athena executes the definitions and `open`s reached from one file: the
/// prelude first, then the file, with each `load` replaced by the loaded file the first time it
/// is loaded (Athena skips a file it has already loaded).
#[derive(Debug, Default)]
pub struct Timeline {
    pub sym_time: FxHashMap<SymbolId, u32>,
    /// By scope, in time order.
    pub opens: FxHashMap<String, Vec<OpenEvent>>,
    /// The time of each item of the root file (see `FileSymbols::items`), in item order.
    pub own_times: Vec<u32>,
    /// The time at which the root file starts.
    pub start: u32,
}

impl Timeline {
    /// The time of a use at `offset` of the root file: right after the last item before it.
    /// `offsets` are the offsets of the items of the root file, in order.
    pub fn time_at(&self, offsets: &[syntax::TextSize], offset: syntax::TextSize) -> Option<u32> {
        if offsets.len() != self.own_times.len() {
            return None;
        }
        let k = offsets.partition_point(|o| *o < offset);
        Some(if k == 0 {
            self.start
        } else {
            self.own_times[k - 1]
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct World {
    pub files: Arc<FxHashMap<FileId, Arc<FileData>>>,
    pub paths: Arc<FxHashMap<PathBuf, FileId>>,
    pub index: Arc<Index>,
    pub graph: Arc<LoadGraph>,
    pub config: Arc<Config>,
    /// Timelines computed so far, by root file. Replaced whenever the index is rebuilt.
    timelines: Arc<std::sync::Mutex<FxHashMap<FileId, Arc<Timeline>>>>,
    /// Uses computed so far, by file, and the graph built from all of them.
    deps: Arc<std::sync::Mutex<FxHashMap<FileId, Arc<crate::deps::FileDeps>>>>,
    dgraph: Arc<std::sync::Mutex<Option<Arc<crate::deps::DepGraph>>>>,
    /// Held while the graph is built, so that concurrent requests build it once.
    dgraph_build: Arc<std::sync::Mutex<()>>,
    /// Documents of the project that some features read (assumptions, contract).
    pub project: Arc<crate::project::Project>,
    next_id: u32,
}

impl World {
    pub fn new(config: Config) -> World {
        World {
            config: Arc::new(config),
            ..World::default()
        }
    }

    pub fn file(&self, id: FileId) -> Option<&Arc<FileData>> {
        self.files.get(&id)
    }

    pub fn file_id(&self, path: &Path) -> Option<FileId> {
        self.paths.get(path).copied()
    }

    pub fn symbol(&self, id: SymbolId) -> Option<&Symbol> {
        self.files
            .get(&id.file)?
            .symbols
            .symbols
            .get(id.index as usize)
    }

    /// Adds or replaces files, then rebuilds the index and the load graph. Files the new files
    /// load are read from disk and added too, so library files come in on demand.
    pub fn set_files(&mut self, changes: Vec<(PathBuf, Arc<str>, bool)>) {
        let mut pending = changes;
        let mut rounds = 0;
        while !pending.is_empty() && rounds < 64 {
            rounds += 1;
            let mut added = Vec::new();
            for (path, text, in_workspace) in pending.drain(..) {
                let id = match self.paths.get(&path) {
                    Some(&id) => id,
                    None => {
                        let id = FileId(self.next_id);
                        self.next_id += 1;
                        Arc::make_mut(&mut self.paths).insert(path.clone(), id);
                        id
                    }
                };
                let in_workspace =
                    in_workspace || self.files.get(&id).is_some_and(|f| f.in_workspace);
                let data = FileData::new(id, path, text, in_workspace);
                added.push(id);
                Arc::make_mut(&mut self.files).insert(id, Arc::new(data));
            }
            // Bring in the files the new ones load.
            for id in added {
                let file = self.files[&id].clone();
                for load in &file.symbols.loads {
                    if let Some(target) = self.locate_load(&file.path, &load.path) {
                        if !self.paths.contains_key(&target)
                            && !pending.iter().any(|(p, _, _)| p == &target)
                        {
                            if let Ok(text) = std::fs::read_to_string(&target) {
                                pending.push((target, Arc::from(text), false));
                            }
                        }
                    }
                }
            }
            if pending.is_empty() {
                for p in self.config.prelude() {
                    if !self.paths.contains_key(&p) && !pending.iter().any(|(q, _, _)| q == &p) {
                        if let Ok(text) = std::fs::read_to_string(&p) {
                            pending.push((p, Arc::from(text), false));
                        }
                    }
                }
            }
        }
        self.rebuild();
    }

    /// Replaces the text of one file. Rebuilds the index only when the definitions or the loads
    /// of the file change, which keeps typing cheap.
    pub fn update_file(&mut self, path: PathBuf, text: Arc<str>) {
        let Some(&id) = self.paths.get(&path) else {
            self.set_files(vec![(path, text, true)]);
            return;
        };
        let old = self.files[&id].clone();
        let data = FileData::new(id, path.clone(), text, old.in_workspace);
        let same_shape = same_symbol_shape(&old.symbols, &data.symbols);
        let mut extra: Vec<(PathBuf, Arc<str>, bool)> = Vec::new();
        for l in &data.symbols.loads {
            if let Some(t) = self.locate_load(&path, &l.path) {
                if !self.paths.contains_key(&t) && !extra.iter().any(|(p, _, _)| p == &t) {
                    if let Ok(text) = std::fs::read_to_string(&t) {
                        extra.push((t, Arc::from(text), false));
                    }
                }
            }
        }
        Arc::make_mut(&mut self.files).insert(id, Arc::new(data));
        // The uses of this file moved. Other files keep theirs; earlier snapshots keep their own
        // caches.
        let mut kept = self.deps.lock().map(|m| m.clone()).unwrap_or_default();
        kept.remove(&id);
        self.deps = Arc::new(std::sync::Mutex::new(kept));
        self.dgraph = Arc::default();
        self.dgraph_build = Arc::default();
        if !extra.is_empty() {
            self.set_files(extra);
        } else if !same_shape {
            self.rebuild();
        }
    }

    pub fn remove_file(&mut self, path: &Path) {
        if let Some(id) = Arc::make_mut(&mut self.paths).remove(path) {
            Arc::make_mut(&mut self.files).remove(&id);
            self.rebuild();
        }
    }

    /// Where `load "name"` written in `from` reads its file: next to `from`, then in the library.
    pub fn locate_load(&self, from: &Path, name: &str) -> Option<PathBuf> {
        let mut candidates = Vec::new();
        let base = from.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut dirs = vec![base];
        dirs.extend(self.config.library_dirs());
        for dir in dirs {
            let p = dir.join(name);
            candidates.push(p.clone());
            if p.extension().is_none_or(|e| e != "ath") {
                candidates.push(dir.join(format!("{name}.ath")));
            }
        }
        candidates
            .into_iter()
            .find(|c| c.is_file())
            .map(|c| normalize(&c))
    }

    fn rebuild(&mut self) {
        let mut index = Index::default();
        let mut ids: Vec<&FileId> = self.files.keys().collect();
        ids.sort();
        for &id in ids {
            let file = &self.files[&id];
            for (i, s) in file.symbols.symbols.iter().enumerate() {
                let sid = SymbolId {
                    file: id,
                    index: i as u32,
                };
                index
                    .by_qualified
                    .entry(s.qualified.clone())
                    .or_default()
                    .push(sid);
                index
                    .by_last
                    .entry(last_segment(&s.name).to_string())
                    .or_default()
                    .push(sid);
            }
        }
        self.index = Arc::new(index);
        self.timelines = Arc::default();
        self.deps = Arc::default();
        self.dgraph = Arc::default();
        self.dgraph_build = Arc::default();
        self.rebuild_graph();
    }

    fn rebuild_graph(&mut self) {
        let mut graph = LoadGraph::default();
        for (&id, file) in self.files.iter() {
            let targets = file
                .symbols
                .loads
                .iter()
                .map(|l| {
                    self.locate_load(&file.path, &l.path)
                        .and_then(|p| self.paths.get(&p).copied())
                })
                .collect();
            graph.targets.insert(id, targets);
        }
        let prelude: Vec<FileId> = self
            .config
            .prelude()
            .iter()
            .filter_map(|p| self.paths.get(p).copied())
            .collect();
        for &id in self.files.keys() {
            let mut seen = FxHashSet::default();
            let mut stack = vec![id];
            stack.extend(prelude.iter().copied());
            while let Some(f) = stack.pop() {
                if !seen.insert(f) {
                    continue;
                }
                if let Some(ts) = graph.targets.get(&f) {
                    stack.extend(ts.iter().flatten().copied());
                }
            }
            let mut opens = Vec::new();
            let mut files: Vec<&FileId> = seen.iter().collect();
            files.sort();
            for f in files {
                for o in &self.files[f].symbols.opens {
                    // `open B` inside module `A` may name `A.B` or `B`.
                    if let Some(m) = &o.module {
                        opens.push(qualify(Some(m), &o.name));
                    }
                    opens.push(o.name.clone());
                }
            }
            opens.sort();
            opens.dedup();
            graph.closure.insert(id, Arc::new(seen));
            graph.opens.insert(id, Arc::new(opens));
        }
        self.graph = Arc::new(graph);
    }

    pub fn file_deps(&self, file: FileId) -> Arc<crate::deps::FileDeps> {
        if let Some(d) = self.deps.lock().ok().and_then(|m| m.get(&file).cloned()) {
            return d;
        }
        let d = Arc::new(crate::deps::file_deps(self, file));
        if let Ok(mut m) = self.deps.lock() {
            m.insert(file, d.clone());
        }
        d
    }

    /// The uses between all definitions of all files. The first call resolves every name of
    /// every file (a few seconds on ActorAPI); later calls reuse it until something changes.
    pub fn dep_graph(&self) -> Arc<crate::deps::DepGraph> {
        if let Some(g) = self.dep_graph_if_ready() {
            return g;
        }
        let _building = self.dgraph_build.lock();
        if let Some(g) = self.dep_graph_if_ready() {
            return g;
        }
        let mut ids: Vec<FileId> = self.files.keys().copied().collect();
        ids.sort();
        let parts: Vec<Arc<crate::deps::FileDeps>> =
            ids.iter().map(|&f| self.file_deps(f)).collect();
        let g = Arc::new(crate::deps::DepGraph::build(&parts));
        if let Ok(mut slot) = self.dgraph.lock() {
            *slot = Some(g.clone());
        }
        g
    }

    /// The graph, if some earlier call already built it for this state.
    pub fn dep_graph_if_ready(&self) -> Option<Arc<crate::deps::DepGraph>> {
        self.dgraph.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_project(&mut self, project: crate::project::Project) {
        self.project = Arc::new(project);
    }

    pub fn timeline(&self, root: FileId) -> Arc<Timeline> {
        if let Some(t) = self
            .timelines
            .lock()
            .ok()
            .and_then(|m| m.get(&root).cloned())
        {
            return t;
        }
        let t = Arc::new(self.build_timeline(root));
        if let Ok(mut m) = self.timelines.lock() {
            m.insert(root, t.clone());
        }
        t
    }

    fn build_timeline(&self, root: FileId) -> Timeline {
        struct Walk<'a> {
            world: &'a World,
            root: FileId,
            time: u32,
            seen: FxHashSet<FileId>,
            out: Timeline,
        }
        impl Walk<'_> {
            fn visit(&mut self, file: FileId, depth: usize) {
                if depth > 200 || !self.seen.insert(file) {
                    return;
                }
                let Some(data) = self.world.files.get(&file).cloned() else {
                    return;
                };
                if file == self.root {
                    self.out.start = self.time;
                }
                for (_, item) in data.symbols.items() {
                    match item {
                        symbols::Item::Load(i) => {
                            if let Some(t) = self.world.load_target(file, i) {
                                self.visit(t, depth + 1);
                            }
                            self.time += 1;
                        }
                        symbols::Item::Symbol(i) => {
                            self.time += 1;
                            self.out.sym_time.insert(
                                SymbolId {
                                    file,
                                    index: i as u32,
                                },
                                self.time,
                            );
                        }
                        symbols::Item::Open(i) => {
                            self.time += 1;
                            let o = &data.symbols.opens[i];
                            let scope = o.module.clone().unwrap_or_default();
                            let target = self.open_target(&scope, &o.name);
                            self.out
                                .opens
                                .entry(scope.clone())
                                .or_default()
                                .push(OpenEvent {
                                    time: self.time,
                                    scope,
                                    target,
                                });
                        }
                    }
                    if file == self.root {
                        self.out.own_times.push(self.time);
                    }
                }
            }
        }
        impl Walk<'_> {
            fn open_target(&self, scope: &str, name: &str) -> String {
                let scope = Some(scope).filter(|s| !s.is_empty());
                for p in crate::syntax_util::module_prefixes(scope) {
                    let q = qualify(Some(&p), name);
                    let exists = self.world.index.by_qualified.get(&q).is_some_and(|ids| {
                        ids.iter().any(|id| {
                            matches!(
                                self.world.symbol_kind(*id),
                                Some(SymbolKind::Module | SymbolKind::ModuleExtension)
                            ) && self.out.sym_time.contains_key(id)
                        })
                    });
                    if exists {
                        return q;
                    }
                }
                name.to_string()
            }
        }
        let mut w = Walk {
            world: self,
            root,
            time: 0,
            seen: FxHashSet::default(),
            out: Timeline::default(),
        };
        for p in self.config.prelude() {
            if let Some(&id) = self.paths.get(&p) {
                if id != root {
                    w.visit(id, 0);
                }
            }
        }
        w.visit(root, 0);
        w.out
    }

    pub fn closure(&self, file: FileId) -> Arc<FxHashSet<FileId>> {
        self.graph.closure.get(&file).cloned().unwrap_or_default()
    }

    pub fn opens(&self, file: FileId) -> Arc<Vec<String>> {
        self.graph.opens.get(&file).cloned().unwrap_or_default()
    }

    /// The file a `load` of `file` points to.
    pub fn load_target(&self, file: FileId, load_index: usize) -> Option<FileId> {
        self.graph
            .targets
            .get(&file)?
            .get(load_index)
            .copied()
            .flatten()
    }

    pub fn all_files(&self) -> impl Iterator<Item = &Arc<FileData>> {
        self.files.values()
    }

    pub fn symbol_kind(&self, id: SymbolId) -> Option<SymbolKind> {
        self.symbol(id).map(|s| s.kind)
    }
}

/// Two versions of a file with the same definitions, opens and loads, in the same order, give
/// the same index, load graph and timelines.
fn same_symbol_shape(a: &FileSymbols, b: &FileSymbols) -> bool {
    a.item_signature() == b.item_signature()
        && a.opens
            .iter()
            .zip(&b.opens)
            .all(|(x, y)| x.module == y.module)
        && a.symbols
            .iter()
            .zip(&b.symbols)
            .all(|(x, y)| x.name == y.name)
}

/// Removes `.` and `..` components without touching the file system.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
