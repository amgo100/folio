//! How diagnostics show their source in a terminal (#600): a long line is
//! shown as a window around the place a diagnostic points at, with the
//! line and column in the file itself.

use folio::{Target, World, diag};

const MANIFEST: &str =
    "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

fn rendered(main: &str) -> String {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    diag::render(&world, &compiled.diagnostics, false)
}

#[test]
fn a_long_line_is_shown_as_a_window() {
    let words = "word ".repeat(800);
    let text = rendered(&format!("= Title\n\n{words}#oops and more {words}\n"));
    // The file's own line and column.
    let column = words.len() + 2;
    assert!(text.contains(&format!("main.fol:3:{column}")), "{text}");
    // No line of the excerpt is anywhere near the line's length.
    let longest = text.lines().map(|l| l.chars().count()).max().unwrap();
    assert!(longest < 200, "{longest}\n{text}");
    assert!(text.contains("… word"), "{text}");
    assert!(text.contains("#oops and more"), "{text}");
    // A short line is shown whole, as it was.
    let short = rendered("Some #oops here.\n");
    assert!(short.contains("Some #oops here."), "{short}");
    assert!(!short.contains('…'), "{short}");
}
