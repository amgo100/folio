//! Videos built with `folio` (SPEC §13.10): the picture on a static target
//! and its link, and the checks of the address and the times.

use folio::{Diagnostic, Severity, Target, World};

fn world(text: &str) -> World {
    let mut world = World::new(
        "[components]\nmedia = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
         compiler = \"0.0.0\"\nlang = \"en-GB\"\n",
    )
    .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn diagnostics(text: &str) -> Vec<Diagnostic> {
    let compiled = folio::compile(&world(text), Target::Pdf, None).unwrap();
    compiled.diagnostics.to_vec()
}

fn codes(text: &str) -> Vec<String> {
    let errors = diagnostics(text).into_iter();
    errors
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code.unwrap_or_default().to_string())
        .collect()
}

#[test]
fn a_video_without_a_poster_shows_its_description() {
    let text = "#video(\"https://youtu.be/aqz-KE-bpKQ\", alt: \"A feather and a hammer\")\n";
    assert_eq!(diagnostics(text), []);
    let compiled = folio::compile(&world(text), Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let shown = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    assert!(shown.contains("A feather and a hammer"), "{shown}");
    let address = b"https://www.youtube.com/watch?v=aqz-KE-bpKQ";
    assert!(
        pdf.windows(address.len()).any(|w| w == address),
        "the picture opens the video's page"
    );
}

#[test]
fn other_addresses_and_times_out_of_order_are_errors() {
    let video = |arguments: &str| codes(&format!("#video({arguments})\n"));
    assert_eq!(
        video("\"https://example.com/film.mp4\", alt: \"A film\""),
        ["media.video-address"]
    );
    let youtube = "\"https://youtu.be/aqz-KE-bpKQ?t=20\", alt: \"A film\"";
    assert_eq!(video(&format!("{youtube}, to: 10s")), ["media.video-times"]);
    assert_eq!(
        video(&format!("{youtube}, from: 5s, to: 10s")),
        Vec::<String>::new()
    );
}

#[test]
fn a_poster_that_is_missing_is_reported() {
    let text = "#video(\"https://youtu.be/aqz-KE-bpKQ\", alt: \"A film\", poster: \"none.png\")\n";
    assert!(!diagnostics(text).is_empty());
}
