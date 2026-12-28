//! The server's state and main loop.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::thread;

use crossbeam_channel::{Receiver, Sender, select};
use folio::diag::Files;
use folio::loader::{self, LoadError, Loader, ProjectErrors};
use folio::{Diagnostic, FontCache, Manifest, World};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{self as note, Notification as _};
use lsp_types::request::{self as req, Request as _};
use lsp_types::{self as lsp, Uri};

use crate::convert::{self, Encoding, LineIndex, Uris};
use crate::{Error, Event, Hook, Options, Outcome};

/// Messages to log, with their kinds.
type Messages = Vec<(lsp::MessageType, String)>;

/// The command that starts the preview and answers its address.
const PREVIEW_COMMAND: &str = "folio.preview";

/// Whether a command's argument names a place as a code action does.
fn is_place(argument: &serde_json::Value) -> bool {
    argument.get("uri").is_some_and(|u| u.is_string())
        && argument.get("position").is_some_and(|p| p.is_object())
        && argument.get("revision").is_some_and(|r| r.is_u64())
}

/// The command that checks the move of a local override into an id rule
/// and, when `folio promote` would make it, asks the client to apply its
/// edit (`workspace/applyEdit`): the code action of a client that does not
/// resolve code actions (D-639-1).
const PROMOTE_COMMAND: &str = "folio.promote";

/// The notification that shows the editor's cursor in the preview.
const REVEAL: &str = "folio/reveal";

/// The request that answers the local overrides of the last check, of the
/// whole project or of one file (SPEC §5.4, §12.3).
const OVERRIDES: &str = "folio/overrides";

/// The request that answers the text of an element's schema page, which
/// go-to-definition names for an element no file declares (SPEC §12.3).
const SCHEMA: &str = "folio/schema";

/// The URI scheme of the schema pages of elements no file declares: the
/// built-in elements and those of native components.
const SCHEMA_SCHEME: &str = "folio-schema";

/// The request that answers why each computed property of the element at
/// a position has its value, in a build (SPEC §5.1, §12.3).
const STYLES: &str = "folio/styles";

/// Runs the server on a connection until the client shuts it down or goes
/// away: answers `initialize`, then handles messages. The caller joins the
/// connection's I/O threads after.
pub fn run(connection: &Connection, options: Options) -> Result<(), Error> {
    let (id, params) = connection.initialize_start()?;
    let params: lsp::InitializeParams = serde_json::from_value(params)
        .map_err(|e| Error(format!("the `initialize` request is not valid: {e}")))?;
    let encoding = Encoding::choose(
        params
            .capabilities
            .general
            .as_ref()
            .and_then(|general| general.position_encodings.as_deref()),
    );
    let prepares_renames = params
        .capabilities
        .text_document
        .as_ref()
        .and_then(|t| t.rename.as_ref())
        .and_then(|r| r.prepare_support)
        .unwrap_or(false);
    let capabilities = lsp::ServerCapabilities {
        position_encoding: Some(encoding.kind()),
        text_document_sync: Some(lsp::TextDocumentSyncCapability::Options(
            lsp::TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(lsp::TextDocumentSyncKind::INCREMENTAL),
                save: Some(lsp::TextDocumentSyncSaveOptions::Supported(true)),
                ..lsp::TextDocumentSyncOptions::default()
            },
        )),
        code_action_provider: Some(lsp::CodeActionProviderCapability::Options(
            lsp::CodeActionOptions {
                resolve_provider: Some(true),
                ..lsp::CodeActionOptions::default()
            },
        )),
        definition_provider: Some(lsp::OneOf::Left(true)),
        hover_provider: Some(lsp::HoverProviderCapability::Simple(true)),
        completion_provider: Some(lsp::CompletionOptions {
            trigger_characters: Some(
                ["#", "@", ".", "$", "{", "(", "[", "=", "\"", ":"]
                    .map(String::from)
                    .to_vec(),
            ),
            ..lsp::CompletionOptions::default()
        }),
        // Rename options only for a client that prepares renames.
        rename_provider: Some(if prepares_renames {
            lsp::OneOf::Right(lsp::RenameOptions {
                prepare_provider: Some(true),
                work_done_progress_options: lsp::WorkDoneProgressOptions::default(),
            })
        } else {
            lsp::OneOf::Left(true)
        }),
        execute_command_provider: Some(lsp::ExecuteCommandOptions {
            commands: vec![PREVIEW_COMMAND.into(), PROMOTE_COMMAND.into()],
            ..lsp::ExecuteCommandOptions::default()
        }),
        ..lsp::ServerCapabilities::default()
    };
    let result = lsp::InitializeResult {
        capabilities,
        server_info: Some(lsp::ServerInfo {
            name: "folio".into(),
            version: Some(folio::VERSION.into()),
        }),
    };
    let result = serde_json::to_value(result).expect("the result serialises");
    connection.initialize_finish(id, result)?;

    let (results_tx, results_rx) = crossbeam_channel::unbounded();
    let (clicks_tx, clicks_rx) = crossbeam_channel::unbounded();
    let show_document = params
        .capabilities
        .window
        .as_ref()
        .and_then(|w| w.show_document.as_ref())
        .is_some_and(|s| s.support);
    let resolves_edits = params
        .capabilities
        .text_document
        .as_ref()
        .and_then(|t| t.code_action.as_ref())
        .and_then(|c| c.resolve_support.as_ref())
        .is_some_and(|r| r.properties.iter().any(|p| p == "edit"));
    let mut server = Server {
        connection,
        encoding,
        options,
        project: None,
        docs: HashMap::new(),
        revision: 0,
        dirty: false,
        results_tx,
        published: BTreeMap::new(),
        overrides: BTreeMap::new(),
        noticed: BTreeSet::new(),
        request_id: 0,
        watch: Watch::No,
        watched_packages: Vec::new(),
        folders: Vec::new(),
        shut_down: false,
        retry: false,
        preview: None,
        clicks: clicks_tx,
        show_document,
        promotions: (0, Vec::new()),
        resolves_edits,
        applying: Vec::new(),
    };
    server.watch = watch_support(&params);
    #[allow(deprecated)]
    let folders = params
        .workspace_folders
        .iter()
        .flatten()
        .map(|f| &f.uri)
        .chain(&params.root_uri)
        .filter_map(convert::uri_to_path)
        .collect();
    server.folders = folders;
    if let Some(root) = server.initial_root(&params) {
        server.open_project(root);
    }
    let result = server.main_loop(&results_rx, &clicks_rx);
    // The preview's threads stop before the connection goes.
    server.preview = None;
    result
}

/// A file the client has open: its text is the editor's buffer, which may
/// not be saved.
struct Doc {
    uri: Uri,
    version: i32,
    text: String,
}

/// The project the server checks.
struct Project {
    root: PathBuf,
    /// The project directory with links resolved, which paths from the
    /// client may be under instead.
    canonical: PathBuf,
    loader: Loader,
    /// `None` while `folio.toml` or `folio.lock` has errors that keep the
    /// project from loading at all.
    world: Option<World>,
    /// The errors of the manifest or lockfile on disk, which the world did
    /// not take, and the texts they point into.
    errors: Option<ProjectErrors>,
}

impl Project {
    /// The roots in the world of the packages read from outside the
    /// project, with their directories on disk (#1178).
    fn package_dirs(&self) -> Vec<(String, PathBuf)> {
        self.loader
            .package_dirs()
            .map(|(root, dir)| (root.to_owned(), dir.to_path_buf()))
            .collect()
    }

    /// The project path of a path on this machine, if it is inside the
    /// project, or the path in the world of a file of a package read from
    /// outside it (#1178).
    fn project_path(&self, path: &Path) -> Option<String> {
        if let Some(path) = self.loader.package_path(path) {
            return Some(path);
        }
        let rel = match path
            .strip_prefix(&self.root)
            .or_else(|_| path.strip_prefix(&self.canonical))
        {
            Ok(rel) => rel.to_path_buf(),
            Err(_) => path
                .canonicalize()
                .ok()?
                .strip_prefix(&self.canonical)
                .ok()?
                .to_path_buf(),
        };
        let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
        let joined = parts?.join("/");
        (!joined.is_empty()).then_some(joined)
    }
}

/// What a check thread hands back.
struct Done {
    revision: u64,
    /// The diagnostics by project path, or `None` when the check was
    /// cancelled.
    files: Option<BTreeMap<String, Vec<lsp::Diagnostic>>>,
    /// The versions of the open files the check saw, by project path.
    versions: HashMap<String, i32>,
    /// The local overrides the check found, by project path, as
    /// `folio/overrides` answers them.
    overrides: BTreeMap<String, Vec<serde_json::Value>>,
}

struct Server<'a> {
    connection: &'a Connection,
    encoding: Encoding,
    options: Options,
    project: Option<Project>,
    /// The open sources of the project, by project path.
    docs: HashMap<String, Doc>,
    /// The revision of the world: one more for every batch of edits.
    revision: u64,
    /// Whether the world changed since the last check started.
    dirty: bool,
    results_tx: Sender<Done>,
    /// The files that have diagnostics shown, by project path, with the URI
    /// they were published under.
    published: BTreeMap<String, Uri>,
    /// The local overrides of the last check published, by project path.
    overrides: BTreeMap<String, Vec<serde_json::Value>>,
    /// The compiler pins the server gave notice of.
    noticed: BTreeSet<String>,
    request_id: i32,
    /// Whether the client can be asked to report changes on disk, and how.
    watch: Watch,
    /// The directories of the packages outside the project whose changes
    /// the client was asked to report ([`Self::watch_packages`]).
    watched_packages: Vec<PathBuf>,
    /// The client's workspace folders, which file events with a pattern of
    /// [`Watch::Workspace`] are relative to.
    folders: Vec<PathBuf>,
    /// Whether the client asked the server to shut down.
    shut_down: bool,
    /// Whether a check could not be started, to be tried again at the
    /// next message.
    retry: bool,
    /// The browser preview, once the client has started it.
    preview: Option<folio_preview::Preview>,
    /// Where the preview sends clicks on its pages.
    clicks: Sender<folio_preview::Source>,
    /// Whether the client can be asked to show a document.
    show_document: bool,
    /// The promotions the code action checked in the current revision,
    /// with whether `folio promote` would make them.
    promotions: (u64, Vec<Checked>),
    /// Whether the client asks for a code action's edit when it is chosen
    /// (`codeAction/resolve`), so the edit is checked only then.
    resolves_edits: bool,
    /// The `workspace/applyEdit` requests of `folio.promote` whose answers
    /// are awaited, to say when the client did not apply an edit.
    applying: Vec<RequestId>,
}

/// A promotion the code action checked, with whether `folio promote`
/// would make it, or why not.
type Checked = (folio::promote::Promotion, Result<(), String>);

/// How the client can be asked to report changes to files.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Watch {
    /// It cannot.
    No,
    /// With patterns relative to its workspace folders.
    Workspace,
    /// With patterns relative to a directory, the project's.
    Relative,
}

/// How the client can be asked to report changes to files.
fn watch_support(params: &lsp::InitializeParams) -> Watch {
    let Some(caps) = params
        .capabilities
        .workspace
        .as_ref()
        .and_then(|w| w.did_change_watched_files.as_ref())
    else {
        return Watch::No;
    };
    match (caps.dynamic_registration, caps.relative_pattern_support) {
        (Some(true), Some(true)) => Watch::Relative,
        (Some(true), _) => Watch::Workspace,
        _ => Watch::No,
    }
}

impl Server<'_> {
    fn main_loop(
        &mut self,
        results: &Receiver<Done>,
        clicks: &Receiver<folio_preview::Source>,
    ) -> Result<(), Error> {
        loop {
            // Edits that arrived together are applied before checking.
            if self.dirty && self.connection.receiver.is_empty() {
                self.check();
            }
            select! {
                recv(self.connection.receiver) -> message => {
                    let Ok(message) = message else { return Ok(()) };
                    if std::mem::take(&mut self.retry) {
                        self.dirty = true;
                    }
                    match message {
                        Message::Request(request) => {
                            if request.method == req::Shutdown::METHOD {
                                // Nothing more is done until `exit`.
                                self.shut_down = true;
                                self.dirty = false;
                                self.retry = false;
                                self.send(Response::new_ok(request.id, ()));
                            } else if self.shut_down {
                                self.send(Response::new_err(
                                    request.id,
                                    ErrorCode::InvalidRequest as i32,
                                    "the server is shutting down".into(),
                                ));
                            } else {
                                self.request(request);
                            }
                        }
                        Message::Notification(notification) => {
                            if notification.method == note::Exit::METHOD {
                                // The protocol asks for a failure when the
                                // client exits without shutting down.
                                return match self.shut_down {
                                    true => Ok(()),
                                    false => Err(Error("the client exited without shutting the server down".into())),
                                };
                            }
                            if !self.shut_down {
                                self.notification(notification);
                            }
                        }
                        Message::Response(response) => self.response(response),
                    }
                }
                recv(results) -> done => {
                    if let Ok(done) = done {
                        self.done(done);
                    }
                }
                recv(clicks) -> source => {
                    if let Ok(source) = source && !self.shut_down {
                        self.show_source(&source);
                    }
                }
            }
        }
    }

    fn emit(&self, event: Event) {
        if let Some(hook) = &self.options.on_event {
            hook(&event);
        }
    }

    fn send(&self, message: impl Into<Message>) {
        // A client that went away is noticed by the main loop.
        let _ = self.connection.sender.send(message.into());
    }

    fn notify<N: lsp_types::notification::Notification>(&self, params: N::Params) {
        self.send(Notification::new(N::METHOD.into(), params));
    }

    fn show(&self, typ: lsp::MessageType, message: String) {
        self.notify::<note::ShowMessage>(lsp::ShowMessageParams { typ, message });
    }

    fn log(&self, typ: lsp::MessageType, message: String) {
        self.notify::<note::LogMessage>(lsp::LogMessageParams { typ, message });
    }

    fn request(&mut self, request: Request) {
        if request.method == req::ExecuteCommand::METHOD {
            let id = request.id.clone();
            let response =
                match request.extract::<lsp::ExecuteCommandParams>(req::ExecuteCommand::METHOD) {
                    Ok((_, params)) if params.command == PREVIEW_COMMAND => {
                        match self.start_preview(params.arguments.first()) {
                            Ok(url) => Response::new_ok(id, serde_json::json!({ "url": url })),
                            Err(message) => {
                                Response::new_err(id, ErrorCode::RequestFailed as i32, message)
                            }
                        }
                    }
                    Ok((_, params)) if params.command == PROMOTE_COMMAND => {
                        match params.arguments.first().filter(|a| is_place(a)) {
                            Some(place) => {
                                self.promote_command(place);
                                Response::new_ok(id, serde_json::Value::Null)
                            }
                            None => Response::new_err(
                                id,
                                ErrorCode::InvalidParams as i32,
                                format!(
                                    "`{PROMOTE_COMMAND}` takes the place its code action names: \
                                     `uri`, `position` and `revision`"
                                ),
                            ),
                        }
                    }
                    Ok((_, params)) => Response::new_err(
                        id,
                        ErrorCode::InvalidParams as i32,
                        format!("there is no command `{}`", params.command),
                    ),
                    Err(e) => Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
                };
            self.send(response);
            return;
        }
        if request.method == req::CodeActionRequest::METHOD {
            let response = self.code_action(request);
            self.send(response);
            return;
        }
        if request.method == req::CodeActionResolveRequest::METHOD {
            let response = self.resolve_code_action(request);
            self.send(response);
            return;
        }
        if request.method == req::PrepareRenameRequest::METHOD {
            let response = self.prepare_rename(request);
            self.send(response);
            return;
        }
        if request.method == req::Rename::METHOD {
            let response = self.rename(request);
            self.send(response);
            return;
        }
        if request.method == req::HoverRequest::METHOD {
            let response = self.hover(request);
            self.send(response);
            return;
        }
        if request.method == req::Completion::METHOD {
            let response = self.completion(request);
            self.send(response);
            return;
        }
        if request.method == req::GotoDefinition::METHOD {
            let response = self.definition(request);
            self.send(response);
            return;
        }
        if request.method == SCHEMA {
            let response = self.schema(&request);
            self.send(response);
            return;
        }
        if request.method == STYLES {
            let response = self.styles(&request);
            self.send(response);
            return;
        }
        if request.method == OVERRIDES {
            let response = self.overrides(&request);
            self.send(response);
            return;
        }
        self.send(Response::new_err(
            request.id,
            ErrorCode::MethodNotFound as i32,
            format!("`{}` is not supported", request.method),
        ));
    }

    /// Answers `textDocument/codeAction`: the quick fixes of the
    /// diagnostics in the request's context, from their `data`; and at a
    /// local override, the action
    /// that moves it into an id rule of the overrides sheet, as `folio
    /// promote` does (SPEC §5.4); a quick fix of strict mode's error there
    /// (SPEC §5.5). Like `folio promote`, it makes the move only when the
    /// output stays the same ([`Self::promotion_check`]), checked when the
    /// action is chosen, never when it is offered, as the cursor moves:
    /// when the client resolves it, its edit; otherwise the command
    /// `folio.promote`, which applies the edit (D-639-1).
    // `WorkspaceEdit::changes` is keyed by `Uri`, whose parsed parts are
    // cached inside it; the key is never changed while in the map.
    #[allow(clippy::mutable_key_type)]
    fn code_action(&mut self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request.extract::<lsp::CodeActionParams>(req::CodeActionRequest::METHOD)
        {
            Ok((_, params)) => params,
            Err(e) => {
                return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string());
            }
        };
        // The fixes of the diagnostics the client hands back, which the
        // server put in their `data`: declaring a component, for one.
        let mut actions: Vec<lsp::CodeActionOrCommand> = params
            .context
            .diagnostics
            .iter()
            .flat_map(convert::quick_fixes)
            .map(lsp::CodeActionOrCommand::CodeAction)
            .collect();
        let uri = &params.text_document.uri;
        let Some(promotion) = self.promotion_at(uri, params.range.start) else {
            return Response::new_ok(id, actions);
        };
        // The files it edits are known before it is checked.
        if self.workspace_edit(&promotion.files).is_none() {
            return Response::new_ok(id, actions);
        }
        let title = "Move to an id rule in the overrides sheet";
        let place = serde_json::json!({
            "uri": uri,
            "position": params.range.start,
            "revision": self.revision,
        });
        let strict: Vec<lsp::Diagnostic> = params
            .context
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(lsp::NumberOrString::String(folio::STRICT_MODE.into())))
            .cloned()
            .collect();
        let action = lsp::CodeAction {
            title: title.into(),
            kind: Some(if strict.is_empty() {
                lsp::CodeActionKind::REFACTOR_REWRITE
            } else {
                lsp::CodeActionKind::QUICKFIX
            }),
            diagnostics: (!strict.is_empty()).then_some(strict),
            command: (!self.resolves_edits).then(|| lsp::Command {
                title: title.into(),
                command: PROMOTE_COMMAND.into(),
                arguments: Some(vec![place.clone()]),
            }),
            data: self.resolves_edits.then_some(place),
            ..lsp::CodeAction::default()
        };
        actions.push(lsp::CodeActionOrCommand::CodeAction(action));
        Response::new_ok(id, actions)
    }

    /// Answers `codeAction/resolve` for the action of [`Self::code_action`]:
    /// its edit, if `folio promote` would make it, or no edit, with a
    /// message that says why not.
    fn resolve_code_action(&mut self, request: Request) -> Response {
        let id = request.id.clone();
        let mut action =
            match request.extract::<lsp::CodeAction>(req::CodeActionResolveRequest::METHOD) {
                Ok((_, action)) => action,
                Err(e) => {
                    return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string());
                }
            };
        // A quick fix comes with its edit and nothing to resolve; only
        // the promotion carries the place it moves in `data`.
        if let Some(place) = action.data.take() {
            action.edit = self.checked_edit(Some(&place));
        }
        Response::new_ok(id, action)
    }

    /// Runs the command `folio.promote` of [`Self::code_action`]: checks
    /// the move, and asks the client to apply its edit.
    fn promote_command(&mut self, place: &serde_json::Value) {
        let Some(edit) = self.checked_edit(Some(place)) else {
            return;
        };
        self.request_id += 1;
        self.applying.push(self.request_id.into());
        self.send(Request::new(
            self.request_id.into(),
            req::ApplyWorkspaceEdit::METHOD.into(),
            lsp::ApplyWorkspaceEditParams {
                label: Some("Move to an id rule in the overrides sheet".into()),
                edit,
            },
        ));
    }

    /// Handles a response of the client: one to `workspace/applyEdit` that
    /// says the edit was not applied is said to the user.
    fn response(&mut self, response: Response) {
        let Some(at) = self.applying.iter().position(|id| *id == response.id) else {
            return;
        };
        self.applying.swap_remove(at);
        let why = match response.response_result {
            Ok(result) => match serde_json::from_value::<lsp::ApplyWorkspaceEditResponse>(result) {
                Ok(answer) if answer.applied => return,
                Ok(answer) => answer.failure_reason,
                Err(_) => None,
            },
            Err(error) => Some(error.message),
        };
        self.show(
            lsp::MessageType::WARNING,
            match why {
                Some(why) => format!("Folio: the editor did not move the override: {why}"),
                None => "Folio: the editor did not move the override".into(),
            },
        );
    }

    /// The edit of the move of the override at a place that a code action
    /// names, if `folio promote` would make it; otherwise none, with a
    /// message that says why not.
    fn checked_edit(&mut self, place: Option<&serde_json::Value>) -> Option<lsp::WorkspaceEdit> {
        let revision = self.revision;
        // The place names an override only in the revision it was offered in.
        let place = place.and_then(|data| {
            (data.get("revision")?.as_u64()? == revision).then_some(())?;
            let uri: Uri = serde_json::from_value(data.get("uri")?.clone()).ok()?;
            let position: lsp::Position =
                serde_json::from_value(data.get("position")?.clone()).ok()?;
            Some((uri, position))
        });
        let promotion = place.and_then(|(uri, position)| self.promotion_at(&uri, position));
        let Some(promotion) = promotion else {
            self.show(
                lsp::MessageType::WARNING,
                "Folio: the document changed since the action was offered: ask for it again".into(),
            );
            return None;
        };
        match self.promotion_check(&promotion) {
            Ok(()) => self.workspace_edit(&promotion.files),
            Err(message) => {
                self.show(
                    lsp::MessageType::WARNING,
                    format!("Folio: the override was not moved: {message}"),
                );
                None
            }
        }
    }

    /// The promotion of the local override at a place in a document.
    fn promotion_at(
        &self,
        uri: &Uri,
        position: lsp::Position,
    ) -> Option<folio::promote::Promotion> {
        let project = self.project.as_ref()?;
        let world = project.world.as_ref()?;
        let path = convert::uri_to_path(uri).and_then(|path| project.project_path(&path))?;
        let source = world.source(&path)?;
        let byte = LineIndex::new(source.text()).offset(position, self.encoding);
        folio::promote::promote_at(world, &path, byte, &folio::promote::PromoteTo::Id).ok()
    }

    /// Edits of files, by project path, as the client applies them, if
    /// every file they edit is in the world: a promotion's or a rename's.
    // See `code_action`.
    #[allow(clippy::mutable_key_type)]
    fn workspace_edit<P: AsRef<str>>(
        &self,
        files: &[(P, folio::rename::Edits)],
    ) -> Option<lsp::WorkspaceEdit> {
        let project = self.project.as_ref()?;
        let world = project.world.as_ref()?;
        let open: HashMap<String, Uri> = self
            .docs
            .iter()
            .map(|(path, doc)| (path.clone(), doc.uri.clone()))
            .collect();
        let packages = project.package_dirs();
        let uris = Uris {
            root: &project.root,
            open: &open,
            packages: &packages,
        };
        let mut changes: HashMap<Uri, Vec<lsp::TextEdit>> = HashMap::new();
        for (file, edits) in files {
            let file = file.as_ref();
            let (uri, text) = (uris.get(file)?, world.source(file)?);
            let index = LineIndex::new(text.text());
            changes
                .entry(uri)
                .or_default()
                .extend(edits.iter().map(|edit| {
                    lsp::TextEdit::new(
                        index.range(edit.range.clone(), self.encoding),
                        edit.text.to_string(),
                    )
                }));
        }
        Some(lsp::WorkspaceEdit {
            changes: Some(changes),
            ..lsp::WorkspaceEdit::default()
        })
    }

    /// Whether `folio promote` would make a promotion: whether it leaves
    /// every build's output as it was (`folio::promote::check`), or why
    /// not. The answer is kept for the revision. Checking makes the edits
    /// in the world and takes them back, which cancels a check in
    /// progress, so the world is checked again.
    fn promotion_check(&mut self, promotion: &folio::promote::Promotion) -> Result<(), String> {
        if self.promotions.0 != self.revision {
            self.promotions = (self.revision, Vec::new());
        }
        if let Some((_, result)) = self.promotions.1.iter().find(|(p, _)| p == promotion) {
            return result.clone();
        }
        let Some(world) = self.world_mut() else {
            return Err("the project is not loaded".into());
        };
        let result = folio::promote::check(world, promotion).map_err(|e| e.to_string());
        self.promotions.1.push((promotion.clone(), result.clone()));
        self.dirty = true;
        result
    }

    /// The project path of a source the client names and the byte of a
    /// position in its text, as the world has it: the editor's buffer
    /// where the file is open.
    fn place(&self, uri: &Uri, position: lsp::Position) -> Result<(String, usize), String> {
        let project = self.project.as_ref().ok_or("no Folio project is open")?;
        let world = project.world.as_ref().ok_or("the project is not loaded")?;
        let path = convert::uri_to_path(uri)
            .and_then(|path| project.project_path(&path))
            .ok_or_else(|| format!("`{}` is not a file of the project", uri.as_str()))?;
        let source = world
            .source(&path)
            .ok_or_else(|| format!("`{path}` is not a source of the project"))?;
        let byte = LineIndex::new(source.text()).offset(position, self.encoding);
        Ok((path, byte))
    }

    /// Answers `textDocument/prepareRename`: the name of the label at the
    /// position, which the editor offers to rename, or why there is none
    /// to rename there (SPEC §12.3).
    fn prepare_rename(&self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request
            .extract::<lsp::TextDocumentPositionParams>(req::PrepareRenameRequest::METHOD)
        {
            Ok((_, params)) => params,
            Err(e) => return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
        };
        let found = self
            .place(&params.text_document.uri, params.position)
            .and_then(|(path, byte)| {
                let world = self.project.as_ref().and_then(|p| p.world.as_ref());
                let world = world.ok_or("the project is not loaded")?;
                let (label, range) = folio::rename::label_at(world, &path, byte)
                    .ok_or_else(|| folio::rename::RenameError::NoLabel.to_string())?;
                let text = world.source(&path).expect("a source of the world");
                let range = LineIndex::new(text.text()).range(range, self.encoding);
                Ok(lsp::PrepareRenameResponse::RangeWithPlaceholder {
                    range,
                    placeholder: label.to_string(),
                })
            });
        match found {
            Ok(answer) => Response::new_ok(id, answer),
            Err(message) => Response::new_err(id, ErrorCode::RequestFailed as i32, message),
        }
    }

    /// Answers `textDocument/rename`: the edits that rename the label at
    /// the position in every content file and stylesheet of the project,
    /// or why it cannot be renamed so (`folio::rename`, D-1154-1).
    fn rename(&self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request.extract::<lsp::RenameParams>(req::Rename::METHOD) {
            Ok((_, params)) => params,
            Err(e) => return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
        };
        let place = &params.text_document_position;
        let edit = self
            .place(&place.text_document.uri, place.position)
            .and_then(|(path, byte)| {
                let world = self.project.as_ref().and_then(|p| p.world.as_ref());
                let world = world.ok_or("the project is not loaded")?;
                let renamed = folio::rename::rename(world, &path, byte, &params.new_name)
                    .map_err(|e| e.to_string())?;
                self.workspace_edit(&renamed.files).ok_or_else(|| {
                    "a file the label is written in cannot be named to the editor".into()
                })
            });
        match edit {
            Ok(edit) => Response::new_ok(id, edit),
            Err(message) => Response::new_err(id, ErrorCode::RequestFailed as i32, message),
        }
    }

    /// Answers `textDocument/definition` (SPEC §12.3): from an element's
    /// call or a selector's element name, the element's declaration in a
    /// file of the project or a package, or its schema page
    /// (`folio-schema:`) where no file declares it; from a reference to a
    /// label, or an id selector, where the label is written; from a token's
    /// use (`$accent`, `tok.accent`), its definitions. An empty answer
    /// where there is nothing to go to.
    fn definition(&self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request.extract::<lsp::GotoDefinitionParams>(req::GotoDefinition::METHOD)
        {
            Ok((_, params)) => params,
            Err(e) => return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
        };
        let place = &params.text_document_position_params;
        let found = self
            .place(&place.text_document.uri, place.position)
            .map(|(path, byte)| {
                let Some(world) = self.project.as_ref().and_then(|p| p.world.as_ref()) else {
                    return Vec::new();
                };
                folio::definition::definition(world, &path, byte)
                    .iter()
                    .filter_map(|target| self.location(world, target))
                    .collect::<Vec<_>>()
            });
        // Outside the project, nothing is defined.
        let locations = found.unwrap_or_default();
        Response::new_ok(id, lsp::GotoDefinitionResponse::Array(locations))
    }

    /// Answers `textDocument/hover` (SPEC §12.3): the documentation of the
    /// element, field, property, token or label at the position, in
    /// Markdown ([`folio::hover`]); `null` where nothing documented is.
    fn hover(&self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request.extract::<lsp::HoverParams>(req::HoverRequest::METHOD) {
            Ok((_, params)) => params,
            Err(e) => return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
        };
        let place = &params.text_document_position_params;
        let found = self
            .place(&place.text_document.uri, place.position)
            .ok()
            .and_then(|(path, byte)| {
                let world = self.project.as_ref()?.world.as_ref()?;
                let found = folio::hover::hover(world, &path, byte)?;
                let source = world.source(&path)?;
                let range = LineIndex::new(source.text()).range(found.range, self.encoding);
                Some(lsp::Hover {
                    contents: lsp::HoverContents::Markup(lsp::MarkupContent {
                        kind: lsp::MarkupKind::Markdown,
                        value: found.text,
                    }),
                    range: Some(range),
                })
            });
        Response::new_ok(id, found)
    }

    /// Answers `textDocument/completion` (SPEC §12.3): after `#` element
    /// names, inside an element's call its fields, after `@` labels; in a
    /// stylesheet element and part names where a selector stands and
    /// pseudo-classes after its `:`, property
    /// names in a rule's block and, after a property's `:`, its keywords and
    /// the project's tokens ([`folio::complete`]). An empty list elsewhere.
    fn completion(&self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request.extract::<lsp::CompletionParams>(req::Completion::METHOD) {
            Ok((_, params)) => params,
            Err(e) => return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
        };
        let place = &params.text_document_position;
        let items = self
            .place(&place.text_document.uri, place.position)
            .ok()
            .and_then(|(path, byte)| {
                let world = self.project.as_ref()?.world.as_ref()?;
                let found = folio::complete::complete(world, &path, byte)?;
                let source = world.source(&path)?;
                let range = LineIndex::new(source.text()).range(found.range, self.encoding);
                Some(
                    found
                        .items
                        .into_iter()
                        .map(|item| completion_item(item, range))
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or_default();
        Response::new_ok(
            id,
            lsp::CompletionResponse::List(lsp::CompletionList {
                // Incomplete, so that the editor asks again as each
                // character is typed, rather than filtering a list made for
                // an earlier place: what fits a stylesheet changes at `:`,
                // `{` and `-` (#1245).
                is_incomplete: true,
                items,
            }),
        )
    }

    /// Where a definition is, as the client opens it.
    fn location(&self, world: &World, target: &folio::definition::Target) -> Option<lsp::Location> {
        match target {
            folio::definition::Target::Source { path, range } => {
                let project = self.project.as_ref()?;
                let open: HashMap<String, Uri> = self
                    .docs
                    .iter()
                    .map(|(path, doc)| (path.clone(), doc.uri.clone()))
                    .collect();
                let packages = project.package_dirs();
                let uris = Uris {
                    root: &project.root,
                    open: &open,
                    packages: &packages,
                };
                let source = world.source(path)?;
                let range = LineIndex::new(source.text()).range(range.clone(), self.encoding);
                // A package outside the project is in its own directory.
                Some(lsp::Location::new(uris.get(path)?, range))
            }
            folio::definition::Target::Schema(name) => {
                let uri = format!("{SCHEMA_SCHEME}:/{name}.md").parse().ok()?;
                Some(lsp::Location::new(uri, lsp::Range::default()))
            }
            // A kind of place this server does not know yet.
            _ => None,
        }
    }

    /// Answers `folio/schema`: the text of the schema page a `folio-schema:`
    /// URI names (`uri`), in Markdown: the element's kind, component,
    /// fields with their types and defaults, body, counter and reference
    /// word.
    fn schema(&self, request: &Request) -> Response {
        let id = request.id.clone();
        let uri = request.params.get("uri").and_then(|u| u.as_str());
        let name = uri
            .and_then(|uri| uri.strip_prefix(SCHEMA_SCHEME)?.strip_prefix(':'))
            .map(|rest| rest.trim_start_matches('/'))
            .map(|rest| rest.strip_suffix(".md").unwrap_or(rest))
            .filter(|name| !name.is_empty());
        let Some(name) = name else {
            return Response::new_err(
                id,
                ErrorCode::InvalidParams as i32,
                format!("`{SCHEMA}` takes the `uri` of a `{SCHEMA_SCHEME}:` page"),
            );
        };
        let world = self.project.as_ref().and_then(|p| p.world.as_ref());
        match world.and_then(|world| folio::definition::schema_text(world, name)) {
            Some(text) => Response::new_ok(id, serde_json::json!({ "text": text })),
            None => Response::new_err(
                id,
                ErrorCode::RequestFailed as i32,
                format!("the project has no element `{name}`"),
            ),
        }
    }

    /// Answers `folio/styles` (SPEC §12.3): for the element at a position,
    /// in the build the parameters choose (`variant` and `target`, each
    /// optional; the manifest's first build that has them), every computed
    /// property with where its value comes from, the declaration that sets
    /// it and those it overrides, each with its origin, its rule's
    /// selector, specificity, place and whether it is a local override
    /// (SPEC §5.4). `null` where the build styles no element.
    fn styles(&self, request: &Request) -> Response {
        let id = request.id.clone();
        let params = &request.params;
        let place = serde_json::from_value::<lsp::TextDocumentPositionParams>(params.clone());
        let place = match place {
            Ok(place) => place,
            Err(e) => return Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
        };
        // An absent variant is any; `null` is a build of no variant.
        let wanted_variant = params.get("variant").map(|v| v.as_str());
        let wanted_target = params.get("target").map(|v| v.as_str());
        let invalid = |key: &str, ok: bool| (!ok).then(|| format!("`{key}` must be a string"));
        if let Some(message) = invalid(
            "variant",
            params
                .get("variant")
                .is_none_or(|v| v.is_null() || v.is_string()),
        )
        .or_else(|| invalid("target", wanted_target.is_none_or(|t| t.is_some())))
        {
            return Response::new_err(id, ErrorCode::InvalidParams as i32, message);
        }
        let wanted_target = wanted_target.flatten();
        let answer = self
            .place(&place.text_document.uri, place.position)
            .and_then(|(path, byte)| {
                let world = self.project.as_ref().and_then(|p| p.world.as_ref());
                let world = world.ok_or("the project is not loaded")?;
                let build = world
                    .builds()
                    .into_iter()
                    .find(|(variant, target)| {
                        wanted_variant.is_none_or(|w| variant.as_ref().map(|v| v.as_str()) == w)
                            && wanted_target.is_none_or(|w| target.as_str() == w)
                    })
                    .ok_or_else(|| {
                        "the manifest declares no build of that variant and target".to_owned()
                    })?;
                self.explain(world, &build, &path, byte)
            });
        match answer {
            Ok(answer) => Response::new_ok(id, answer),
            Err(message) => Response::new_err(id, ErrorCode::RequestFailed as i32, message),
        }
    }

    /// [`Self::styles`] in a world, for a build and a place.
    fn explain(
        &self,
        world: &World,
        (variant, target): &(Option<folio::Name>, folio::Target),
        path: &str,
        byte: usize,
    ) -> Result<serde_json::Value, String> {
        let failed = |e: folio::Failed| e.to_string();
        let Some(element) =
            folio::explain::element_at(world, *target, variant.as_ref(), path, byte)
                .map_err(failed)?
        else {
            return Ok(serde_json::Value::Null);
        };
        let Some(explanation) =
            folio::explain::explain(world, *target, variant.as_ref(), element.location)
                .map_err(failed)?
        else {
            return Ok(serde_json::Value::Null);
        };
        let project = self.project.as_ref().ok_or("no Folio project is open")?;
        let open: HashMap<String, Uri> = self
            .docs
            .iter()
            .map(|(path, doc)| (path.clone(), doc.uri.clone()))
            .collect();
        let packages = project.package_dirs();
        let uris = Uris {
            root: &project.root,
            open: &open,
            packages: &packages,
        };
        let snapshot = world.snapshot();
        let encoding = self.encoding;
        // The sources declarations are in, with their lines, once each.
        let mut sources: HashMap<String, folio::Source> = HashMap::new();
        let mut locations = Vec::new();
        for entry in &explanation.entries {
            for decl in entry.declaration.iter().chain(&entry.overridden) {
                for span in std::iter::once(decl.span).chain(decl.selector) {
                    if let Some(location) = folio::diag::locate(&snapshot, span.into()) {
                        if !sources.contains_key(location.path.as_str())
                            && let Some(source) = world.source(&location.path)
                        {
                            sources.insert(location.path.to_string(), source);
                        }
                        locations.push((span, location));
                    }
                }
            }
        }
        let indexes: HashMap<&str, LineIndex<'_>> = sources
            .iter()
            .map(|(path, source)| (path.as_str(), LineIndex::new(source.text())))
            .collect();
        let located: HashMap<folio::Span, _> = locations.into_iter().collect();
        // A span's file, range and text, where it is in a file: the base
        // sheet and native components' are in none, and a bundled
        // package's (D-1588-4) is the compiler's, with a text and no place
        // to open.
        let locate = |span: folio::Span| {
            let location = located.get(&span)?;
            let uri = uris.get(&location.path)?;
            let source = sources.get(location.path.as_str())?;
            let text = source.text().get(location.bytes.clone())?.to_owned();
            let range = indexes
                .get(location.path.as_str())?
                .range(location.bytes.clone(), encoding);
            let place = (!world.is_bundled(&location.path)).then_some((uri, range));
            Some((place, text))
        };
        let declaration = |decl: &folio::explain::Declaration| {
            let at = locate(decl.span);
            // As written, or as the compiled rule has it.
            let selector = decl
                .selector
                .and_then(&locate)
                .map(|(_, text)| text)
                .or_else(|| decl.selector_text.as_ref().map(|t| t.to_string()));
            let (place, text) = at.unzip();
            let (uri, range) = place.flatten().unzip();
            serde_json::json!({
                "uri": uri,
                "range": range,
                "text": text,
                "selector": selector,
                "origin": decl.origin.name(),
                "specificity": decl.specificity.map(|s| [s.0, s.1, s.2]),
                "override": decl.is_override(),
                "fits": decl.fits,
            })
        };
        let props = &explanation.properties;
        let properties: Vec<serde_json::Value> = explanation
            .entries
            .iter()
            .map(|entry| {
                let prop = props.get(entry.property);
                let value = match &entry.value {
                    folio::style::Computed::Value(value)
                    | folio::style::Computed::Drawn(value, _) => folio::explain::value_text(value),
                    folio::style::Computed::Template(_) => "render { .. }".into(),
                };
                serde_json::json!({
                    "name": prop.name.to_string(),
                    "group": props.group_name(prop.group),
                    "value": value,
                    "source": match entry.source {
                        folio::explain::PropertySource::Declared => "declared",
                        folio::explain::PropertySource::Inherited => "inherited",
                        folio::explain::PropertySource::Initial => "initial",
                        folio::explain::PropertySource::Manifest => "manifest",
                    },
                    "declaration": entry.declaration.as_ref().map(declaration),
                    "overridden": entry.overridden.iter().map(declaration).collect::<Vec<_>>(),
                })
            })
            .collect();
        let element_uri = uris.get(path);
        let element_range = world
            .source(path)
            .map(|s| LineIndex::new(s.text()).range(element.range.clone(), encoding));
        Ok(serde_json::json!({
            "build": {
                "variant": variant.as_ref().map(|v| v.as_str()),
                "target": target.as_str(),
            },
            "element": {
                "name": element.name.to_string(),
                "label": element.label,
                "uri": element_uri,
                "range": element_range,
            },
            "properties": properties,
            "builds": world
                .builds()
                .iter()
                .map(|(variant, target)| serde_json::json!({
                    "variant": variant.as_ref().map(|v| v.as_str()),
                    "target": target.as_str(),
                }))
                .collect::<Vec<_>>(),
        }))
    }

    /// Answers `folio/overrides`: the local overrides that the last check
    /// published found, in the files of the project, or in the one file
    /// whose `textDocument` the parameters name.
    fn overrides(&self, request: &Request) -> Response {
        let id = request.id.clone();
        let file = request
            .params
            .get("textDocument")
            .and_then(|doc| doc.get("uri"))
            .and_then(|uri| uri.as_str());
        let list: Vec<&serde_json::Value> = match file {
            None => self.overrides.values().flatten().collect(),
            Some(text) => {
                let path = text
                    .parse::<Uri>()
                    .ok()
                    .as_ref()
                    .and_then(convert::uri_to_path)
                    .and_then(|path| self.project.as_ref()?.project_path(&path));
                let Some(path) = path else {
                    return Response::new_err(
                        id,
                        ErrorCode::InvalidParams as i32,
                        format!("`{text}` is not a file of the project"),
                    );
                };
                self.overrides.get(&path).into_iter().flatten().collect()
            }
        };
        Response::new_ok(id, list)
    }

    /// Starts the preview of the project, unless it runs already, and
    /// answers its address. An `externalUri` in the argument is the address
    /// through which the editor reaches the preview when it forwards the
    /// port (`vscode.env.asExternalUri`), which the preview then accepts as
    /// well as its local ones (D-397-1).
    fn start_preview(&mut self, argument: Option<&serde_json::Value>) -> Result<String, String> {
        let external = match argument.and_then(|a| a.get("externalUri")) {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(uri)) => Some(uri.as_str()),
            Some(_) => return Err("`externalUri` is not a string".into()),
        };
        if let Some(preview) = &self.preview {
            if let Some(uri) = external {
                preview.accept_external(uri).map_err(|e| e.to_string())?;
            }
            return Ok(preview.url());
        }
        let Some(project) = &self.project else {
            return Err("no Folio project is open: open a folder that holds `folio.toml`".into());
        };
        let mut options = folio_preview::Options::new(&project.root)
            .system_fonts(self.options.system_fonts.unwrap_or(true));
        if let Some(variant) = argument
            .and_then(|a| a.get("variant"))
            .and_then(|v| v.as_str())
        {
            options = options.variant(variant);
        }
        if let Some(version) = argument
            .and_then(|a| a.get("version"))
            .and_then(|v| v.as_str())
        {
            options = options.version(version);
        }
        let clicks = self.clicks.clone();
        options = options.on_event(move |event| {
            if let folio_preview::Event::Clicked(source) = event {
                let _ = clicks.send(source.clone());
            }
        });
        let preview = folio_preview::Preview::start(options)
            .map_err(|e| format!("cannot start the preview: {e}"))?;
        if let Some(uri) = external {
            preview.accept_external(uri).map_err(|e| e.to_string())?;
        }
        let url = preview.url();
        self.log(
            lsp::MessageType::INFO,
            format!(
                "Folio: the preview of {} is running",
                project.root.display()
            ),
        );
        self.preview = Some(preview);
        Ok(url)
    }

    /// Shows the editor's cursor in the preview (`folio/reveal`).
    fn reveal(&mut self, params: lsp::TextDocumentPositionParams) {
        if self.preview.is_none() {
            return;
        }
        let Some(path) = self.source_path(&params.text_document.uri) else {
            return;
        };
        let Some(project) = &self.project else {
            return;
        };
        // The preview shows the file on disk.
        let file = path
            .split('/')
            .fold(project.root.clone(), |dir, part| dir.join(part));
        let Some(text) = disk_text(&file) else {
            return;
        };
        let at = LineIndex::new(&text).offset(params.position, self.encoding);
        let Some(preview) = &self.preview else {
            return;
        };
        let areas = preview.reveal(&path, at..at);
        self.emit(Event::Revealed {
            path,
            bytes: at..at,
            areas,
        });
    }

    /// Asks the editor to show the source a click in the preview found.
    fn show_source(&mut self, source: &folio_preview::Source) {
        let Some(project) = &self.project else {
            return;
        };
        let location = &source.location;
        // Project paths separate with `/` on every system.
        let file = location
            .path
            .split('/')
            .fold(project.root.clone(), |dir, part| dir.join(part));
        let Some(uri) = convert::path_to_uri(&file) else {
            return;
        };
        // The preview's places are in the text of the file on disk.
        let Some(text) = disk_text(&file) else {
            return;
        };
        let range = LineIndex::new(&text).range(location.bytes.clone(), self.encoding);
        self.emit(Event::ShowSource {
            uri: uri.as_str().to_owned(),
            range,
        });
        if !self.show_document {
            self.log(
                lsp::MessageType::INFO,
                format!(
                    "Folio: the preview shows {}:{}:{}",
                    location.path, location.start.line, location.start.column
                ),
            );
            return;
        }
        self.request_id += 1;
        self.send(Request::new(
            self.request_id.into(),
            req::ShowDocument::METHOD.into(),
            lsp::ShowDocumentParams {
                uri,
                external: Some(false),
                take_focus: Some(true),
                selection: Some(range),
            },
        ));
    }

    /// Asks the client to report changes to every file of the project in
    /// `root`, when it can be asked: the loader reads the files it names
    /// again.
    fn watch_files(&mut self, root: &Path) {
        let glob_pattern = match self.watch {
            Watch::No => return,
            Watch::Workspace => {
                if !self.folders.iter().any(|folder| root.starts_with(folder)) {
                    self.log(
                        lsp::MessageType::WARNING,
                        format!(
                            "Folio: the project in {} is outside the workspace, so changes \
                             made to its files outside the editor are not seen; open the \
                             project's folder as the workspace",
                            root.display()
                        ),
                    );
                }
                lsp::GlobPattern::String("**/*".into())
            }
            Watch::Relative => match convert::path_to_uri(root) {
                Some(base) => lsp::GlobPattern::Relative(lsp::RelativePattern {
                    base_uri: lsp::OneOf::Right(base),
                    pattern: "**/*".into(),
                }),
                None => lsp::GlobPattern::String("**/*".into()),
            },
        };
        let options = lsp::DidChangeWatchedFilesRegistrationOptions {
            watchers: vec![lsp::FileSystemWatcher {
                glob_pattern,
                kind: None,
            }],
        };
        let registration = lsp::Registration {
            id: "folio-watch".into(),
            method: note::DidChangeWatchedFiles::METHOD.into(),
            register_options: Some(serde_json::to_value(options).expect("options serialise")),
        };
        self.request_id += 1;
        self.send(Request::new(
            self.request_id.into(),
            req::RegisterCapability::METHOD.into(),
            lsp::RegistrationParams {
                registrations: vec![registration],
            },
        ));
    }

    /// The project directory to start with: the one given, or the nearest
    /// one from a workspace folder up.
    fn initial_root(&self, params: &lsp::InitializeParams) -> Option<PathBuf> {
        if let Some(root) = &self.options.root {
            return Some(root.clone());
        }
        #[allow(deprecated)]
        let folders = params
            .workspace_folders
            .iter()
            .flatten()
            .map(|f| &f.uri)
            .chain(&params.root_uri);
        folders
            .filter_map(convert::uri_to_path)
            .find_map(|dir| find_root(&dir))
    }

    /// Loads the project in `root`.
    fn open_project(&mut self, root: PathBuf) {
        // Paths from the client and the URIs of diagnostics are absolute.
        let root = std::path::absolute(&root).unwrap_or(root);
        let cache = FontCache::default_dir().map(FontCache::new);
        let loader = match Loader::new(&root) {
            Ok(loader) => loader.with_font_cache(cache),
            Err(e) => {
                self.show(lsp::MessageType::ERROR, format!("Folio: {e}"));
                return;
            }
        };
        let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
        let watched = root.clone();
        self.project = Some(Project {
            root,
            canonical,
            loader,
            world: None,
            errors: None,
        });
        self.watch_files(&watched);
        self.load_world();
    }

    /// Builds the project's world from the disk, with the open buffers on
    /// top.
    fn load_world(&mut self) {
        let Some(mut project) = self.project.take() else {
            return;
        };
        let loaded = self.build_world(&mut project);
        self.project = Some(project);
        match loaded {
            Ok((pin, messages)) => {
                for (typ, message) in messages {
                    self.log(typ, message);
                }
                if let Some(pin) = pin {
                    self.notice_pin(&pin);
                }
            }
            Err(message) => self.show(lsp::MessageType::ERROR, message),
        }
        self.watch_packages();
        self.edited();
    }

    /// Asks the client to report changes to the files of the packages read
    /// from outside the project, as it does for the project's own, when it
    /// can be asked with patterns relative to a directory (#1178). The
    /// registration is made again when the packages' directories change.
    fn watch_packages(&mut self) {
        if self.watch != Watch::Relative {
            return;
        }
        let Some(project) = &self.project else {
            return;
        };
        let dirs: Vec<PathBuf> = project
            .package_dirs()
            .into_iter()
            .map(|(_, dir)| dir)
            .collect();
        let dirs: Vec<PathBuf> = dirs
            .into_iter()
            .filter(|dir| convert::path_to_uri(dir).is_some())
            .collect();
        if dirs == self.watched_packages {
            return;
        }
        const ID: &str = "folio-watch-packages";
        if !self.watched_packages.is_empty() {
            self.request_id += 1;
            self.send(Request::new(
                self.request_id.into(),
                req::UnregisterCapability::METHOD.into(),
                lsp::UnregistrationParams {
                    unregisterations: vec![lsp::Unregistration {
                        id: ID.into(),
                        method: note::DidChangeWatchedFiles::METHOD.into(),
                    }],
                },
            ));
        }
        self.watched_packages = dirs;
        let watchers: Vec<lsp::FileSystemWatcher> = self
            .watched_packages
            .iter()
            .filter_map(|dir| convert::path_to_uri(dir))
            .map(|base| lsp::FileSystemWatcher {
                glob_pattern: lsp::GlobPattern::Relative(lsp::RelativePattern {
                    base_uri: lsp::OneOf::Right(base),
                    pattern: "**/*".into(),
                }),
                kind: None,
            })
            .collect();
        if watchers.is_empty() {
            return;
        }
        let options = lsp::DidChangeWatchedFilesRegistrationOptions { watchers };
        let registration = lsp::Registration {
            id: ID.into(),
            method: note::DidChangeWatchedFiles::METHOD.into(),
            register_options: Some(serde_json::to_value(options).expect("options serialise")),
        };
        self.request_id += 1;
        self.send(Request::new(
            self.request_id.into(),
            req::RegisterCapability::METHOD.into(),
            lsp::RegistrationParams {
                registrations: vec![registration],
            },
        ));
    }

    /// [`Self::load_world`] for a project taken out of the server: the
    /// version the manifest pins, if it can be read, and what to log; or
    /// why the project cannot be loaded at all.
    fn build_world(&self, project: &mut Project) -> Result<(Option<String>, Messages), String> {
        project.world = None;
        project.errors = None;
        let mut builder = World::builder().long_lived(true);
        if let Some(hook) = self.options.on_event.clone() {
            builder = builder.on_event(move |event| hook(&Event::World(event.clone())));
        }
        let mut world = match project.loader.world(builder) {
            Ok(world) => world,
            Err(LoadError::Project(errors)) => {
                // A manifest that only the pinned version understands is
                // the likeliest cause: say which version it pins.
                let pin = project
                    .loader
                    .read_manifest()
                    .ok()
                    .and_then(|text| Manifest::compiler_pin(&text, World::MANIFEST))
                    .map(|pin| pin.v.to_string());
                project.errors = Some(errors);
                return Ok((pin, Vec::new()));
            }
            Err(e) => return Err(format!("Folio: {e}")),
        };
        let mut warnings = Vec::new();
        project
            .loader
            .load(&mut world, &mut warnings)
            .map_err(|e| format!("Folio: {e}"))?;
        let mut messages = messages(&warnings);
        let cache = FontCache::default_dir().map(FontCache::new);
        if let Err(e) = world.load_fonts(&project.root, cache.as_ref()) {
            messages.push((
                lsp::MessageType::ERROR,
                format!("Folio: cannot read the project's fonts: {e}"),
            ));
        }
        if self.options.system_fonts.unwrap_or(true) {
            world.set_system_fonts(folio::system_fonts());
        }
        for (path, doc) in &self.docs {
            let _ = world.set_source(path, &doc.text);
        }
        let pin = world.manifest().project.compiler.v.to_string();
        project.world = Some(world);
        Ok((Some(pin), messages))
    }

    /// Gives notice once when the project pins a compiler version other
    /// than this one.
    fn notice_pin(&mut self, pin: &str) {
        if pin == folio::VERSION || !self.noticed.insert(pin.to_owned()) {
            return;
        }
        // Any version builds a project that pins a pre-release (D-2029-1).
        let what = if semver::Version::parse(pin).is_ok_and(|pin| folio::pin::is_prerelease(&pin)) {
            "the output may differ from that of the version it pins"
        } else {
            "its diagnostics may differ from those of `folio build`"
        };
        let message = format!(
            "This project pins Folio {pin}, but the language server is Folio {}: {what}.",
            folio::VERSION
        );
        // Also in the log, where it stays when the editor hides notices.
        self.log(lsp::MessageType::WARNING, message.clone());
        self.show(lsp::MessageType::WARNING, message);
    }

    /// Logs what loading found that is not in any file.
    fn warn(&self, warnings: &[Diagnostic]) {
        for (typ, message) in messages(warnings) {
            self.log(typ, message);
        }
    }

    /// Marks the world as changed.
    fn edited(&mut self) {
        self.revision += 1;
        self.dirty = true;
        self.emit(Event::Edited {
            revision: self.revision,
        });
    }

    fn notification(&mut self, notification: Notification) {
        match notification.method.as_str() {
            note::DidOpenTextDocument::METHOD => {
                if let Ok(params) = notification.extract(note::DidOpenTextDocument::METHOD) {
                    self.did_open(params);
                }
            }
            note::DidChangeTextDocument::METHOD => {
                if let Ok(params) = notification.extract(note::DidChangeTextDocument::METHOD) {
                    self.did_change(params);
                }
            }
            note::DidCloseTextDocument::METHOD => {
                if let Ok(params) = notification
                    .extract::<lsp::DidCloseTextDocumentParams>(note::DidCloseTextDocument::METHOD)
                {
                    self.did_close(&params.text_document.uri);
                }
            }
            note::DidSaveTextDocument::METHOD => {
                if let Ok(params) = notification
                    .extract::<lsp::DidSaveTextDocumentParams>(note::DidSaveTextDocument::METHOD)
                    && let Some(path) = convert::uri_to_path(&params.text_document.uri)
                {
                    self.disk_changed(vec![path]);
                }
            }
            REVEAL => {
                if let Ok(params) = notification.extract::<lsp::TextDocumentPositionParams>(REVEAL)
                {
                    self.reveal(params);
                }
            }
            note::DidChangeWatchedFiles::METHOD => {
                if let Ok(params) = notification.extract::<lsp::DidChangeWatchedFilesParams>(
                    note::DidChangeWatchedFiles::METHOD,
                ) {
                    let paths = params
                        .changes
                        .iter()
                        .filter_map(|change| convert::uri_to_path(&change.uri))
                        .collect();
                    self.disk_changed(paths);
                }
            }
            _ => {}
        }
    }

    /// The project path of a source the client names, finding the project
    /// from the file up when there is none yet.
    fn source_path(&mut self, uri: &Uri) -> Option<String> {
        let path = convert::uri_to_path(uri)?;
        if self.project.is_none()
            && self.options.root.is_none()
            && let Some(root) = path.parent().and_then(find_root)
        {
            self.open_project(root);
        }
        let rel = self.project.as_ref()?.project_path(&path)?;
        matches!(Path::new(&rel).extension()?.to_str()?, "fol" | "fsty").then_some(rel)
    }

    fn did_open(&mut self, params: lsp::DidOpenTextDocumentParams) {
        let document = params.text_document;
        let Some(path) = self.source_path(&document.uri) else {
            return;
        };
        if let Some(world) = self.world_mut() {
            let _ = world.set_source(&path, &document.text);
        }
        self.docs.insert(
            path,
            Doc {
                uri: document.uri,
                version: document.version,
                text: document.text,
            },
        );
        self.edited();
    }

    fn did_change(&mut self, params: lsp::DidChangeTextDocumentParams) {
        let Some(path) = self.path_of_open(&params.text_document.uri) else {
            return;
        };
        let encoding = self.encoding;
        let Some(doc) = self.docs.get_mut(&path) else {
            return;
        };
        doc.version = params.text_document.version;
        // The edits to make to the world, in order: a byte range and its
        // new text, or the whole text.
        let mut edits = Vec::new();
        for change in params.content_changes {
            match change.range {
                Some(range) => {
                    let index = LineIndex::new(&doc.text);
                    let start = index.offset(range.start, encoding);
                    let end = index.offset(range.end, encoding).max(start);
                    doc.text.replace_range(start..end, &change.text);
                    edits.push((Some(start..end), change.text));
                }
                None => {
                    doc.text.clone_from(&change.text);
                    edits.push((None, change.text));
                }
            }
        }
        let text = doc.text.clone();
        if let Some(world) = self.world_mut() {
            for (range, with) in edits {
                let applied = match range {
                    Some(range) => world.edit_source(&path, range, &with).is_ok(),
                    None => world.set_source(&path, &with).is_ok(),
                };
                if !applied {
                    // The world and the buffer disagree: take the buffer.
                    let _ = world.set_source(&path, &text);
                    break;
                }
            }
        }
        self.edited();
    }

    fn did_close(&mut self, uri: &Uri) {
        let Some(path) = self.path_of_open(uri) else {
            return;
        };
        if self.docs.remove(&path).is_none() {
            return;
        }
        // The file is what the disk has again.
        let Some(project) = &self.project else {
            return;
        };
        // A package's file outside the project is in its directory.
        let file = project.loader.disk_path(&path);
        self.disk_changed(vec![file.clone()]);
        // The loader leaves out hidden files and outputs, so the buffer of
        // one stays unless it is dropped here.
        let hidden = path.split('/').any(|part| part.starts_with('.'));
        if let Some(world) = self.world_mut() {
            // The files every build writes, each version's among them.
            let output = world.versioned_builds().iter().any(|build| {
                world
                    .manifest()
                    .versioned_output_path(
                        build.variant.as_ref(),
                        build.version.as_ref(),
                        build.target,
                    )
                    .is_some_and(|out| out.as_str() == path)
            });
            if (hidden || output) && world.remove_source(&path) {
                self.edited();
            }
        }
    }

    /// The project path of an open file.
    fn path_of_open(&self, uri: &Uri) -> Option<String> {
        let path = convert::uri_to_path(uri)?;
        let rel = self.project.as_ref()?.project_path(&path)?;
        self.docs.contains_key(&rel).then_some(rel)
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        self.project.as_mut()?.world.as_mut()
    }

    /// Brings the world in step with the disk at paths that changed there.
    fn disk_changed(&mut self, paths: Vec<PathBuf>) {
        let Some(project) = &mut self.project else {
            return;
        };
        // The project directory stands for every file in it.
        let names_project_file = paths.iter().any(|path| {
            path == &project.root
                || path == &project.canonical
                || project
                    .project_path(path)
                    .is_some_and(|rel| rel == loader::MANIFEST || rel == loader::LOCKFILE)
        });
        let Some(world) = &mut project.world else {
            // The project could not be loaded: try again when a file it
            // reads changes.
            // Only a valid manifest and lockfile can mend their errors;
            // any other failure may mend with any file the loader reads.
            let read = names_project_file
                || project.errors.is_none()
                    && paths.iter().any(|path| {
                        project
                            .project_path(path)
                            .is_some_and(|rel| !rel.split('/').any(|part| part.starts_with('.')))
                    });
            if read {
                self.load_world();
            }
            return;
        };
        // Both are read again, so that the errors are those of both.
        let mut paths = paths;
        if names_project_file {
            paths.push(project.root.join(loader::MANIFEST));
            paths.push(project.root.join(loader::LOCKFILE));
        }
        let mut warnings = Vec::new();
        let update = match project.loader.update(world, &paths, &mut warnings) {
            Ok(update) => update,
            Err(e) => {
                // Some paths may have been read: the buffers stand over
                // them, and the world is checked again.
                for (path, doc) in &self.docs {
                    let _ = world.set_source(path, &doc.text);
                }
                self.show(lsp::MessageType::ERROR, format!("Folio: {e}"));
                self.edited();
                return;
            }
        };
        if names_project_file {
            project.errors = update.errors;
        }
        // The open buffers stand over the disk.
        for (path, doc) in &self.docs {
            if update.changed.contains(path) {
                let _ = world.set_source(path, &doc.text);
            }
        }
        let pin = world.manifest().project.compiler.v.to_string();
        self.warn(&warnings);
        if update.changed.contains(loader::MANIFEST) {
            self.notice_pin(&pin);
            // The packages the manifest declares may be others now.
            self.watch_packages();
        }
        if !update.changed.is_empty() || names_project_file {
            self.edited();
        }
    }

    /// Starts checking the current revision on a thread of its own. A check
    /// still running for an earlier revision was cancelled by the edits
    /// since.
    fn check(&mut self) {
        self.dirty = false;
        let revision = self.revision;
        let Some(project) = &self.project else {
            return;
        };
        let versions: HashMap<String, i32> = self
            .docs
            .iter()
            .map(|(path, doc)| (path.clone(), doc.version))
            .collect();
        let tx = self.results_tx.clone();
        let Some(world) = &project.world else {
            // Only the manifest's or lockfile's errors are left to show.
            self.emit(Event::Started { revision });
            let _ = tx.send(Done {
                revision,
                files: Some(BTreeMap::new()),
                versions,
                overrides: BTreeMap::new(),
            });
            return;
        };
        let handle = world.clone();
        let snapshot = world.snapshot();
        // Every build, in each shuffled version, as `folio
        // check` checks them: a diagnostic one version gives reaches the
        // editor too.
        let builds = world.versioned_builds();
        let root = project.root.clone();
        let packages = project.package_dirs();
        let open: HashMap<String, Uri> = self
            .docs
            .iter()
            .map(|(path, doc)| (path.clone(), doc.uri.clone()))
            .collect();
        let encoding = self.encoding;
        let hook: Option<Hook> = self.options.on_event.clone();
        if let Some(hook) = &hook {
            hook(&Event::Started { revision });
        }
        let spawned = thread::Builder::new()
            .name("folio-lsp-check".into())
            .spawn(move || {
                let outputs = folio::check_versioned_builds(&handle, builds.clone());
                // The overrides of the same revision: its checks found them,
                // in every version.
                let overrides = folio::overrides(&handle, builds);
                // The next edit waits for every handle to go.
                drop(handle);
                let mut diagnostics = Vec::new();
                for output in outputs {
                    match output.result {
                        // What plain `folio check` shows (SPEC §7.9).
                        Ok(checked) => diagnostics
                            .extend(folio::LayoutDiagnostics::Serious.filter(checked.diagnostics)),
                        Err(folio::Cancelled) => {
                            let _ = tx.send(Done {
                                revision,
                                files: None,
                                versions,
                                overrides: BTreeMap::new(),
                            });
                            return;
                        }
                    }
                }
                let uris = Uris {
                    root: &root,
                    open: &open,
                    packages: &packages,
                };
                let overrides = match overrides {
                    Ok(list) => convert::overrides(&snapshot, &list, &uris, encoding),
                    // A panic is shown as the internal error it is, with
                    // the check's diagnostics (D-492-1).
                    Err(folio::Failed::Internal(error)) => {
                        diagnostics.push(error);
                        BTreeMap::new()
                    }
                    Err(folio::Failed::Cancelled) => {
                        let _ = tx.send(Done {
                            revision,
                            files: None,
                            versions,
                            overrides: BTreeMap::new(),
                        });
                        return;
                    }
                };
                let files = convert::diagnostics(&snapshot, &diagnostics, &uris, encoding);
                let _ = tx.send(Done {
                    revision,
                    files: Some(files),
                    versions,
                    overrides,
                });
            });
        if let Err(e) = spawned {
            // Checked again at the next message.
            self.retry = true;
            self.log(
                lsp::MessageType::ERROR,
                format!("Folio: cannot start a check: {e}"),
            );
        }
    }

    /// Publishes what a check found, unless an edit has overtaken it.
    fn done(&mut self, done: Done) {
        // After `shutdown`, the server sends nothing but answers.
        if self.shut_down {
            return;
        }
        let revision = done.revision;
        let outcome = match done.files {
            None => Outcome::Cancelled,
            Some(_) if revision != self.revision => Outcome::Stale,
            Some(files) => {
                self.publish(files, &done.versions);
                self.overrides = done.overrides;
                Outcome::Published
            }
        };
        self.emit(Event::Checked { revision, outcome });
    }

    /// Publishes diagnostics by project path, with the errors of the
    /// manifest and lockfile, and clears those of files that have none
    /// now.
    fn publish(
        &mut self,
        mut files: BTreeMap<String, Vec<lsp::Diagnostic>>,
        versions: &HashMap<String, i32>,
    ) {
        let Some(project) = &self.project else {
            return;
        };
        let open: HashMap<String, Uri> = self
            .docs
            .iter()
            .map(|(path, doc)| (path.clone(), doc.uri.clone()))
            .collect();
        let packages = project.package_dirs();
        let uris = Uris {
            root: &project.root,
            open: &open,
            packages: &packages,
        };
        if let Some(errors) = &project.errors {
            let found = convert::diagnostics(
                &errors.files as &dyn Files,
                &errors.diagnostics,
                &uris,
                self.encoding,
            );
            for (path, diagnostics) in found {
                files.entry(path).or_default().extend(diagnostics);
            }
        }
        let files: Vec<(String, Uri, Vec<lsp::Diagnostic>)> = files
            .into_iter()
            .filter_map(|(path, diagnostics)| Some((uris.get(&path)?, path, diagnostics)))
            .map(|(uri, path, diagnostics)| (path, uri, diagnostics))
            .collect();
        // Clears first: a client that takes two spellings of a URI for one
        // file must not clear what was just published.
        let now: BTreeMap<&String, &Uri> = files.iter().map(|(p, u, _)| (p, u)).collect();
        for (path, uri) in std::mem::take(&mut self.published) {
            if now.get(&path) != Some(&&uri) {
                self.notify::<note::PublishDiagnostics>(lsp::PublishDiagnosticsParams {
                    uri,
                    diagnostics: Vec::new(),
                    version: versions.get(&path).copied(),
                });
            }
        }
        let mut published = BTreeMap::new();
        for (path, uri, diagnostics) in files {
            self.notify::<note::PublishDiagnostics>(lsp::PublishDiagnosticsParams {
                uri: uri.clone(),
                diagnostics,
                version: versions.get(&path).copied(),
            });
            published.insert(path, uri);
        }
        self.published = published;
    }
}

/// A completion's item as the protocol has it, replacing `range`.
fn completion_item(item: folio::complete::Item, range: lsp::Range) -> lsp::CompletionItem {
    use folio::complete::ItemKind as K;
    let kind = match item.kind {
        K::Element => lsp::CompletionItemKind::CLASS,
        K::Field => lsp::CompletionItemKind::FIELD,
        K::Label => lsp::CompletionItemKind::REFERENCE,
        K::Part => lsp::CompletionItemKind::STRUCT,
        K::Property => lsp::CompletionItemKind::PROPERTY,
        K::Keyword => lsp::CompletionItemKind::ENUM_MEMBER,
        K::Token => lsp::CompletionItemKind::CONSTANT,
        _ => lsp::CompletionItemKind::TEXT,
    };
    lsp::CompletionItem {
        label: item.label.to_string(),
        kind: Some(kind),
        detail: Some(item.detail.to_string()),
        filter_text: Some(item.label.to_string()),
        text_edit: Some(lsp::CompletionTextEdit::Edit(lsp::TextEdit::new(
            range,
            item.insert.to_string(),
        ))),
        ..lsp::CompletionItem::default()
    }
}

/// The nearest directory from `dir` up that holds `folio.toml`.
fn find_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|dir| dir.join(loader::MANIFEST).is_file())
        .map(Path::to_path_buf)
}

/// Messages to log for what loading found that is not in any file.
fn messages(warnings: &[Diagnostic]) -> Messages {
    warnings
        .iter()
        .map(|warning| {
            let typ = if warning.is_error() {
                lsp::MessageType::ERROR
            } else {
                lsp::MessageType::WARNING
            };
            (typ, format!("Folio: {}", warning.message))
        })
        .collect()
}

/// The text of a source as the preview counts its bytes: the file on disk
/// without the byte order mark the loader leaves out of a source's text,
/// which an editor does not show either. With the mark, every place on the
/// first line would be off by it.
fn disk_text(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    Some(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}
