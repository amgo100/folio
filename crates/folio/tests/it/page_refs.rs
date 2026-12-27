//! Page-number references (SPEC §2.3, §4.5): `#ref(<label>, form:
//! "page")` shows the page its target is on, found by a bounded fixpoint
//! of layout passes that converges in one extra pass for an ordinary
//! document, and freezes, deterministically and with a warning, for one
//! whose references move their own targets.

use folio::{Target, World};

fn manifest(lang: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n"
    )
}

fn world(style: &str, text: &str) -> World {
    world_in("en", style, text)
}

fn world_in(lang: &str, style: &str, text: &str) -> World {
    let mut world = World::new(&manifest(lang)).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn paragraphs(world: &World, target: Target) -> Vec<String> {
    folio::text(world, target, None)
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', "~"))
        .collect()
}

const BREAKS: &str = "heading { break-before: page; }\n";

const DOC: &str = "= One <one>\n\nSee #ref(<three>, form: \"page\") and #ref(<one>, form: \"page\").\n\n= Two\n\nText.\n\n= Three <three>\n\nMore.\n";

#[test]
fn shows_the_page_of_its_target() {
    let world = world(BREAKS, DOC);
    assert_eq!(paragraphs(&world, Target::Pdf)[1], "See page~3 and page~1.");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn entering_at_pages_gives_the_same() {
    let world = world(BREAKS, DOC);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.pages.len(), 3);
    assert_eq!(paragraphs(&world, Target::Pdf)[1], "See page~3 and page~1.");
}

#[test]
fn ordinary_converges_in_one_extra_pass() {
    let world = world(BREAKS, DOC);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.page_refs.pass, 1);
    assert!(!pages.page_refs.frozen);
}

#[test]
fn docx_measures_its_own_layout() {
    let world = world(BREAKS, DOC);
    assert_eq!(
        paragraphs(&world, Target::Docx)[1],
        "See page~3 and page~1."
    );
}

#[test]
fn incremental_matches_fresh() {
    let mut w = world(BREAKS, DOC);
    let _ = folio::compile(&w, Target::Pdf, None).unwrap();
    let edited = DOC.replace("= Two\n", "= Two\n\nInserted.\n\n= Two b\n");
    w.set_source("main.fol", &edited).unwrap();
    let a = folio::compile(&w, Target::Pdf, None).unwrap();
    let fresh = world(BREAKS, &edited);
    let b = folio::compile(&fresh, Target::Pdf, None).unwrap();
    assert_eq!(a.output, b.output);
    assert_eq!(paragraphs(&w, Target::Pdf)[1], "See page~4 and page~1.");
}

#[test]
fn polish_word_and_supplement() {
    let doc = "= Jeden <one>\n\nZob. #ref(<two>, form: \"page\"), #ref(<two>, form: \"page\", supplement: [str.]) i #ref(<two>, form: \"page\")[].\n\n= Dwa <two>\n\nTekst.\n";
    let world = world_in("pl", BREAKS, doc);
    assert_eq!(paragraphs(&world, Target::Pdf)[1], "Zob. s.~2, str.~2 i 2.");
}

#[test]
fn number_and_page_side_by_side() {
    let style = "heading { break-before: page; numbering: \"1\"; }\n";
    let doc = "= One\n\nSee @two on #ref(<two>, form: \"page\").\n\n= Two <two>\n\nText.\n";
    let world = world(style, doc);
    assert_eq!(
        paragraphs(&world, Target::Pdf)[1],
        "See Section~2 on page~2."
    );
}

#[test]
fn missing_label_warns_once() {
    let doc = "See #ref(<nowhere>, form: \"page\").\n";
    let world = world("", doc);
    assert_eq!(paragraphs(&world, Target::Pdf)[0], "See ??.");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let messages: Vec<_> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("<nowhere>"), "{messages:?}");
}

#[test]
fn no_page_refs_no_passes() {
    let world = world(BREAKS, "= One <one>\n\nSee @one.\n");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.page_refs, Default::default());
}

const WORDS: &[&str] = &[
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
    "lambda", "mu",
];

fn filler(n: usize, seed: usize) -> String {
    (0..n)
        .map(|i| WORDS[(i * 7 + seed) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Small pages, each broken alone, and a section that starts on an even
/// page.
const OSCILLATING_STYLE: &str = "heading.big { break-before: even-page; }\n\
     page { page-size: 80mm 40mm; margin-top: 5mm; margin-bottom: 5mm; \
     margin-inner: 5mm; margin-outer: 5mm; page-breaks: forward; }\n";

/// A document whose two page-number references move each other's targets
/// for ever. `<t1>` is on page 9 or 10, after a paragraph that refers to
/// `<t2>`, and a page number of three digits there pushes `<t1>` to page
/// 10; `<t2>` is on page 99 or 100, after a paragraph that refers to
/// `<t1>`, and *??* or a number of two digits there pushes `<t2>` to page
/// 100, while a number of one digit leaves it on page 99. The section
/// between starts on page 12 either way. From no page known, the targets
/// go (9, 100), (10, 99), (9, 100), ... and never settle. The filler lengths were found by search: a change to
/// line or page breaking may make the document settle, and then they
/// need finding again.
fn oscillating() -> String {
    format!(
        "{}\n\n{} {} #ref(<t2>, form: \"page\")\n\n= One <t1>\n\n{}\n\n\
         #heading(class: \"big\")[B]\n\n{}\n\n{} {} #ref(<t1>, form: \"page\")\n\n\
         = Two <t2>\n\n{}\n",
        (0..5)
            .map(|i| filler(30, i))
            .collect::<Vec<_>>()
            .join("\n\n"),
        filler(3, 3),
        "x".repeat(12),
        filler(20, 2),
        (0..56)
            .map(|i| filler(30, i + 7))
            .collect::<Vec<_>>()
            .join("\n\n"),
        filler(57, 3),
        "x".repeat(13),
        filler(25, 2),
    )
}

#[test]
fn oscillating_references_freeze_with_a_warning() {
    let world = world(OSCILLATING_STYLE, &oscillating());
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let numbers = &pages.page_refs;
    assert!(
        numbers.frozen,
        "the document no longer oscillates; find its filler lengths again: {numbers:?}"
    );
    assert_eq!(numbers.pass, 3, "three extra passes, then frozen");
    assert_eq!(numbers.unsettled.len(), 2);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let warnings: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| m.contains("did not settle"))
        .collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("<t2>") && warnings[1].contains("<t1>"));
}

#[test]
fn oscillating_output_is_deterministic() {
    let text = oscillating();
    // From a fresh world, entered at the PDF build, at the text stage and
    // at the DOCX build first.
    let first = world(OSCILLATING_STYLE, &text);
    let a = folio::compile(&first, Target::Pdf, None).unwrap();
    let second = world(OSCILLATING_STYLE, &text);
    let _ = folio::text(&second, Target::Pdf, None);
    let b = folio::compile(&second, Target::Pdf, None).unwrap();
    let third = world(OSCILLATING_STYLE, &text);
    let _ = folio::compile(&third, Target::Docx, None);
    let c = folio::compile(&third, Target::Pdf, None).unwrap();
    assert!(a.output.is_some());
    assert_eq!(a.output, b.output);
    assert_eq!(a.output, c.output);
    assert_eq!(a.diagnostics, b.diagnostics);
    // After edits that leave the document as it was, as from scratch.
    let mut edited = world(OSCILLATING_STYLE, &text);
    let _ = folio::compile(&edited, Target::Pdf, None).unwrap();
    edited
        .set_source("main.fol", &text.replace("= Two", "= Twofold"))
        .unwrap();
    let _ = folio::compile(&edited, Target::Pdf, None).unwrap();
    edited.set_source("main.fol", &text).unwrap();
    let d = folio::compile(&edited, Target::Pdf, None).unwrap();
    assert_eq!(a.output, d.output);
    assert_eq!(a.diagnostics, d.diagnostics);
}

#[test]
fn a_target_on_no_page_shows_unresolved_with_a_warning() {
    let doc = "= One\n\nA #emph[word] <word> here.\n\n= Two\n\nSee #ref(<word>, form: \"page\").\n";
    let world = world(BREAKS, doc);
    assert_eq!(paragraphs(&world, Target::Pdf)[3], "See page~??.");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let messages: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        ["`<word>` is on no page, so the reference has no page number to show"]
    );
}

/// Front matter on pages of its own, numbered i, ii (D-881-1).
const FRONT: &str = "doc { font-size: 10pt; }\n\
                     page footer { content: \"Page \" page-number() \" of \" page-count(); }\n\
                     page.front { page-numbering: \"i\"; }\n\
                     page.extra { page-numbering: \"A-1\"; }\n\
                     section.front { break-before: page(front); }\n\
                     section.extra { break-before: page(extra); }\n\
                     heading[level=1] { break-before: page; }\n";

const BOOK: &str = "#section(class: \"front\")[\n= Preface <preface>\n\n#outline(heading)\n]\n\n\
                    #section(class: \"front\")[\n= Thanks <thanks>\n\nTo all, on #ref(<body>, form: \"page\").\n]\n\n\
                    = Body <body>\n\nSee #ref(<thanks>, form: \"page\") and \
                    #ref(<extra>, form: \"page\").\n\n= More\n\nText.\n\n\
                    #section(class: \"extra\")[\n= Tables <extra>\n\nText.\n]\n";

/// The numbers of a world's pages.
fn labels(world: &World) -> Vec<String> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    (pages.pages.iter())
        .map(|page| page.number.label().to_string())
        .collect()
}

/// What each page prints in its header and footer.
fn furniture(world: &World) -> Vec<String> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    (pages.pages.iter())
        .map(|page| {
            (page.furniture.iter())
                .flat_map(|part| &part.runs)
                .map(|(text, _)| text.as_str())
                .collect()
        })
        .collect()
}

#[test]
fn front_pages_have_numbers_of_their_own() {
    let world = world(FRONT, BOOK);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(labels(&world), ["i", "ii", "1", "2", "A-1"]);
    assert_eq!(
        furniture(&world),
        [
            "Page i of ii",
            "Page ii of ii",
            "Page 1 of 2",
            "Page 2 of 2",
            "Page A-1 of A-1"
        ]
    );
    let text = paragraphs(&world, Target::Pdf);
    for shown in [
        "Preface, i",
        "Thanks, ii",
        "Body, 1",
        "More, 2",
        "Tables, A-1",
        "To all, on page~1.",
        "See page~ii and page~A-1.",
    ] {
        assert!(text.iter().any(|t| t == shown), "{shown}: {text:?}");
    }
    let bytes = compiled.output.unwrap();
    let pdf = String::from_utf8_lossy(&bytes).replace(['\n', '\r'], " ");
    let at = pdf.find("/PageLabels").expect("the pages are labelled");
    assert!(
        pdf.contains("/S /r") || pdf.contains("/S/r"),
        "{}",
        &pdf[at..at + 200]
    );
}

#[test]
fn a_cover_has_no_number_and_blank_pages_count_with_the_page_before() {
    let style = "page { sides: two; page-count-multiple: 4; }\n\
                 page:first { page-numbering: none; }\n\
                 page.front { page-numbering: \"i\"; }\n\
                 page footer { content: page-number(); }\n\
                 section.front { break-before: page(front); }\n\
                 heading.body { break-before: odd-page; }\n";
    let doc = "Cover, before #ref(<cover>, form: \"page\").\n\n#figure[Mark.] <cover>\n\n\
               #section(class: \"front\")[\n= Preface\n\nText.\n]\n\n\
               #section(class: \"front\")[\n= Thanks\n\nText.\n]\n\n\
               #heading(class: \"body\")[Body]\n\nText.\n\n#heading(class: \"body\")[End]\n\nText.\n";
    let world = world(style, doc);
    // The front matter fills page 2, so the body starts on page 3; its
    // second part on page 5, after a blank page 2; and the document is
    // padded to eight pages.
    assert_eq!(labels(&world), ["", "i", "1", "2", "3", "4", "5", "6"]);
    assert_eq!(furniture(&world)[..3], ["", "i", "1"]);
    assert!(paragraphs(&world, Target::Pdf)[0].ends_with("before page~??."));
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("on a page without a number")),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn a_page_numbering_counts_with_a_symbol() {
    let world = world("page { page-numbering: \"Cover\"; }\n", "Text.\n");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("holds a counting symbol")),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn an_edit_to_the_numbering_alone_matches_a_fresh_build() {
    let mut w = world(FRONT, BOOK);
    let _ = folio::compile(&w, Target::Pdf, None).unwrap();
    let edited = FRONT.replace("\"i\"", "\"I\"");
    w.set_source("styles/main.fsty", &edited).unwrap();
    let a = folio::compile(&w, Target::Pdf, None).unwrap();
    let b = folio::compile(&world(&edited, BOOK), Target::Pdf, None).unwrap();
    assert_eq!(a.output, b.output);
    assert_eq!(labels(&w), ["I", "II", "1", "2", "A-1"]);
}
