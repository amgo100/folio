//! Outputs are never inputs (SPEC §12.1, #369): a build that names a file
//! any declared build writes says it is an output, in `folio check`,
//! `folio build` and a narrowed run alike, and `folio fmt` says nothing of
//! it.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn folio(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(args)
        .current_dir(dir)
        .env_remove("FOLIO_CACHE_DIR")
        .env_remove("FOLIO_DISPATCHED_BY")
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_build_that_reads_an_output_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("folio.toml"),
        format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{}\"\n\n\
             [variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n",
            folio::VERSION
        ),
    )
    .unwrap();
    // The exam embeds a file the mark scheme's build writes, which a
    // teacher put there by hand.
    fs::write(
        root.join("main.fol"),
        "= Forces\n\n#image(\"out/main-markscheme.pdf\")\n",
    )
    .unwrap();
    fs::create_dir(root.join("out")).unwrap();
    fs::write(root.join("out/main-markscheme.pdf"), "%PDF- by hand").unwrap();

    // A run of the exam alone, which does not build the mark scheme, says
    // so at the reference.
    let message = "`out/main-markscheme.pdf` is an output of this project (markscheme, pdf), \
                   so no build can read it";
    for command in ["check", "build"] {
        let output = folio(root, &[command, "--variant", "exam"]);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(stderr(&output).contains(message), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("main.fol:3"),
            "{}",
            stderr(&output)
        );
    }
    assert!(!root.join("out/main-exam.pdf").exists());

    // `folio fmt` formats sources only, and says nothing of outputs.
    let output = folio(root, &["fmt", "--check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
}
