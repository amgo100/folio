//! The preview end to end: a project copied from the corpus, watched on
//! disk, served on localhost, read over a websocket.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{
    TIMEOUT, effects_deck, node, playwright, present_corpus, present_dir, present_lesson, tests_dir,
};
use crossbeam_channel::{Receiver, unbounded};
use folio_preview::{Event, Options, Outputs, Preview, Update};
use folio_render::wire;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message, WebSocket};

/// A copy of a corpus project in a temporary directory.
fn project(name: &str) -> tempfile::TempDir {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let dir = tempfile::tempdir().unwrap();
    copy(&corpus, dir.path());
    dir
}

fn copy(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir(&target).unwrap();
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Starts a preview whose events arrive on the returned channel.
fn start(root: &Path, options: impl FnOnce(Options) -> Options) -> (Preview, Receiver<Event>) {
    let (tx, rx) = unbounded();
    let options = options(Options::new(root).system_fonts(false)).on_event(move |event| {
        let _ = tx.send(event.clone());
    });
    (Preview::start(options).unwrap(), rx)
}

/// Waits for the update of a revision that `accept` accepts.
fn updated(events: &Receiver<Event>, accept: impl Fn(&Update) -> bool) -> Arc<Update> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Updated(update)) if accept(&update) => return update,
            Ok(_) => {}
            Err(_) => panic!("no update in time"),
        }
    }
}

/// Waits until the pages of a revision are indexed for source sync.
fn indexed(events: &Receiver<Event>, revision: u64) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Indexed { revision: r }) if r >= revision => return,
            Ok(_) => {}
            Err(_) => panic!("revision {revision} not indexed in time"),
        }
    }
}

/// Opens the websocket with a token and, if given, an `Origin` header.
fn connect(
    preview: &Preview,
    token: &str,
    origin: Option<&str>,
) -> Result<WebSocket<TcpStream>, tungstenite::Error> {
    let url = format!("ws://{}/ws?token={token}", preview.addr());
    let mut request = url.into_client_request().unwrap();
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(origin).unwrap());
    }
    let stream = TcpStream::connect(preview.addr()).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    tungstenite::client::client(request, stream)
        .map(|(ws, _)| ws)
        .map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => e,
            tungstenite::HandshakeError::Interrupted(_) => panic!("blocking stream"),
        })
}

/// A revision as a client receives it: the `update` message, and the
/// wire messages that follow, by page.
struct Received {
    update: Value,
    frames: Vec<(u32, wire::Message)>,
}

/// Reads one revision from the websocket.
fn receive(ws: &mut WebSocket<TcpStream>) -> Received {
    let update = match ws.read().unwrap() {
        Message::Text(text) => serde_json::from_str::<Value>(&text).unwrap(),
        other => panic!("expected the update, got {other:?}"),
    };
    assert_eq!(update["type"], "update");
    assert_eq!(update["protocol"], 1);
    let mut frames = Vec::new();
    loop {
        match ws.read().unwrap() {
            Message::Binary(bytes) => {
                let (index, body) = bytes.split_at(4);
                let index = u32::from_le_bytes(index.try_into().unwrap());
                // This client does not say it keeps images: every list
                // holds their bytes.
                frames.push((index, wire::decode(body).expect("a valid wire message")));
            }
            Message::Text(text) => {
                let done: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(done["type"], "done");
                assert_eq!(done["revision"], update["revision"]);
                return Received { update, frames };
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// Reads revisions until one at least `revision`.
fn receive_from(ws: &mut WebSocket<TcpStream>, revision: u64) -> Received {
    loop {
        let received = receive(ws);
        if received.update["revision"].as_u64().unwrap() >= revision {
            return received;
        }
    }
}

/// Sends a raw HTTP request and returns the status line and the body.
fn get(preview: &Preview, target: &str, headers: &[(&str, &str)]) -> (String, Vec<u8>) {
    let (head, body) = request(preview, target, headers);
    (head.lines().next().unwrap().to_owned(), body)
}

/// Sends a raw HTTP request and returns the response's head and body.
fn request(preview: &Preview, target: &str, headers: &[(&str, &str)]) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(preview.addr()).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut request = format!("GET {target} HTTP/1.1\r\n");
    if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
        request.push_str(&format!("Host: {}\r\n", preview.addr()));
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response head");
    let head = String::from_utf8_lossy(&response[..end]).into_owned();
    (head, response[end + 4..].to_vec())
}

fn edit(root: &Path, path: &str, from: &str, to: &str) -> PathBuf {
    let file = root.join(path);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(from), "`{from}` is in {path}");
    std::fs::write(&file, text.replacen(from, to, 1)).unwrap();
    file
}

#[test]
fn edits_on_disk_send_only_the_pages_that_changed() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o);
    let first = updated(&events, |u| u.pages > 0);
    assert!(first.banner.is_none(), "{first:?}");
    assert_eq!(first.lists, (0..first.pages).collect::<Vec<_>>());

    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    let pages = received.update["pages"].as_u64().unwrap() as usize;
    assert_eq!(pages, first.pages);
    assert_eq!(received.update["variant"], "exam");
    assert_eq!(received.update["target"], "pdf");
    assert_eq!(received.frames.len(), pages, "a new client gets every page");
    assert!(
        received
            .frames
            .iter()
            .all(|(_, m)| matches!(m, wire::Message::List(_)))
    );

    // Through the file-system watcher: a word on the last page.
    edit(dir.path(), "main.fol", "weight 260 N", "weight 261 N");
    let next = updated(&events, |u| u.revision > first.revision);
    assert!(next.banner.is_none());
    assert_eq!(next.pages, first.pages);
    assert!(!next.lists.is_empty());
    assert!(
        next.lists.len() < next.pages,
        "only changed pages: {next:?}"
    );
    let received = receive_from(&mut ws, next.revision);
    let sent: Vec<usize> = received.update["lists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect();
    assert_eq!(sent, next.lists);
    assert_eq!(received.frames.len(), next.lists.len() + next.spans.len());

    // The pages are served as images too.
    let token = preview.token().to_owned();
    let (status, body) = get(&preview, &format!("/page/0.png?token={token}"), &[]);
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(body.starts_with(b"\x89PNG"));
    let (status, body) = get(&preview, &format!("/?token={token}"), &[]);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let page = String::from_utf8(body).unwrap();
    assert!(page.contains("/render.js?token=") && page.contains("/viewer.js?token="));
    let (status, _) = get(&preview, &format!("/page/999.png?token={token}"), &[]);
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    preview.stop();
}

#[test]
fn visible_pages_come_first() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 1);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    receive_from(&mut ws, first.revision);
    let last = first.pages - 1;
    ws.send(Message::text(format!(
        r#"{{"type":"visible","pages":[{last}]}}"#
    )))
    .unwrap();
    // A change to every page: the body's font size.
    let file = edit(
        dir.path(),
        "styles/exam.fsty",
        "font-size: 11pt",
        "font-size: 11.5pt",
    );
    preview.changed([file]);
    let next = updated(&events, |u| u.revision > first.revision);
    assert!(next.lists.contains(&last), "{next:?}");
    let received = receive_from(&mut ws, next.revision);
    assert_eq!(received.update["lists"][0], last);
    assert_eq!(received.frames[0].0 as usize, last);
}

#[test]
fn wrong_tokens_hosts_and_origins_are_refused() {
    let dir = project("exam");
    let (preview, _events) = start(dir.path(), |o| o.watch(false));
    let token = preview.token().to_owned();
    let addr = preview.addr().to_string();
    let port = preview.addr().port();

    let refused = |result: Result<WebSocket<TcpStream>, tungstenite::Error>| match result {
        Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("the websocket was opened"),
    };
    // A wrong token, a token one character short, and none.
    let wrong: String = token.chars().rev().collect();
    assert_eq!(refused(connect(&preview, &wrong, None)), 403);
    assert_eq!(refused(connect(&preview, &token[1..], None)), 403);
    assert_eq!(refused(connect(&preview, "", None)), 403);
    // A page on another site, with the right token.
    assert_eq!(
        refused(connect(&preview, &token, Some("http://evil.example"))),
        403
    );
    assert_eq!(
        refused(connect(
            &preview,
            &token,
            Some(&format!("http://127.0.0.1:{}", port.wrapping_add(1)))
        )),
        403
    );
    // The preview's own origins, and a program without one.
    connect(&preview, &token, Some(&format!("http://127.0.0.1:{port}"))).unwrap();
    connect(&preview, &token, Some(&format!("http://localhost:{port}"))).unwrap();
    connect(&preview, &token, None).unwrap();

    // Plain requests.
    let forbidden = "HTTP/1.1 403 Forbidden";
    assert_eq!(get(&preview, "/", &[]).0, forbidden);
    assert_eq!(get(&preview, &format!("/?token={wrong}"), &[]).0, forbidden);
    assert_eq!(get(&preview, "/font/0", &[]).0, forbidden);
    assert_eq!(get(&preview, "/page/0.png", &[]).0, forbidden);
    // DNS rebinding: the right token through another host name.
    let rebound = [("Host", "evil.example")];
    assert_eq!(
        get(&preview, &format!("/?token={token}"), &rebound).0,
        forbidden
    );
    assert_eq!(
        get(
            &preview,
            &format!("/?token={token}"),
            &[("Host", addr.as_str())]
        )
        .0,
        "HTTP/1.1 200 OK"
    );
}

#[test]
fn external_addresses_are_accepted_once_the_editor_names_them() {
    let dir = project("exam");
    let (preview, _events) = start(dir.path(), |o| o.watch(false));
    let token = preview.token().to_owned();
    let ok = "HTTP/1.1 200 OK";
    let forbidden = "HTTP/1.1 403 Forbidden";
    let page = format!("/?token={token}");
    let codespace = "name-8000.app.github.dev";
    let forwarded = "localhost:61234";
    let websocket = |origin: &str| match connect(&preview, &token, Some(origin)) {
        Ok(_) => 101,
        Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
        Err(e) => panic!("{e}"),
    };

    // Before the editor names them, the forwarded hosts are refused.
    assert_eq!(get(&preview, &page, &[("Host", codespace)]).0, forbidden);
    assert_eq!(get(&preview, &page, &[("Host", forwarded)]).0, forbidden);
    assert_eq!(websocket(&format!("https://{codespace}")), 403);

    // As `asExternalUri` gives them.
    preview
        .accept_external(&format!("https://{codespace}/?token={token}"))
        .unwrap();
    preview
        .accept_external(&format!("http://{forwarded}/?token={token}"))
        .unwrap();
    assert!(preview.accept_external("ftp://example.org/").is_err());
    assert!(preview.accept_external("http://user@example.org/").is_err());

    assert_eq!(get(&preview, &page, &[("Host", codespace)]).0, ok);
    assert_eq!(get(&preview, &page, &[("Host", forwarded)]).0, ok);
    assert_eq!(websocket(&format!("https://{codespace}")), 101);
    assert_eq!(websocket(&format!("http://{forwarded}")), 101);
    // The local ones still pass.
    assert_eq!(get(&preview, &page, &[]).0, ok);
    assert_eq!(
        websocket(&format!("http://127.0.0.1:{}", preview.addr().port())),
        101
    );

    // A page served over https, as a Codespace serves it, opens its
    // websocket over TLS too: browsers refuse `ws://` from it.
    let (status, script) = get(
        &preview,
        &format!("/viewer.js?token={token}"),
        &[("Host", codespace)],
    );
    assert_eq!(status, ok);
    assert!(
        String::from_utf8(script)
            .unwrap()
            .contains(r#"${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws"#)
    );

    // The token still guards every request.
    assert_eq!(get(&preview, "/", &[("Host", codespace)]).0, forbidden);
    let wrong: String = token.chars().rev().collect();
    assert_eq!(
        get(
            &preview,
            &format!("/?token={wrong}"),
            &[("Host", codespace)]
        )
        .0,
        forbidden
    );
    // Every other host and origin stays refused.
    for host in [
        "evil.example",
        "evil.example:8000",
        "other-8000.app.github.dev",
        "name-8000.app.github.dev.evil.example",
        "localhost:61235",
    ] {
        assert_eq!(
            get(&preview, &page, &[("Host", host)]).0,
            forbidden,
            "{host}"
        );
    }
    for origin in [
        "http://evil.example",
        "http://name-8000.app.github.dev",
        "https://other-8000.app.github.dev",
        "https://localhost:61234",
    ] {
        assert_eq!(websocket(origin), 403, "{origin}");
    }
}

/// The value of a header in a response head, matching its name in any case.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (n, v) = line.split_once(':')?;
        n.eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

#[test]
fn the_viewer_may_be_framed() {
    // Editors show the preview beside the source in an iframe (decision
    // D-332-1): the viewer's policy names no frame ancestors, and nothing
    // else forbids framing.
    let dir = project("exam");
    let (preview, _events) = start(dir.path(), |o| o.watch(false));
    let (head, _) = request(&preview, &format!("/?token={}", preview.token()), &[]);
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    let policy = header(&head, "Content-Security-Policy").expect("a policy");
    assert!(!policy.contains("frame-ancestors"), "{policy}");
    assert!(policy.contains("default-src 'none'"), "{policy}");
    assert_eq!(header(&head, "X-Frame-Options"), None, "{head}");
}

#[test]
fn the_viewer_draws_pages_inside_an_iframe() {
    // A page on another origin frames the viewer as VS Code's Simple
    // Browser does (`tests/iframe.cjs`), and Chromium must draw its pages.
    // The test needs Node.js with Playwright and its Chromium; without
    // them it says so and passes, and `the_viewer_may_be_framed` still
    // checks the headers.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    updated(&events, |u| u.pages > 0);
    node("iframe.cjs", &[&preview.url()]);
}

#[test]
fn the_viewer_draws_images() {
    // Every image of the acceptance exam (SVG, PNG) and of the figures
    // corpus (every format, PDF among them) is drawn on its page in
    // Chromium (`tests/images.cjs`). Needs Node.js with Playwright, as
    // above; `figures_are_served_as_svg` checks the server's part.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = project("acceptance");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    updated(&events, |u| u.pages > 0);
    node("images.cjs", &[&preview.url()]);
    // Then an edit moves every page of the figures, whose lists name the
    // images the connection had by content hash alone, and the viewer
    // draws them again.
    let dir = project("figures");
    let (preview, events) = start(dir.path(), |o| o);
    updated(&events, |u| u.pages > 0);
    let file = dir.path().join("main.fol");
    node(
        "images.cjs",
        &[
            &preview.url(),
            file.to_str().unwrap(),
            "#figure[#image(\"assets/wave.png\"",
        ],
    );
}

#[test]
fn the_viewer_shows_the_baseline_grid() {
    // SPEC §7.3: the Grid button shows each page's baseline grid and the
    // lines off it in Chromium (`tests/grid.cjs`). Needs Node.js with
    // Playwright, as above; `the_baseline_grid_reaches_clients` checks
    // the server's part.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = project("grid");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    updated(&events, |u| u.pages > 0);
    node("grid.cjs", &[&preview.url()]);
}

#[test]
fn the_viewer_draws_a_step_through_a_message_port() {
    // @folio/viewer's `<folio-page>` draws a display list a stand-in core
    // sends through a MessagePort, with the glyphs it asks for, without a
    // server (`tests/viewer-port.cjs`, #1380). Needs Node.js with
    // Playwright and its Chromium; without them it says so and passes.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/viewer/folio-viewer.js");
    node("viewer-port.cjs", &[bundle.to_str().unwrap()]);
}

#[test]
fn the_viewer_bundle_is_built_from_its_sources() {
    // `src/viewer/folio-viewer.js` is @folio/viewer (`packages/viewer`)
    // compiled and bundled; it must be what its sources make. Needs Node.js
    // and TypeScript's `tsc`; without them it says so and passes.
    let has = |program: &str| {
        std::process::Command::new(program)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if !has("node") || !has("tsc") {
        eprintln!("skipped: Node.js or tsc is not installed");
        return;
    }
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/viewer");
    let out = std::env::temp_dir().join(format!("folio-viewer-check-{}", std::process::id()));
    let status = std::process::Command::new("tsc")
        .current_dir(&package)
        .args(["-p", ".", "--outDir"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "tsc failed on packages/viewer");
    let output = std::process::Command::new("node")
        .current_dir(&package)
        .args(["scripts/bundle.mjs", "--check", "--dist"])
        .arg(&out)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&out);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_client_calls_a_core_through_a_message_port() {
    // @folio/client (`packages/client`) calls a stand-in core with the
    // shapes of folio-node's `Project` and `Deck` through a MessageChannel
    // (`packages/client/test/client.test.mjs`, #1380). Needs Node.js and
    // TypeScript's `tsc`; without them it says so and passes.
    let has = |program: &str| {
        std::process::Command::new(program)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if !has("node") || !has("tsc") {
        eprintln!("skipped: Node.js or tsc is not installed");
        return;
    }
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/client");
    let out = std::env::temp_dir().join(format!("folio-client-check-{}", std::process::id()));
    let status = std::process::Command::new("tsc")
        .current_dir(&package)
        .args(["-p", ".", "--outDir"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "tsc failed on packages/client");
    let output = std::process::Command::new("node")
        .current_dir(&package)
        .args(["--test", "test/client.test.mjs"])
        .env("FOLIO_CLIENT_DIST", &out)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&out);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_viewer_hit_tests_as_the_core_does() {
    // @folio/viewer's `hitTest` and `sourceAt` find the items, glyphs and
    // nodes at a point that `DisplayList::hit` and the server's click find
    // (SPEC §12.2, #1380), at a grid of points on every page of the
    // acceptance exam, its glyph runs, rules, images and boxes
    // (`tests/viewer-hit.cjs`). Needs Node.js only.
    let has_node = std::process::Command::new("node")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_node {
        eprintln!("skipped: Node.js is not installed");
        return;
    }
    let dir = project("acceptance");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    let mut input = String::new();
    for (_, message) in &received.frames {
        let wire::Message::List(list) = message else {
            continue;
        };
        let mut points = Vec::new();
        // Every 9pt, and through the middle of every fifth glyph's box,
        // where the runs are.
        let mut at = Vec::new();
        for i in 0..(list.width / 9.0) as usize {
            for j in 0..(list.height / 9.0) as usize {
                at.push((i as f32 * 9.0 + 0.5, j as f32 * 9.0 + 0.25));
            }
        }
        for item in &list.items {
            if let folio_render::Command::Glyphs(run) = &item.command {
                for (p, glyph) in run.positioned().step_by(5) {
                    at.push((
                        p.x - glyph.dx + glyph.advance / 2.0,
                        run.origin.y - run.size / 3.0,
                    ));
                }
            }
        }
        for (x, y) in at {
            let hit = list.hit(x, y);
            let hits: Vec<(usize, Option<usize>)> = hit.iter().map(|h| (h.item, h.glyph)).collect();
            // The server's click: the topmost hit whose node is known.
            let source = hit.into_iter().find_map(|hit| {
                let item = &list.items[hit.item];
                let node = match (&item.command, hit.glyph) {
                    (folio_render::Command::Glyphs(run), Some(g)) => run.glyphs[g].source.0,
                    _ => item.span.source,
                };
                (!node.is_detached()).then(|| (hit.item, hit.glyph, node.0.to_string()))
            });
            points.push(serde_json::json!({ "x": x, "y": y, "hits": hits, "source": source }));
        }
        let hex: String = wire::encode(list)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        input.push_str(&format!("{hex} {}\n", Value::from(points)));
    }
    assert!(!input.is_empty(), "no pages");
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/viewer/folio-viewer.js");
    let mut child = std::process::Command::new("node")
        .current_dir(tests_dir())
        .arg("viewer-hit.cjs")
        .arg(&bundle)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_viewer_hashes_images_as_the_server_does() {
    // The viewer names figures to `/figure/` by `Image::content_hash`,
    // which `contentHash` in @folio/viewer computes again. Needs Node.js only.
    let has_node = std::process::Command::new("node")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_node {
        eprintln!("skipped: Node.js is not installed");
        return;
    }
    let script = include_str!("../src/viewer/folio-viewer.js");
    let start = script.find("function contentHash(").expect("contentHash");
    let end = start + script[start..].find("\n}\n").expect("its end") + 3;
    let mut inputs: Vec<Vec<u8>> = [0, 1, 7, 8, 9, 15, 16, 17, 1000]
        .iter()
        .map(|&n| (0..n).map(|i: usize| (i * 151 + 7) as u8).collect())
        .collect();
    inputs.push(vec![0xff; 64]);
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    for file in ["acceptance/assets/sledge.svg", "figures/assets/field.pdf"] {
        inputs.push(std::fs::read(corpus.join(file)).unwrap());
    }
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let program = format!(
        "{}\nfor (const line of require('fs').readFileSync(0, 'utf8').split('\\n')) {{\n\
         if (line === '') continue;\n\
         console.log(contentHash(Uint8Array.from(Buffer.from(line.slice(1), 'hex'))));\n}}",
        &script[start..end]
    );
    let mut child = std::process::Command::new("node")
        .args(["-e", &program])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdin: String = inputs.iter().map(|i| format!("x{}\n", hex(i))).collect();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let got: Vec<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let want: Vec<String> = inputs
        .iter()
        .map(|bytes| {
            let image = folio_component::Image::new(
                bytes.as_slice().into(),
                folio_component::ImageFormat::Png,
            );
            format!("{:016x}", image.content_hash())
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn figures_are_served_as_svg() {
    use folio_component::ImageFormat;
    let dir = project("figures");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    let mut images = Vec::new();
    for (_, message) in &received.frames {
        if let wire::Message::List(list) = message {
            for item in &list.items {
                if let folio_render::Command::Image(image) = &item.command {
                    images.push(image.image.clone());
                }
            }
        }
    }
    let format = |f: ImageFormat| images.iter().filter(|i| i.format() == f).count();
    assert!(
        format(ImageFormat::Svg) > 0 && format(ImageFormat::Pdf) > 0,
        "{images:?}"
    );

    let token = preview.token().to_owned();
    let path = |image: &folio_component::Image| {
        format!("/figure/{:016x}.svg?token={token}", image.content_hash())
    };
    for image in &images {
        let (head, body) = request(&preview, &path(image), &[]);
        if matches!(image.format(), ImageFormat::Svg | ImageFormat::Pdf) {
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
            assert_eq!(header(&head, "Content-Type"), Some("image/svg+xml"));
            let policy = header(&head, "Content-Security-Policy").expect("a policy");
            assert!(policy.contains("default-src 'none'"), "{policy}");
            let svg = String::from_utf8(body).unwrap();
            // Stretched to any box that holds the figure, as in the PDF.
            assert!(
                svg.starts_with("<svg preserveAspectRatio=\"none\" "),
                "{svg:.100}"
            );
            // The figure itself, embedded: a PDF figure as the SVG it
            // converts to.
            assert!(
                svg.contains("href=\"data:image/svg+xml;base64,"),
                "{svg:.300}"
            );
        } else {
            // Raster images are drawn from the list's own bytes.
            assert_eq!(get(&preview, &path(image), &[]).0, "HTTP/1.1 404 Not Found");
        }
    }
    let svg = images
        .iter()
        .find(|i| i.format() == ImageFormat::Svg)
        .unwrap();
    let without_token = format!("/figure/{:016x}.svg", svg.content_hash());
    assert_eq!(
        get(&preview, &without_token, &[]).0,
        "HTTP/1.1 403 Forbidden"
    );
    // The hash only as 16 lowercase digits: in capitals, or with a sign
    // for its first digit, it names nothing.
    let lower = format!("{:016x}", svg.content_hash());
    let mut bad = vec![
        "/figure/0123.svg".to_owned(),
        "/figure/zzzzzzzzzzzzzzzz.svg".to_owned(),
        "/figure/0000000000000000.svg".to_owned(),
    ];
    if lower.bytes().any(|b| b.is_ascii_alphabetic()) {
        bad.push(format!("/figure/{}.svg", lower.to_uppercase()));
    }
    if let Some(rest) = lower.strip_prefix('0') {
        bad.push(format!("/figure/+{rest}.svg"));
    }
    for bad in &bad {
        let target = format!("{bad}?token={token}");
        assert_eq!(
            get(&preview, &target, &[]).0,
            "HTTP/1.1 404 Not Found",
            "{bad}"
        );
    }
}

#[test]
fn a_broken_manifest_keeps_the_last_valid_one_with_a_banner() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);

    // A manifest that does not parse: the world keeps the last valid one,
    // whose pages stay, and says so.
    let manifest = edit(dir.path(), "folio.toml", "[project]", "[project");
    preview.changed([&manifest]);
    let broken = updated(&events, |u| u.revision > first.revision);
    assert!(broken.banner.is_some(), "{broken:?}");
    assert_eq!(broken.pages, first.pages);
    assert!(broken.lists.is_empty());
    assert!(broken.diagnostics.iter().any(|d| d.is_error()));
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, broken.revision);
    assert!(received.update["banner"].is_string());
    assert_eq!(received.frames.len(), first.pages);
    let errors = received.update["diagnostics"].as_array().unwrap();
    assert!(errors.iter().any(|d| d["location"]["path"] == "folio.toml"));

    // Fixed again.
    edit(dir.path(), "folio.toml", "[project", "[project]");
    preview.changed([&manifest]);
    let fixed = updated(&events, |u| u.revision > broken.revision);
    assert!(fixed.banner.is_none(), "{fixed:?}");
    assert!(fixed.diagnostics.is_empty(), "{fixed:?}");
    let received = receive_from(&mut ws, fixed.revision);
    assert!(received.update["banner"].is_null());
}

#[test]
fn when_nothing_can_be_laid_out_the_last_pages_stay_with_a_banner() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);

    // The entry file is gone.
    let entry = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&entry).unwrap();
    std::fs::remove_file(&entry).unwrap();
    preview.changed([&entry]);
    let broken = updated(&events, |u| u.revision > first.revision);
    assert!(
        broken.diagnostics.iter().any(|d| d.is_error()),
        "{broken:?}"
    );
    assert!(broken.banner.is_some(), "{broken:?}");
    assert_eq!(broken.pages, first.pages, "the last pages stay");
    assert!(broken.lists.is_empty());

    std::fs::write(&entry, text).unwrap();
    preview.changed([&entry]);
    let fixed = updated(&events, |u| u.revision > broken.revision);
    assert!(fixed.banner.is_none(), "{fixed:?}");
    assert!(
        fixed.lists.is_empty(),
        "the pages are as they were: {fixed:?}"
    );
}

#[test]
fn failing_constructs_are_error_markers_on_the_pages() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let file = edit(
        dir.path(),
        "main.fol",
        "= Section A",
        "= Section A #nonexistent()",
    );
    preview.changed([file]);
    let next = updated(&events, |u| u.revision > first.revision);
    assert!(
        next.banner.is_none(),
        "partial compilation lays the rest out"
    );
    assert!(next.diagnostics.iter().any(|d| d.is_error()));
    assert!(!next.lists.is_empty());
}

#[test]
fn outputs_are_written_once_the_project_is_quiet() {
    let dir = project("exam");
    let written: Arc<Mutex<Vec<(u64, usize)>>> = Arc::default();
    let sink = written.clone();
    let (_preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(Duration::from_millis(200))
            .on_outputs(move |outputs: &Outputs| {
                let pdfs = outputs
                    .outputs
                    .iter()
                    .filter(|(o, path)| {
                        path.is_some() && o.result.as_ref().is_ok_and(|c| c.output.is_some())
                    })
                    .count();
                sink.lock().unwrap().push((outputs.revision, pdfs));
            })
    });
    let first = updated(&events, |u| u.pages > 0);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Written { revision }) => {
                assert_eq!(revision, first.revision);
                break;
            }
            Ok(_) => {}
            Err(_) => panic!("nothing was written"),
        }
    }
    // Both PDF builds and the exam's DOCX.
    assert_eq!(*written.lock().unwrap(), [(first.revision, 3)]);
}

#[test]
fn outputs_are_handed_over_again_while_writing_fails() {
    // A hook whose write failed asks for the outputs again (#601): they
    // are handed over after a quiet period that doubles each time, for the
    // same revision, until it stops asking.
    let dir = project("exam");
    let handed: Arc<Mutex<Vec<(u64, Instant)>>> = Arc::default();
    let sink = handed.clone();
    let idle = Duration::from_millis(200);
    let (_preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(idle)
            .on_outputs(move |outputs: &Outputs| {
                let mut handed = sink.lock().unwrap();
                handed.push((outputs.revision, Instant::now()));
                if handed.len() < 3 {
                    outputs.retry();
                }
            })
    });
    let first = updated(&events, |u| u.pages > 0);
    let mut written = 0;
    let deadline = Instant::now() + TIMEOUT;
    while written < 3 {
        match events.recv_deadline(deadline) {
            Ok(Event::Written { revision }) => {
                assert_eq!(revision, first.revision);
                written += 1;
            }
            Ok(_) => {}
            Err(_) => panic!("handed over {written} time(s), not 3"),
        }
    }
    // No fourth time once the hook stops asking.
    let quiet = Instant::now() + idle * 5;
    while let Ok(event) = events.recv_deadline(quiet) {
        assert!(!matches!(event, Event::Written { .. }), "{event:?}");
    }
    let handed = handed.lock().unwrap();
    assert_eq!(handed.len(), 3);
    assert!(handed.iter().all(|(r, _)| *r == first.revision));
    // Each after a further quiet period, which doubles.
    assert!(handed[1].1 - handed[0].1 >= idle, "{handed:?}");
    assert!(handed[2].1 - handed[1].1 >= idle * 2, "{handed:?}");
}

#[test]
fn nothing_is_written_while_the_manifest_has_errors() {
    let dir = project("exam");
    let written: Arc<Mutex<Vec<u64>>> = Arc::default();
    let sink = written.clone();
    let idle = Duration::from_millis(200);
    let (preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(idle)
            .on_outputs(move |outputs: &Outputs| sink.lock().unwrap().push(outputs.revision))
    });
    let first = updated(&events, |u| u.pages > 0);
    let wait_written = |after: u64| {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match events.recv_deadline(deadline) {
                Ok(Event::Written { revision }) if revision > after => return revision,
                Ok(_) => {}
                Err(_) => panic!("nothing was written"),
            }
        }
    };
    wait_written(0);

    // A broken manifest, then an edit to the content: the preview shows
    // the edit under the last valid manifest, with its banner, but writes
    // nothing, as `folio build` would refuse the project.
    let manifest = edit(dir.path(), "folio.toml", "[project]", "[project");
    preview.changed([&manifest]);
    let broken = updated(&events, |u| u.revision > first.revision);
    assert!(broken.banner.is_some(), "{broken:?}");
    let file = edit(dir.path(), "main.fol", "= Section A", "= Section A edited");
    preview.changed([file]);
    let edited = updated(&events, |u| u.revision > broken.revision);
    assert!(edited.banner.is_some(), "{edited:?}");
    assert!(!edited.lists.is_empty(), "the edit is shown: {edited:?}");
    let quiet = Instant::now() + idle * 5;
    while let Ok(event) = events.recv_deadline(quiet) {
        assert!(
            !matches!(event, Event::Written { .. }),
            "written while the manifest has errors: {event:?}"
        );
    }
    assert_eq!(*written.lock().unwrap(), [first.revision]);

    // Fixed again: the edit is written.
    edit(dir.path(), "folio.toml", "[project", "[project]");
    preview.changed([&manifest]);
    let fixed = updated(&events, |u| u.revision > edited.revision);
    assert!(fixed.banner.is_none(), "{fixed:?}");
    assert_eq!(wait_written(edited.revision), fixed.revision);
    assert_eq!(*written.lock().unwrap(), [first.revision, fixed.revision]);
}

#[test]
fn nothing_is_written_while_the_manifest_is_missing() {
    let dir = project("exam");
    let written: Arc<Mutex<Vec<u64>>> = Arc::default();
    let sink = written.clone();
    let idle = Duration::from_millis(200);
    let (preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(idle)
            .on_outputs(move |outputs: &Outputs| sink.lock().unwrap().push(outputs.revision))
    });
    let first = updated(&events, |u| u.pages > 0);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Written { revision }) if revision == first.revision => break,
            Ok(_) => {}
            Err(_) => panic!("nothing was written"),
        }
    }

    // The manifest is gone: the world keeps it, but `folio build` would
    // find no project, so nothing is written.
    let manifest = dir.path().join("folio.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::remove_file(&manifest).unwrap();
    preview.changed([&manifest]);
    let gone = updated(&events, |u| u.revision > first.revision);
    let quiet = Instant::now() + idle * 5;
    while let Ok(event) = events.recv_deadline(quiet) {
        assert!(
            !matches!(event, Event::Written { .. }),
            "written while the manifest is missing: {event:?}"
        );
    }
    assert_eq!(*written.lock().unwrap(), [first.revision]);

    std::fs::write(&manifest, text).unwrap();
    preview.changed([&manifest]);
    let back = updated(&events, |u| u.revision > gone.revision);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Written { revision }) => {
                assert_eq!(revision, back.revision);
                break;
            }
            Ok(_) => {}
            Err(_) => panic!("nothing was written"),
        }
    }
}

#[test]
fn pages_that_look_the_same_get_new_span_maps() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    receive_from(&mut ws, first.revision);
    // The document moved to another file: the pages show the same, from
    // other sources.
    let entry = dir.path().join("main.fol");
    let chapter = dir.path().join("chapter.fol");
    std::fs::rename(&entry, &chapter).unwrap();
    std::fs::write(&entry, "#include \"chapter.fol\"\n").unwrap();
    preview.changed([&entry, &chapter]);
    let next = updated(&events, |u| u.revision > first.revision);
    assert!(next.lists.is_empty(), "{next:?}");
    assert_eq!(next.spans, (0..next.pages).collect::<Vec<_>>());
    let received = receive_from(&mut ws, next.revision);
    assert_eq!(received.frames.len(), next.pages);
    assert!(
        received
            .frames
            .iter()
            .all(|(_, m)| matches!(m, wire::Message::Spans(_)))
    );
}

#[test]
fn a_font_change_sends_every_page_again() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let before = receive_from(&mut ws, first.revision);
    // A font file in the project's font directory, of a family the exam
    // does not use: the pages' hashes stay, but every page is drawn again.
    let font =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio-fonts/bundled/NewCM10-Regular.otf");
    let fonts = dir.path().join("fonts");
    std::fs::create_dir(&fonts).unwrap();
    std::fs::copy(&font, fonts.join(font.file_name().unwrap())).unwrap();
    preview.changed([&fonts]);
    let next = updated(&events, |u| u.revision > first.revision);
    assert_eq!(next.lists, (0..next.pages).collect::<Vec<_>>());
    let received = receive_from(&mut ws, next.revision);
    assert_eq!(
        received.frames.len(),
        next.pages,
        "the client gets every page"
    );
    assert_ne!(
        received.update["fonts"], before.update["fonts"],
        "the client drops the glyphs it has"
    );
    assert!(
        received
            .frames
            .iter()
            .all(|(_, m)| matches!(m, wire::Message::List(_)))
    );
}

/// So does one in a package's fonts (#2045), also where the file keeps its
/// names and its length, which leaves the pages' hashes as they were.
#[test]
fn a_package_font_change_sends_every_page_again() {
    let dir = project("exam");
    let manifest = dir.path().join("folio.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let declared = format!("{text}\n[components]\n\"@school/theme\" = {{ path = \"theme\" }}\n");
    std::fs::write(&manifest, declared).unwrap();
    let theme = dir.path().join("theme");
    std::fs::create_dir_all(theme.join("fonts")).unwrap();
    std::fs::write(
        theme.join("folio-package.toml"),
        "[package]\nname = \"@school/theme\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
         edition = \"2027\"\n",
    )
    .unwrap();
    std::fs::write(theme.join("lib.fol"), "").unwrap();
    let mut font = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio-fonts/bundled/NewCM10-Regular.otf"),
    )
    .unwrap();
    font.push(0);
    let file = theme.join("fonts/Regular.otf");
    std::fs::write(&file, &font).unwrap();

    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    *font.last_mut().unwrap() = 1;
    std::fs::write(&file, &font).unwrap();
    preview.changed([&file]);
    let next = updated(&events, |u| u.revision > first.revision);
    assert_eq!(next.lists, (0..next.pages).collect::<Vec<_>>());
}

/// Reads text messages until one of `kind`, skipping revisions.
fn message_of(ws: &mut WebSocket<TcpStream>, kind: &str) -> Value {
    loop {
        match ws.read().unwrap() {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == kind {
                    return value;
                }
            }
            Message::Binary(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[test]
fn the_cursor_reveals_pages_and_a_click_finds_the_source() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let laid_out = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let first = receive_from(&mut ws, laid_out.revision);
    let revision = first.update["revision"].as_u64().unwrap();
    indexed(&events, revision);
    let text = std::fs::read_to_string(dir.path().join("main.fol")).unwrap();
    let at = text.find("Answer *all*").unwrap();

    // The editor's cursor, inside the word: one glyph.
    assert_eq!(preview.reveal("main.fol", at + 2..at + 2), 1);
    let reveal = message_of(&mut ws, "reveal");
    assert_eq!(reveal["revision"], revision);
    let area = &reveal["areas"][0];
    assert_eq!(area["page"], 0);
    let rect: Vec<f64> = serde_json::from_value(area["rect"].clone()).unwrap();
    assert!(rect[2] > 0.0 && rect[3] > 0.0);
    // A range: the whole word, one area.
    assert_eq!(preview.reveal("main.fol", at..at + 6), 1);
    let word = message_of(&mut ws, "reveal");
    let wide: Vec<f64> = serde_json::from_value(word["areas"][0]["rect"].clone()).unwrap();
    assert!(wide[2] > rect[2]);
    // Nowhere: nothing is sent.
    assert_eq!(preview.reveal("nothing.fol", 0..0), 0);

    // A click in the middle of that glyph finds its character.
    let click = serde_json::json!({
        "type": "click", "revision": revision, "page": 0,
        "x": rect[0] + rect[2] / 2.0, "y": rect[1] + rect[3] / 2.0,
    });
    ws.send(Message::text(click.to_string())).unwrap();
    let source = message_of(&mut ws, "source");
    assert_eq!(source["location"]["path"], "main.fol");
    assert_eq!(
        source["location"]["bytes"],
        serde_json::json!({"start": at + 2, "end": at + 3})
    );
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Clicked(clicked)) => {
                assert_eq!(clicked.location.bytes, at + 2..at + 3);
                assert_eq!(clicked.location.start.line, 5);
                break;
            }
            Ok(_) => {}
            Err(_) => panic!("no click event"),
        }
    }

    // A click on another revision, or off every item, finds nothing; a
    // message of a later version is ignored.
    ws.send(Message::text(r#"{"type":"later","x":1}"#)).unwrap();
    let stale = serde_json::json!({
        "type": "click", "revision": revision + 100, "page": 0,
        "x": rect[0] + 1.0, "y": rect[1] + 1.0,
    });
    ws.send(Message::text(stale.to_string())).unwrap();
    assert!(message_of(&mut ws, "source")["location"].is_null());
    let off = serde_json::json!({
        "type": "click", "revision": revision, "page": 99, "x": 1.0, "y": 1.0,
    });
    ws.send(Message::text(off.to_string())).unwrap();
    assert!(message_of(&mut ws, "source")["location"].is_null());
}

#[test]
fn diagnostics_are_marked_on_the_pages() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let laid_out = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let first = receive_from(&mut ws, laid_out.revision);
    let revision = first.update["revision"].as_u64().unwrap();
    let file = edit(
        dir.path(),
        "main.fol",
        "= Section A",
        "= Section A #nonexistent",
    );
    preview.changed([file]);
    let edited = updated(&events, |u| u.revision > revision);
    // The overlays follow the pages, in an update of the same revision.
    let mut next = receive_from(&mut ws, edited.revision);
    while next.update["overlays"].as_array().unwrap().is_empty() {
        next = receive(&mut ws);
    }
    assert_eq!(next.update["revision"], edited.revision);
    let diagnostics = next.update["diagnostics"].as_array().unwrap();
    let error = diagnostics
        .iter()
        .position(|d| d["severity"] == "error")
        .expect("an error");
    let overlays = next.update["overlays"].as_array().unwrap();
    let marked = overlays
        .iter()
        .find(|o| o["diagnostic"] == error)
        .expect("the error is marked on a page");
    assert!(!marked["rects"].as_array().unwrap().is_empty());
}

#[test]
fn glyphs_are_rasterised_for_clients_that_draw() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let laid_out = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let first = receive_from(&mut ws, laid_out.revision);
    let (font, id) = first
        .frames
        .iter()
        .find_map(|(_, message)| match message {
            wire::Message::List(list) => list.items.iter().find_map(|item| match &item.command {
                folio_render::Command::Glyphs(run) => Some((run.font.0, run.glyphs[0].id)),
                _ => None,
            }),
            _ => None,
        })
        .expect("a glyph run");
    let token = preview.token();
    let (status, body) = get(
        &preview,
        &format!("/glyphs/{font}?token={token}&size=24&g={id}.0,{id}.2,3"),
        &[],
    );
    assert!(status.contains("200"), "{status}");
    let u32_at = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap());
    assert_eq!(u32_at(0), 3);
    let mut at = 4;
    let mut glyphs = Vec::new();
    for _ in 0..3 {
        let gid = u16::from_le_bytes(body[at..at + 2].try_into().unwrap());
        let sub = body[at + 2];
        let (width, height) = (u32_at(at + 12), u32_at(at + 16));
        at += 20 + (width * height) as usize;
        glyphs.push((gid, sub, width, height));
    }
    assert_eq!(at, body.len());
    assert_eq!((glyphs[0].0, glyphs[0].1), (id, 0));
    assert_eq!((glyphs[1].0, glyphs[1].1), (id, 2));
    assert!(glyphs[0].2 > 0 && glyphs[0].3 > 0);

    for bad in [
        format!("/glyphs/{font}?token={token}&size=0&g=1"),
        format!("/glyphs/{font}?token={token}&size=24&g=1.4"),
        format!("/glyphs/{font}?token={token}&size=99999&g=1"),
        format!("/glyphs/x?token={token}&size=24&g=1"),
    ] {
        assert!(get(&preview, &bad, &[]).0.contains("400"), "{bad}");
    }
    let (missing, _) = get(
        &preview,
        &format!("/glyphs/999?token={token}&size=24&g=1"),
        &[],
    );
    assert!(missing.contains("404"));
    let (refused, _) = get(&preview, &format!("/glyphs/{font}?size=24&g=1"), &[]);
    assert!(refused.contains("403"));
}

#[test]
fn pages_kept_from_an_earlier_revision_find_no_source() {
    let dir = project("exam");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    indexed(&events, first.revision);
    let text = std::fs::read_to_string(dir.path().join("main.fol")).unwrap();
    let at = text.find("Answer").unwrap();
    assert_eq!(preview.reveal("main.fol", at..at), 1);

    // The entry file is gone: the last pages stay, under a banner.
    let entry = dir.path().join("main.fol");
    std::fs::remove_file(&entry).unwrap();
    preview.changed([&entry]);
    let broken = updated(&events, |u| u.revision > first.revision);
    assert!(broken.banner.is_some());
    assert_eq!(preview.reveal("main.fol", at..at), 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    receive_from(&mut ws, broken.revision);
    let click = serde_json::json!({
        "type": "click", "revision": broken.revision, "page": 0, "x": 100.0, "y": 100.0,
    });
    ws.send(Message::text(click.to_string())).unwrap();
    assert!(message_of(&mut ws, "source")["location"].is_null());
}

/// A project of `sections` sections of prose, many pages long, in a
/// temporary directory.
fn long_project(sections: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en\"\n",
    )
    .unwrap();
    let mut text = String::new();
    for s in 0..sections {
        text.push_str(&format!("= Section {s}\n\n"));
        for p in 0..4 {
            for w in 0..15 {
                text.push_str(&format!("Sentence {w} of paragraph {p} in section {s}. "));
            }
            text.push_str("\n\n");
        }
    }
    std::fs::write(dir.path().join("main.fol"), text).unwrap();
    dir
}

#[test]
fn the_visible_pages_are_laid_out_first() {
    let dir = long_project(30);
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    assert!(first.pages >= 10, "{} pages", first.pages);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    receive_from(&mut ws, first.revision);
    ws.send(Message::text(r#"{"type":"visible","pages":[0,1]}"#))
        .unwrap();
    // A click is answered after the visible pages are recorded.
    let click = serde_json::json!({
        "type": "click", "revision": first.revision, "page": 0, "x": 100.0, "y": 100.0,
    });
    ws.send(Message::text(click.to_string())).unwrap();
    message_of(&mut ws, "source");

    // A sentence added at the top reflows every page.
    let file = edit(
        dir.path(),
        "main.fol",
        "Sentence 0 of paragraph 0 in section 0.",
        "Sentence 0 of paragraph 0 in section 0, said again at length.",
    );
    preview.changed([file]);
    let deadline = Instant::now() + TIMEOUT;
    let (revision, laid, early) = loop {
        match events.recv_deadline(deadline) {
            Ok(Event::FirstPages {
                revision,
                laid,
                pages,
                lists,
                spans,
            }) => {
                assert!(revision > first.revision);
                assert_eq!(pages, first.pages, "the pages after stay");
                assert!(spans.is_empty(), "{spans:?}");
                break (revision, laid, lists);
            }
            Ok(Event::Updated(update)) if update.revision > first.revision => {
                panic!(
                    "checked before the first pages were sent: {:?}",
                    update.lists
                )
            }
            Ok(_) => {}
            Err(_) => panic!("no first pages in time"),
        }
    };
    // Through the last visible page, and not the whole document.
    assert!(
        (2..first.pages).contains(&laid),
        "{laid} pages laid out first"
    );
    assert!(!early.is_empty());
    assert!(early.iter().all(|&i| i < laid), "{early:?}");
    let next = updated(&events, |u| u.revision == revision);
    assert!(next.banner.is_none());
    // The rest follows; the pages laid out first are not sent again.
    assert!(next.lists.iter().all(|&i| i >= laid), "{:?}", next.lists);
    assert!(next.lists.len() > first.pages / 2, "{:?}", next.lists);
    indexed(&events, revision);

    // The client receives each page that changed once, the first pages
    // first, whether in an update of their own or, when the server sends
    // only the latest, together with the rest.
    let mut sent = Vec::new();
    while sent.len() < early.len() + next.lists.len() {
        let received = receive_from(&mut ws, revision);
        assert_eq!(received.update["revision"], revision);
        let frames: Vec<usize> = received.frames.iter().map(|(i, _)| *i as usize).collect();
        if received.update["partial"] == true {
            assert!(frames.iter().all(|&i| i < laid), "{frames:?}");
        } else {
            assert_eq!(received.update["partial"], false);
        }
        sent.extend(frames);
    }
    let mut expected = early.clone();
    expected.extend(&next.lists);
    assert_eq!(sent.len(), expected.len(), "{sent:?}");
    assert_eq!(&sent[..2], &[0, 1], "{sent:?}");
    sent.sort_unstable();
    expected.sort_unstable();
    assert_eq!(sent, expected);
    preview.stop();
}

#[test]
fn without_a_visible_page_the_revision_is_sent_at_once() {
    let dir = long_project(30);
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let file = edit(
        dir.path(),
        "main.fol",
        "Sentence 0 of paragraph 0 in section 0.",
        "Sentence 0 of paragraph 0 in section 0, said again at length.",
    );
    preview.changed([file]);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::FirstPages { .. }) => panic!("no client said what it shows"),
            Ok(Event::Updated(update)) if update.revision > first.revision => {
                assert!(update.lists.contains(&0), "{:?}", update.lists);
                break;
            }
            Ok(_) => {}
            Err(_) => panic!("no update in time"),
        }
    }
    preview.stop();
}

/// The page counts of every revision sent, first pages and updates, until
/// `until`, with the revision of each.
fn page_counts(events: &Receiver<Event>, until: Instant) -> Vec<(u64, usize)> {
    let mut counts = Vec::new();
    while let Ok(event) = events.recv_deadline(until) {
        match event {
            Event::FirstPages {
                revision, pages, ..
            } => counts.push((revision, pages)),
            Event::Updated(update) => counts.push((update.revision, update.pages)),
            _ => {}
        }
    }
    counts
}

// Held until the writer closes the file, which inotify reports; other
// watchers hold nothing until they have reported a close.
#[cfg(target_os = "linux")]
#[test]
fn saves_in_place_never_show_the_file_between_truncate_and_write() {
    let dir = long_project(6);
    let (preview, events) = start(dir.path(), |o| o);
    let first = updated(&events, |u| u.pages > 0);
    assert!(first.pages >= 2, "{} pages", first.pages);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    receive_from(&mut ws, first.revision);
    ws.send(Message::text(r#"{"type":"visible","pages":[0]}"#))
        .unwrap();

    // Each save truncates the file, waits longer than the debounce, and
    // writes it again, as a slow editor saving in place would.
    let file = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&file).unwrap();
    let saver = std::thread::spawn(move || {
        for i in 0..25 {
            let new = text.replacen("Section 0", &format!("Section 0, save {i}"), 1);
            let mut handle = std::fs::File::create(&file).unwrap();
            std::thread::sleep(Duration::from_millis(40));
            handle.write_all(new.as_bytes()).unwrap();
            drop(handle);
            std::thread::sleep(Duration::from_millis(15));
        }
    });
    let counts = page_counts(&events, Instant::now() + Duration::from_secs(4));
    saver.join().unwrap();
    assert!(
        counts.iter().any(|&(r, _)| r > first.revision),
        "no revision sent: {counts:?}"
    );
    assert!(
        counts.iter().all(|&(_, pages)| pages == first.pages),
        "{} pages, then {counts:?}",
        first.pages
    );
    preview.stop();
}

#[test]
fn saves_faster_than_a_check_still_update_the_pages() {
    let dir = long_project(30);
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let file = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&file).unwrap();
    // A save every 20 ms, each reflowing every page and cancelling the
    // check of the save before if nothing else did.
    let start = Instant::now();
    let mut i = 0;
    let mut sent = None;
    while sent.is_none() && start.elapsed() < Duration::from_secs(10) {
        let words = "word ".repeat(i * 7);
        let new = text.replacen("Sentence 0 ", &format!("{words}Sentence 0 "), 1);
        std::fs::write(&file, new).unwrap();
        preview.changed([&file]);
        i += 1;
        std::thread::sleep(Duration::from_millis(20));
        while let Ok(event) = events.try_recv() {
            if let Event::Updated(update) = event
                && update.revision > first.revision
                && sent.is_none()
            {
                sent = Some(start.elapsed());
            }
        }
    }
    let sent = sent.expect("no revision sent while the saves went on");
    eprintln!("first revision sent after {sent:?} of saves");
    preview.stop();
}

/// `paint.cjs` running against a preview: its lines arrive on a channel,
/// and dropping it closes its standard input, which stops it.
struct Painter {
    child: std::process::Child,
    lines: Receiver<String>,
}

impl Painter {
    /// Starts `paint.cjs` showing page `page` and waits until it is ready;
    /// returns it with the revision it shows.
    fn start(url: &str, page: usize) -> (Self, u64) {
        let mut child = std::process::Command::new("node")
            .current_dir(tests_dir())
            .args(["paint.cjs", url, &page.to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = unbounded();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut painter = Self { child, lines };
        let revision = painter.until("ready", 0).0;
        (painter, revision)
    }

    /// Waits for a line `<word> <revision>` with a revision after `after`;
    /// returns it with the lines of holes seen before it.
    fn until(&mut self, word: &str, after: u64) -> (u64, Vec<String>) {
        let deadline = Instant::now() + TIMEOUT;
        let mut holes = Vec::new();
        loop {
            let line = self
                .lines
                .recv_deadline(deadline)
                .unwrap_or_else(|_| panic!("no `{word}` from paint.cjs in time"));
            assert!(!line.starts_with("error "), "the viewer failed: {line}");
            let (w, r) = line.split_once(' ').expect("a word and a revision");
            let r: u64 = r.parse().unwrap();
            if w == "holes" && r > after {
                holes.push(line.clone());
            }
            if w == word && r > after {
                return (r, holes);
            }
        }
    }
}

impl Painter {
    /// Closes its standard input and checks that it exits cleanly, as it
    /// does unless the viewer threw.
    fn finish(mut self) {
        drop(self.child.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "paint.cjs failed: {status}");
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + TIMEOUT;
        while self.child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn edits_never_paint_text_with_holes() {
    // Each edit reflows the first page, so its glyphs land on quarter-pixel
    // offsets the viewer has not fetched yet: the old pixels stay, or a
    // fetched offset stands in, until they arrive, and no frame shows text
    // with holes. Needs Node.js with Playwright, as above.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = long_project(3);
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    updated(&events, |u| u.pages > 0);
    let (mut painter, mut revision) = Painter::start(&preview.url(), 0);
    let file = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut times = Vec::new();
    for i in 1..=5 {
        let words = "reflowed ".repeat(i * 3);
        let new = text.replacen("Sentence 0 ", &format!("{words}Sentence 0 "), 1);
        std::fs::write(&file, new).unwrap();
        let start = Instant::now();
        preview.changed([&file]);
        let (painted, holes) = painter.until("painted", revision);
        times.push(start.elapsed());
        assert!(holes.is_empty(), "edit {i}: {holes:?}");
        revision = painted;
    }
    eprintln!("edit to the completed canvas: {times:?}");
    painter.finish();
    preview.stop();
}

/// Reads one revision's binary frames as they came, to its `done`.
fn raw_frames(ws: &mut WebSocket<TcpStream>) -> (u64, Vec<Vec<u8>>) {
    let mut frames = Vec::new();
    loop {
        match ws.read().unwrap() {
            Message::Binary(bytes) => frames.push(bytes[4..].to_vec()),
            Message::Text(text) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["type"] == "done" {
                    return (message["revision"].as_u64().unwrap(), frames);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn images_are_sent_once_to_clients_that_keep_them() {
    let dir = project("figures");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    let mut keeps = connect(&preview, preview.token(), None).unwrap();
    let mut plain = connect(&preview, preview.token(), None).unwrap();
    let mut images = wire::Images::new();
    loop {
        let (revision, frames) = raw_frames(&mut keeps);
        for frame in &frames {
            wire::decode_with(frame, &mut images).unwrap();
        }
        if revision >= first.revision {
            break;
        }
    }
    while raw_frames(&mut plain).0 < first.revision {}
    assert!(!images.is_empty(), "the figures were sent");
    keeps
        .send(Message::text(
            r#"{"type":"visible","pages":[0],"images":true}"#,
        ))
        .unwrap();
    // A visible message is answered by nothing: a click after it is, once
    // the server has read both.
    let click = serde_json::json!({
        "type": "click", "revision": first.revision, "page": 0, "x": 1.0, "y": 1.0,
    });
    keeps.send(Message::text(click.to_string())).unwrap();
    message_of(&mut keeps, "source");

    // A paragraph before the first figure moves every page.
    let file = edit(
        dir.path(),
        "main.fol",
        "#figure[#image(\"assets/wave.png\"",
        "A paragraph that moves every page.\n\n#figure[#image(\"assets/wave.png\"",
    );
    preview.changed([file]);
    let next = updated(&events, |u| u.revision > first.revision);
    let named_alone = |frames: &[Vec<u8>]| {
        frames
            .iter()
            .filter(|frame| wire::decode(frame) == Err(wire::DecodeError::UnknownImage))
            .count()
    };
    let (mut kept, mut whole) = (Vec::new(), Vec::new());
    while kept.is_empty() || raw_frames_revision(&kept) < next.revision {
        kept.push(raw_frames(&mut keeps));
    }
    while whole.is_empty() || raw_frames_revision(&whole) < next.revision {
        whole.push(raw_frames(&mut plain));
    }
    let kept: Vec<Vec<u8>> = kept.into_iter().flat_map(|(_, f)| f).collect();
    let whole: Vec<Vec<u8>> = whole.into_iter().flat_map(|(_, f)| f).collect();
    assert!(
        named_alone(&kept) > 0,
        "the client that keeps images got them again"
    );
    for frame in &kept {
        wire::decode_with(frame, &mut images).expect("named images it has");
    }
    assert_eq!(
        named_alone(&whole),
        0,
        "a plain client was sent lists without bytes"
    );

    // A client that lacks an image it was named is sent the pages that show
    // it again, whole.
    let hash = kept
        .iter()
        .find_map(|frame| {
            let Ok(wire::Message::List(list)) = wire::decode_with(frame, &mut images) else {
                return None;
            };
            list.items.iter().find_map(|item| match &item.command {
                folio_render::Command::Image(image) => Some(image.image.content_hash()),
                _ => None,
            })
        })
        .expect("an image on the pages");
    let missing = serde_json::json!({"type": "missing", "images": [format!("{hash:016x}")]});
    keeps.send(Message::text(missing.to_string())).unwrap();
    // Updates already on their way (the overlays) may come first.
    let whole_again = (0..5).any(|_| {
        raw_frames(&mut keeps)
            .1
            .iter()
            .any(|frame| match wire::decode(frame) {
                Ok(wire::Message::List(list)) => list.items.iter().any(|item| {
                    matches!(&item.command, folio_render::Command::Image(image)
                        if image.image.content_hash() == hash)
                }),
                _ => false,
            })
    });
    assert!(whole_again, "the missing image was not sent again");
    preview.stop();
}

/// The revision of the last of the updates read.
fn raw_frames_revision(read: &[(u64, Vec<Vec<u8>>)]) -> u64 {
    read.last().map_or(0, |(revision, _)| *revision)
}

#[test]
fn every_version_is_written() {
    // A project with shuffled versions writes each variant in each version (SPEC §6.4),
    // never the paper in source order.
    let dir = project("versions");
    // Each output's path, and whether it compiled to a file.
    type Written = Vec<(Option<String>, bool)>;
    let written: Arc<Mutex<Written>> = Arc::default();
    let sink = written.clone();
    let (_preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(Duration::from_millis(200))
            .on_outputs(move |outputs: &Outputs| {
                // Asserted on the test's thread, not the writer's.
                let mut sink = sink.lock().unwrap();
                sink.clear();
                for (output, path) in &outputs.outputs {
                    let compiled = output.result.as_ref().is_ok_and(|c| c.output.is_some());
                    sink.push((path.clone(), compiled));
                }
            })
    });
    updated(&events, |u| u.pages > 0);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.recv_deadline(deadline) {
            Ok(Event::Written { .. }) => break,
            Ok(_) => {}
            Err(_) => panic!("nothing was written"),
        }
    }
    let written = written.lock().unwrap().clone();
    assert!(written.iter().all(|(_, compiled)| *compiled), "{written:?}");
    let paths: Vec<_> = written.into_iter().filter_map(|(path, _)| path).collect();
    assert_eq!(
        paths,
        [
            "out/main-exam-A.pdf",
            "out/main-markscheme-A.pdf",
            "out/main-exam-B.pdf",
            "out/main-markscheme-B.pdf"
        ]
    );
}

// A file reached through a link inside the project is read under both
// paths, and the watcher names it by one of them (here the link's, which
// is why the document includes it by the other): while it is truncated
// and still open, the whole project is read again, as after lost events,
// and the document must not show it empty.
#[cfg(target_os = "linux")]
#[test]
fn a_file_read_through_a_link_while_written_is_not_shown() {
    let dir = long_project(6);
    let root = dir.path();
    std::fs::create_dir(root.join("shared")).unwrap();
    let text = std::fs::read_to_string(root.join("main.fol")).unwrap();
    std::fs::write(root.join("shared/a.fol"), &text).unwrap();
    std::os::unix::fs::symlink("shared", root.join("chapters")).unwrap();
    std::fs::write(root.join("main.fol"), "#include \"shared/a.fol\"\n").unwrap();
    let (preview, events) = start(root, |o| o);
    let first = updated(&events, |u| u.pages > 0);
    assert!(first.pages >= 2, "{} pages", first.pages);

    let file = root.join("shared/a.fol");
    let mut handle = std::fs::File::create(&file).unwrap();
    // The truncate's event is handled: the file is held. Both waits are
    // well inside its hold of half a second.
    let mut counts = page_counts(&events, Instant::now() + Duration::from_millis(100));
    preview.changed([root]);
    counts.extend(page_counts(
        &events,
        Instant::now() + Duration::from_millis(150),
    ));
    assert!(
        counts.iter().all(|&(_, pages)| pages == first.pages),
        "{} pages, then {counts:?} while the file was written",
        first.pages
    );
    // The save, twice as long, is shown once it is closed.
    handle
        .write_all(format!("{text}{text}").as_bytes())
        .unwrap();
    drop(handle);
    let saved = updated(&events, |u| u.pages > first.pages);
    assert!(saved.pages > first.pages);
    preview.stop();
}

// A source emptied on purpose is held as if caught mid-save, and shown
// empty once its hold runs out.
#[cfg(target_os = "linux")]
#[test]
fn a_source_emptied_on_purpose_is_shown_empty() {
    let dir = long_project(6);
    let (preview, events) = start(dir.path(), |o| o);
    let first = updated(&events, |u| u.pages > 0);
    assert!(first.pages >= 2, "{} pages", first.pages);
    std::fs::write(dir.path().join("main.fol"), "").unwrap();
    let emptied = updated(&events, |u| u.pages < first.pages);
    assert_eq!(emptied.pages, 1);
    preview.stop();
}

/// A small project with two versions whose version B has an error.
fn versioned_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en\"\nversions = [\"A\", \"B\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("main.fol"),
        "= Forces\n\nVersion #version.\n\n#if version == \"B\" [#nope]\n",
    )
    .unwrap();
    dir
}

#[test]
fn the_first_version_is_previewed_with_every_versions_diagnostics() {
    // SPEC §6.4, §12.2: the preview shows the first version declared, and
    // the diagnostics of every version, so an error only B gives is seen.
    let dir = versioned_project();
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    assert!(
        first.diagnostics.iter().any(|d| d.is_error()),
        "{:?}",
        first.diagnostics
    );
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    assert_eq!(received.update["version"], "A");
    preview.stop();

    // Another version is chosen by name; an unknown one is an error.
    let (preview, events) = start(dir.path(), |o| o.watch(false).version("B"));
    let first = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    assert_eq!(receive_from(&mut ws, first.revision).update["version"], "B");
    preview.stop();
    let (preview, events) = start(dir.path(), |o| o.watch(false).version("C"));
    let failed = updated(&events, |u| u.banner.is_some());
    assert!(
        failed.banner.as_deref().unwrap().contains("no version `C`"),
        "{:?}",
        failed.banner
    );
    preview.stop();
}

#[test]
fn a_strict_project_previews_a_missing_image_and_writes_no_file() {
    let dir = project("exam");
    let main = dir.path().join("main.fol");
    let mut text = std::fs::read_to_string(&main).unwrap();
    text.push_str("\n#image(\"nowhere.png\", alt: \"A ball\")\n");
    std::fs::write(&main, text).unwrap();
    let manifest = dir.path().join("folio.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    assert!(!text.contains("[formatting]"));
    text.push_str("\n[formatting]\nmode = \"strict\"\n");
    std::fs::write(&manifest, text).unwrap();
    // Whether each build handed over has errors, which leave it unwritten.
    let handed: Arc<Mutex<Vec<bool>>> = Arc::default();
    let sink = handed.clone();
    let (preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(Duration::from_millis(200))
            .on_outputs(move |outputs: &Outputs| {
                let mut sink = sink.lock().unwrap();
                sink.extend(
                    outputs
                        .outputs
                        .iter()
                        .map(|(o, _)| o.result.as_ref().unwrap().has_errors()),
                );
            })
    });
    let nowhere = |update: &Update| -> Vec<folio::Severity> {
        update
            .diagnostics
            .iter()
            .filter(|d| d.message.contains("nowhere"))
            .map(|d| d.severity)
            .collect()
    };
    let first = updated(&events, |u| u.pages > 0);
    assert_eq!(nowhere(&first), [folio::Severity::Warning], "{first:?}");
    // The files are refused, and the preview says why.
    let second = updated(&events, |u| u.revision == first.revision);
    assert_eq!(
        nowhere(&second),
        [folio::Severity::Warning, folio::Severity::Error],
        "{second:?}"
    );
    let handed = handed.lock().unwrap();
    assert!(!handed.is_empty());
    assert!(handed.iter().all(|errors| *errors), "{handed:?}");
    preview.stop();
}

#[test]
fn the_errors_of_builds_not_written_follow_the_preview_s() {
    // The exam is previewed; the mark scheme alone has an error, which the
    // check of the preview does not find.
    let dir = project("exam");
    let main = dir.path().join("main.fol");
    let mut text = std::fs::read_to_string(&main).unwrap();
    text.push_str("\n#if variant == \"markscheme\" [#nowhere]\n");
    std::fs::write(&main, text).unwrap();
    let unshown: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = unshown.clone();
    let (preview, events) = start(dir.path(), |o| {
        o.watch(false)
            .idle(Duration::from_millis(200))
            .on_outputs(move |outputs: &Outputs| {
                let mut sink = sink.lock().unwrap();
                sink.extend(outputs.unshown.iter().map(|d| d.message.to_string()));
            })
    });
    let nowhere = |diagnostics: &[folio::Diagnostic]| {
        diagnostics
            .iter()
            .filter(|d| d.message.contains("nowhere"))
            .count()
    };
    let first = updated(&events, |u| u.pages > 0);
    assert_eq!(nowhere(&first.diagnostics), 0, "{first:?}");

    // Once the outputs are written, the same revision again, with no
    // pages and the mark scheme's error after the preview's diagnostics.
    let second = updated(&events, |u| u.revision == first.revision);
    assert!(
        second.lists.is_empty() && second.spans.is_empty(),
        "{second:?}"
    );
    assert_eq!(second.pages, first.pages);
    assert_eq!(
        second.diagnostics[..first.diagnostics.len()],
        first.diagnostics
    );
    assert_eq!(nowhere(&second.diagnostics), 1, "{second:?}");
    assert_eq!(
        *unshown.lock().unwrap(),
        ["unknown variable: nowhere"],
        "the hook is handed them first"
    );

    // A client is sent them too, as the viewer lists them.
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    let messages: Vec<&str> = received.update["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["message"].as_str())
        .collect();
    assert!(
        messages.iter().any(|m| m.contains("nowhere")),
        "{messages:?}"
    );
}

/// A project whose one page shows an SVG figure with text that names no
/// family, set in the document's font, Source Serif 4.
fn svg_text_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("main.fsty"),
        "doc { font: \"Source Serif 4\"; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("main.fol"),
        "#doc(title: [Figures])\n\n#image(\"t.svg\", alt: \"t\")\n",
    )
    .unwrap();
    std::fs::write(
        root.join("t.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="10" y="35" font-size="16">Force</text></svg>"#,
    )
    .unwrap();
    dir
}

/// A figure's text is set in the fonts of SVG text: when they change, the
/// server converts the figure again and the update's `figures` number
/// changes, so that clients fetch it again (#532).
#[test]
fn figures_follow_the_fonts_of_svg_text() {
    let dir = svg_text_project();
    let root = dir.path();
    let (preview, events) = start(root, |o| o);
    let first = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    let hash = received
        .frames
        .iter()
        .find_map(|(_, message)| match message {
            wire::Message::List(list) => list.items.iter().find_map(|item| match &item.command {
                folio_render::Command::Image(image) => Some(image.image.content_hash()),
                _ => None,
            }),
            _ => None,
        })
        .expect("the figure is sent");
    let target = format!("/figure/{hash:016x}.svg?token={}", preview.token());
    let figure = || {
        let (head, body) = request(&preview, &target, &[]);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        body
    };
    let serif = figure();
    let generation = received.update["figures"].as_u64().expect("a number");

    edit(root, "main.fsty", "Source Serif 4", "Source Sans 3");
    let after = updated(&events, |u| u.revision > first.revision);
    let received = receive_from(&mut ws, after.revision);
    assert_ne!(
        received.update["figures"].as_u64(),
        Some(generation),
        "the figure generation changes"
    );
    assert!(figure() != serif, "the figure is converted again");
}

#[test]
fn the_viewer_fetches_figures_again() {
    // When the fonts of SVG text change, the viewer fetches its figures
    // again and gets them in the new fonts (`tests/figures.cjs`, #532).
    // Needs Node.js with Playwright, as above.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = svg_text_project();
    let (preview, events) = start(dir.path(), |o| o);
    updated(&events, |u| u.pages > 0);
    let file = dir.path().join("main.fsty");
    node(
        "figures.cjs",
        &[
            &preview.url(),
            file.to_str().unwrap(),
            "Source Serif 4",
            "Source Sans 3",
        ],
    );
}

#[test]
fn the_preview_leaves_out_the_layout_details_plain_check_leaves_out() {
    // SPEC §7.9, §12.2: the preview shows the diagnostics of plain `folio
    // check`, without underfull lines, in the previewed version and in the
    // variant's other versions, whose diagnostics are merged with them.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\nversions = [\"A\", \"B\"]\n";
    let style = "page { page-size: A6; }\n\
                 doc { font: \"Source Serif 4\"; justify: true; }\n\
                 paragraph { hyphenate: false; }\n";
    let text = "Incomprehensibilities notwithstanding, characteristically \
                unconventional internationalisation considerations overwhelmingly \
                predominate.\n\n#if version == \"B\" [#nope]\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("folio.toml"), manifest).unwrap();
    std::fs::create_dir(dir.path().join("styles")).unwrap();
    std::fs::write(dir.path().join("styles/main.fsty"), style).unwrap();
    std::fs::write(dir.path().join("main.fol"), text).unwrap();

    // The check reports underfull lines in both versions.
    let mut world = folio::World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    let underfull = |diagnostics: &[folio::Diagnostic]| {
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("underfull-line"))
    };
    for version in ["A", "B"] {
        let version = folio::Name::new(version).unwrap();
        let checked =
            folio::check_versioned(&world, folio::Target::Pdf, None, Some(&version)).unwrap();
        assert!(underfull(&checked.diagnostics), "{:?}", checked.diagnostics);
    }

    // The preview of A shows B's error but neither version's underfull
    // lines.
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let first = updated(&events, |u| u.pages > 0);
    assert!(
        first.diagnostics.iter().any(|d| d.is_error()),
        "{:?}",
        first.diagnostics
    );
    assert!(!underfull(&first.diagnostics), "{:?}", first.diagnostics);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let received = receive_from(&mut ws, first.revision);
    let codes: Vec<&str> = received.update["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(!codes.contains(&"underfull-line"), "{codes:?}");
    preview.stop();
}

/// SPEC §7.3: every page's baseline grid, with the body's lines off it,
/// reaches a new client in its first update.
#[test]
fn the_baseline_grid_reaches_clients() {
    let dir = project("grid");
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let laid_out = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let first = receive_from(&mut ws, laid_out.revision);
    let pages = first.update["pages"].as_u64().unwrap() as usize;
    let grids = first.update["grids"].as_array().unwrap();
    assert_eq!(grids.len(), pages);
    for (i, entry) in grids.iter().enumerate() {
        assert_eq!(entry["page"], i);
        let grid = &entry["grid"];
        assert_eq!(grid["step"], 14.0);
        assert_eq!(grid["rect"].as_array().unwrap().len(), 4);
    }
    // The first page's headings are off the grid.
    assert!(!grids[0]["grid"]["off"].as_array().unwrap().is_empty());
}

/// A grid that changes reaches a client even where no page looks
/// different, as when no line snaps to it; a page without one has none.
#[test]
fn a_changed_grid_is_sent_without_pages() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en\"\nstyles = [\"main.fsty\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("main.fsty"),
        "page { page-size: A5; }\nparagraph { grid-snap: none; }\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("main.fol"), "A line of text.\n").unwrap();
    let (preview, events) = start(dir.path(), |o| o.watch(false));
    let laid_out = updated(&events, |u| u.pages > 0);
    let mut ws = connect(&preview, preview.token(), None).unwrap();
    let first = receive_from(&mut ws, laid_out.revision);
    let revision = first.update["revision"].as_u64().unwrap();
    let grids = first.update["grids"].as_array().unwrap();
    assert_eq!(grids.len(), 1);
    assert!(grids[0]["grid"].is_null());

    let file = edit(
        dir.path(),
        "main.fsty",
        "page { page-size: A5; }",
        "page { page-size: A5; baseline-grid: 15pt; }",
    );
    preview.changed([file]);
    let edited = updated(&events, |u| u.revision > revision);
    let next = receive_from(&mut ws, edited.revision);
    assert!(
        next.update["lists"].as_array().unwrap().is_empty(),
        "{}",
        next.update
    );
    let grids = next.update["grids"].as_array().unwrap();
    assert_eq!(grids.len(), 1, "{}", next.update);
    assert_eq!(grids[0]["page"], 0);
    assert_eq!(grids[0]["grid"]["step"], 15.0);
    // What the client has is not sent again: an edit that changes the
    // page and not the grid sends the page alone.
    let file = edit(
        dir.path(),
        "main.fol",
        "A line of text.",
        "A line of words.",
    );
    preview.changed([file]);
    let again = updated(&events, |u| u.revision > edited.revision);
    let after = receive_from(&mut ws, again.revision);
    assert_eq!(
        after.update["lists"],
        serde_json::json!([0]),
        "{}",
        after.update
    );
    assert!(
        after.update["grids"].as_array().unwrap().is_empty(),
        "{}",
        after.update
    );
}

/// `folio watch` watches the directory of a package declared by a path
/// outside the project, so an edit there is read and checked (#1178).
#[test]
fn an_edit_in_a_package_outside_the_project_is_rebuilt() {
    let outer = tempfile::tempdir().unwrap();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/packages");
    let root = outer.path().join("notes");
    std::fs::create_dir(&root).unwrap();
    copy(&corpus, &root);
    std::fs::rename(root.join("house-style"), outer.path().join("house")).unwrap();
    let manifest = std::fs::read_to_string(root.join("folio.toml"))
        .unwrap()
        .replace("path = \"house-style\"", "path = \"../house\"");
    std::fs::write(root.join("folio.toml"), manifest).unwrap();
    std::fs::remove_file(root.join("folio.lock")).unwrap();
    let (preview, events) = start(&root, |o| o);
    let first = updated(&events, |u| u.pages > 0);
    let errors = |u: &Update| {
        u.diagnostics
            .iter()
            .any(|d| d.message.contains("wrongtype"))
    };
    assert!(!errors(&first), "{first:?}");

    // An error added to the package's file, outside the project.
    let lib = outer.path().join("house/lib.fol");
    let text = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(
        &lib,
        format!("{text}\n#element broken(x: wrongtype) {{}}\n"),
    )
    .unwrap();
    let next = updated(&events, |u| u.revision > first.revision && errors(u));
    assert!(errors(&next));
    preview.stop();
}

// ---------------------------------------------------------------------
// `folio present` (`folio_preview::present`).

/// Opens a presentation's websocket with its token.
fn present_socket(presenter: &folio_preview::present::Presenter) -> WebSocket<TcpStream> {
    let url = format!("ws://{}/ws?token={}", presenter.addr(), presenter.token());
    let stream = TcpStream::connect(presenter.addr()).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let (ws, _) = tungstenite::client::client(url.into_client_request().unwrap(), stream)
        .map_err(|e| format!("{e}"))
        .unwrap();
    ws
}

/// Reads a presentation's messages until a text message of `kind`,
/// counting the slides and display lists that came before it.
fn present_message(
    ws: &mut WebSocket<TcpStream>,
    kind: &str,
    slides: &mut Vec<u64>,
    lists: &mut usize,
) -> Value {
    loop {
        match ws.read().unwrap() {
            Message::Text(text) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["type"] == "slide" {
                    slides.push(message["slide"].as_u64().unwrap());
                }
                if message["type"] == kind {
                    return message;
                }
            }
            Message::Binary(bytes) => {
                assert!(bytes.len() > 12);
                assert!(matches!(
                    wire::decode(&bytes[12..]).expect("a valid wire message"),
                    wire::Message::List(_)
                ));
                *lists += 1;
            }
            _ => {}
        }
    }
}

#[test]
fn a_presentation_sends_its_slides_ahead() {
    let presenter = present_lesson();
    assert_eq!(presenter.slides(), 20);
    assert!(presenter.diagnostics().iter().all(|d| !d.is_error()));
    let mut ws = present_socket(&presenter);
    let (mut slides, mut lists) = (Vec::new(), 0);
    let deck = present_message(&mut ws, "deck", &mut slides, &mut lists);
    assert_eq!(deck["protocol"], 4);
    assert_eq!(deck["variant"], "slides");
    assert_eq!(deck["steps"].as_array().unwrap().len(), 20);
    // The first slide and the next, before the place shown.
    let state = present_message(&mut ws, "state", &mut slides, &mut lists);
    assert_eq!(
        (state["slide"].as_u64(), state["step"].as_u64()),
        (Some(0), Some(1))
    );
    assert_eq!(state["blank"], false);
    slides.sort_unstable();
    assert_eq!(slides, [0, 1]);
    assert!(lists >= 2);
    // Moving to the second slide sends the third, and every window hears
    // where the deck is.
    let mut other = present_socket(&presenter);
    let (mut seen, mut count) = (Vec::new(), 0);
    present_message(&mut other, "state", &mut seen, &mut count);
    ws.send(Message::text(r#"{"type":"go","slide":1,"step":1}"#))
        .unwrap();
    let moved = present_message(&mut other, "state", &mut seen, &mut count);
    assert_eq!(moved["slide"], 1);
    slides.clear();
    let mut laid = 0;
    while !slides.contains(&2) {
        let _ = present_message(&mut ws, "slide", &mut slides, &mut laid);
    }
    // A place past the deck is its last step.
    ws.send(Message::text(r#"{"type":"go","slide":99,"step":9}"#))
        .unwrap();
    let last = present_message(&mut other, "state", &mut seen, &mut count);
    assert_eq!(last["slide"], 19);
    presenter.stop();
}

#[test]
fn a_presentation_shows_every_page_of_a_long_slide() {
    // `tests/corpus/longslides` (#2044, D-2044-1).
    let presenter = present_corpus("longslides");
    let mut ws = present_socket(&presenter);
    let (mut slides, mut lists) = (Vec::new(), 0);
    present_message(&mut ws, "state", &mut slides, &mut lists);
    let mut go = |to: Value, slide: u64, step: u64, part: u64| {
        ws.send(Message::text(to.to_string())).unwrap();
        loop {
            let state = present_message(&mut ws, "state", &mut slides, &mut lists);
            if (&state["slide"], &state["step"], &state["part"])
                == (&json!(slide), &json!(step), &json!(part))
            {
                return;
            }
        }
    };
    // A page of a step, the last place of a step for a page past it, also
    // of a slide not laid out yet, and the first without a page.
    go(
        json!({"type": "go", "slide": 1, "step": 2, "part": 1}),
        1,
        2,
        1,
    );
    go(
        json!({"type": "go", "slide": 3, "step": 1, "part": u32::MAX}),
        3,
        1,
        1,
    );
    go(json!({"type": "go", "slide": 2, "step": 1}), 2, 1, 0);
    // The slider is out of sight on the first page, and on the second.
    let (views, _) = views_until(&mut ws, |v| v["slide"] == 2 && v["part"] == 0);
    assert_eq!(views["elements"][0]["hidden"], true);
    assert_eq!(views["mirror"], json!([]));
    assert_eq!(views["regions"], json!([]));
    ws.send(Message::text(
        json!({"type": "go", "slide": 2, "step": 1, "part": 1}).to_string(),
    ))
    .unwrap();
    let (views, _) = views_until(&mut ws, |v| v["slide"] == 2 && v["part"] == 1);
    assert_eq!(views["elements"][0]["hidden"], false);
    assert_eq!(views["regions"].as_array().unwrap().len(), 1);
    presenter.stop();
}

#[test]
fn a_presentation_turns_the_pages_of_a_long_slide_in_chromium() {
    // The audience and presenter views in Chromium (`tests/present.cjs
    // pages`). Needs Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let presenter = present_corpus("longslides");
    node(
        "present.cjs",
        &["pages", &presenter.url(), &presenter.presenter_url()],
    );
    presenter.stop();
}

#[test]
fn a_presentation_needs_its_token() {
    let presenter = present_lesson();
    let addr = presenter.addr();
    let get = |target: &str| {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let request = format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        String::from_utf8_lossy(&response).into_owned()
    };
    assert!(get("/").starts_with("HTTP/1.1 403"));
    assert!(get("/?token=wrong").starts_with("HTTP/1.1 403"));
    let page = get(&format!("/?token={}", presenter.token()));
    assert!(page.starts_with("HTTP/1.1 200"));
    assert!(page.contains("/render.js?token=") && page.contains("/present.js?token="));
    assert!(page.contains("/effects.js?token="));
    let presenter_page = get(&format!("/presenter?token={}", presenter.token()));
    assert!(presenter_page.starts_with("HTTP/1.1 200"));
    assert!(
        presenter_page.contains("/nav.js?token=")
            && presenter_page.contains("/presenter.js?token=")
    );
    assert!(get("/presenter").starts_with("HTTP/1.1 403"));
    for script in [
        "/render.js",
        "/nav.js",
        "/present.js",
        "/present.css",
        "/presenter.js",
        "/presenter.css",
        "/effects.js",
    ] {
        let answer = get(&format!("{script}?token={}", presenter.token()));
        assert!(answer.starts_with("HTTP/1.1 200"), "{script}");
    }
    presenter.stop();
}

#[test]
fn a_presenter_view_is_sent_the_notes_and_the_clock() {
    // `tests/corpus/speaker`: a `#speaker` on each slide (D-1014-4).
    let presenter = present_corpus("speaker");
    assert!(presenter.presenter_url().contains("/presenter?token="));
    let mut ws = present_socket(&presenter);
    let (mut slides, mut lists) = (Vec::new(), 0);
    present_message(&mut ws, "state", &mut slides, &mut lists);
    ws.send(Message::text(r#"{"type":"presenter"}"#)).unwrap();
    let notes = present_message(&mut ws, "notes", &mut slides, &mut lists);
    let each = notes["slides"].as_array().unwrap();
    assert_eq!(each.len(), 3);
    assert_eq!(each[0]["title"], "Moving in a circle");
    let first: Vec<&str> = each[0]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|n| n["paragraphs"].as_array().unwrap())
        .map(|p| p.as_str().unwrap())
        .collect();
    assert_eq!(first.len(), 2);
    assert!(each[0]["notes"][0]["steps"].is_null());
    assert!(first[0].starts_with("Swing the bung"));
    assert_eq!(
        each[1]["notes"][0]["paragraphs"][0],
        "Remind them that centripetal force is not a new kind of force."
    );
    assert_eq!(notes["sections"].as_array().unwrap().len(), 0);
    // The clock starts with the first move; a presenter view pauses it,
    // every presenter view hears so, and a reset sets it to zero.
    let clock = present_message(&mut ws, "clock", &mut slides, &mut lists);
    assert_eq!(
        (clock["running"].as_bool(), clock["elapsed"].as_u64()),
        (Some(false), Some(0))
    );
    let mut other = present_socket(&presenter);
    present_message(&mut other, "state", &mut slides, &mut lists);
    other
        .send(Message::text(r#"{"type":"presenter"}"#))
        .unwrap();
    present_message(&mut other, "clock", &mut slides, &mut lists);
    // The start button changes no place.
    ws.send(Message::text(r#"{"type":"start","seq":1}"#))
        .unwrap();
    ws.send(Message::text(r#"{"type":"go","slide":1,"step":1,"seq":2}"#))
        .unwrap();
    let started = present_message(&mut other, "clock", &mut slides, &mut lists);
    assert_eq!(started["running"], true);
    let moved = present_message(&mut other, "state", &mut slides, &mut lists);
    // The presenter view sent no numbered message: it acknowledges none.
    assert_eq!(
        (moved["slide"].as_u64(), moved["ack"].as_u64()),
        (Some(1), Some(0))
    );
    ws.send(Message::text(
        r#"{"type":"clock","action":"pause","seq":3}"#,
    ))
    .unwrap();
    let paused = present_message(&mut other, "clock", &mut slides, &mut lists);
    assert_eq!(paused["running"], false);
    ws.send(Message::text(
        r#"{"type":"clock","action":"reset","seq":4}"#,
    ))
    .unwrap();
    let reset = present_message(&mut other, "clock", &mut slides, &mut lists);
    assert_eq!(
        (reset["running"].as_bool(), reset["elapsed"].as_u64()),
        (Some(false), Some(0))
    );
    // A later move leaves a paused clock paused.
    ws.send(Message::text(r#"{"type":"go","slide":2,"step":1,"seq":5}"#))
        .unwrap();
    present_message(&mut other, "state", &mut slides, &mut lists);
    ws.send(Message::text(
        r#"{"type":"clock","action":"resume","seq":6}"#,
    ))
    .unwrap();
    let resumed = present_message(&mut other, "clock", &mut slides, &mut lists);
    assert_eq!(resumed["running"], true);
    presenter.stop();
}

#[test]
fn a_presenter_view_is_sent_the_deck_sections() {
    let presenter = present_lesson();
    let mut ws = present_socket(&presenter);
    let (mut slides, mut lists) = (Vec::new(), 0);
    present_message(&mut ws, "state", &mut slides, &mut lists);
    ws.send(Message::text(r#"{"type":"presenter"}"#)).unwrap();
    let notes = present_message(&mut ws, "notes", &mut slides, &mut lists);
    assert_eq!(notes["slides"].as_array().unwrap().len(), 20);
    let sections: Vec<&str> = notes["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        sections,
        ["Getting started", "The theory", "In the lab", "Review"]
    );
    presenter.stop();
}

#[test]
fn a_presenter_view_shows_the_next_step_and_leads() {
    // The presenter view and the audience view in Chromium
    // (`tests/present.cjs presenter`): the presenter view shows the current
    // step and the next, its notes, and moves the audience view by key and
    // from its navigator. Needs Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let presenter = present_corpus("speaker");
    node(
        "present.cjs",
        &["presenter", &presenter.url(), &presenter.presenter_url()],
    );
    let lesson = present_lesson();
    node(
        "present.cjs",
        &["presenter", &lesson.url(), &lesson.presenter_url()],
    );
    lesson.stop();
    presenter.stop();
}

#[test]
fn notes_move_on_while_the_slide_stays() {
    // `tests/present.cjs notes`: each press shows the notes of its step and
    // leaves the slide as it is (#2275). Needs Node.js with Playwright and
    // its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| std::fs::write(dir.path().join(path), text).unwrap();
    write(
        "folio.toml",
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\n\n[variants.slides]\ntargets = [\"pdf\"]\n",
    );
    write(
        "main.fol",
        "#slide[\n  == Falling balls\n\n  Which lands first?\n\n  #speaker[General.]\n\n  \
         #speaker(\"2\")[Second.]\n\n  #speaker(\"3\")[Third.]\n]\n",
    );
    let presenter = present_dir(dir.path());
    node(
        "present.cjs",
        &["notes", &presenter.url(), &presenter.presenter_url()],
    );
    presenter.stop();
}

// ---------------------------------------------------------------------
// Dynamic elements in `folio present` (#1303, #135, #1304, #134).

/// A deck of every control and two countdowns: one that a button starts,
/// on the first slide, and one that its slide's first step starts.
fn controls_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("folio.toml"),
        "[components]\ninputs = {}\n\"@school/clock\" = { path = \"clock\" }\n\n\
         [project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\n\n[variants.slides]\ntargets = [\"pdf\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("main.fol"),
        r#"#doc(title: [Controls])

#slide[
  = Controls

  #slider("angle", label: [Launch angle], min: 10, max: 80, step: 1, value: 45, unit: "deg")

  #stepper("count", label: [Balls], min: 1, max: 5, step: 1, value: 2)

  #toggle("air", label: [Air resistance])

  #choice("planet", label: [Planet], options: ("Earth", "Mars", "Moon"))

  #button("again", label: [New sample]) <again>

  #countdown(90s, start: on(<again>))
]

#slide[
  = Starter

  #countdown(2min, start: on-step(1), warn-at: 1min)
]
"#,
    )
    .unwrap();
    // The example package that has the countdown.
    let clock = dir.path().join("clock");
    std::fs::create_dir(&clock).unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson/clock");
    for file in std::fs::read_dir(from).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), clock.join(file.file_name())).unwrap();
    }
    dir
}

fn present_controls(dir: &Path) -> folio_preview::present::Presenter {
    let options = folio_preview::present::PresentOptions::new(dir)
        .variant("slides")
        .system_fonts(false);
    folio_preview::present::Presenter::start(options).unwrap()
}

thread_local! {
    /// The number of the last painted page each socket was sent, by its
    /// local address: the server does not send a page again (#137).
    static PAINTED: std::cell::RefCell<std::collections::HashMap<std::net::SocketAddr, Value>> =
        std::cell::RefCell::default();
}

/// Reads a presentation's messages until a `views` message that `accept`
/// takes, with the painted page that follows it, if any: none where the
/// socket was sent that page last.
fn views_until(
    ws: &mut WebSocket<TcpStream>,
    accept: impl Fn(&Value) -> bool,
) -> (Value, Option<Vec<u8>>) {
    let me = ws.get_ref().local_addr().unwrap();
    let had = |views: &Value| PAINTED.with(|p| p.borrow().get(&me) == Some(&views["painted"]));
    // The number of the page the last views message said follows.
    let mut coming: Option<Value> = None;
    let mut found: Option<Value> = None;
    loop {
        match ws.read().unwrap() {
            Message::Text(text) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["type"] != "views" {
                    continue;
                }
                let follows = message["page"] == true && !had(&message);
                coming = follows.then(|| message["painted"].clone());
                if accept(&message) {
                    if !follows {
                        return (message, None);
                    }
                    found = Some(message);
                } else {
                    // An accepted views message overtaken before its page.
                    found = None;
                }
            }
            Message::Binary(bytes) => {
                let layout = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
                if layout != u32::MAX {
                    continue;
                }
                if let Some(painted) = coming.take() {
                    PAINTED.with(|p| p.borrow_mut().insert(me, painted));
                }
                if let Some(views) = found.take() {
                    assert!(matches!(
                        wire::decode(&bytes[12..]).expect("a valid wire message"),
                        wire::Message::List(_)
                    ));
                    return (views, Some(bytes.to_vec()));
                }
            }
            _ => {}
        }
    }
}

/// The mirror item of the element whose role is `role`, the `n`th of them.
fn mirror_item<'v>(views: &'v Value, role: &str, n: usize) -> &'v Value {
    views["mirror"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["role"] == role)
        .nth(n)
        .unwrap_or_else(|| panic!("no {role} {n} in {views}"))
}

#[test]
fn a_presentation_runs_its_controls_by_mouse_and_keyboard() {
    let dir = controls_project();
    let presenter = present_controls(dir.path());
    let mut ws = present_socket(&presenter);
    let send = |ws: &mut WebSocket<TcpStream>, text: &str| ws.send(Message::text(text)).unwrap();
    // Every control of the first slide is placed, and named in the mirror.
    let (first, page) = views_until(&mut ws, |v| v["slide"] == 0);
    // At their defaults, they paint the slider's track alone.
    let page = page.expect("the slider's track");
    assert!(page_paths(&page).len() >= 2);
    let elements = first["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 6);
    let roles: Vec<&str> = first["mirror"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["role"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        [
            "slider",
            "spinbutton",
            "switch",
            "radiogroup",
            "button",
            "status"
        ]
    );
    assert_eq!(mirror_item(&first, "slider", 0)["label"], "Launch angle");
    assert_eq!(mirror_item(&first, "slider", 0)["now"], 45.0);

    // The slider, dragged by the mouse to the end of its box.
    let rect: Vec<f64> = elements[0]["rect"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let (x, y) = (rect[0] + 1.0, rect[1] + rect[3] / 2.0);
    send(
        &mut ws,
        &format!(r#"{{"type":"input","pointer":"down","at":[{x},{y}]}}"#),
    );
    let end = rect[0] + rect[2] + 20.0;
    send(
        &mut ws,
        &format!(r#"{{"type":"input","pointer":"move","at":[{end},{y}]}}"#),
    );
    send(
        &mut ws,
        &format!(r#"{{"type":"input","pointer":"up","at":[{end},{y}]}}"#),
    );
    let (dragged, page) = views_until(&mut ws, |v| mirror_item(v, "slider", 0)["now"] == 80.0);
    assert!(page.is_some(), "the slider's new value is painted");
    assert_eq!(mirror_item(&dragged, "slider", 0)["text"], "80 deg");

    // The keyboard: the slider kept the focus, though the drag ended past
    // its box (#2120), and takes the left arrow; Tab to the stepper,
    // the up arrow; Tab to the toggle, Space; Tab to the choice, the right
    // arrow; Tab to the button, Enter, which starts the countdown.
    send(&mut ws, r#"{"type":"key","key":"ArrowLeft"}"#);
    let (v, _) = views_until(&mut ws, |v| mirror_item(v, "slider", 0)["now"] == 79.0);
    assert_eq!(mirror_item(&v, "slider", 0)["focused"], true);
    send(&mut ws, r#"{"type":"tab","back":false}"#);
    send(&mut ws, r#"{"type":"key","key":"ArrowUp"}"#);
    views_until(&mut ws, |v| mirror_item(v, "spinbutton", 0)["now"] == 3.0);
    send(&mut ws, r#"{"type":"tab","back":false}"#);
    send(&mut ws, r#"{"type":"key","key":" "}"#);
    views_until(&mut ws, |v| mirror_item(v, "switch", 0)["checked"] == true);
    send(&mut ws, r#"{"type":"tab","back":false}"#);
    send(&mut ws, r#"{"type":"key","key":"ArrowRight"}"#);
    views_until(&mut ws, |v| {
        mirror_item(v, "radiogroup", 0)["text"] == "Mars"
    });
    send(&mut ws, r#"{"type":"tab","back":false}"#);
    send(&mut ws, r#"{"type":"key","key":"Enter"}"#);
    let (pressed, _) = views_until(&mut ws, |v| mirror_item(v, "button", 0)["now"] == 1.0);
    let timer = &pressed["elements"][5];
    assert!(
        timer["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "running"),
        "{pressed}"
    );
    // The countdown counts down, and its page is painted.
    let (counting, page) = views_until(&mut ws, |v| {
        mirror_item(v, "status", 0)["text"]
            .as_str()
            .is_some_and(|left| left < "01:29")
    });
    assert!(page.is_some());
    assert_eq!(counting["slide"], 0);
    // Escape takes the focus away.
    send(&mut ws, r#"{"type":"blur"}"#);
    views_until(&mut ws, |v| {
        v["mirror"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["focused"] == false)
    });

    // The mouse on the toggle, the choice and the button.
    let click = |ws: &mut WebSocket<TcpStream>, element: &Value| {
        let r: Vec<f64> = element["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        for kind in ["down", "up", "click"] {
            ws.send(Message::text(format!(
                r#"{{"type":"input","pointer":"{kind}","at":[{x},{y}]}}"#
            )))
            .unwrap();
        }
    };
    click(&mut ws, &elements[2]);
    views_until(&mut ws, |v| mirror_item(v, "switch", 0)["checked"] == false);
    click(&mut ws, &elements[3]);
    views_until(&mut ws, |v| {
        mirror_item(v, "radiogroup", 0)["text"] == "Moon"
    });
    click(&mut ws, &elements[4]);
    views_until(&mut ws, |v| mirror_item(v, "button", 0)["now"] == 2.0);
    // The stepper's right half steps it up.
    let r: Vec<f64> = elements[1]["rect"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let (x, y) = (r[0] + r[2] * 0.9, r[1] + r[3] / 2.0);
    for kind in ["down", "up", "click"] {
        send(
            &mut ws,
            &format!(r#"{{"type":"input","pointer":"{kind}","at":[{x},{y}]}}"#),
        );
    }
    views_until(&mut ws, |v| mirror_item(v, "spinbutton", 0)["now"] == 4.0);

    // The next slide's countdown starts with its first step, and the
    // pause key holds it.
    send(&mut ws, r#"{"type":"go","slide":1,"step":1}"#);
    let (starter, _) = views_until(&mut ws, |v| {
        v["slide"] == 1
            && v["elements"][0]["states"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "running")
    });
    assert_eq!(starter["elements"].as_array().unwrap().len(), 1);
    send(&mut ws, r#"{"type":"pause"}"#);
    let (paused, _) = views_until(&mut ws, |v| v["slide"] == 1 && v["paused"] == true);
    assert!(
        paused["elements"][0]["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "paused"),
        "{paused}"
    );
    presenter.stop();
}

/// The paths a binary page message draws, in order.
fn page_paths(bytes: &[u8]) -> Vec<folio_render::PathShape> {
    let wire::Message::List(list) = wire::decode(&bytes[12..]).expect("a valid wire message")
    else {
        panic!("a display list");
    };
    list.items
        .iter()
        .filter_map(|item| match &item.command {
            folio_render::Command::Path(path) => Some(path.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_presentation_repaints_its_live_region_as_a_slider_moves() {
    // `tests/corpus/dynamic`: the third slide's graph reads its sliders.
    let presenter = present_corpus("dynamic");
    let mut ws = present_socket(&presenter);
    let send = |ws: &mut WebSocket<TcpStream>, text: &str| ws.send(Message::text(text)).unwrap();
    send(&mut ws, r#"{"type":"go","slide":2,"step":1,"seq":1}"#);
    let (first, _) = views_until(&mut ws, |v| v["slide"] == 2);
    let regions = first["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 1, "{first}");
    let rect: Vec<f64> = regions[0]["rect"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert!(rect[3] > 200.0, "8cm reserved: {rect:?}");

    // The angle slider, moved by the keyboard, a degree at a time: each
    // move repaints the graph.
    send(&mut ws, r#"{"type":"tab","back":false}"#);
    // The region's drawing alone: the sliders' tracks, above it, move at
    // once.
    let region_paths = |page: &[u8]| -> Vec<folio_render::PathShape> {
        let mut paths = page_paths(page);
        paths.retain(|p| match p.segments.first() {
            Some(folio_render::Segment::MoveTo(at)) => f64::from(at.y) >= rect[1],
            _ => true,
        });
        paths
    };
    // A move soon after the last rendering waits out its frame, and the
    // page that shows it follows.
    let mut paths: Vec<Vec<folio_render::PathShape>> = Vec::new();
    for angle in [44.0, 43.0, 42.0] {
        send(&mut ws, r#"{"type":"key","key":"ArrowLeft"}"#);
        loop {
            let (_, page) = views_until(&mut ws, |v| mirror_item(v, "slider", 0)["now"] == angle);
            let Some(page) = page else { continue };
            let now = region_paths(&page);
            if paths.last() != Some(&now) {
                paths.push(now);
                break;
            }
        }
    }
    assert_ne!(paths[0], paths[1], "the trajectory moves");
    assert_ne!(paths[1], paths[2]);
    // Back to a value it showed: the same page, from the region's cache.
    send(&mut ws, r#"{"type":"key","key":"ArrowRight"}"#);
    let (_, page) = views_until(&mut ws, |v| mirror_item(v, "slider", 0)["now"] == 43.0);
    assert_eq!(region_paths(&page.unwrap()), paths[1]);
    presenter.stop();
}

#[test]
fn a_presentation_runs_an_element_of_a_package() {
    // `tests/corpus/timers`: a click on a score of the example package
    // adds a point, which the package counts and draws.
    let presenter = present_corpus("timers");
    let mut ws = present_socket(&presenter);
    let send = |ws: &mut WebSocket<TcpStream>, text: &str| ws.send(Message::text(text)).unwrap();
    send(&mut ws, r#"{"type":"go","slide":2,"step":1,"seq":1}"#);
    let (first, _) = views_until(&mut ws, |v| v["slide"] == 2);
    // The slide's first element is the first score.
    let element = &first["elements"][0];
    assert_eq!(element["states"], serde_json::json!(["counting"]));
    let rect: Vec<f64> = element["rect"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    for _ in 0..3 {
        for kind in ["down", "up", "click"] {
            send(
                &mut ws,
                &format!(r#"{{"type":"input","pointer":"{kind}","at":[{x},{y}]}}"#),
            );
        }
    }
    let (won, _) = views_until(&mut ws, |v| {
        v["elements"][0]["states"] == serde_json::json!(["won"])
    });
    assert_eq!(won["page"], true, "its drawing is painted");
    assert_eq!(won["elements"][0]["problem"], Value::Null);
    presenter.stop();
}

#[test]
fn a_presentation_clips_a_live_region_that_outgrows_its_box_and_warns() {
    // A region that only an angle of 47°, which the overflow check does
    // not render, makes far taller than its box.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("folio.toml"),
        "[components]\ninputs = {}\n\n\
         [project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\n\n[variants.slides]\ntargets = [\"pdf\"]\n",
    )
    .unwrap();
    let lines: String = (1..=30).map(|i| format!("Line {i}.\n\n")).collect();
    std::fs::write(
        dir.path().join("main.fol"),
        format!(
            "#slide[\n  #slider(\"angle\", label: [Angle], min: 10, max: 80, step: 1, \
             value: 45)\n\n  #live(reserve: (100%, 2cm), (angle) => if angle == 47 \
             [{lines}] else [Short.])\n]\n"
        ),
    )
    .unwrap();
    let presenter = present_controls(dir.path());
    let mut ws = present_socket(&presenter);
    let send = |ws: &mut WebSocket<TcpStream>, text: &str| ws.send(Message::text(text)).unwrap();
    let (first, _) = views_until(&mut ws, |v| v["slide"] == 0);
    assert_eq!(first["regions"][0]["overflow"], Value::Null);
    send(&mut ws, r#"{"type":"tab","back":false}"#);
    send(&mut ws, r#"{"type":"key","key":"ArrowRight"}"#);
    send(&mut ws, r#"{"type":"key","key":"ArrowRight"}"#);
    let (clipped, page) = views_until(&mut ws, |v| {
        mirror_item(v, "slider", 0)["now"] == 47.0 && v["regions"][0]["overflow"] != Value::Null
    });
    let region = &clipped["regions"][0];
    let box_height = region["rect"][3].as_f64().unwrap();
    assert!(
        region["overflow"].as_f64().unwrap() > box_height * 3.0,
        "{region}"
    );
    assert!(page.is_some());
    // Back to 46: the warning goes.
    send(&mut ws, r#"{"type":"key","key":"ArrowLeft"}"#);
    let (fine, _) = views_until(&mut ws, |v| {
        mirror_item(v, "slider", 0)["now"] == 46.0 && v["regions"][0]["overflow"] == Value::Null
    });
    assert_eq!(fine["regions"][0]["overflow"], Value::Null);
    presenter.stop();
}

#[test]
fn a_presentation_draws_its_controls_in_chromium() {
    // The audience view in Chromium (`tests/present-controls.cjs`): each
    // control worked by the mouse and the keyboard, and the countdown
    // counting down on the canvas. Needs Node.js with Playwright and its
    // Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = controls_project();
    let presenter = present_controls(dir.path());
    node(
        "present-controls.cjs",
        &[&presenter.url(), &presenter.presenter_url()],
    );
    presenter.stop();
}

#[test]
fn a_presentation_plays_its_online_videos_in_chromium() {
    // The audience view in Chromium (`tests/present-video.cjs`) with
    // stand-ins for the sites' players. Needs Node.js with Playwright and
    // its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let presenter = present_corpus("video");
    node(
        "present-video.cjs",
        &[&presenter.url(), &presenter.presenter_url()],
    );
    presenter.stop();
}

#[test]
fn a_black_step_hides_the_slide_and_holds_its_video_in_chromium() {
    // `tests/present-blackout.cjs`: `#blackout` in both views (#2277), with a
    // stand-in for the video's player. Needs Node.js with Playwright and its
    // Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| std::fs::write(dir.path().join(path), text).unwrap();
    write(
        "folio.toml",
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\nstyles = [\"deck.fsty\"]\n\n[components]\nmedia = {}\n\n\
         [variants.slides]\ntargets = [\"pdf\"]\n",
    );
    write("deck.fsty", "video image { width: 40%; }\n");
    write(
        "main.fol",
        "#slide[\n  == A feather and a hammer\n\n  \
         #video(\"https://www.youtube.com/watch?v=aqz-KE-bpKQ\", alt: \"A drop on the Moon\")\n\n  \
         #blackout(\"2\")\n\n  #uncover(\"3-\")[Together.]\n\n  #speaker[General.]\n\n  \
         #speaker(\"2\")[Drop them.]\n]\n\n\
         #slide[\n  #blackout\n  #speaker[Hand out the sheets.]\n]\n",
    );
    let presenter = present_dir(dir.path());
    node(
        "present-blackout.cjs",
        &[&presenter.url(), &presenter.presenter_url()],
    );
    presenter.stop();
}

#[test]
fn the_presenter_view_shows_notes_with_their_format_in_chromium() {
    // `tests/present-notes.cjs` (#2279). Needs Node.js with Playwright and its
    // Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| std::fs::write(dir.path().join(path), text).unwrap();
    write(
        "folio.toml",
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\nstyles = [\"deck.fsty\"]\n\n\
         [variants.slides]\ntargets = [\"pdf\"]\n",
    );
    write("deck.fsty", "");
    write(
        "main.fol",
        "#slide[\n  == Forces\n\n  Push.\n\n  #speaker(\"1\")[\n    Go *slowly* and _ask_:\n\n    \
         + What is $F = m a$?\n      - Newton\n    + Why?\n\n    \
         $ E = (m v^2) / 2 $\n  ]\n\n  #speaker(\"2\")[Plain.]\n]\n",
    );
    let presenter = present_dir(dir.path());
    node("present-notes.cjs", &[&presenter.presenter_url()]);
    presenter.stop();
}

#[test]
fn a_presentation_shows_its_cameras_in_chromium() {
    // The audience view in Chromium (`tests/present-camera.cjs`) with the
    // cameras Chromium makes up. Needs Node.js with Playwright and its
    // Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let presenter = present_corpus("camera");
    node(
        "present-camera.cjs",
        &[&presenter.url(), &presenter.presenter_url()],
    );
    presenter.stop();
}

#[test]
fn a_presentation_sends_its_animation_once_and_then_events() {
    // `tests/corpus/dynamic`: the projectile of SPEC §10.3 on the last
    // slide, starting on its first step and running for 4 s (#1306). The
    // window is sent its frames once, as a table, and then where its
    // timeline stands only when that changes: the server sends no frames.
    let presenter = present_corpus("dynamic");
    let mut ws = present_socket(&presenter);
    // A window that draws animations asks for their tables, which are
    // sampled once the deck is beside their slide.
    ws.send(Message::text(r#"{"type":"animations"}"#)).unwrap();
    ws.send(Message::text(r#"{"type":"go","slide":2,"step":1,"seq":1}"#))
        .unwrap();
    // The table: 60 frames a second of its 4 s, the drawing's place in the
    // one page of the slide's one step, and a binary message per frame but the last, the
    // final state, which the layout draws.
    let mut frames = std::collections::BTreeSet::new();
    let table = loop {
        match ws.read().unwrap() {
            Message::Text(text) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["type"] == "animation" {
                    break message;
                }
            }
            Message::Binary(_) => {}
            _ => {}
        }
    };
    assert_eq!(table["slide"], 3, "{table}");
    let animation = &table["animations"][0];
    assert_eq!(animation["from"], 0);
    assert_eq!(animation["to"], 2_400_000);
    assert_eq!(animation["duration"], 4_000_000);
    assert_eq!(animation["start"], 1);
    assert_eq!(animation["frames"], 240);
    let place = animation["steps"][0][0][0].as_array().expect("a place");
    assert_eq!(place.len(), 4);
    let id = animation["id"].clone();
    while frames.len() < 240 {
        match ws.read().unwrap() {
            Message::Binary(bytes) => {
                let word =
                    |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
                if word(1) != 0xFFFF_FFFE {
                    continue;
                }
                assert_eq!((word(0), word(2), word(3)), (3, 0, 0));
                let wire::Message::List(list) =
                    wire::decode(&bytes[20..]).expect("a valid wire message")
                else {
                    panic!("a frame is a display list");
                };
                assert!(!list.items.is_empty());
                assert!(frames.insert(word(4)), "frame {} twice", word(4));
            }
            Message::Text(_) => {}
            _ => {}
        }
    }
    assert_eq!(frames.first(), Some(&0));
    assert_eq!(frames.last(), Some(&239));

    // Going there starts it: the views say it runs, once.
    ws.send(Message::text(r#"{"type":"go","slide":3,"step":1,"seq":2}"#))
        .unwrap();
    let (views, page) = views_until(&mut ws, |v| {
        v["slide"] == 3 && v["animations"][0]["run"] == "running"
    });
    assert!(page.is_none(), "no page is painted for an animation");
    assert_eq!(views["page"], false);
    let running = &views["animations"][0];
    assert_eq!(running["id"], id);
    assert_eq!(running["places"][0], animation["steps"][0][0][0]);
    assert!(views["now"].as_u64().unwrap() >= views["clock"].as_u64().unwrap());
    assert!(running["elapsed"].as_u64().unwrap() < 1_000_000);
    // While it runs, no views and no painted page are sent, only the
    // slides laid out ahead and the state of the move, which may come
    // after the views.
    let quiet = Instant::now() + Duration::from_millis(1500);
    while let Some(left) = quiet.checked_duration_since(Instant::now()) {
        ws.get_mut().set_read_timeout(Some(left)).unwrap();
        match ws.read() {
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Ok(Message::Text(text)) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                assert!(
                    message["type"] == "slide" || message["type"] == "state",
                    "sent while it runs: {message}"
                );
            }
            Ok(Message::Binary(bytes)) => {
                let layout = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
                assert!(layout < 0xFFFF_FFFE, "a frame sent while it runs");
            }
            other => panic!("{other:?}"),
        }
    }
    ws.get_mut().set_read_timeout(Some(TIMEOUT)).unwrap();
    // The pause key holds it, and says how long it had run.
    ws.send(Message::text(r#"{"type":"pause","seq":3}"#))
        .unwrap();
    let (held, _) = views_until(&mut ws, |v| v["animations"][0]["run"] == "held");
    let elapsed = held["animations"][0]["elapsed"].as_u64().unwrap();
    assert!(elapsed >= 1_000_000, "{elapsed}");
    presenter.stop();
}

/// Reads a presentation's messages until a `state` message.
fn next_state(ws: &mut WebSocket<TcpStream>) -> Value {
    let (mut slides, mut lists) = (Vec::new(), 0);
    present_message(ws, "state", &mut slides, &mut lists)
}

#[test]
fn a_presentation_acknowledges_each_window_s_messages() {
    // #137: every window hears of every change, with the number of its own
    // last message the server had taken.
    let presenter = present_lesson();
    let mut a = present_socket(&presenter);
    let mut b = present_socket(&presenter);
    assert_eq!(next_state(&mut a)["ack"], 0);
    assert_eq!(next_state(&mut b)["ack"], 0);
    a.send(Message::text(r#"{"type":"go","slide":1,"step":1,"seq":1}"#))
        .unwrap();
    let mine = next_state(&mut a);
    let theirs = next_state(&mut b);
    assert_eq!(
        (mine["slide"].as_u64(), mine["ack"].as_u64()),
        (Some(1), Some(1))
    );
    assert_eq!(
        (theirs["slide"].as_u64(), theirs["ack"].as_u64()),
        (Some(1), Some(0))
    );
    // A move that changes nothing is acknowledged to its window, and no
    // other window is sent the same state again.
    b.send(Message::text(r#"{"type":"go","slide":1,"step":1,"seq":1}"#))
        .unwrap();
    let theirs = next_state(&mut b);
    assert_eq!(
        (theirs["slide"].as_u64(), theirs["ack"].as_u64()),
        (Some(1), Some(1))
    );
    a.send(Message::text(r#"{"type":"go","slide":0,"step":1,"seq":2}"#))
        .unwrap();
    let theirs = next_state(&mut b);
    assert_eq!(
        (theirs["slide"].as_u64(), theirs["ack"].as_u64()),
        (Some(0), Some(1))
    );
    let mine = next_state(&mut a);
    assert_eq!(
        (mine["slide"].as_u64(), mine["ack"].as_u64()),
        (Some(0), Some(2))
    );
    // A window's numbers start again with its connection.
    drop(b);
    let mut c = present_socket(&presenter);
    assert_eq!(next_state(&mut c)["ack"], 0);
    c.send(Message::text(r#"{"type":"blank","on":true,"seq":1}"#))
        .unwrap();
    let blanked = next_state(&mut c);
    assert_eq!(
        (blanked["blank"].as_bool(), blanked["ack"].as_u64()),
        (Some(true), Some(1))
    );
    // A message the server does not know is acknowledged all the same.
    c.send(Message::text(r#"{"type":"later","seq":2}"#))
        .unwrap();
    assert_eq!(next_state(&mut c)["ack"], 2);
    let seen = next_state(&mut a);
    assert_eq!(
        (seen["blank"].as_bool(), seen["ack"].as_u64()),
        (Some(true), Some(2))
    );
    presenter.stop();
}

#[test]
fn a_strict_deck_with_a_missing_image_is_not_presented() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.1.0-alpha.10\"\n\n[variants.deck]\ntargets = [\"live\"]\n";
    let deck = "#slide[\n= Balls\n\n#image(\"nowhere.png\", alt: \"A ball\")\n]\n";
    std::fs::write(dir.path().join("main.fol"), deck).unwrap();
    let start = |manifest: &str| {
        std::fs::write(dir.path().join("folio.toml"), manifest).unwrap();
        let options = folio_preview::present::PresentOptions::new(dir.path());
        folio_preview::present::Presenter::start(options)
    };
    // A draft is presented with the box.
    start(manifest).unwrap().stop();
    let strict = format!("{manifest}\n[formatting]\nmode = \"strict\"\n");
    let error = start(&strict).err().unwrap();
    let missing: Vec<_> = error
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("nowhere"))
        .map(|d| d.severity)
        .collect();
    assert_eq!(missing, [folio::Severity::Error]);
}

#[test]
fn a_presentation_refuses_other_origins_and_hosts() {
    // #137: the presentation's websocket and pages, as the preview's, need
    // the token, the server's own host name and, from a page, its origin.
    let presenter = present_lesson();
    let addr = presenter.addr();
    let token = presenter.token().to_owned();
    let open = |token: &str, origin: Option<&str>, host: Option<&str>| {
        let url = format!("ws://{addr}/ws?token={token}");
        let mut request = url.into_client_request().unwrap();
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("Origin", HeaderValue::from_str(origin).unwrap());
        }
        if let Some(host) = host {
            request
                .headers_mut()
                .insert("Host", HeaderValue::from_str(host).unwrap());
        }
        let stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        match tungstenite::client::client(request, stream) {
            Ok(_) => 101,
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                response.status().as_u16()
            }
            Err(e) => panic!("{e}"),
        }
    };
    let port = addr.port();
    assert_eq!(open("wrong", None, None), 403);
    assert_eq!(open("", None, None), 403);
    assert_eq!(open(&token, Some("http://evil.example"), None), 403);
    assert_eq!(
        open(
            &token,
            Some(&format!("http://127.0.0.1:{}", port.wrapping_add(1))),
            None
        ),
        403
    );
    assert_eq!(open(&token, None, Some("evil.example")), 403);
    assert_eq!(
        open(&token, Some(&format!("http://127.0.0.1:{port}")), None),
        101
    );
    assert_eq!(
        open(&token, Some(&format!("http://localhost:{port}")), None),
        101
    );
    assert_eq!(open(&token, None, None), 101);
    presenter.stop();
}

#[test]
fn two_windows_see_a_slider_dragged_in_one() {
    // #137: the server owns the controls' state; a drag in one window
    // reaches the other as views and the painted page, and each window is
    // told which of its own messages the views answer.
    let dir = controls_project();
    let presenter = present_controls(dir.path());
    let mut a = present_socket(&presenter);
    let mut b = present_socket(&presenter);
    let (first, _) = views_until(&mut a, |v| v["slide"] == 0);
    views_until(&mut b, |v| v["slide"] == 0);
    let rect: Vec<f64> = first["elements"][0]["rect"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let y = rect[1] + rect[3] / 2.0;
    let mut seq = 0;
    let mut send = |ws: &mut WebSocket<TcpStream>, kind: &str, x: f64| {
        seq += 1;
        ws.send(Message::text(format!(
            r#"{{"type":"input","pointer":"{kind}","at":[{x},{y}],"seq":{seq}}}"#
        )))
        .unwrap();
        seq
    };
    send(&mut a, "down", rect[0] + 1.0);
    // Three quarters along, the other window shows the value the window
    // that drags was told of for its last move.
    let mut last = 0;
    for i in 1..=15 {
        last = send(&mut a, "move", rect[0] + rect[2] * f64::from(i) / 20.0);
    }
    let (mine, _) = views_until(&mut a, |v| v["ack"].as_u64() >= Some(last));
    let along = mirror_item(&mine, "slider", 0)["now"].clone();
    assert!(along.as_f64().unwrap() > 45.0, "{mine}");
    let (theirs, _) = views_until(&mut b, |v| mirror_item(v, "slider", 0)["now"] == along);
    assert_eq!(theirs["ack"], 0, "the other window sent nothing");
    for i in 16..=30 {
        send(&mut a, "move", rect[0] + rect[2] * f64::from(i) / 20.0);
    }
    send(&mut a, "up", rect[0] + rect[2] * 1.5);
    // Both windows end with the same views and the same painted page.
    let done = |v: &Value| {
        mirror_item(v, "slider", 0)["now"] == 80.0
            && !v["elements"][0]["states"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "dragging")
    };
    let (theirs, their_page) = views_until(&mut b, done);
    let (mine, my_page) = views_until(&mut a, done);
    assert_eq!(theirs["ack"], 0);
    assert!(mine["ack"].as_u64() > Some(last), "{mine}");
    assert_eq!(theirs["seq"], mine["seq"], "{theirs} {mine}");
    assert!(their_page.is_some());
    assert_eq!(their_page, my_page, "both windows are sent the same page");
    presenter.stop();
}

#[test]
fn two_windows_stay_in_sync_in_chromium() {
    // #137, in Chromium (`tests/present.cjs sync`): the slider dragged in
    // one audience view, which the other follows value by value. Needs
    // Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dir = controls_project();
    let presenter = present_controls(dir.path());
    node("present.cjs", &["sync", &presenter.url()]);
    presenter.stop();
}

#[test]
fn a_presentation_sends_each_slide_s_effects() {
    // The slide message says which control holds what each item draws,
    // with the controls' effects and the slide's transition (#1302).
    let (dir, _) = effects_deck();
    let presenter = present_dir(dir.path());
    assert!(
        presenter.diagnostics().iter().all(|d| !d.is_error()),
        "{:?}",
        presenter.diagnostics()
    );
    let mut ws = present_socket(&presenter);
    let mut effects = std::collections::HashMap::new();
    while effects.len() < 2 {
        let Message::Text(text) = ws.read().unwrap() else {
            continue;
        };
        let message: Value = serde_json::from_str(&text).unwrap();
        if message["type"] == "slide" {
            effects.insert(
                message["slide"].as_u64().unwrap(),
                message["effects"].clone(),
            );
        }
    }
    // The second slide fades in what it uncovers on its second step, and
    // is entered with a fade.
    let fade = &effects[&1];
    assert_eq!(fade["transition"]["name"], "fade");
    assert_eq!(fade["transition"]["ms"], 300);
    let controls = fade["controls"].as_array().unwrap();
    let uncover = controls
        .iter()
        .position(|c| c["kind"] == "uncover")
        .expect("the uncover control");
    assert_eq!(controls[uncover]["steps"], serde_json::json!([[2, null]]));
    assert_eq!(controls[uncover]["entrance"]["name"], "fade");
    assert_eq!(controls[uncover]["entrance"]["ms"], 300);
    // Some item of the second step's layout is held by it.
    let chains = fade["chains"].as_array().unwrap();
    assert_eq!(chains[0], serde_json::json!([]));
    let held = |h: &Value| {
        let chain = |c: &Value| {
            chains[c.as_u64().unwrap() as usize]
                .as_array()
                .unwrap()
                .clone()
        };
        match h {
            Value::Array(glyphs) => glyphs.iter().flat_map(chain).collect::<Vec<_>>(),
            one => chain(one),
        }
    };
    let layouts = fade["holders"].as_array().unwrap();
    assert!(
        layouts.iter().any(|layout| layout[0]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| held(h).contains(&serde_json::json!(uncover)))),
        "no item is held by the uncover control: {fade}"
    );
    // The first slide has no transition.
    assert_eq!(effects[&0]["transition"], Value::Null);
    presenter.stop();
}
