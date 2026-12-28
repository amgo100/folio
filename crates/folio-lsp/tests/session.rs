//! Language server sessions (SPEC §12.3) driven over in-memory channels: a
//! client opens and edits files and sees diagnostics published while it
//! types; an edit cancels the check still running for the revision before
//! it, whose diagnostics are never published; a project that pins another
//! compiler version gets a notice; the errors of `folio.toml` are shown
//! until it is fixed on disk.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use folio_lsp::{Event, Options, Outcome};
use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use serde_json::{Value, json};

/// How long to wait for any one message before failing.
const TIMEOUT: Duration = Duration::from_secs(120);

fn manifest(pin: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{pin}\"\nlang = \"en-GB\"\n"
    )
}

/// A project directory with `folio.toml` and `main.fol`.
fn project(manifest: &str, main: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("folio.toml"), manifest).unwrap();
    fs::write(dir.path().join("main.fol"), main).unwrap();
    dir
}

fn uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    let text = path.to_str().unwrap().replace('\\', "/");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                uri.push(char::from(byte));
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// The client's end of a session with a server running on a thread named
/// `server`.
struct Client {
    connection: Connection,
    server: Option<JoinHandle<Result<(), folio_lsp::Error>>>,
    /// The server's events, except the world's.
    events: Receiver<Event>,
    /// The capabilities the server answered `initialize` with.
    capabilities: Value,
    /// Notifications the server sent, in order.
    notifications: Vec<Notification>,
    /// `window/showDocument` requests the server sent, in order.
    shown: Vec<Value>,
    /// The edits of the `workspace/applyEdit` requests the server sent, in
    /// order.
    applied: Vec<Value>,
    next_id: i32,
    /// The revision the server checks next, from its last `Edited` event.
    latest: u64,
    /// Whether the server has changed the world since [`Self::settle`] last
    /// returned. It starts true: starting the server loads the world.
    edited: bool,
    /// The revisions whose checks have started and not yet ended.
    running: BTreeSet<u64>,
    /// The checks that ended since [`Self::settle`] last returned.
    ended: Vec<(u64, Outcome)>,
}

impl Client {
    /// Starts a server on `root` and initialises it. `hook` sees every
    /// event first.
    fn start(root: &Path, hook: impl Fn(&Event) + Send + Sync + 'static) -> Self {
        Self::start_with(root, json!({}), hook)
    }

    /// [`Self::start`] for a client with these window capabilities.
    fn start_with(
        root: &Path,
        window: Value,
        hook: impl Fn(&Event) + Send + Sync + 'static,
    ) -> Self {
        Self::start_capable(root, window, json!({}), hook)
    }

    /// [`Self::start`] for a client with these window and text document
    /// capabilities.
    fn start_capable(
        root: &Path,
        window: Value,
        text_document: Value,
        hook: impl Fn(&Event) + Send + Sync + 'static,
    ) -> Self {
        let (events_tx, events) = crossbeam_channel::unbounded();
        let options = Options::default()
            .system_fonts(false)
            .on_event(move |event| {
                hook(event);
                if !matches!(event, Event::World(_)) {
                    let _ = events_tx.send(event.clone());
                }
            });
        let (server_end, connection) = Connection::memory();
        let server = thread::Builder::new()
            .name("server".into())
            .spawn(move || folio_lsp::run(&server_end, options))
            .unwrap();
        let mut client = Self {
            connection,
            server: Some(server),
            events,
            capabilities: Value::Null,
            notifications: Vec::new(),
            shown: Vec::new(),
            applied: Vec::new(),
            next_id: 0,
            latest: 0,
            edited: true,
            running: BTreeSet::new(),
            ended: Vec::new(),
        };
        let response = client.request(
            "initialize",
            json!({
                "processId": null,
                "rootUri": uri(root),
                "capabilities": {
                    "general": { "positionEncodings": ["utf-16"] },
                    "workspace": { "didChangeWatchedFiles": { "dynamicRegistration": true } },
                    "window": window,
                    "textDocument": text_document,
                },
            }),
        );
        let result = response.response_result.unwrap();
        assert_eq!(result["capabilities"]["positionEncoding"], "utf-16");
        assert_eq!(result["serverInfo"]["name"], "folio");
        client.capabilities = result["capabilities"].clone();
        client.notify("initialized", json!({}));
        client
    }

    fn notify(&self, method: &str, params: Value) {
        self.connection
            .sender
            .send(Notification::new(method.into(), params).into())
            .unwrap();
    }

    /// Sends a request and waits for its response, keeping the
    /// notifications that come before it.
    fn request(&mut self, method: &str, params: Value) -> Response {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.connection
            .sender
            .send(Request::new(id.clone(), method.into(), params).into())
            .unwrap();
        loop {
            match self.recv() {
                Message::Response(response) if response.id == id => return response,
                _ => {}
            }
        }
    }

    /// The next message, answering the server's requests and keeping
    /// notifications.
    fn recv(&mut self) -> Message {
        let message = self
            .connection
            .receiver
            .recv_timeout(TIMEOUT)
            .expect("the server answers");
        self.take(&message);
        message
    }

    /// Answers a request of the server, or keeps a notification.
    fn take(&mut self, message: &Message) {
        match message {
            Message::Request(request) if request.method == "window/showDocument" => {
                self.shown.push(request.params.clone());
                self.connection
                    .sender
                    .send(Response::new_ok(request.id.clone(), json!({ "success": true })).into())
                    .unwrap();
            }
            Message::Request(request) if request.method == "workspace/applyEdit" => {
                self.applied.push(request.params["edit"].clone());
                self.connection
                    .sender
                    .send(Response::new_ok(request.id.clone(), json!({ "applied": true })).into())
                    .unwrap();
            }
            Message::Request(request) => {
                assert_eq!(request.method, "client/registerCapability");
                self.connection
                    .sender
                    .send(Response::new_ok(request.id.clone(), Value::Null).into())
                    .unwrap();
            }
            Message::Notification(notification) => self.notifications.push(notification.clone()),
            Message::Response(_) => {}
        }
    }

    /// Waits for an event of the server. Every event it reads, wanted or
    /// not, is accounted for in the checks [`Self::settle`] waits for.
    fn event(&mut self, wanted: impl Fn(&Event) -> bool) -> Event {
        loop {
            let Ok(event) = self.events.recv_timeout(TIMEOUT) else {
                panic!(
                    "the server reports (checks still running: {:?})",
                    self.running
                );
            };
            match event {
                Event::Edited { revision } => {
                    self.latest = revision;
                    self.edited = true;
                }
                Event::Started { revision } => {
                    self.running.insert(revision);
                }
                Event::Checked { revision, outcome } => {
                    self.running.remove(&revision);
                    self.ended.push((revision, outcome));
                }
                _ => {}
            }
            if wanted(&event) {
                return event;
            }
        }
    }

    /// Waits until the server has changed the world since the last call, the
    /// check of the latest revision has been published and every check that
    /// started has ended, and returns the outcomes of the checks that ended
    /// since the last call.
    ///
    /// A cancelled check's thread drops its world handle, which lets the
    /// next edit through, before it sends its result to the server, so the
    /// server can emit its `Checked` after that of the check that overtook
    /// it: waiting for the latest revision alone would miss it.
    fn settle(&mut self) -> Vec<(u64, Outcome)> {
        loop {
            let published = self.ended.contains(&(self.latest, Outcome::Published));
            if self.edited && published && self.running.is_empty() {
                break;
            }
            self.event(|_| true);
        }
        // Every notification of that check is sent before the event; take
        // them in.
        while let Ok(message) = self.connection.receiver.try_recv() {
            self.take(&message);
        }
        self.edited = false;
        std::mem::take(&mut self.ended)
    }

    /// The diagnostics published last for a file, if any were.
    fn diagnostics(&self, uri: &str) -> Option<Vec<Value>> {
        self.published(uri).last().cloned()
    }

    /// Every list of diagnostics published for a file, in order.
    fn published(&self, uri: &str) -> Vec<Vec<Value>> {
        self.notifications
            .iter()
            .filter(|n| n.method == "textDocument/publishDiagnostics")
            .filter(|n| n.params["uri"] == uri)
            .map(|n| n.params["diagnostics"].as_array().unwrap().clone())
            .collect()
    }

    fn open(&self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": { "uri": uri, "languageId": "folio", "version": 1, "text": text },
            }),
        );
    }

    fn change(&self, uri: &str, version: i32, range: [u32; 4], text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{
                    "range": {
                        "start": { "line": range[0], "character": range[1] },
                        "end": { "line": range[2], "character": range[3] },
                    },
                    "text": text,
                }],
            }),
        );
    }

    /// Shuts the server down, which then returns.
    fn shut_down(mut self) {
        let response = self.request("shutdown", Value::Null);
        assert!(response.response_result.is_ok());
        self.notify("exit", Value::Null);
        self.server.take().unwrap().join().unwrap().unwrap();
    }
}

const VALID: &str = "= Forces\n\nA ball is thrown.\n";

#[test]
fn diagnostics_follow_typing() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let main = uri(&dir.path().join("main.fol"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    assert_eq!(client.diagnostics(&main), None, "a valid project has none");

    // The editor's buffer differs from the disk and is what is checked.
    client.open(&main, VALID);
    client.settle();
    client.change(&main, 2, [2, 17, 2, 17], "\n\n#nope\n");
    client.settle();
    let found = client
        .diagnostics(&main)
        .expect("diagnostics are published");
    assert_eq!(found.len(), 1, "{found:#?}");
    let error = &found[0];
    assert_eq!(error["severity"], 1);
    assert_eq!(error["source"], "folio");
    assert_eq!(
        error["range"]["start"],
        json!({ "line": 4, "character": 1 })
    );
    assert_eq!(error["range"]["end"], json!({ "line": 4, "character": 5 }));
    let version = client
        .notifications
        .iter()
        .rev()
        .find(|n| n.method == "textDocument/publishDiagnostics" && n.params["uri"] == main)
        .unwrap()
        .params["version"]
        .clone();
    assert_eq!(version, 2);

    // Fixing it clears them.
    client.change(&main, 3, [4, 0, 4, 5], "");
    client.settle();
    assert_eq!(client.diagnostics(&main), Some(Vec::new()));

    // Closing the file goes back to the disk, which has no error.
    client.change(&main, 4, [0, 0, 0, 0], "#nope\n");
    client.settle();
    assert_eq!(client.diagnostics(&main).unwrap().len(), 1);
    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": main } }),
    );
    client.settle();
    assert_eq!(client.diagnostics(&main), Some(Vec::new()));

    // A client that does not prepare renames is offered rename alone.
    assert_eq!(client.capabilities["renameProvider"], true);

    // Requests other than shutdown are not supported yet.
    let response = client.request("textDocument/hover", json!({}));
    assert!(response.response_result.is_err());
    client.shut_down();
}

/// `folio/overrides` answers the local overrides of the last check, with
/// their ranges, and follows the editor's buffer (SPEC §5.4, §12.3).
#[test]
fn overrides_are_listed() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let main = uri(&dir.path().join("main.fol"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let response = client.request("folio/overrides", json!({}));
    assert_eq!(response.response_result.unwrap(), json!([]));

    client.open(&main, VALID);
    // A check per batch: the change is checked after the open's.
    client.settle();
    client.change(
        &main,
        2,
        [2, 17, 2, 17],
        "\n#figure(override: (space-before: 2pt))[]",
    );
    client.settle();
    let response = client.request(
        "folio/overrides",
        json!({ "textDocument": { "uri": main } }),
    );
    let list = response.response_result.expect("an answer");
    assert_eq!(
        list,
        json!([{
            "uri": main,
            "range": {
                "start": { "line": 3, "character": 1 },
                "end": { "line": 3, "character": 40 },
            },
            "form": "override",
            "subject": "figure",
            "label": null,
            "properties": ["space-before"],
            "scope": null,
        }])
    );
    let response = client.request(
        "folio/overrides",
        json!({ "textDocument": { "uri": "file:///elsewhere/main.fol" } }),
    );
    assert!(response.response_result.is_err());
    client.shut_down();
}

/// An element of a first-party component the project does not declare is
/// an error with a quick fix that declares it in `folio.toml` (D-1557-1):
/// the fix rides in the diagnostic's `data`, and the code action the client
/// asks for with that diagnostic edits the manifest.
#[test]
fn a_quick_fix_declares_a_component() {
    let dir = project(&manifest(folio::VERSION), "#question(marks: 2)[Why?]\n");
    let main_uri = uri(&dir.path().join("main.fol"));
    let manifest_uri = uri(&dir.path().join("folio.toml"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let diagnostics = client.diagnostics(&main_uri).expect("diagnostics");
    let error = diagnostics
        .iter()
        .find(|d| d["code"] == "component-undeclared")
        .unwrap_or_else(|| panic!("{diagnostics:?}"))
        .clone();
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .starts_with("`question` is an element of the `exam` component"),
        "{error}"
    );
    let response = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": main_uri },
            "range": error["range"],
            "context": { "diagnostics": [error] },
        }),
    );
    let actions = response.response_result.expect("an answer");
    assert_eq!(
        actions[0]["title"],
        "Declare the `exam` component in folio.toml"
    );
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(
        actions[0]["edit"]["changes"][&manifest_uri],
        json!([{
            "range": { "start": { "line": 5, "character": 0 }, "end": { "line": 5, "character": 0 } },
            "newText": "\n[components]\nexam = {}\n",
        }])
    );
    client.shut_down();
}

/// At a local override, the server offers to move it into an id rule of
/// the overrides sheet (SPEC §5.4). A client that does not resolve code
/// actions gets the command `folio.promote`, which checks the move when it
/// is chosen and asks the client to apply the edits of the content file
/// and the sheet (D-639-1).
#[test]
fn a_code_action_promotes_an_override() {
    let manifest = format!(
        "{}styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n",
        manifest(folio::VERSION)
    );
    let main = "#figure(placement: top)[A] <fig:a>\n";
    let dir = project(&manifest, main);
    fs::create_dir_all(dir.path().join("styles")).unwrap();
    fs::write(dir.path().join("styles/main.fsty"), "").unwrap();
    fs::write(dir.path().join("styles/overrides.fsty"), "").unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let sheet_uri = uri(&dir.path().join("styles/overrides.fsty"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let response = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": main_uri },
            "range": { "start": { "line": 0, "character": 10 }, "end": { "line": 0, "character": 10 } },
            "context": { "diagnostics": [] },
        }),
    );
    let actions = response.response_result.expect("an answer");
    assert_eq!(
        actions[0]["title"],
        "Move to an id rule in the overrides sheet"
    );
    assert_eq!(actions[0]["kind"], "refactor.rewrite");
    assert!(actions[0].get("edit").is_none(), "{}", actions[0]);
    let command = actions[0]["command"].clone();
    assert_eq!(command["command"], "folio.promote");
    let response = client.request(
        "workspace/executeCommand",
        json!({ "command": command["command"], "arguments": command["arguments"] }),
    );
    assert_eq!(response.response_result.unwrap(), Value::Null);
    assert_eq!(client.applied.len(), 1);
    // Without the place its action names, the command is refused.
    let response = client.request(
        "workspace/executeCommand",
        json!({ "command": "folio.promote", "arguments": [] }),
    );
    assert!(response.response_result.is_err());
    let changes = &client.applied[0]["changes"].clone();
    assert_eq!(
        changes[&main_uri],
        json!([{
            "range": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 23 } },
            "newText": "",
        }])
    );
    assert_eq!(
        changes[&sheet_uri][0]["newText"],
        "#{fig:a} {\n  placement: top;\n}\n"
    );
    // Elsewhere, nothing.
    let response = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": main_uri },
            "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 0 } },
            "context": { "diagnostics": [] },
        }),
    );
    assert_eq!(response.response_result.unwrap(), json!([]));
    client.shut_down();
}

/// The code action's command checks the move as `folio promote` does (SPEC
/// §5.5), when it is run, not when the action is offered: in a list item,
/// where a label after the call would label the item, it gives the element
/// an `id`; and where a scoped rule in content would win over the rule
/// written, so the output would change, it applies nothing and says why.
#[test]
fn a_code_action_moves_only_when_the_output_stays() {
    let manifest = format!(
        "{}styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n",
        manifest(folio::VERSION)
    );
    let main = "- Item #strong(override: (font-size: 20pt))[big]\n\n\
                #rule figure { space-before: 1pt; }\n\n\
                #figure(override: (space-before: 40pt))[A] <fig:a>\n";
    let dir = project(&manifest, main);
    fs::create_dir_all(dir.path().join("styles")).unwrap();
    fs::write(dir.path().join("styles/main.fsty"), "").unwrap();
    fs::write(dir.path().join("styles/overrides.fsty"), "").unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let at = |client: &mut Client, line: u32, character: u32| {
        client
            .request(
                "textDocument/codeAction",
                json!({
                    "textDocument": { "uri": main_uri },
                    "range": {
                        "start": { "line": line, "character": character },
                        "end": { "line": line, "character": character },
                    },
                    "context": { "diagnostics": [] },
                }),
            )
            .response_result
            .expect("an answer")
    };
    let run = |client: &mut Client, actions: &Value| {
        let command = &actions[0]["command"];
        client
            .request(
                "workspace/executeCommand",
                json!({ "command": command["command"], "arguments": command["arguments"] }),
            )
            .response_result
            .expect("an answer");
    };
    let actions = at(&mut client, 0, 10);
    // Asked again, as clients do when the cursor moves, the same answer.
    assert_eq!(at(&mut client, 0, 11)[0]["title"], actions[0]["title"]);
    run(&mut client, &actions);
    assert_eq!(
        client.applied[0]["changes"][&main_uri],
        json!([{
            "range": { "start": { "line": 0, "character": 15 }, "end": { "line": 0, "character": 42 } },
            "newText": "id: <strong:1>",
        }])
    );
    let actions = at(&mut client, 4, 10);
    run(&mut client, &actions);
    assert_eq!(client.applied.len(), 1);
    let message = client
        .notifications
        .iter()
        .rfind(|n| n.method == "window/showMessage")
        .expect("a message");
    assert!(
        message.params["message"]
            .as_str()
            .unwrap()
            .contains("the override was not moved"),
        "{message:?}"
    );
    client.shut_down();
}

/// A client that resolves code actions gets the action without its edit,
/// and the edit when it resolves it, checked then: none, with a message,
/// where the output would change.
#[test]
fn a_resolved_code_action_is_checked_when_chosen() {
    let manifest = format!(
        "{}styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n",
        manifest(folio::VERSION)
    );
    let main = "- Item #strong(override: (font-size: 20pt))[big]\n\n\
                #rule figure { space-before: 1pt; }\n\n\
                #figure(override: (space-before: 40pt))[A] <fig:a>\n";
    let dir = project(&manifest, main);
    fs::create_dir_all(dir.path().join("styles")).unwrap();
    fs::write(dir.path().join("styles/main.fsty"), "").unwrap();
    fs::write(dir.path().join("styles/overrides.fsty"), "").unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let capabilities = json!({
        "codeAction": { "resolveSupport": { "properties": ["edit"] } },
    });
    let mut client = Client::start_capable(dir.path(), json!({}), capabilities, |_| {});
    client.settle();
    let resolved = |client: &mut Client, line: u32| {
        let actions = client
            .request(
                "textDocument/codeAction",
                json!({
                    "textDocument": { "uri": main_uri },
                    "range": {
                        "start": { "line": line, "character": 10 },
                        "end": { "line": line, "character": 10 },
                    },
                    "context": { "diagnostics": [] },
                }),
            )
            .response_result
            .expect("an answer");
        let action = actions[0].clone();
        assert!(action.get("edit").is_none(), "{action}");
        client
            .request("codeAction/resolve", action)
            .response_result
            .expect("an answer")
    };
    let action = resolved(&mut client, 0);
    assert_eq!(
        action["edit"]["changes"][&main_uri][0]["newText"],
        "id: <strong:1>"
    );
    let action = resolved(&mut client, 4);
    assert!(action.get("edit").is_none(), "{action}");
    let message = client
        .notifications
        .iter()
        .rfind(|n| n.method == "window/showMessage")
        .expect("a message");
    assert!(
        message.params["message"]
            .as_str()
            .unwrap()
            .contains("the override was not moved"),
        "{message:?}"
    );
    client.shut_down();
}

/// A gate that holds the first query to run after it is armed until an
/// edit asks the running queries to stop.
#[derive(Default)]
struct Gate {
    armed: AtomicBool,
    /// Whether a query is held, and whether it has been let go.
    state: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Gate {
    fn hook(self: &Arc<Self>, held: Sender<()>) -> impl Fn(&Event) + Send + Sync + 'static {
        let gate = self.clone();
        move |event| {
            let Event::World(event) = event else { return };
            match event {
                // Queries run on the check's threads, never the server's.
                folio::Event::Execute { .. }
                    if thread::current().name() != Some("server")
                        && gate.armed.swap(false, Ordering::SeqCst) =>
                {
                    let mut state = gate.state.lock().unwrap();
                    state.0 = true;
                    held.send(()).unwrap();
                    let (state, timeout) = gate
                        .changed
                        .wait_timeout_while(state, TIMEOUT, |state| !state.1)
                        .unwrap();
                    assert!(!timeout.timed_out(), "an edit lets the query go");
                    drop(state);
                }
                folio::Event::Cancel => {
                    let mut state = gate.state.lock().unwrap();
                    if state.0 {
                        state.1 = true;
                        gate.changed.notify_all();
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn an_edit_cancels_the_stale_check() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let main = uri(&dir.path().join("main.fol"));
    let gate = Arc::new(Gate::default());
    let (held_tx, held) = crossbeam_channel::unbounded();
    let mut client = Client::start(dir.path(), gate.hook(held_tx));
    client.open(&main, VALID);
    client.settle();

    // An error whose check is held inside a query...
    gate.armed.store(true, Ordering::SeqCst);
    client.change(&main, 2, [2, 17, 2, 17], "\n\n#nope\n");
    held.recv_timeout(TIMEOUT).expect("the check runs a query");
    let Event::Started { revision: stale } = client.event(|e| matches!(e, Event::Started { .. }))
    else {
        unreachable!()
    };

    // ...is fixed before the check ends: the edit cancels it, and its
    // diagnostics are never published.
    client.change(&main, 3, [4, 0, 4, 5], "");
    let outcomes = client.settle();
    assert!(
        outcomes.contains(&(stale, Outcome::Cancelled)),
        "{outcomes:?}"
    );
    assert!(
        client.published(&main).iter().all(Vec::is_empty),
        "{:#?}",
        client.published(&main)
    );
    client.shut_down();
}

#[test]
fn another_pin_gets_a_notice() {
    let dir = project(&manifest("9.9.9"), VALID);
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let notice = client
        .notifications
        .iter()
        .find(|n| n.method == "window/showMessage")
        .expect("a notice");
    assert_eq!(notice.params["type"], 2);
    let message = notice.params["message"].as_str().unwrap();
    assert!(message.contains("9.9.9"), "{message}");
    assert!(message.contains(folio::VERSION), "{message}");
    client.shut_down();
}

#[test]
fn manifest_errors_are_shown_until_fixed() {
    let dir = project("[project]\nentry = 3\n", VALID);
    let toml = uri(&dir.path().join("folio.toml"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let found = client.diagnostics(&toml).expect("the manifest's errors");
    assert!(!found.is_empty());
    assert!(found.iter().all(|d| d["severity"] == 1), "{found:#?}");

    fs::write(dir.path().join("folio.toml"), manifest(folio::VERSION)).unwrap();
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({ "changes": [{ "uri": toml, "type": 2 }] }),
    );
    client.settle();
    assert_eq!(client.diagnostics(&toml), Some(Vec::new()));

    // An error in a file on disk that is not open is shown too.
    let main = uri(&dir.path().join("main.fol"));
    fs::write(dir.path().join("main.fol"), "#nope\n").unwrap();
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({ "changes": [{ "uri": main, "type": 2 }] }),
    );
    client.settle();
    assert_eq!(client.diagnostics(&main).unwrap().len(), 1);
    client.shut_down();
}

#[test]
fn exiting_without_shutting_down_is_a_failure() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    client.notify("exit", Value::Null);
    let result = client.server.take().unwrap().join().unwrap();
    assert!(result.is_err());
}

#[test]
fn notifications_between_shutdown_and_exit_are_ignored() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let main = uri(&dir.path().join("main.fol"));
    let mut client = Client::start(dir.path(), |_| {});
    client.open(&main, VALID);
    client.settle();
    let response = client.request("shutdown", Value::Null);
    assert!(response.response_result.is_ok());
    // Editors close their files as they quit.
    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": main } }),
    );
    let response = client.request("textDocument/hover", json!({}));
    assert!(response.response_result.is_err());
    client.notify("exit", Value::Null);
    client.server.take().unwrap().join().unwrap().unwrap();
}

/// The notices of the pin a client was shown.
fn notices(client: &Client) -> Vec<String> {
    client
        .notifications
        .iter()
        .filter(|n| n.method == "window/showMessage")
        .map(|n| n.params["message"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_changed_pin_gets_a_notice() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let toml = uri(&dir.path().join("folio.toml"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    assert_eq!(notices(&client), Vec::<String>::new());

    // Through a file event...
    fs::write(dir.path().join("folio.toml"), manifest("9.9.9")).unwrap();
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({ "changes": [{ "uri": toml, "type": 2 }] }),
    );
    client.settle();
    let found = notices(&client);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("9.9.9"), "{found:?}");

    // ...and through a save, for a client that watches no files.
    fs::write(dir.path().join("folio.toml"), manifest("9.9.8")).unwrap();
    client.notify(
        "textDocument/didSave",
        json!({ "textDocument": { "uri": toml } }),
    );
    client.settle();
    let found = notices(&client);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[1].contains("9.9.8"), "{found:?}");
    client.shut_down();
}

/// Reads the preview's websocket until a text message of `kind`.
fn ws_message(
    ws: &mut tokio_tungstenite::tungstenite::WebSocket<std::net::TcpStream>,
    kind: &str,
) -> Value {
    use tokio_tungstenite::tungstenite::Message as Ws;
    loop {
        if let Ws::Text(text) = ws.read().unwrap() {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == kind {
                return value;
            }
        }
    }
}

#[test]
fn the_preview_follows_the_cursor_and_clicks_open_the_source() {
    // The cursor in `ball` on the third line.
    preview_round_trip("", VALID.find("ball").unwrap() + 2, 2, 4);
}

/// In a file that starts with a byte order mark, which the editor does not
/// show and the loader leaves out of the text, the cursor and clicks on the
/// first line land on the same character (#468).
#[test]
fn the_preview_round_trip_skips_a_byte_order_mark() {
    // The cursor in `Forces` on the first line.
    preview_round_trip("\u{FEFF}", VALID.find("Forces").unwrap() + 2, 0, 4);
}

/// Sends a request for `/` with the token through `host` and answers the
/// status line.
fn status_through(addr: &str, token: &str, host: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    write!(
        stream,
        "GET /?token={token} HTTP/1.1\r\nHost: {host}\r\n\r\n"
    )
    .unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let response = String::from_utf8_lossy(&response);
    response.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn the_preview_accepts_the_address_the_editor_forwards() {
    let dir = project(&manifest(folio::VERSION), VALID);
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let preview = |client: &mut Client, arguments: Value| {
        client
            .request(
                "workspace/executeCommand",
                json!({ "command": "folio.preview", "arguments": arguments }),
            )
            .response_result
    };
    let url = preview(&mut client, json!([])).unwrap()["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let (addr, token) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once("/?token=")
        .unwrap();
    let codespace = "name-8000.app.github.dev";
    let forbidden = "HTTP/1.1 403 Forbidden";
    assert_eq!(status_through(addr, token, codespace), forbidden);

    // The extension passes what `asExternalUri` gives for the URL, and is
    // answered the same preview.
    let again = preview(
        &mut client,
        json!([{ "externalUri": format!("https://{codespace}/?token={token}") }]),
    );
    assert_eq!(again.unwrap()["url"], url.as_str());
    assert_eq!(status_through(addr, token, codespace), "HTTP/1.1 200 OK");
    assert_eq!(status_through(addr, token, addr), "HTTP/1.1 200 OK");
    assert_eq!(status_through(addr, "", codespace), forbidden);
    assert_eq!(status_through(addr, token, "evil.example"), forbidden);

    // An address that is not one is refused, and so is one that is no
    // string.
    for bad in [json!("file:///etc/passwd"), json!("http://a@b/"), json!(7)] {
        assert!(preview(&mut client, json!([{ "externalUri": bad }])).is_err());
    }
    assert_eq!(status_through(addr, token, "b"), forbidden);
}

/// Opens the preview of a project whose `main.fol` is `VALID` after
/// `prefix`, reveals the cursor at `line` and `character`, which is at byte
/// `at` of the text, in it, and clicks the glyph it marks, which must show
/// the source at the same character.
fn preview_round_trip(prefix: &str, at: usize, line: u32, character: u32) {
    use tokio_tungstenite::tungstenite::{self, Message as Ws};

    let dir = project(&manifest(folio::VERSION), &format!("{prefix}{VALID}"));
    let main = uri(&dir.path().join("main.fol"));
    let mut client = Client::start_with(
        dir.path(),
        json!({ "showDocument": { "support": true } }),
        |_| {},
    );
    client.settle();

    // Before the preview runs, the cursor goes nowhere.
    client.notify(
        "folio/reveal",
        json!({ "textDocument": { "uri": main }, "position": { "line": 2, "character": 4 } }),
    );

    let response = client.request(
        "workspace/executeCommand",
        json!({ "command": "folio.preview", "arguments": [] }),
    );
    let url = response.response_result.unwrap()["url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    // Asking again answers the same preview.
    let again = client.request(
        "workspace/executeCommand",
        json!({ "command": "folio.preview" }),
    );
    assert_eq!(again.response_result.unwrap()["url"], url.as_str());
    let unknown = client.request(
        "workspace/executeCommand",
        json!({ "command": "folio.nope" }),
    );
    assert!(unknown.response_result.is_err());

    let (addr, token) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once("/?token=")
        .unwrap();
    let stream = std::net::TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let (mut ws, _) =
        tungstenite::client::client(format!("ws://{addr}/ws?token={token}"), stream).unwrap();
    let revision = loop {
        let update = ws_message(&mut ws, "update");
        if update["pages"].as_u64().unwrap() > 0 {
            break update["revision"].as_u64().unwrap();
        }
    };

    // One glyph, marked in the preview, once the preview has indexed its
    // pages, which follows them.
    let mut revealed;
    let mut tries = 0;
    loop {
        client.notify(
            "folio/reveal",
            json!({ "textDocument": { "uri": main }, "position": { "line": line, "character": character } }),
        );
        revealed = client.event(|e| matches!(e, Event::Revealed { .. }));
        tries += 1;
        if !matches!(revealed, Event::Revealed { areas: 0, .. }) || tries == 100 {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        revealed,
        Event::Revealed {
            path: "main.fol".into(),
            bytes: at..at,
            areas: 1,
        }
    );
    let reveal = ws_message(&mut ws, "reveal");
    let rect: Vec<f64> = serde_json::from_value(reveal["areas"][0]["rect"].clone()).unwrap();

    // A click on that glyph opens the source at its character.
    let click = json!({
        "type": "click", "revision": revision, "page": 0,
        "x": rect[0] + rect[2] / 2.0, "y": rect[1] + rect[3] / 2.0,
    });
    ws.send(Ws::text(click.to_string())).unwrap();
    // Its bytes count in the text, without a byte order mark.
    let source = ws_message(&mut ws, "source");
    assert_eq!(source["location"]["bytes"]["start"], at, "{source}");
    client.event(|e| matches!(e, Event::ShowSource { .. }));
    while client.shown.is_empty() {
        client.recv();
    }
    let shown = &client.shown[0];
    assert_eq!(shown["uri"], main.as_str());
    assert_eq!(shown["takeFocus"], true);
    assert_eq!(
        shown["selection"],
        json!({
            "start": { "line": line, "character": character },
            "end": { "line": line, "character": character + 1 },
        })
    );
    drop(ws);
    client.shut_down();
}

/// Every shuffled version is checked (SPEC §6.4): an error that
/// only one version gives reaches the editor.
#[test]
fn every_version_is_checked() {
    let manifest = format!("{}versions = [\"A\", \"B\"]\n", manifest(folio::VERSION));
    let dir = project(&manifest, "= Forces\n\n#if version == \"B\" [#nope]\n");
    let main = uri(&dir.path().join("main.fol"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let found = client
        .diagnostics(&main)
        .expect("diagnostics are published");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["severity"], 1);
    assert_eq!(
        found[0]["range"]["start"],
        json!({ "line": 2, "character": 21 })
    );
    client.shut_down();
}

/// Renaming a label (SPEC §12.3): `textDocument/prepareRename` answers the
/// label's name at the cursor, on its definition, a reference or an id
/// selector, and `textDocument/rename` edits its definition, every
/// reference and every id selector, in the editor's unsaved buffer, the
/// files on disk and the overrides sheet; a name the project already uses
/// is refused (D-1154-1).
#[test]
fn a_label_is_renamed_across_content_and_stylesheets() {
    let manifest = format!(
        "{}styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n",
        manifest(folio::VERSION)
    );
    let main = "#figure[A] <fig:a>\n\n#include \"part.fol\"\n";
    let dir = project(&manifest, main);
    fs::write(
        dir.path().join("part.fol"),
        "See @fig:a, on #ref(<fig:a>, form: \"page\").\n\n#figure[B] <fig:b>\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("styles")).unwrap();
    fs::write(
        dir.path().join("styles/main.fsty"),
        "figure { width: 50%; }\n#{fig:a} strong { font-weight: 700; }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("styles/overrides.fsty"),
        "#{fig:a} {\n  width: 40%;\n}\n",
    )
    .unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let part_uri = uri(&dir.path().join("part.fol"));
    let sheet_uri = uri(&dir.path().join("styles/main.fsty"));
    let overrides_uri = uri(&dir.path().join("styles/overrides.fsty"));
    let mut client = Client::start_capable(
        dir.path(),
        json!({}),
        json!({ "rename": { "prepareSupport": true } }),
        |_| {},
    );
    client.settle();
    let capabilities = &client.capabilities;
    assert_eq!(capabilities["renameProvider"]["prepareProvider"], true);

    // The editor's buffer, unsaved, moves the label down a line.
    client.open(&main_uri, main);
    client.settle();
    client.change(&main_uri, 2, [0, 0, 0, 0], "\n");
    client.settle();

    let place = |uri: &str, line: u32, character: u32| {
        json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character },
        })
    };
    let range = |line: u32, start: u32, end: u32| {
        json!({
            "start": { "line": line, "character": start },
            "end": { "line": line, "character": end },
        })
    };
    // On the definition in the buffer, a reference and an id selector.
    for (at, expected) in [
        (place(&main_uri, 1, 12), range(1, 12, 17)),
        (place(&part_uri, 0, 4), range(0, 5, 10)),
        (place(&overrides_uri, 0, 0), range(0, 2, 7)),
    ] {
        let response = client.request("textDocument/prepareRename", at);
        let answer = response.response_result.expect("a label");
        assert_eq!(answer, json!({ "range": expected, "placeholder": "fig:a" }));
    }
    // Elsewhere there is nothing to rename.
    let response = client.request("textDocument/prepareRename", place(&part_uri, 0, 1));
    let error = response.response_result.expect_err("no label");
    assert_eq!(error.message, "there is no label here to rename");

    let mut rename = place(&part_uri, 0, 6);
    rename["newName"] = json!("fig:ball");
    let response = client.request("textDocument/rename", rename.clone());
    let edit = response.response_result.expect("an edit");
    let changes = &edit["changes"];
    let named = |line: u32, start: u32, end: u32| json!({ "range": range(line, start, end), "newText": "fig:ball" });
    assert_eq!(changes[&main_uri], json!([named(1, 12, 17)]));
    assert_eq!(
        changes[&part_uri],
        json!([named(0, 5, 10), named(0, 21, 26)])
    );
    assert_eq!(changes[&sheet_uri], json!([named(1, 2, 7)]));
    assert_eq!(changes[&overrides_uri], json!([named(0, 2, 7)]));
    assert_eq!(changes.as_object().unwrap().len(), 4);

    // A name in use, or no label, is refused, and says why.
    rename["newName"] = json!("fig:b");
    let response = client.request("textDocument/rename", rename.clone());
    let error = response.response_result.expect_err("refused");
    assert!(error.message.contains("already used"), "{}", error.message);
    rename["newName"] = json!("fig.ball");
    let response = client.request("textDocument/rename", rename);
    let error = response.response_result.expect_err("refused");
    assert!(
        error.message.contains("is not a label"),
        "{}",
        error.message
    );
    client.shut_down();
}

/// `folio/styles` answers, for the element at a position in the editor's
/// buffer, every computed property with the declaration that sets it and
/// those it overrides, each with its place, selector, origin and
/// specificity, and whether it is a local override (SPEC §5.1, §5.4,
/// §12.3); the build is the manifest's first unless the parameters choose
/// one.
#[test]
fn the_styles_of_an_element_are_explained() {
    let manifest = format!(
        "{}styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n",
        manifest(folio::VERSION)
    );
    let main = "= Forces\n\n#figure[A] <fig:a>\n";
    let dir = project(&manifest, main);
    fs::create_dir_all(dir.path().join("styles")).unwrap();
    fs::write(
        dir.path().join("styles/main.fsty"),
        "figure { space-before: 6pt; }\n@variant markscheme { figure { space-before: 8pt; } }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("styles/overrides.fsty"),
        "#{fig:a} {\n  space-before: 14pt;\n}\n",
    )
    .unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let sheet_uri = uri(&dir.path().join("styles/main.fsty"));
    let overrides_uri = uri(&dir.path().join("styles/overrides.fsty"));
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    // The buffer moves the figure down a line.
    client.open(&main_uri, main);
    client.settle();
    client.change(&main_uri, 2, [0, 0, 0, 0], "\n");
    client.settle();

    let at = json!({
        "textDocument": { "uri": main_uri },
        "position": { "line": 3, "character": 2 },
    });
    let response = client.request("folio/styles", at.clone());
    let answer = response.response_result.expect("an answer");
    assert_eq!(
        answer["build"],
        json!({ "variant": "exam", "target": "pdf" })
    );
    assert_eq!(answer["builds"].as_array().unwrap().len(), 2);
    assert_eq!(answer["element"]["name"], "figure");
    assert_eq!(answer["element"]["label"], "fig:a");
    assert_eq!(answer["element"]["uri"], main_uri);
    assert_eq!(
        answer["element"]["range"]["start"],
        json!({ "line": 3, "character": 1 })
    );
    let property = |answer: &Value, name: &str| {
        answer["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap()
    };
    let before = property(&answer, "space-before");
    assert_eq!(before["value"], "14pt");
    assert_eq!(before["source"], "declared");
    assert_eq!(
        before["declaration"],
        json!({
            "uri": overrides_uri,
            "range": {
                "start": { "line": 1, "character": 2 },
                "end": { "line": 1, "character": 21 },
            },
            "text": "space-before: 14pt;",
            "selector": "#{fig:a}",
            "origin": "overrides",
            "specificity": [1, 0, 0],
            "override": true,
            "fits": true,
        })
    );
    let overridden = before["overridden"].as_array().unwrap();
    // The project's rule, then the base stylesheet's, which is in no file.
    assert_eq!(overridden.len(), 2);
    assert_eq!(overridden[1]["origin"], "base");
    assert_eq!(overridden[1]["uri"], Value::Null);
    assert_eq!(overridden[1]["selector"], "figure");
    assert_eq!(overridden[0]["uri"], sheet_uri);
    assert_eq!(overridden[0]["selector"], "figure");
    assert_eq!(overridden[0]["origin"], "project");
    assert_eq!(overridden[0]["override"], false);
    // A property nothing declares: inherited or initial, with no
    // declaration.
    let lang = property(&answer, "lang");
    assert_eq!(lang["source"], "inherited");
    assert_eq!(lang["declaration"], Value::Null);

    // Another build: the mark scheme's overlay is overridden too.
    let mut chosen = at.clone();
    chosen["variant"] = json!("markscheme");
    let response = client.request("folio/styles", chosen.clone());
    let answer = response.response_result.expect("an answer");
    assert_eq!(answer["build"]["variant"], "markscheme");
    let before = property(&answer, "space-before");
    let origins: Vec<&Value> = before["overridden"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["origin"])
        .collect();
    assert_eq!(
        origins,
        [&json!("variant"), &json!("project"), &json!("base")]
    );
    // A build the manifest does not declare is refused.
    chosen["variant"] = json!("slides");
    let response = client.request("folio/styles", chosen);
    assert!(response.response_result.is_err());
    client.shut_down();
}

/// Copies a directory with what it holds.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Go-to-definition (SPEC §12.3): from an element's call or a selector's
/// element name to its `#element` declaration, in the project or a package
/// (unqualified and qualified), or to its schema page (`folio-schema:`,
/// whose text `folio/schema` answers) for a built-in element; from a
/// reference or an id selector to the label; from a token's use, in a
/// stylesheet or content, to its definition.
#[test]
fn definitions_are_found() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/packages");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus, dir.path());
    let main = format!(
        "{}\n#element aside() {{\n  kind: block\n}}\n\n#aside[See @c:units.]\n\n\
         #emph(override: (color: tok.accent))[Red]\n\n#figure(caption: [A ramp.])[Ramp]\n",
        fs::read_to_string(dir.path().join("main.fol")).unwrap()
    );
    fs::write(dir.path().join("main.fol"), &main).unwrap();
    let sheet = format!(
        "{}\n$accent: #b03a2e;\naside {{ color: $accent; }}\n#{{c:units}} {{ space-before: 4pt; }}\n",
        fs::read_to_string(dir.path().join("styles/notes.fsty")).unwrap()
    );
    fs::write(dir.path().join("styles/notes.fsty"), &sheet).unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let sheet_uri = uri(&dir.path().join("styles/notes.fsty"));
    let lib_uri = uri(&dir.path().join("house-style/lib.fol"));
    let lib = fs::read_to_string(dir.path().join("house-style/lib.fol")).unwrap();
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    assert_eq!(client.capabilities["definitionProvider"], true);

    // The line and character of a byte of a text, which is ASCII here.
    let position = |text: &str, byte: usize| {
        let line = text[..byte].matches('\n').count();
        let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
        json!({ "line": line, "character": byte - start })
    };
    let definition = |client: &mut Client, uri: &str, text: &str, needle: &str, offset: usize| {
        let byte = text.find(needle).unwrap_or_else(|| panic!("{needle}")) + offset;
        let response = client.request(
            "textDocument/definition",
            json!({ "textDocument": { "uri": uri }, "position": position(text, byte) }),
        );
        response.response_result.expect("an answer")
    };
    let at = |uri: &str, text: &str, needle: &str| {
        let byte = text.find(needle).unwrap();
        json!({ "uri": uri, "start": position(text, byte) })
    };
    let first =
        |answer: &Value| json!({ "uri": answer[0]["uri"], "start": answer[0]["range"]["start"] });

    // A package's element, unqualified and qualified, in content and a
    // selector: its name in its declaration.
    let callout = at(&lib_uri, &lib, "callout(");
    assert_eq!(
        first(&definition(&mut client, &main_uri, &main, "#callout(", 2)),
        callout
    );
    assert_eq!(
        first(&definition(
            &mut client,
            &main_uri,
            &main,
            "#house.callout(",
            8
        )),
        callout
    );
    assert_eq!(
        first(&definition(
            &mut client,
            &sheet_uri,
            &sheet,
            "house.callout[",
            7
        )),
        callout
    );
    assert_eq!(
        first(&definition(&mut client, &sheet_uri, &sheet, "callout {", 1)),
        callout
    );
    // The project's own element.
    let aside = at(&main_uri, &main, "aside()");
    assert_eq!(
        first(&definition(&mut client, &main_uri, &main, "#aside[", 2)),
        aside
    );
    assert_eq!(
        first(&definition(&mut client, &sheet_uri, &sheet, "aside {", 1)),
        aside
    );
    // A built-in element: its schema page.
    let found = definition(&mut client, &main_uri, &main, "#figure(caption", 2);
    assert_eq!(found[0]["uri"], "folio-schema:/figure.md");
    let response = client.request("folio/schema", json!({ "uri": "folio-schema:/figure.md" }));
    let text = response.response_result.expect("a page")["text"].clone();
    let text = text.as_str().unwrap();
    assert!(text.starts_with("# `figure`"), "{text}");
    assert!(text.contains("`caption`"), "{text}");
    // A reference and an id selector: the label.
    let label = at(&main_uri, &main, "c:units>");
    assert_eq!(
        first(&definition(&mut client, &main_uri, &main, "@c:units.", 2)),
        label
    );
    assert_eq!(
        first(&definition(
            &mut client,
            &sheet_uri,
            &sheet,
            "#{c:units}",
            3
        )),
        label
    );
    // A token, in a stylesheet and in content: its definition.
    let token = at(&sheet_uri, &sheet, "$accent:");
    assert_eq!(
        first(&definition(
            &mut client,
            &sheet_uri,
            &sheet,
            "color: $accent",
            9
        )),
        token
    );
    assert_eq!(
        first(&definition(&mut client, &main_uri, &main, "tok.accent", 5)),
        token
    );
    // Plain text: nothing.
    assert_eq!(
        definition(&mut client, &main_uri, &main, "Newton's", 2),
        json!([])
    );
    client.shut_down();
}

/// Go-to-definition into a package outside the project opens its file
/// where it is on disk, and finds a token that only an `@variant` block
/// defines.
#[test]
fn definitions_reach_outside_packages_and_overlays() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/packages");
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("notes");
    copy_dir(&corpus, &dir);
    // The package moves beside the project.
    fs::rename(dir.join("house-style"), outer.path().join("house")).unwrap();
    let manifest = fs::read_to_string(dir.join("folio.toml"))
        .unwrap()
        .replace("path = \"house-style\"", "path = \"../house\"")
        + "\n[variants.notes]\ntargets = [\"pdf\"]\n";
    fs::write(dir.join("folio.toml"), manifest).unwrap();
    fs::remove_file(dir.join("folio.lock")).unwrap();
    let sheet = format!(
        "{}\n@variant notes {{ $shade: #eeeeee; }}\nparagraph {{ background: $shade; }}\n",
        fs::read_to_string(dir.join("styles/notes.fsty")).unwrap()
    );
    fs::write(dir.join("styles/notes.fsty"), &sheet).unwrap();
    let main = fs::read_to_string(dir.join("main.fol")).unwrap();
    let main_uri = uri(&dir.join("main.fol"));
    let sheet_uri = uri(&dir.join("styles/notes.fsty"));
    let lib = fs::read_to_string(outer.path().join("house/lib.fol")).unwrap();
    let lib_uri = uri(&outer.path().join("house/lib.fol").canonicalize().unwrap());
    let mut client = Client::start(&dir, |_| {});
    client.settle();
    let position = |text: &str, byte: usize| {
        let line = text[..byte].matches('\n').count();
        let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
        json!({ "line": line, "character": byte - start })
    };
    {
        let mut definition = |uri: &str, text: &str, needle: &str, offset: usize| {
            let byte = text.find(needle).unwrap() + offset;
            let response = client.request(
                "textDocument/definition",
                json!({ "textDocument": { "uri": uri }, "position": position(text, byte) }),
            );
            response.response_result.expect("an answer")
        };
        let found = definition(&main_uri, &main, "#callout(", 2);
        assert_eq!(found[0]["uri"], lib_uri, "{found}");
        let byte = lib.find("callout(").unwrap();
        assert_eq!(found[0]["range"]["start"], position(&lib, byte));
        let found = definition(&sheet_uri, &sheet, "background: $shade", 13);
        let byte = sheet.find("$shade:").unwrap();
        assert_eq!(
            found[0]["range"]["start"],
            position(&sheet, byte),
            "{found}"
        );
    }
    client.shut_down();
}

/// Completion (SPEC §12.3) in each context: element names after `#`
/// (a package's unqualified, as its binding stands, and qualified), fields
/// inside an element's call, labels after `@`; in a stylesheet, element
/// and part names where a selector stands, labels after `#{`, property
/// names in a rule's block (a package's unqualified too), and after a
/// property's `:` its keywords and the project's tokens.
#[test]
fn completion_offers_what_fits_each_place() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/packages");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus, dir.path());
    let sheet = format!(
        "{}\n$shade: #eeeeee;\n",
        fs::read_to_string(dir.path().join("styles/notes.fsty")).unwrap()
    );
    fs::write(dir.path().join("styles/notes.fsty"), &sheet).unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let sheet_uri = uri(&dir.path().join("styles/notes.fsty"));
    let main = fs::read_to_string(dir.path().join("main.fol")).unwrap();
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    let triggers = client.capabilities["completionProvider"]["triggerCharacters"].clone();
    assert!(
        triggers.as_array().unwrap().contains(&json!("#")),
        "{triggers}"
    );
    client.open(&main_uri, &main);
    client.open(&sheet_uri, &sheet);
    client.settle();

    // Types `text` at the end of a buffer and asks for completion there:
    // the labels offered, after the edit is undone.
    let mut version = 1;
    let mut offered = |client: &mut Client, uri: &str, buffer: &str, text: &str| {
        let lines: Vec<&str> = buffer.split('\n').collect();
        let last = (lines.len() - 1) as u32;
        let end = lines.last().unwrap().len() as u32;
        version += 1;
        client.change(uri, version, [last, end, last, end], text);
        client.settle();
        let typed: Vec<&str> = text.split('\n').collect();
        let line = last + (typed.len() as u32 - 1);
        let character = if typed.len() == 1 { end } else { 0 } + typed.last().unwrap().len() as u32;
        let response = client.request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line, "character": character },
            }),
        );
        let list = response.response_result.expect("an answer");
        // The editor asks again as each character is typed (#1245).
        assert_eq!(list["isIncomplete"], true);
        version += 1;
        client.change(uri, version, [last, end, line, character], "");
        client.settle();
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect::<Vec<String>>()
    };

    let labels = offered(&mut client, &main_uri, &main, "\n#cal");
    assert!(labels.contains(&"callout".into()), "{labels:?}");
    let labels = offered(&mut client, &main_uri, &main, "\n#house.");
    // The package's elements, then its aggregate (#1562).
    assert_eq!(
        labels,
        ["house.callout", "house.keyword", "house.callout-count"]
    );
    let labels = offered(&mut client, &main_uri, &main, "\n#callout(tone: \"info\", ");
    assert!(labels.contains(&"title".into()), "{labels:?}");
    assert!(!labels.contains(&"tone".into()), "{labels:?}");
    assert!(labels.contains(&"class".into()), "{labels:?}");
    let labels = offered(&mut client, &main_uri, &main, "\nSee @c:");
    assert_eq!(labels, ["c:units"]);

    let labels = offered(&mut client, &sheet_uri, &sheet, "\ncal");
    assert!(labels.contains(&"callout".into()), "{labels:?}");
    assert!(labels.contains(&"house.callout".into()), "{labels:?}");
    let labels = offered(&mut client, &sheet_uri, &sheet, "\nfigure > cap");
    assert!(labels.contains(&"caption".into()), "{labels:?}");
    let labels = offered(&mut client, &sheet_uri, &sheet, "\n#{c:");
    assert_eq!(labels, ["c:units"]);
    let labels = offered(&mut client, &sheet_uri, &sheet, "\ncallout {\n  acc");
    assert!(labels.contains(&"accent-bar".into()), "{labels:?}");
    let labels = offered(&mut client, &sheet_uri, &sheet, "\ncallout {\n  house.acc");
    assert_eq!(labels, ["house.accent-bar"]);
    let labels = offered(&mut client, &sheet_uri, &sheet, "\nparagraph {\n  align: ");
    assert!(
        labels.starts_with(&["start".into(), "center".into(), "end".into()]),
        "{labels:?}"
    );
    assert!(labels.contains(&"$shade".into()), "{labels:?}");
    let labels = offered(
        &mut client,
        &sheet_uri,
        &sheet,
        "\nparagraph {\n  background: $sh",
    );
    assert_eq!(labels, ["$shade"]);
    // Plain text: nothing.
    let labels = offered(&mut client, &main_uri, &main, "\nplain words");
    assert!(labels.is_empty(), "{labels:?}");
    client.shut_down();
}

/// Hover (SPEC §12.3): an element's schema, a field's type and default, a
/// property's type, initial value and component, a token's definitions,
/// and what a label names, with its number.
#[test]
fn hover_documents_what_is_written() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/packages");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus, dir.path());
    let sheet = format!(
        "{}\n$shade: #eeeeee;\nparagraph {{ background: $shade; }}\n",
        fs::read_to_string(dir.path().join("styles/notes.fsty")).unwrap()
    );
    fs::write(dir.path().join("styles/notes.fsty"), &sheet).unwrap();
    let main_uri = uri(&dir.path().join("main.fol"));
    let sheet_uri = uri(&dir.path().join("styles/notes.fsty"));
    let main = fs::read_to_string(dir.path().join("main.fol")).unwrap();
    let mut client = Client::start(dir.path(), |_| {});
    client.settle();
    assert_eq!(client.capabilities["hoverProvider"], true);
    let position = |text: &str, byte: usize| {
        let line = text[..byte].matches('\n').count();
        let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
        json!({ "line": line, "character": byte - start })
    };
    let mut hover = |uri: &str, text: &str, needle: &str, offset: usize| -> String {
        let byte = text.find(needle).unwrap_or_else(|| panic!("{needle}")) + offset;
        let response = client.request(
            "textDocument/hover",
            json!({ "textDocument": { "uri": uri }, "position": position(text, byte) }),
        );
        let answer = response.response_result.expect("an answer");
        if answer.is_null() {
            return String::new();
        }
        assert_eq!(answer["contents"]["kind"], "markdown");
        answer["contents"]["value"].as_str().unwrap().to_owned()
    };

    let text = hover(&main_uri, &main, "#callout(", 2);
    assert!(text.starts_with("# `house.callout`"), "{text}");
    assert!(text.contains("of the component `house`"), "{text}");
    let text = hover(&main_uri, &main, "tone: \"warning\"", 1);
    assert!(
        text.contains("`tone`: choice(\"info\", \"warning\")"),
        "{text}"
    );
    assert!(text.contains("default `\"info\"`"), "{text}");
    let text = hover(&sheet_uri, &sheet, "house.accent-bar:", 8);
    assert!(text.contains("`house.accent-bar`: colour"), "{text}");
    assert!(text.contains("From the component `house`"), "{text}");
    let text = hover(&sheet_uri, &sheet, "paragraph { background", 13);
    assert!(text.contains("`background`"), "{text}");
    assert!(text.contains("not inherited"), "{text}");
    let text = hover(&sheet_uri, &sheet, "background: $shade", 14);
    assert!(text.contains("`#eeeeee`"), "{text}");
    let text = hover(&main_uri, &main, "@c:units", 3);
    assert!(text.contains("`house.callout`, number 1"), "{text}");
    assert!(hover(&main_uri, &main, "Newton's", 2).is_empty());
    client.shut_down();
}

/// A package declared by a path outside the project (#1178): diagnostics
/// in its files are published at their paths on disk, and an open buffer
/// of one of its files is what the server checks.
#[test]
fn a_package_outside_the_project_is_followed() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/packages");
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("notes");
    copy_dir(&corpus, &dir);
    fs::rename(dir.join("house-style"), outer.path().join("house")).unwrap();
    let manifest = fs::read_to_string(dir.join("folio.toml"))
        .unwrap()
        .replace("path = \"house-style\"", "path = \"../house\"");
    fs::write(dir.join("folio.toml"), manifest).unwrap();
    fs::remove_file(dir.join("folio.lock")).unwrap();
    let lib_path = outer.path().join("house/lib.fol").canonicalize().unwrap();
    let lib_uri = uri(&lib_path);
    let lib = fs::read_to_string(&lib_path).unwrap();
    let mut client = Client::start(&dir, |_| {});
    client.settle();

    // The editor's unsaved buffer of the package's file, with an error.
    client.open(&lib_uri, &lib);
    client.settle();
    let lines = lib.split('\n').count() as u32 - 1;
    client.change(
        &lib_uri,
        2,
        [lines, 0, lines, 0],
        "#element broken(x: wrongtype) {}\n",
    );
    client.settle();
    let found = client
        .diagnostics(&lib_uri)
        .expect("published at the file on disk");
    assert!(
        found
            .iter()
            .any(|d| d["message"].as_str().unwrap().contains("wrongtype")),
        "{found:#?}"
    );
    // No diagnostic goes to a path that does not exist.
    let wrong = uri(&dir.join("@school/house/lib.fol"));
    assert_eq!(client.diagnostics(&wrong), None);
    // Closing the buffer, unsaved, goes back to the file on disk.
    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": lib_uri } }),
    );
    client.settle();
    let found = client.diagnostics(&lib_uri).unwrap_or_default();
    assert!(
        found
            .iter()
            .all(|d| !d["message"].as_str().unwrap().contains("wrongtype")),
        "{found:#?}"
    );
    client.shut_down();
}
