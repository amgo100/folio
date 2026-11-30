//! `folio watch` as a process: it serves the preview, refuses requests
//! without the session token, and writes the outputs once the project is
//! quiet.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Stops the process when the test ends, passing or not.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The status line of a GET request.
fn status(addr: &str, target: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    write!(stream, "GET {target} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn serves_the_preview_and_writes_outputs() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/exam");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus, dir.path());
    let mut child = Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(["watch", "--root"])
        .arg(dir.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let _running = Running(child);
    let mut lines = BufReader::new(stdout).lines();
    let first = lines.next().unwrap().unwrap();
    // The address holds the token, which is not printed here.
    let url = first
        .strip_prefix("Preview at http://")
        .expect("the preview's address first");
    let (addr, query) = url.split_once("/?").unwrap();
    let token = query.strip_prefix("token=").unwrap();
    assert_eq!(token.len(), 64);
    assert!(addr.starts_with("127.0.0.1:"));

    assert_eq!(status(addr, &format!("/?{query}")), "HTTP/1.1 200 OK");
    assert_eq!(status(addr, "/"), "HTTP/1.1 403 Forbidden");
    assert_eq!(status(addr, "/?token=0"), "HTTP/1.1 403 Forbidden");

    let pdf = dir.path().join("out/main-exam.pdf");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !pdf.is_file() {
        assert!(Instant::now() < deadline, "no output was written");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
}

/// `folio watch` running on a copy of the guide's example of the leak
/// check, its standard error read line by line.
struct Watching {
    dir: tempfile::TempDir,
    lines: std::sync::mpsc::Receiver<String>,
    _running: Running,
}

impl Watching {
    /// Starts `folio watch` on the example changed by `edit`.
    fn start(edit: impl FnOnce(&Path)) -> Self {
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/examples/variants/leaks");
        let dir = tempfile::tempdir().unwrap();
        copy_dir(&example, dir.path());
        edit(dir.path());
        let mut child = Command::new(env!("CARGO_BIN_EXE_folio"))
            .args([
                "watch",
                "--compiler",
                "current",
                "--color",
                "never",
                "--root",
            ])
            .arg(dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            dir,
            lines,
            _running: Running(child),
        }
    }

    /// What it prints until it says of both outputs whether it wrote them.
    fn until_written(&self) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut lines = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("the outputs were not written: {lines:#?}"));
            lines.push(line);
            // One line for each of the two variants, written or not.
            let said = |l: &&String| l.starts_with("wrote ") || l.starts_with("did not write ");
            if lines.iter().filter(said).count() == 2 {
                return lines;
            }
        }
    }
}

/// The position of the first line that starts with `start`.
fn position(lines: &[String], start: &str) -> usize {
    lines
        .iter()
        .position(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no line starts with {start:?}: {lines:#?}"))
}

#[test]
fn shows_the_errors_of_a_variant_it_does_not_preview_before_leaving_it_unwritten() {
    // The exam is previewed; the mark scheme alone has an error.
    let watching = Watching::start(|dir| {
        let main = dir.join("main.fol");
        let mut text = std::fs::read_to_string(&main).unwrap();
        text.push_str("\n#if variant == \"markscheme\" [#nowhere]\n");
        std::fs::write(&main, text).unwrap();
    });
    let lines = watching.until_written();
    let previewed = position(&lines, "1 page(s), 0 error(s), 0 warning(s)");
    let error = position(&lines, "error: unknown variable: nowhere");
    let counted = position(&lines, "1 page(s), 1 error(s), 0 warning(s)");
    let unwritten = position(
        &lines,
        "did not write out/main-markscheme.pdf: the build of markscheme (pdf) has errors",
    );
    assert!(
        previewed < error && error < counted && counted < unwritten,
        "{lines:#?}"
    );
    assert!(
        lines.contains(&"wrote out/main-exam.pdf".to_owned()),
        "{lines:#?}"
    );
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("error")).count(),
        1,
        "{lines:#?}"
    );

    // An edit that changes no diagnostic prints none again, nor counts.
    let main = watching.dir.path().join("main.fol");
    let mut text = std::fs::read_to_string(&main).unwrap();
    text.push_str("\nMore text.\n");
    std::fs::write(&main, text).unwrap();
    let again = watching.until_written();
    assert!(
        again
            .iter()
            .all(|l| l.starts_with("wrote ") || l.starts_with("did not write ")),
        "{again:#?}"
    );

    // Fixing the error counts it out.
    let text = std::fs::read_to_string(&main).unwrap();
    let line = "#if variant == \"markscheme\" [#nowhere]\n";
    std::fs::write(&main, text.replace(line, "")).unwrap();
    let fixed = watching.until_written();
    assert_eq!(
        fixed,
        [
            "1 page(s), 0 error(s), 0 warning(s)",
            "wrote out/main-exam.pdf",
            "wrote out/main-markscheme.pdf"
        ],
        "{fixed:#?}"
    );
}

#[test]
fn shows_the_leaks_of_the_previewed_variant_in_strict_mode() {
    // Without the allowlist, the exam's subject leaks the marker's note.
    let lines = Watching::start(|dir| {
        let manifest = dir.join("folio.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let kept = &text[..text.find("[leaks]").unwrap()];
        std::fs::write(&manifest, kept).unwrap();
    })
    .until_written();
    let previewed = position(&lines, "1 page(s), 0 error(s), 0 warning(s)");
    let leak = position(&lines, "error[leak-text]:");
    let counted = position(&lines, "1 page(s), 1 error(s), 0 warning(s)");
    let unwritten = position(
        &lines,
        "did not write out/main-exam.pdf: the build of exam (pdf) has errors",
    );
    assert!(
        previewed < leak && leak < counted && counted < unwritten,
        "{lines:#?}"
    );
    assert!(
        lines.contains(&"wrote out/main-markscheme.pdf".to_owned()),
        "{lines:#?}"
    );
}

#[test]
fn an_undeclared_variant_or_version_is_an_error() {
    // As for `folio build`: nothing is previewed or written (#601).
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/exam");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus, dir.path());
    for (flag, message) in [
        ("--variant", "the manifest declares no variant `nope`"),
        ("--versions", "the manifest declares no version `nope`"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_folio"))
            .args(["watch", "--color", "never", flag, "nope", "--root"])
            .arg(dir.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{stderr}");
        assert!(output.stdout.is_empty(), "nothing is served");
        assert!(!dir.path().join("out").exists(), "nothing is written");
    }
}

#[test]
fn a_failed_write_is_tried_again_once_the_project_is_quiet() {
    // #601: an output that cannot be written is written again after the
    // quiet period while writing fails, with no edit, and its error is
    // printed once. A file where the output folder should be stands for a
    // full disk or a file another program holds.
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/exam");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus, dir.path());
    std::fs::write(dir.path().join("out"), "not a folder").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(["watch", "--color", "never", "--root"])
        .arg(dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let _running = Running(child);
    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = Vec::new();
    let mut wait_for = |want: &str, seen: &mut Vec<String>| loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = lines
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no line with {want:?}: {seen:#?}"));
        seen.push(line.clone());
        if line.contains(want) {
            return;
        }
    };
    wait_for("cannot write", &mut seen);
    // Two more quiet periods without an edit: still failing, said once.
    std::thread::sleep(Duration::from_millis(2500));
    std::fs::remove_file(dir.path().join("out")).unwrap();
    wait_for("wrote out/main-exam.pdf", &mut seen);
    let pdf = dir.path().join("out/main-exam.pdf");
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
    let errors = seen
        .iter()
        .filter(|l| l.contains("cannot write `out/main-exam.pdf`"))
        .count();
    assert_eq!(errors, 1, "{seen:#?}");
}
