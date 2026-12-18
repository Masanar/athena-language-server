//! The main loop. Notifications that change files are applied in order on this thread. Each
//! request is answered on its own thread from a snapshot of the world, inside `catch_unwind`, so
//! a bug in a feature produces an error response and never stops the server.

use std::{path::PathBuf, sync::Arc, time::Instant};

use analysis::{Config, World};
use crossbeam_channel::{select, unbounded, Receiver, Sender};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    notification::{self as notif, Notification as _},
    request as req, *,
};
use rustc_hash::FxHashMap;
use serde::Deserialize;

use crate::{convert, discover, handlers};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InitOptions {
    pub athena_home: Option<String>,
    pub exclude: Vec<String>,
    pub code_lens: Option<bool>,
    pub trust_lens: Option<bool>,
    pub assumptions_file: Option<String>,
    pub contract_file: Option<String>,
    pub contract_skip_folders: Vec<String>,
}

pub struct Settings {
    pub code_lens: bool,
    pub trust_lens: bool,
}

/// Where the project documents are, relative to the first workspace folder.
#[derive(Clone)]
struct ProjectFiles {
    root: Option<PathBuf>,
    assumptions: Option<String>,
    contract: Option<String>,
    skip: Vec<String>,
}

impl ProjectFiles {
    fn load(&self) -> analysis::project::Project {
        match &self.root {
            Some(r) => analysis::project::Project::load(
                r,
                self.assumptions.as_deref(),
                self.contract.as_deref(),
                &self.skip,
            ),
            None => analysis::project::Project::default(),
        }
    }

    fn concerns(&self, path: &std::path::Path) -> bool {
        let Some(r) = &self.root else { return false };
        [&self.assumptions, &self.contract]
            .into_iter()
            .flatten()
            .any(|f| path == r.join(f))
    }
}

enum Event {
    /// The files of the workspace folders were read from disk.
    Indexed(World, usize, std::time::Duration),
    /// The dependency graph of the current world is built.
    GraphReady,
}

struct State {
    world: World,
    sender: Sender<Message>,
    events: Sender<Event>,
    /// Documents open in the editor, with their current text.
    open: FxHashMap<PathBuf, Arc<str>>,
    settings: Arc<Settings>,
    next_request_id: i32,
    progress: bool,
    refresh_tokens: bool,
    refresh_lenses: bool,
    project_files: ProjectFiles,
}

pub fn run() -> Result<(), Box<dyn std::error::Error + Sync + Send>> {
    let (connection, io_threads) = Connection::stdio();
    let (id, params) = connection.initialize_start()?;
    let init: InitializeParams = serde_json::from_value(params)?;
    let opts: InitOptions = init
        .initialization_options
        .clone()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

    let result = InitializeResult {
        capabilities: handlers::capabilities(),
        server_info: Some(ServerInfo {
            name: "athena-language-server".to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        }),
    };
    connection.initialize_finish(id, serde_json::to_value(result)?)?;

    let athena_home = discover::athena_home(opts.athena_home.as_deref());
    eprintln!(
        "athena-language-server {}: ATHENA_HOME = {}",
        env!("CARGO_PKG_VERSION"),
        athena_home
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found (library loads are not resolved)".to_string())
    );
    let config = Config { athena_home };

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(folders) = &init.workspace_folders {
        roots.extend(folders.iter().filter_map(|f| convert::path(&f.uri)));
    }
    #[allow(deprecated)]
    if roots.is_empty() {
        if let Some(p) = init.root_uri.as_ref().and_then(convert::path) {
            roots.push(p);
        }
    }

    let caps = &init.capabilities;
    let progress = caps
        .window
        .as_ref()
        .and_then(|w| w.work_done_progress)
        .unwrap_or(false);
    let refresh_tokens = caps
        .workspace
        .as_ref()
        .and_then(|w| w.semantic_tokens.as_ref())
        .and_then(|s| s.refresh_support)
        .unwrap_or(false);
    let refresh_lenses = caps
        .workspace
        .as_ref()
        .and_then(|w| w.code_lens.as_ref())
        .and_then(|s| s.refresh_support)
        .unwrap_or(false);

    let (ev_tx, ev_rx) = unbounded();
    let mut state = State {
        world: World::new(config.clone()),
        sender: connection.sender.clone(),
        events: ev_tx,
        open: FxHashMap::default(),
        settings: Arc::new(Settings {
            code_lens: opts.code_lens.unwrap_or(true),
            trust_lens: opts.trust_lens.unwrap_or(true),
        }),
        next_request_id: 0,
        progress,
        refresh_tokens,
        refresh_lenses,
        project_files: ProjectFiles {
            root: roots.first().cloned(),
            assumptions: opts
                .assumptions_file
                .clone()
                .filter(|s| !s.trim().is_empty()),
            contract: opts.contract_file.clone().filter(|s| !s.trim().is_empty()),
            skip: opts.contract_skip_folders.clone(),
        },
    };
    state.start_indexing(roots, opts.exclude, config);
    main_loop(&connection, &mut state, ev_rx)?;
    // The shutdown response is already written. Joining the reader would wait for the client to
    // close stdin, which some clients do only after the process exits.
    drop(state);
    drop(connection);
    drop(io_threads);
    Ok(())
}

fn main_loop(
    connection: &Connection,
    state: &mut State,
    events: Receiver<Event>,
) -> Result<(), Box<dyn std::error::Error + Sync + Send>> {
    loop {
        select! {
            recv(connection.receiver) -> msg => {
                let Ok(msg) = msg else { return Ok(()) };
                match msg {
                    Message::Request(r) => {
                        if connection.handle_shutdown(&r)? {
                            return Ok(());
                        }
                        state.on_request(r);
                    }
                    Message::Notification(n) => state.on_notification(n),
                    Message::Response(_) => {}
                }
            }
            recv(events) -> ev => {
                if let Ok(ev) = ev {
                    state.on_event(ev);
                }
            }
        }
    }
}

const INDEX_TOKEN: &str = "athena/indexing";

impl State {
    fn send(&self, m: Message) {
        let _ = self.sender.send(m);
    }

    fn send_request<R: req::Request>(&mut self, params: R::Params) {
        self.next_request_id += 1;
        let r = Request::new(
            RequestId::from(format!("athena-{}", self.next_request_id)),
            R::METHOD.to_string(),
            params,
        );
        self.send(r.into());
    }

    fn notify<N: notif::Notification>(&self, params: N::Params) {
        self.send(Notification::new(N::METHOD.to_string(), params).into());
    }

    fn start_indexing(&mut self, roots: Vec<PathBuf>, exclude: Vec<String>, config: Config) {
        if self.progress {
            self.send_request::<req::WorkDoneProgressCreate>(WorkDoneProgressCreateParams {
                token: NumberOrString::String(INDEX_TOKEN.to_string()),
            });
            self.notify::<notif::Progress>(ProgressParams {
                token: NumberOrString::String(INDEX_TOKEN.to_string()),
                value: ProgressParamsValue::WorkDone(WorkDoneProgress::Begin(
                    WorkDoneProgressBegin {
                        title: "Indexing Athena files".to_string(),
                        cancellable: Some(false),
                        message: None,
                        percentage: None,
                    },
                )),
            });
        }
        let events = self.events.clone();
        let project_files = self.project_files.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let excludes = discover::build_excludes(&exclude);
            let mut changes = Vec::new();
            for root in &roots {
                for p in discover::ath_files(root, &excludes) {
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        changes.push((
                            analysis::world::normalize(&p),
                            Arc::<str>::from(text),
                            true,
                        ));
                    }
                }
            }
            let n = changes.len();
            let mut world = World::new(config);
            let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                world.set_files(changes);
                world.set_project(project_files.load());
                world
            }));
            match built {
                Ok(world) => {
                    let _ = events.send(Event::Indexed(world, n, start.elapsed()));
                }
                Err(_) => eprintln!("athena-language-server: indexing failed"),
            }
        });
    }

    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Indexed(mut world, n, took) => {
                eprintln!(
                    "athena-language-server: indexed {n} workspace files ({} with the library) in {took:?}",
                    world.files.len()
                );
                // Documents edited while indexing ran keep their editor text.
                let open: Vec<(PathBuf, Arc<str>)> = self
                    .open
                    .iter()
                    .map(|(p, t)| (p.clone(), t.clone()))
                    .collect();
                if !open.is_empty() {
                    world.set_files(open.into_iter().map(|(p, t)| (p, t, true)).collect());
                }
                self.world = world;
                if self.progress {
                    self.notify::<notif::Progress>(ProgressParams {
                        token: NumberOrString::String(INDEX_TOKEN.to_string()),
                        value: ProgressParamsValue::WorkDone(WorkDoneProgress::End(
                            WorkDoneProgressEnd {
                                message: Some(format!("{n} files")),
                            },
                        )),
                    });
                }
                self.publish_all_open();
                if self.refresh_tokens {
                    self.send_request::<req::SemanticTokensRefresh>(());
                }
                if self.refresh_lenses {
                    self.send_request::<req::CodeLensRefresh>(());
                }
                self.warm_up();
            }
            Event::GraphReady => {
                if self.refresh_lenses {
                    self.send_request::<req::CodeLensRefresh>(());
                }
            }
        }
    }

    /// Builds the dependency graph in the background, so that the first trust lens or call
    /// hierarchy does not wait for it.
    fn warm_up(&self) {
        let world = self.world.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                world.dep_graph();
            }))
            .is_ok();
            if ok {
                eprintln!(
                    "athena-language-server: dependency graph built in {:?}",
                    start.elapsed()
                );
                let _ = events.send(Event::GraphReady);
            }
        });
    }

    fn publish(&self, path: &std::path::Path) {
        let Some(id) = self.world.file_id(path) else {
            return;
        };
        let Some(data) = self.world.file(id) else {
            return;
        };
        let Some(uri) = convert::url(path) else {
            return;
        };
        let diags = analysis::editing::diagnostics(&self.world, id)
            .into_iter()
            .map(|d| Diagnostic {
                range: convert::range(data, d.range),
                severity: Some(match d.severity {
                    analysis::editing::Severity::Error => DiagnosticSeverity::ERROR,
                    analysis::editing::Severity::Warning => DiagnosticSeverity::WARNING,
                }),
                source: Some("athena-ls".to_string()),
                message: d.message,
                ..Diagnostic::default()
            })
            .collect();
        self.notify::<notif::PublishDiagnostics>(PublishDiagnosticsParams::new(uri, diags, None));
    }

    fn publish_all_open(&self) {
        for p in self.open.keys() {
            self.publish(p);
        }
    }

    fn on_notification(&mut self, n: Notification) {
        match n.method.as_str() {
            notif::DidOpenTextDocument::METHOD => {
                let Ok(p) = serde_json::from_value::<DidOpenTextDocumentParams>(n.params) else {
                    return;
                };
                let Some(path) = convert::path(&p.text_document.uri) else {
                    return;
                };
                let text: Arc<str> = Arc::from(p.text_document.text);
                self.open.insert(path.clone(), text.clone());
                self.apply(|w| match w.file_id(&path) {
                    Some(_) => w.update_file(path.clone(), text),
                    None => w.set_files(vec![(path.clone(), text, true)]),
                });
                self.publish(&path);
            }
            notif::DidChangeTextDocument::METHOD => {
                let Ok(p) = serde_json::from_value::<DidChangeTextDocumentParams>(n.params) else {
                    return;
                };
                let Some(path) = convert::path(&p.text_document.uri) else {
                    return;
                };
                // Full synchronization: the last change holds the whole text.
                let Some(change) = p.content_changes.into_iter().last() else {
                    return;
                };
                let text: Arc<str> = Arc::from(change.text);
                self.open.insert(path.clone(), text.clone());
                self.apply(|w| w.update_file(path.clone(), text));
                self.publish(&path);
            }
            notif::DidCloseTextDocument::METHOD => {
                let Ok(p) = serde_json::from_value::<DidCloseTextDocumentParams>(n.params) else {
                    return;
                };
                let Some(path) = convert::path(&p.text_document.uri) else {
                    return;
                };
                self.open.remove(&path);
                // Drop unsaved edits: the file on disk is the truth again.
                match std::fs::read_to_string(&path) {
                    Ok(text) => self.apply(|w| w.update_file(path.clone(), Arc::from(text))),
                    Err(_) => self.apply(|w| w.remove_file(&path)),
                }
                if let Some(uri) = convert::url(&path) {
                    self.notify::<notif::PublishDiagnostics>(PublishDiagnosticsParams::new(
                        uri,
                        Vec::new(),
                        None,
                    ));
                }
            }
            notif::DidChangeWatchedFiles::METHOD => {
                let Ok(p) = serde_json::from_value::<DidChangeWatchedFilesParams>(n.params) else {
                    return;
                };
                let mut changed = false;
                for ev in p.changes {
                    let Some(path) = convert::path(&ev.uri) else {
                        continue;
                    };
                    if self.project_files.concerns(&path) {
                        let project = self.project_files.load();
                        self.apply(|w| w.set_project(project));
                        changed = true;
                        continue;
                    }
                    if path.extension().is_none_or(|e| e != "ath") || self.open.contains_key(&path)
                    {
                        continue;
                    }
                    if ev.typ == FileChangeType::DELETED {
                        self.apply(|w| w.remove_file(&path));
                        changed = true;
                    } else if let Ok(text) = std::fs::read_to_string(&path) {
                        let text: Arc<str> = Arc::from(text);
                        self.apply(|w| match w.file_id(&path) {
                            Some(_) => w.update_file(path.clone(), text),
                            None => w.set_files(vec![(path.clone(), text, true)]),
                        });
                        changed = true;
                    }
                }
                if changed {
                    self.publish_all_open();
                    self.warm_up();
                }
            }
            _ => {}
        }
    }

    /// Applies a change to the world. A panic leaves the previous world in place.
    fn apply(&mut self, f: impl FnOnce(&mut World)) {
        let mut w = self.world.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            f(&mut w);
            w
        }));
        match r {
            Ok(w) => self.world = w,
            Err(_) => eprintln!("athena-language-server: internal error while updating a file"),
        }
    }

    fn on_request(&mut self, r: Request) {
        let world = self.world.clone();
        let settings = self.settings.clone();
        let sender = self.sender.clone();
        let id = r.id.clone();
        std::thread::spawn(move || {
            let method = r.method.clone();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handlers::dispatch(&world, &settings, r)
            }));
            let resp = match result {
                Ok(Ok(value)) => Response::new_ok(id, value),
                Ok(Err(HandlerError::MethodNotFound)) => Response::new_err(
                    id,
                    ErrorCode::MethodNotFound as i32,
                    format!("unknown method {method}"),
                ),
                Ok(Err(HandlerError::InvalidParams(e))) => {
                    Response::new_err(id, ErrorCode::InvalidParams as i32, e)
                }
                Err(_) => Response::new_err(
                    id,
                    ErrorCode::InternalError as i32,
                    format!("internal error in {method}"),
                ),
            };
            let _ = sender.send(resp.into());
        });
    }
}

pub enum HandlerError {
    MethodNotFound,
    InvalidParams(String),
}
