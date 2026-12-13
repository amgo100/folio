//! `folio new` (SPEC §12.1): creates a project from a template: its
//! manifest, its content and its stylesheet, pinned to this compiler.
//!
//! The templates are `exam`, a question paper with its mark scheme written
//! with the exam component, `notes` (decision recorded: D-74-2 = A), and
//! `slides`, a lesson's slides as step pages and a PowerPoint deck, with
//! its handout as a PDF and a Word document.
//! They use only bundled fonts and first-party components, so they need no
//! `folio.lock`, and build without a network. `folio new <template> [dir]`
//! writes into `dir`, by default a directory named after the template. The
//! directory may hold other files, but the command refuses, writing
//! nothing, if it holds a `folio.toml` or any file it would write
//! (decision recorded: D-74-3 = B).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;

use super::{FAILURE, USAGE};

/// The arguments of `folio new`.
#[derive(Debug, Args)]
pub(crate) struct NewArgs {
    /// The template: `exam` (a question paper and its mark scheme), `notes`
    /// or `slides` (a lesson's slides, as PDF and PowerPoint, and its
    /// handout)
    #[arg(value_name = "TEMPLATE")]
    pub(crate) template: String,

    /// The directory to create the project in [default: one named after
    /// the template, in the current directory]
    #[arg(value_name = "DIR")]
    pub(crate) dir: Option<PathBuf>,
}

/// A template: its name, what it makes, and its files, each a path in the
/// project and its text, in which `{compiler}` stands for the compiler
/// version the manifest pins.
struct Template {
    name: &'static str,
    what: &'static str,
    files: &'static [(&'static str, &'static str)],
}

const TEMPLATES: &[Template] = &[
    Template {
        name: "exam",
        what: "a question paper and its mark scheme",
        files: &[
            (
                "folio.toml",
                include_str!("../../templates/exam/folio.toml"),
            ),
            ("main.fol", include_str!("../../templates/exam/main.fol")),
            (
                "styles/exam.fsty",
                include_str!("../../templates/exam/styles/exam.fsty"),
            ),
        ],
    },
    Template {
        name: "notes",
        what: "notes",
        files: &[
            (
                "folio.toml",
                include_str!("../../templates/notes/folio.toml"),
            ),
            ("main.fol", include_str!("../../templates/notes/main.fol")),
            (
                "styles/notes.fsty",
                include_str!("../../templates/notes/styles/notes.fsty"),
            ),
        ],
    },
    Template {
        name: "slides",
        what: "a lesson's slides",
        files: &[
            (
                "folio.toml",
                include_str!("../../templates/slides/folio.toml"),
            ),
            ("main.fol", include_str!("../../templates/slides/main.fol")),
            (
                "styles/deck.fsty",
                include_str!("../../templates/slides/styles/deck.fsty"),
            ),
            (
                "styles/handout.fsty",
                include_str!("../../templates/slides/styles/handout.fsty"),
            ),
        ],
    },
];

/// The names of the templates, for messages.
fn names() -> String {
    let names: Vec<_> = TEMPLATES.iter().map(|t| format!("`{}`", t.name)).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Runs `folio new`.
pub(crate) fn new(args: &NewArgs) -> ExitCode {
    let Some(template) = TEMPLATES.iter().find(|t| t.name == args.template) else {
        errln!("error: there is no template `{}`", args.template);
        errln!("  = hint: the templates are {}", names());
        return ExitCode::from(USAGE);
    };
    let dir = args
        .dir
        .clone()
        .unwrap_or_else(|| PathBuf::from(template.name));
    match create(template, &dir) {
        Ok(()) => {
            errln!(
                "created {} in {}: build it with `folio build --root {}`",
                template.what,
                dir.display(),
                shell_word(&dir.display().to_string())
            );
            ExitCode::SUCCESS
        }
        Err(message) => {
            errln!("error: {message}");
            ExitCode::from(FAILURE)
        }
    }
}

/// A path as a shell reads it as one word: as it is when it needs no
/// quoting, and else in single quotes.
fn shell_word(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Writes a template's files into `dir`, creating it and the directories
/// in it as needed. Writes nothing when `dir` holds a `folio.toml` or any
/// of the files: a file is never replaced.
fn create(template: &Template, dir: &Path) -> Result<(), String> {
    match fs::metadata(dir) {
        Ok(meta) if !meta.is_dir() => {
            return Err(format!("`{}` is not a directory", dir.display()));
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            return Err(format!("cannot read `{}`: {e}", dir.display()));
        }
        _ => {}
    }
    // Every template writes a `folio.toml`.
    let taken: Vec<&str> = template
        .files
        .iter()
        .map(|(path, _)| *path)
        .filter(|path| fs::symlink_metadata(dir.join(path)).is_ok())
        .collect();
    // A directory on the way must be one, not a file or a link, so that
    // every file is written, inside `dir`, or none.
    for (path, _) in template.files {
        let mut walked = PathBuf::new();
        let parents: Vec<_> = Path::new(path).components().collect();
        for component in &parents[..parents.len().saturating_sub(1)] {
            walked.push(component);
            match fs::symlink_metadata(dir.join(&walked)) {
                Ok(meta) if meta.is_dir() => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                _ => {
                    return Err(format!(
                        "`{}` is not a directory, so no project was created in `{}`",
                        dir.join(&walked).display(),
                        dir.display()
                    ));
                }
            }
        }
    }
    if !taken.is_empty() {
        let listed: Vec<_> = taken.iter().map(|p| format!("`{p}`")).collect();
        return Err(format!(
            "`{}` already holds {}, so no project was created there; choose another directory",
            dir.display(),
            listed.join(", ")
        ));
    }
    let files: Vec<(&str, String)> = template
        .files
        .iter()
        .map(|(path, text)| (*path, text.replace("{compiler}", folio::VERSION)))
        .collect();
    write_all(dir, &files, |file, bytes| {
        // A file that appeared since the check is not replaced.
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(file)?;
        io::Write::write_all(&mut out, bytes)
    })
}

/// Writes files into `dir` with `write`, creating the directories they
/// need. When any write fails, removes what it created, the files and then
/// the directories, so the files are written whole or not at all.
fn write_all(
    dir: &Path,
    files: &[(&str, String)],
    write: impl Fn(&Path, &[u8]) -> io::Result<()>,
) -> Result<(), String> {
    let mut created_dirs: Vec<PathBuf> = Vec::new();
    let mut created_files: Vec<PathBuf> = Vec::new();
    let result = (|| {
        for (path, text) in files {
            let file = dir.join(path);
            let message = |e: io::Error| format!("cannot write `{}`: {e}", file.display());
            // The directories on the way that are missing, outermost first.
            let mut missing: Vec<&Path> = file
                .ancestors()
                .skip(1)
                // A relative `dir` ends in the empty path, the current
                // directory.
                .take_while(|d| !d.as_os_str().is_empty() && fs::symlink_metadata(d).is_err())
                .collect();
            missing.reverse();
            for d in missing {
                match fs::create_dir(d) {
                    Ok(()) => created_dirs.push(d.to_owned()),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(message(e)),
                }
            }
            match write(&file, text.as_bytes()) {
                Ok(()) => created_files.push(file),
                Err(e) => {
                    // A file it created but could not fill is removed too;
                    // one that was there already is not its to remove.
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        created_files.push(file.clone());
                    }
                    return Err(message(e));
                }
            }
        }
        Ok(())
    })();
    if result.is_err() {
        for file in created_files.iter().rev() {
            let _ = fs::remove_file(file);
        }
        for d in created_dirs.iter().rev() {
            let _ = fs::remove_dir(d);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_pin_this_compiler() {
        for template in TEMPLATES {
            let (_, manifest) = template.files[0];
            assert!(
                manifest.contains("compiler = \"{compiler}\""),
                "{}",
                template.name
            );
        }
    }

    #[test]
    fn quotes_paths_for_the_shell() {
        assert_eq!(shell_word("exam"), "exam");
        assert_eq!(shell_word("../a/b-c_d.e"), "../a/b-c_d.e");
        assert_eq!(shell_word("My Exam"), "'My Exam'");
        assert_eq!(shell_word("it's"), r"'it'\''s'");
    }

    #[test]
    fn writes_nothing_past_a_file_on_the_way() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("styles"), "a file").unwrap();
        let error = create(&TEMPLATES[0], dir.path()).unwrap_err();
        assert!(error.contains("is not a directory"), "{error}");
        assert!(!dir.path().join("folio.toml").exists());
    }

    #[test]
    fn a_failed_write_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("plan.txt"), "mine").unwrap();
        let project = dir.path().join("new/exam");
        let files = [
            ("folio.toml", "a".to_owned()),
            ("main.fol", "b".to_owned()),
            ("styles/exam.fsty", "c".to_owned()),
        ];
        // The third write fails, after the file was created.
        let error = write_all(&project, &files, |file, bytes| {
            fs::write(file, bytes)?;
            if file.ends_with("exam.fsty") {
                return Err(io::Error::other("the disk is full"));
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.contains("the disk is full"), "{error}");
        let left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, ["plan.txt"]);
        // When every write succeeds, every file is there.
        write_all(&project, &files, |file, bytes| fs::write(file, bytes)).unwrap();
        assert_eq!(
            fs::read_to_string(project.join("styles/exam.fsty")).unwrap(),
            "c"
        );
    }

    #[test]
    fn refuses_a_directory_that_holds_a_project() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("notes.txt"), "mine").unwrap();
        create(&TEMPLATES[0], dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
            "mine"
        );
        let error = create(&TEMPLATES[1], dir.path()).unwrap_err();
        assert!(error.contains("`folio.toml`"), "{error}");
        assert!(!dir.path().join("styles/notes.fsty").exists());
    }
}
