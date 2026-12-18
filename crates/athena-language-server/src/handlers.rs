//! Request handlers: each turns LSP parameters into a call to the analysis and the result back
//! into LSP types.

use analysis::{
    completion::{self, ItemKind},
    context, deps, editing, hover,
    navigation::{self, Reference},
    outline,
    resolve::LocalKind,
    semantic,
    symbols::SymbolKind as SK,
    FileData, FileId, SymbolId, World,
};
use lsp_server::Request;
use lsp_types::{request as req, request::Request as _, *};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use crate::{
    convert,
    server::{HandlerError, Settings},
};

pub fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        definition_provider: Some(OneOf::Left(true)),
        declaration_provider: Some(DeclarationCapability::Simple(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(CompletionOptions {
            resolve_provider: Some(true),
            trigger_characters: Some(vec![".".to_string(), "\"".to_string(), "/".to_string()]),
            ..CompletionOptions::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec![" ".to_string(), "(".to_string()]),
            retrigger_characters: Some(vec![" ".to_string()]),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        document_link_provider: Some(DocumentLinkOptions {
            resolve_provider: Some(false),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
        code_lens_provider: Some(CodeLensOptions {
            resolve_provider: Some(true),
        }),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                legend: SemanticTokensLegend {
                    token_types: semantic::TOKEN_TYPES
                        .iter()
                        .map(|t| SemanticTokenType::new(t))
                        .collect(),
                    token_modifiers: semantic::TOKEN_MODIFIERS
                        .iter()
                        .map(|t| SemanticTokenModifier::new(t))
                        .collect(),
                },
                full: Some(SemanticTokensFullOptions::Bool(true)),
                range: Some(false),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            },
        )),
        ..ServerCapabilities::default()
    }
}

type HResult = Result<Value, HandlerError>;

fn params<P: DeserializeOwned>(v: Value) -> Result<P, HandlerError> {
    serde_json::from_value(v).map_err(|e| HandlerError::InvalidParams(e.to_string()))
}

fn ok<T: Serialize>(t: T) -> HResult {
    Ok(serde_json::to_value(t).unwrap_or(Value::Null))
}

pub fn dispatch(world: &World, settings: &Settings, r: Request) -> HResult {
    match r.method.as_str() {
        req::GotoDefinition::METHOD | req::GotoDeclaration::METHOD => {
            definition(world, params(r.params)?)
        }
        req::References::METHOD => references(world, params(r.params)?),
        req::DocumentHighlightRequest::METHOD => highlights(world, params(r.params)?),
        req::HoverRequest::METHOD => hover_req(world, params(r.params)?),
        req::Completion::METHOD => completion_req(world, params(r.params)?),
        req::ResolveCompletionItem::METHOD => completion_resolve(world, params(r.params)?),
        req::SignatureHelpRequest::METHOD => signature(world, params(r.params)?),
        req::DocumentSymbolRequest::METHOD => document_symbols(world, params(r.params)?),
        req::WorkspaceSymbolRequest::METHOD => workspace_symbols(world, params(r.params)?),
        req::FoldingRangeRequest::METHOD => folding(world, params(r.params)?),
        req::SelectionRangeRequest::METHOD => selection(world, params(r.params)?),
        req::DocumentLinkRequest::METHOD => links(world, params(r.params)?),
        req::PrepareRenameRequest::METHOD => prepare_rename(world, params(r.params)?),
        req::Rename::METHOD => rename(world, params(r.params)?),
        req::CodeLensRequest::METHOD => code_lens(world, settings, params(r.params)?),
        req::CodeLensResolve::METHOD => code_lens_resolve(world, params(r.params)?),
        req::SemanticTokensFullRequest::METHOD => semantic_tokens(world, params(r.params)?),
        req::CallHierarchyPrepare::METHOD => call_prepare(world, params(r.params)?),
        req::CallHierarchyIncomingCalls::METHOD => call_incoming(world, params(r.params)?),
        req::CallHierarchyOutgoingCalls::METHOD => call_outgoing(world, params(r.params)?),
        "athena/syntaxTree" => syntax_tree(world, params(r.params)?),
        "athena/trust" => trust_req(world, params(r.params)?),
        "athena/unused" => unused_req(world),
        "athena/counterparts" => counterparts_req(world, params(r.params)?),
        "athena/proofContext" => proof_context_req(world, params(r.params)?),
        _ => Err(HandlerError::MethodNotFound),
    }
}

/// The file and offset of a text document position, if the file is known.
fn at<'w>(
    world: &'w World,
    p: &TextDocumentPositionParams,
) -> Option<(FileId, &'w FileData, analysis::TextSize)> {
    let path = convert::path(&p.text_document.uri)?;
    let id = world.file_id(&path)?;
    let data = world.file(id)?;
    Some((id, data, convert::offset(data, p.position)))
}

fn file_of<'w>(world: &'w World, uri: &Url) -> Option<(FileId, &'w FileData)> {
    let path = convert::path(uri)?;
    let id = world.file_id(&path)?;
    Some((id, world.file(id)?))
}

fn definition(world: &World, p: GotoDefinitionParams) -> HResult {
    let Some((id, data, off)) = at(world, &p.text_document_position_params) else {
        return ok(Value::Null);
    };
    let Some((origin, targets)) = navigation::goto_definition(world, id, off) else {
        return ok(Value::Null);
    };
    let origin = convert::range(data, origin);
    let links: Vec<LocationLink> = targets
        .into_iter()
        .filter_map(|t| {
            let f = world.file(t.file)?;
            Some(LocationLink {
                origin_selection_range: Some(origin),
                target_uri: convert::url(&f.path)?,
                target_range: convert::range(f, t.full_range),
                target_selection_range: convert::range(f, t.focus_range),
            })
        })
        .collect();
    if links.is_empty() {
        return ok(Value::Null);
    }
    ok(GotoDefinitionResponse::Link(links))
}

fn locations(world: &World, refs: &[Reference]) -> Vec<Location> {
    refs.iter()
        .filter_map(|r| convert::location(world, r.file, r.range))
        .collect()
}

fn references(world: &World, p: ReferenceParams) -> HResult {
    let Some((id, _, off)) = at(world, &p.text_document_position) else {
        return ok(Value::Null);
    };
    let refs = navigation::find_references(world, id, off, p.context.include_declaration);
    ok(locations(world, &refs))
}

fn highlights(world: &World, p: DocumentHighlightParams) -> HResult {
    let Some((id, data, off)) = at(world, &p.text_document_position_params) else {
        return ok(Value::Null);
    };
    let hs: Vec<DocumentHighlight> = navigation::document_highlights(world, id, off)
        .into_iter()
        .map(|r| DocumentHighlight {
            range: convert::range(data, r.range),
            kind: Some(if r.is_definition {
                DocumentHighlightKind::WRITE
            } else {
                DocumentHighlightKind::READ
            }),
        })
        .collect();
    ok(hs)
}

fn hover_req(world: &World, p: HoverParams) -> HResult {
    let Some((id, data, off)) = at(world, &p.text_document_position_params) else {
        return ok(Value::Null);
    };
    let Some(h) = hover::hover(world, id, off) else {
        return ok(Value::Null);
    };
    ok(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: h.markdown,
        }),
        range: Some(convert::range(data, h.range)),
    })
}

#[derive(Serialize, Deserialize)]
struct CompletionData {
    file: u32,
    index: u32,
}

fn completion_kind(k: ItemKind) -> CompletionItemKind {
    match k {
        ItemKind::Local(LocalKind::Parameter) => CompletionItemKind::VARIABLE,
        ItemKind::Local(LocalKind::SortVariable) => CompletionItemKind::TYPE_PARAMETER,
        ItemKind::Local(_) => CompletionItemKind::VARIABLE,
        ItemKind::Global(k) => match k {
            SK::Module | SK::ModuleExtension => CompletionItemKind::MODULE,
            SK::Domain | SK::Datatype | SK::Structure | SK::SortAlias => CompletionItemKind::CLASS,
            SK::Constructor => CompletionItemKind::ENUM_MEMBER,
            SK::Selector => CompletionItemKind::FIELD,
            SK::Function | SK::Procedure | SK::Overload => CompletionItemKind::FUNCTION,
            SK::Constant => CompletionItemKind::CONSTANT,
            SK::Method => CompletionItemKind::METHOD,
            SK::Value => CompletionItemKind::VALUE,
            SK::Axiom | SK::Theorem => CompletionItemKind::PROPERTY,
        },
        ItemKind::Keyword => CompletionItemKind::KEYWORD,
        ItemKind::File => CompletionItemKind::FILE,
    }
}

fn completion_req(world: &World, p: CompletionParams) -> HResult {
    let Some((id, data, off)) = at(world, &p.text_document_position) else {
        return ok(Value::Null);
    };
    let items: Vec<CompletionItem> = completion::completions(world, id, off)
        .into_iter()
        .enumerate()
        .map(|(i, c)| CompletionItem {
            label: c.label.clone(),
            kind: Some(completion_kind(c.kind)),
            detail: Some(c.detail),
            sort_text: Some(format!("{i:05}")),
            filter_text: Some(c.insert.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: convert::range(data, c.range),
                new_text: c.insert,
            })),
            data: c.symbol.map(|s| {
                serde_json::to_value(CompletionData {
                    file: s.file.0,
                    index: s.index,
                })
                .unwrap_or(Value::Null)
            }),
            ..CompletionItem::default()
        })
        .collect();
    ok(CompletionResponse::List(CompletionList {
        is_incomplete: true,
        items,
    }))
}

fn completion_resolve(world: &World, mut item: CompletionItem) -> HResult {
    if let Some(d) = item
        .data
        .clone()
        .and_then(|d| serde_json::from_value::<CompletionData>(d).ok())
    {
        let id = SymbolId {
            file: FileId(d.file),
            index: d.index,
        };
        if world.symbol(id).is_some() {
            item.documentation = Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover::global_hover(world, id),
            }));
        }
    }
    ok(item)
}

fn signature(world: &World, p: SignatureHelpParams) -> HResult {
    let Some((id, _, off)) = at(world, &p.text_document_position_params) else {
        return ok(Value::Null);
    };
    let Some(s) = completion::signature_help(world, id, off) else {
        return ok(Value::Null);
    };
    let to_utf16 = |b: u32| s.label[..b as usize].encode_utf16().count() as u32;
    let params: Vec<ParameterInformation> = s
        .params
        .iter()
        .map(|&(a, b)| ParameterInformation {
            label: ParameterLabel::LabelOffsets([to_utf16(a), to_utf16(b)]),
            documentation: None,
        })
        .collect();
    let active = if params.is_empty() {
        None
    } else {
        Some(s.active.min(params.len() - 1) as u32)
    };
    ok(SignatureHelp {
        signatures: vec![SignatureInformation {
            label: s.label,
            documentation: Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover::global_hover(world, s.symbol),
            })),
            parameters: Some(params),
            active_parameter: active,
        }],
        active_signature: Some(0),
        active_parameter: active,
    })
}

fn lsp_symbol_kind(k: SK) -> SymbolKind {
    match k {
        SK::Module => SymbolKind::MODULE,
        SK::ModuleExtension => SymbolKind::NAMESPACE,
        SK::Domain => SymbolKind::CLASS,
        SK::Datatype => SymbolKind::ENUM,
        SK::Structure => SymbolKind::STRUCT,
        SK::SortAlias => SymbolKind::TYPE_PARAMETER,
        SK::Constructor => SymbolKind::ENUM_MEMBER,
        SK::Selector => SymbolKind::FIELD,
        SK::Function | SK::Procedure => SymbolKind::FUNCTION,
        SK::Constant => SymbolKind::CONSTANT,
        SK::Method => SymbolKind::METHOD,
        SK::Value => SymbolKind::VARIABLE,
        SK::Axiom => SymbolKind::KEY,
        SK::Theorem => SymbolKind::EVENT,
        SK::Overload => SymbolKind::OPERATOR,
    }
}

#[allow(deprecated)]
fn document_symbols(world: &World, p: DocumentSymbolParams) -> HResult {
    let Some((id, data)) = file_of(world, &p.text_document.uri) else {
        return ok(Value::Null);
    };
    fn conv(data: &FileData, item: outline::OutlineItem) -> DocumentSymbol {
        DocumentSymbol {
            name: item.name,
            detail: Some(item.detail),
            kind: lsp_symbol_kind(item.kind),
            tags: None,
            deprecated: None,
            range: convert::range(data, item.range),
            selection_range: convert::range(data, item.selection_range),
            children: Some(item.children.into_iter().map(|c| conv(data, c)).collect()),
        }
    }
    let items: Vec<DocumentSymbol> = outline::document_symbols(world, id)
        .into_iter()
        .map(|i| conv(data, i))
        .collect();
    ok(DocumentSymbolResponse::Nested(items))
}

#[allow(deprecated)]
fn workspace_symbols(world: &World, p: WorkspaceSymbolParams) -> HResult {
    let syms: Vec<SymbolInformation> = outline::workspace_symbols(world, &p.query, 300)
        .into_iter()
        .filter_map(|id| {
            let s = world.symbol(id)?;
            let location = convert::location(world, id.file, s.name_range)?;
            Some(SymbolInformation {
                name: s.qualified.clone(),
                kind: lsp_symbol_kind(s.kind),
                tags: None,
                deprecated: None,
                location,
                container_name: Some(world.file(id.file)?.file_name()),
            })
        })
        .collect();
    ok(syms)
}

fn folding(world: &World, p: FoldingRangeParams) -> HResult {
    let Some((id, _)) = file_of(world, &p.text_document.uri) else {
        return ok(Value::Null);
    };
    let folds: Vec<FoldingRange> = editing::folding_ranges(world, id)
        .into_iter()
        .map(|f| FoldingRange {
            start_line: f.start_line,
            start_character: None,
            end_line: f.end_line,
            end_character: None,
            kind: f.is_comment.then_some(FoldingRangeKind::Comment),
            collapsed_text: None,
        })
        .collect();
    ok(folds)
}

fn selection(world: &World, p: SelectionRangeParams) -> HResult {
    let Some((id, data)) = file_of(world, &p.text_document.uri) else {
        return ok(Value::Null);
    };
    let offsets: Vec<analysis::TextSize> = p
        .positions
        .iter()
        .map(|pos| convert::offset(data, *pos))
        .collect();
    let out: Vec<SelectionRange> = editing::selection_ranges(world, id, &offsets)
        .into_iter()
        .map(|ranges| {
            let mut parent: Option<Box<SelectionRange>> = None;
            for r in ranges.iter().rev() {
                parent = Some(Box::new(SelectionRange {
                    range: convert::range(data, *r),
                    parent,
                }));
            }
            parent.map(|b| *b).unwrap_or(SelectionRange {
                range: Range::default(),
                parent: None,
            })
        })
        .collect();
    ok(out)
}

fn links(world: &World, p: DocumentLinkParams) -> HResult {
    let Some((id, data)) = file_of(world, &p.text_document.uri) else {
        return ok(Value::Null);
    };
    let out: Vec<DocumentLink> = editing::document_links(world, id)
        .into_iter()
        .filter_map(|l| {
            let target = world.file(l.target)?;
            Some(DocumentLink {
                range: convert::range(data, l.range),
                target: convert::url(&target.path),
                tooltip: Some(target.path.display().to_string()),
                data: None,
            })
        })
        .collect();
    ok(out)
}

fn prepare_rename(world: &World, p: TextDocumentPositionParams) -> HResult {
    let Some((id, data, off)) = at(world, &p) else {
        return ok(Value::Null);
    };
    match navigation::prepare_rename(world, id, off) {
        Some(r) => ok(PrepareRenameResponse::Range(convert::range(data, r))),
        None => ok(Value::Null),
    }
}

fn rename(world: &World, p: RenameParams) -> HResult {
    let Some((id, _, off)) = at(world, &p.text_document_position) else {
        return ok(Value::Null);
    };
    let edits =
        navigation::rename(world, id, off, &p.new_name).map_err(HandlerError::InvalidParams)?;
    let mut changes: std::collections::HashMap<Url, Vec<TextEdit>> = Default::default();
    for (file, range, text) in edits {
        let Some(f) = world.file(file) else { continue };
        let Some(uri) = convert::url(&f.path) else {
            continue;
        };
        changes.entry(uri).or_default().push(TextEdit {
            range: convert::range(f, range),
            new_text: text,
        });
    }
    ok(WorkspaceEdit {
        changes: Some(changes),
        ..WorkspaceEdit::default()
    })
}

#[derive(Serialize, Deserialize)]
struct LensData {
    uri: Url,
    file: u32,
    index: u32,
    /// `true` for the trust lens, `false` for the reference count.
    #[serde(default)]
    trust: bool,
}

fn code_lens(world: &World, settings: &Settings, p: CodeLensParams) -> HResult {
    if !settings.code_lens {
        return ok(Value::Null);
    }
    let Some((id, data)) = file_of(world, &p.text_document.uri) else {
        return ok(Value::Null);
    };
    let graph = settings.trust_lens.then(|| world.dep_graph());
    let mut lenses = Vec::new();
    for (i, s) in data.symbols.symbols.iter().enumerate() {
        if matches!(s.kind, SK::ModuleExtension | SK::Selector | SK::Module) {
            continue;
        }
        let sid = SymbolId {
            file: id,
            index: i as u32,
        };
        let lens = |trust: bool| CodeLens {
            range: convert::range(data, s.name_range),
            command: None,
            data: serde_json::to_value(LensData {
                uri: p.text_document.uri.clone(),
                file: id.0,
                index: i as u32,
                trust,
            })
            .ok(),
        };
        lenses.push(lens(false));
        if graph.as_ref().is_some_and(|g| g.is_proved(world, sid)) {
            lenses.push(lens(true));
        }
    }
    ok(lenses)
}

fn code_lens_resolve(world: &World, mut lens: CodeLens) -> HResult {
    let Some(d) = lens
        .data
        .clone()
        .and_then(|d| serde_json::from_value::<LensData>(d).ok())
    else {
        return ok(lens);
    };
    let id = SymbolId {
        file: FileId(d.file),
        index: d.index,
    };
    if d.trust {
        let g = world.dep_graph();
        let t = deps::trust(world, &g, id, &world.project.assumptions);
        lens.command = Some(Command {
            title: format!("rests on: {}", t.summary()),
            command: "athena.showTrust".to_string(),
            arguments: Some(vec![
                serde_json::to_value(&d.uri).unwrap_or(Value::Null),
                serde_json::to_value(lens.range.start).unwrap_or(Value::Null),
            ]),
        });
        return ok(lens);
    }
    let refs = navigation::references_of(world, &analysis::resolve::Def::Global(id), false, None);
    let title = match refs.len() {
        0 => "no references".to_string(),
        1 => "1 reference".to_string(),
        n => format!("{n} references"),
    };
    let locs = locations(world, &refs);
    lens.command = Some(Command {
        title,
        command: "athena.showReferences".to_string(),
        arguments: Some(vec![
            serde_json::to_value(&d.uri).unwrap_or(Value::Null),
            serde_json::to_value(lens.range.start).unwrap_or(Value::Null),
            serde_json::to_value(locs).unwrap_or(Value::Null),
        ]),
    });
    ok(lens)
}

fn semantic_tokens(world: &World, p: SemanticTokensParams) -> HResult {
    let Some((id, data)) = file_of(world, &p.text_document.uri) else {
        return ok(Value::Null);
    };
    let mut out = Vec::new();
    let (mut prev_line, mut prev_col) = (0u32, 0u32);
    for t in semantic::semantic_tokens(world, id) {
        let start = convert::position(data, t.range.start());
        let end = convert::position(data, t.range.end());
        if end.line != start.line {
            continue;
        }
        let delta_line = start.line - prev_line;
        let delta_start = if delta_line == 0 {
            start.character - prev_col
        } else {
            start.character
        };
        out.push(SemanticToken {
            delta_line,
            delta_start,
            length: end.character - start.character,
            token_type: t.ty,
            token_modifiers_bitset: t.modifiers,
        });
        prev_line = start.line;
        prev_col = start.character;
    }
    ok(SemanticTokensResult::Tokens(SemanticTokens {
        result_id: None,
        data: out,
    }))
}

fn syntax_tree(world: &World, p: TextDocumentIdentifier) -> HResult {
    let Some((_, data)) = file_of(world, &p.uri) else {
        return ok(String::new());
    };
    let mut s = format!("{:#?}", data.root());
    for (r, e) in &data.errors {
        s.push_str(&format!("error {r:?}: {e}\n"));
    }
    ok(s)
}

fn global_at(world: &World, p: &TextDocumentPositionParams) -> Option<SymbolId> {
    let (id, _, off) = at(world, p)?;
    navigation::defs_at(world, id, off)
        .into_iter()
        .find_map(|d| match d {
            analysis::resolve::Def::Global(s) => Some(s),
            _ => None,
        })
}

fn symbol_location(world: &World, id: SymbolId) -> Option<Location> {
    let s = world.symbol(id)?;
    convert::location(world, id.file, s.name_range)
}

fn call_item(world: &World, id: SymbolId) -> Option<CallHierarchyItem> {
    let s = world.symbol(id)?;
    let f = world.file(id.file)?;
    Some(CallHierarchyItem {
        name: s.qualified.clone(),
        kind: lsp_symbol_kind(s.kind),
        tags: None,
        detail: Some(format!("{} · {}", s.kind.describe(), f.file_name())),
        uri: convert::url(&f.path)?,
        range: convert::range(f, s.range.cover(s.name_range)),
        selection_range: convert::range(f, s.name_range),
        data: Some(serde_json::json!({ "file": id.file.0, "index": id.index })),
    })
}

fn item_symbol(item: &CallHierarchyItem) -> Option<SymbolId> {
    let d = item.data.as_ref()?;
    Some(SymbolId {
        file: FileId(d.get("file")?.as_u64()? as u32),
        index: d.get("index")?.as_u64()? as u32,
    })
}

fn call_prepare(world: &World, p: CallHierarchyPrepareParams) -> HResult {
    let Some(id) = global_at(world, &p.text_document_position_params) else {
        return ok(Value::Null);
    };
    ok(call_item(world, id).into_iter().collect::<Vec<_>>())
}

/// Groups edges by the symbol on the other side, keeping the ranges that lie in `file_of_ranges`
/// (the ranges of a call item must be in the document of the caller).
fn grouped(
    edges: &[deps::Edge],
    other: impl Fn(&deps::Edge) -> SymbolId,
) -> Vec<(SymbolId, Vec<deps::Edge>)> {
    let mut map: rustc_hash::FxHashMap<SymbolId, Vec<deps::Edge>> = Default::default();
    for e in edges {
        map.entry(other(e)).or_default().push(*e);
    }
    let mut v: Vec<_> = map.into_iter().collect();
    v.sort_by_key(|(id, _)| *id);
    v
}

fn call_incoming(world: &World, p: CallHierarchyIncomingCallsParams) -> HResult {
    let Some(id) = item_symbol(&p.item) else {
        return ok(Value::Null);
    };
    let g = world.dep_graph();
    let edges = g.incoming.get(&id).cloned().unwrap_or_default();
    let out: Vec<CallHierarchyIncomingCall> = grouped(&edges, |e| e.owner)
        .into_iter()
        .filter(|(owner, _)| *owner != id)
        .filter_map(|(owner, es)| {
            let from = call_item(world, owner)?;
            let ranges = es
                .iter()
                .filter(|e| e.file == owner.file)
                .filter_map(|e| world.file(e.file).map(|f| convert::range(f, e.range)))
                .collect();
            Some(CallHierarchyIncomingCall {
                from,
                from_ranges: ranges,
            })
        })
        .collect();
    ok(out)
}

fn call_outgoing(world: &World, p: CallHierarchyOutgoingCallsParams) -> HResult {
    let Some(id) = item_symbol(&p.item) else {
        return ok(Value::Null);
    };
    let g = world.dep_graph();
    let edges = g.outgoing.get(&id).cloned().unwrap_or_default();
    let out: Vec<CallHierarchyOutgoingCall> = grouped(&edges, |e| e.target)
        .into_iter()
        .filter_map(|(target, es)| {
            let to = call_item(world, target)?;
            let ranges = es
                .iter()
                .filter(|e| e.file == id.file)
                .filter_map(|e| world.file(e.file).map(|f| convert::range(f, e.range)))
                .collect();
            Some(CallHierarchyOutgoingCall {
                to,
                from_ranges: ranges,
            })
        })
        .collect();
    ok(out)
}

fn trust_req(world: &World, p: TextDocumentPositionParams) -> HResult {
    let Some(id) = global_at(world, &p) else {
        return ok(Value::Null);
    };
    let g = world.dep_graph();
    let t = deps::trust(world, &g, id, &world.project.assumptions);
    let mut items = Vec::new();
    for (a, class, label) in &t.asserts {
        let group = match (class, label) {
            (deps::AssertClass::Listed, Some(l)) => format!("assumption {l}"),
            (deps::AssertClass::DatatypeAxioms, _) => "datatype axioms".to_string(),
            _ => "other assert".to_string(),
        };
        if let (Some(s), Some(loc)) = (world.symbol(*a), symbol_location(world, *a)) {
            items.push(serde_json::json!({
                "group": group, "name": s.qualified, "detail": s.detail, "location": loc,
            }));
        }
    }
    for (group, list) in [("force", &t.force), ("external prover", &t.atp)] {
        for (owner, f, r) in list.iter() {
            if let (Some(s), Some(loc)) = (world.symbol(*owner), convert::location(world, *f, *r)) {
                items.push(serde_json::json!({
                    "group": group, "name": format!("in {}", s.qualified), "detail": "", "location": loc,
                }));
            }
        }
    }
    let name = world
        .symbol(id)
        .map(|s| s.qualified.clone())
        .unwrap_or_default();
    ok(serde_json::json!({
        "name": name,
        "summary": t.summary(),
        "reached": t.reached,
        "assumptionsFile": world.project.assumptions_file.as_ref().map(|p| p.display().to_string()),
        "items": items,
    }))
}

fn unused_req(world: &World) -> HResult {
    let g = world.dep_graph();
    let items: Vec<Value> = deps::unused(world, &g)
        .into_iter()
        .filter_map(|id| {
            let s = world.symbol(id)?;
            let f = world.file(id.file)?;
            let loc = symbol_location(world, id)?;
            let exported = world
                .project
                .counterparts(&s.qualified, &stem_of(f))
                .is_some();
            Some(serde_json::json!({
                "name": s.qualified,
                "kind": s.kind.describe(),
                "file": f.file_name(),
                "line": f.line_index.line_col(&f.text, s.name_range.start()).line + 1,
                "exported": exported,
                "location": loc,
            }))
        })
        .collect();
    ok(items)
}

fn counterparts_req(world: &World, p: TextDocumentPositionParams) -> HResult {
    let Some(id) = global_at(world, &p) else {
        return ok(Value::Null);
    };
    let Some(s) = world.symbol(id) else {
        return ok(Value::Null);
    };
    let stem = world.file(id.file).map(|f| stem_of(f)).unwrap_or_default();
    let Some((line, cps)) = world.project.counterparts(&s.qualified, &stem) else {
        return ok(serde_json::json!({ "name": s.qualified, "items": [] }));
    };
    let loc = |path: &std::path::Path, line: u32| {
        convert::url(path).map(|u| {
            Location::new(
                u,
                Range::new(Position::new(line, 0), Position::new(line, 0)),
            )
        })
    };
    let items: Vec<Value> = cps
        .iter()
        .map(|c| {
            serde_json::json!({
                "form": c.form.name(),
                "name": c.name,
                "location": c.location.as_ref().and_then(|(p, l)| loc(p, *l)),
            })
        })
        .collect();
    let contract = world
        .project
        .contract_file
        .as_ref()
        .and_then(|p| loc(p, line));
    ok(serde_json::json!({ "name": s.qualified, "contract": contract, "items": items }))
}

fn proof_context_req(world: &World, p: TextDocumentPositionParams) -> HResult {
    let Some((id, _, off)) = at(world, &p) else {
        return ok(Value::Null);
    };
    let items: Vec<Value> = context::proof_context(world, id, off)
        .into_iter()
        .filter_map(|e| {
            let loc = convert::location(world, e.file, e.range)?;
            Some(serde_json::json!({
                "kind": e.kind.name(),
                "name": e.name,
                "via": e.via,
                "text": e.text,
                "location": loc,
            }))
        })
        .collect();
    let name = world.file(id).map(|f| f.file_name()).unwrap_or_default();
    ok(serde_json::json!({ "file": name, "items": items }))
}

fn stem_of(f: &FileData) -> String {
    f.path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}
