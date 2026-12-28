//! `folio fonts lock` (SPEC §2.5, §12.1): locks the system fonts a project
//! uses in `folio.lock` and stores them in the font cache, so that `folio
//! check` passes on a machine without them.
//!
//! A test machine's system fonts are those in the home directory the
//! command is given (`~/.local/share/fonts`), a copy of Fira Math, whose
//! family no bundled font has. Only Linux finds system fonts there, so the
//! tests run on Linux.

#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Fira Math, a font with a family no bundled font has.
fn fira() -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../folio-math/tests/fonts/FiraMath-Regular.otf");
    fs::read(path).unwrap()
}

/// A font whose OS/2 table says its licence forbids embedding it: Fira
/// Math with its `fsType` set to restricted licence embedding.
fn restricted() -> Vec<u8> {
    let mut data = fira();
    let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let os2 = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&record| &data[record..record + 4] == b"OS/2")
        .map(|record| {
            let offset = &data[record + 8..record + 12];
            u32::from_be_bytes(offset.try_into().unwrap()) as usize
        })
        .unwrap();
    // `fsType` is at offset 8 of the table; 0x0002 is restricted.
    data[os2 + 8..os2 + 10].copy_from_slice(&[0, 2]);
    data
}

/// A machine: a home directory whose font directory holds `fonts`, and a
/// Folio cache directory.
struct Machine {
    _dir: tempfile::TempDir,
    home: PathBuf,
    cache: PathBuf,
}

impl Machine {
    fn new(fonts: &[(&str, Vec<u8>)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let font_dir = home.join(".local/share/fonts");
        fs::create_dir_all(&font_dir).unwrap();
        for (name, data) in fonts {
            fs::write(font_dir.join(name), data).unwrap();
        }
        let cache = dir.path().join("cache");
        Self {
            _dir: dir,
            home,
            cache,
        }
    }

    /// Runs `folio` in a directory on this machine.
    fn folio(&self, dir: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_folio"))
            .args(args)
            .current_dir(dir)
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("FOLIO_CACHE_DIR", &self.cache)
            .env_remove("FOLIO_DISPATCHED_BY")
            .output()
            .unwrap()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A project whose text is set in `family`.
fn project(family: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("folio.toml"),
        format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{}\"\n\
             styles = [\"main.fsty\"]\n",
            folio::VERSION
        ),
    )
    .unwrap();
    fs::write(
        dir.path().join("main.fol"),
        "= Waves\n\nA wave carries energy.\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.fsty"),
        // Fira Math has one face, so the heading is not bold.
        format!("doc {{ font: \"{family}\"; }}\nheading {{ font-weight: 400; }}\n"),
    )
    .unwrap();
    dir
}

#[test]
fn locks_the_system_fonts_a_project_uses() {
    let machine = Machine::new(&[("FiraMath-Regular.otf", fira())]);
    let dir = project("Fira Math");
    let output = machine.folio(dir.path(), &["check"]);
    assert!(
        stderr(&output).contains("`FiraMath-Regular` is a system font"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("`folio fonts lock` locks it"));

    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("locked `FiraMath-Regular` (family `Fira Math`)"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("stored 1 font file in the font cache"));
    let hash = folio::FontHash::of(&fira());
    assert_eq!(
        fs::read_to_string(dir.path().join("folio.lock")).unwrap(),
        format!(
            "version = 1\n\n[[font]]\nfamily = \"Fira Math\"\npostscript-name = \
             \"FiraMath-Regular\"\nhash = \"sha256:{}\"\n",
            hash.hex()
        )
    );
    assert!(machine.cache.join("fonts").join(hash.hex()).is_file());

    // Locked, it pins the build: no warning.
    let output = machine.folio(dir.path(), &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");

    // On a machine without the font, with the cache filled, too.
    let bare = Machine::new(&[]);
    fs::rename(&machine.cache, &bare.cache).unwrap();
    let output = bare.folio(dir.path(), &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    fs::rename(&bare.cache, &machine.cache).unwrap();

    // Again, nothing changes.
    let before = fs::read_to_string(dir.path().join("folio.lock")).unwrap();
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("folio.lock already locks these fonts"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("folio.lock")).unwrap(),
        before
    );
}

#[test]
fn locks_the_fonts_of_every_version() {
    let machine = Machine::new(&[("FiraMath-Regular.otf", fira())]);
    // Only version B sets text in the system font, through `version`.
    let dir = project("Source Serif 4");
    let manifest = fs::read_to_string(dir.path().join("folio.toml")).unwrap();
    fs::write(
        dir.path().join("folio.toml"),
        format!("{manifest}versions = [\"A\", \"B\"]\n"),
    )
    .unwrap();
    fs::write(
        dir.path().join("main.fol"),
        "= Waves\n\nA wave carries energy.\n\n\
         #if version == \"B\" [#styled(font: \"Fira Math\")[A wave carries momentum.]]\n",
    )
    .unwrap();
    let output = machine.folio(dir.path(), &["check"]);
    assert!(
        stderr(&output).contains("`FiraMath-Regular` is a system font"),
        "{}",
        stderr(&output)
    );

    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("locked `FiraMath-Regular` (family `Fira Math`)"),
        "{}",
        stderr(&output)
    );
    let lock = fs::read_to_string(dir.path().join("folio.lock")).unwrap();
    assert!(
        lock.contains("postscript-name = \"FiraMath-Regular\""),
        "{lock}"
    );
    let output = machine.folio(dir.path(), &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("is a system font"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn locks_families_by_name() {
    let machine = Machine::new(&[("FiraMath-Regular.otf", fira())]);
    // The project uses no system font, but the family is asked for.
    let dir = project("Source Serif 4");
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("use no system font"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("folio.lock").exists());

    let output = machine.folio(dir.path(), &["fonts", "lock", "fira math"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(dir.path().join("folio.lock")).unwrap();
    assert!(
        lock.contains("postscript-name = \"FiraMath-Regular\""),
        "{lock}"
    );

    // A bundled family needs no lock; a family no font has is an error.
    let output = machine.folio(dir.path(), &["fonts", "lock", "Source Serif 4"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("`Source Serif 4` needs no lock"),
        "{}",
        stderr(&output)
    );
    let output = machine.folio(dir.path(), &["fonts", "lock", "Comic Sans"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("there is no font family `Comic Sans`"),
        "{}",
        stderr(&output)
    );

    // With an error, nothing is locked or stored, not even what could be.
    let dir = project("Source Serif 4");
    let output = machine.folio(dir.path(), &["fonts", "lock", "Fira Math", "Comic Sans"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("nothing was locked or stored"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("folio.lock").exists());
}

#[test]
fn changes_a_lock_only_when_asked() {
    let machine = Machine::new(&[("FiraMath-Regular.otf", fira())]);
    let dir = project("Fira Math");
    let other = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    let locked = format!(
        "version = 1\n\n[[font]]\nfamily = \"Fira Math\"\npostscript-name = \
         \"FiraMath-Regular\"\nhash = \"{other}\"\n"
    );
    fs::write(dir.path().join("folio.lock"), &locked).unwrap();

    // The installed file no longer has the locked hash: an error, nothing
    // written.
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let text = stderr(&output);
    assert!(text.contains(&format!("is locked by {other}")), "{text}");
    assert!(text.contains(&folio::FontHash::of(&fira()).hex()), "{text}");
    assert!(text.contains("`folio fonts lock --update`"), "{text}");
    assert!(text.contains("folio.lock was not changed"), "{text}");
    assert_eq!(
        fs::read_to_string(dir.path().join("folio.lock")).unwrap(),
        locked
    );

    // `--update` locks the installed file.
    let output = machine.folio(dir.path(), &["fonts", "lock", "--update"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(dir.path().join("folio.lock")).unwrap();
    assert!(lock.contains(&folio::FontHash::of(&fira()).hex()), "{lock}");
    assert!(!lock.contains(other), "{lock}");

    // A lock of a font this machine does not have is kept, and said.
    let gone = "\n[[font]]\nfamily = \"Gone\"\npostscript-name = \"Gone-Regular\"\n\
        hash = \"sha256:2222222222222222222222222222222222222222222222222222222222222222\"\n";
    fs::write(dir.path().join("folio.lock"), format!("{lock}{gone}")).unwrap();
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("kept the lock of `Gone-Regular`"),
        "{}",
        stderr(&output)
    );
    let lock = fs::read_to_string(dir.path().join("folio.lock")).unwrap();
    assert!(lock.contains("Gone-Regular"), "{lock}");
}

#[test]
fn skips_a_font_that_forbids_embedding() {
    let machine = Machine::new(&[("FiraMath-Restricted.otf", restricted())]);
    let dir = project("Fira Math");
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains(
            "skipped `FiraMath-Regular` (family `Fira Math`): its licence forbids embedding it"
        ),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("folio.lock").exists());
    assert!(!machine.cache.join("fonts").exists());
}

/// A face of the bundled Source Sans 3 under another family name of the
/// same length, `Sample Sans 3`, which no bundled font has.
fn sample(name: &str) -> Vec<u8> {
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio-fonts/bundled");
    let mut data = fs::read(path.join(name)).unwrap();
    let (from, to) = (utf16("Source"), utf16("Sample"));
    for at in 0..data.len() - from.len() {
        if data[at..].starts_with(&from) {
            data[at..at + to.len()].copy_from_slice(&to);
        }
    }
    data
}

/// A face that a document comes to need after its family was locked is
/// reported by a build and added by `folio fonts lock` (#2055).
#[test]
fn locks_another_face_of_a_locked_family() {
    let machine = Machine::new(&[
        ("Regular.otf", sample("SourceSans3-Regular.otf")),
        ("Italic.otf", sample("SourceSans3-It.otf")),
    ]);
    let dir = project("Sample Sans 3");
    let main = dir.path().join("main.fol");
    fs::write(&main, "Plain text.\n").unwrap();
    let lock = || fs::read_to_string(dir.path().join("folio.lock")).unwrap();
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(lock().matches("[[font]]").count(), 1);

    fs::write(&main, "Plain _italic_ text.\n").unwrap();
    let output = machine.folio(dir.path(), &["check"]);
    let text = stderr(&output);
    assert!(
        text.contains("this text is italic, but `SampleSans3-Regular`"),
        "{text}"
    );
    assert!(text.contains("`folio fonts lock` locks it"), "{text}");
    let output = machine.folio(dir.path(), &["check", "--ci"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));

    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("locked `SampleSans3-It`"),
        "{}",
        stderr(&output)
    );
    assert_eq!(lock().matches("[[font]]").count(), 2);
    let output = machine.folio(dir.path(), &["check", "--ci"]);
    assert_eq!(stderr(&output), "");

    // The family has no bold face: the build says so, and there is nothing
    // more to lock.
    fs::write(&main, "Plain *bold* text.\n").unwrap();
    let output = machine.folio(dir.path(), &["check"]);
    let text = stderr(&output);
    assert!(
        text.contains("Folio finds no bold face of `Sample Sans 3`"),
        "{text}"
    );
    let before = lock();
    let output = machine.folio(dir.path(), &["fonts", "lock"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("folio.lock already locks these fonts"),
        "{}",
        stderr(&output)
    );
    assert_eq!(lock(), before);
}

/// A package outside the project carries the fonts of its stylesheet, and
/// its lock in `folio.lock` covers them (#2045).
#[test]
fn a_package_outside_the_project_carries_its_fonts() {
    let machine = Machine::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, data: &[u8]| {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    };
    write(
        "theme/folio-package.toml",
        b"[package]\nname = \"@school/theme\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
          edition = \"2027\"\nstyle = \"theme.fsty\"\n",
    );
    write("theme/lib.fol", b"");
    write("theme/theme.fsty", b"doc { font: \"Sample Sans 3\"; }\n");
    write(
        "theme/fonts/Regular.otf",
        &sample("SourceSans3-Regular.otf"),
    );
    write(
        "paper/folio.toml",
        format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{}\"\n\n\
             [components]\n\"@school/theme\" = {{ path = \"../theme\" }}\n",
            folio::VERSION
        )
        .as_bytes(),
    );
    write("paper/main.fol", b"Plain text.\n");
    let paper = dir.path().join("paper");
    let output = machine.folio(&paper, &["components", "update"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = machine.folio(&paper, &["check", "--ci"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    // The package pins them, so there is nothing to lock.
    let output = machine.folio(&paper, &["fonts", "lock"]);
    assert!(
        stderr(&output).contains("nothing to lock"),
        "{}",
        stderr(&output)
    );
    // Another file under the same version is a changed package.
    write("theme/fonts/Regular.otf", &sample("SourceSans3-It.otf"));
    let output = machine.folio(&paper, &["check", "--ci"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the files of package `@school/theme` changed"),
        "{}",
        stderr(&output)
    );
}
