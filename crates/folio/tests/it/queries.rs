//! Queries (SPEC §4.5, §6.4): `#total` over a numbering group's common
//! tree, and `#outline` and `#list-of` over the variant's own tree, which
//! never list what the variant hides.

use folio::{Name, QueryResult, Registry, Resolution, Severity, Target, World};

const STYLE: &str = "heading { numbering: \"1.\"; }\n\
                     figure { numbering: \"1\"; }\n\
                     .scheme-only { display: none; }\n\
                     @variant markscheme { .scheme-only { display: auto; } }\n";

fn manifest(group: bool) -> String {
    let group = if group {
        "\n[numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\nshared-counters = []\n"
    } else {
        ""
    };
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\n{group}"
    )
}

/// A world without the first-party components: these projects declare
/// their own `question` and `part`, which the exam component also
/// provides.
fn bare(manifest: &str) -> World {
    World::builder()
        .components(Registry::new())
        .build(manifest, None)
        .unwrap()
}

fn world(group: bool, text: &str) -> World {
    let mut world = bare(&manifest(group));
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

fn resolution(world: &World, variant: &str) -> Resolution {
    folio::resolve(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
}

/// The results of a variant's queries: a total as its text, a list as
/// `level marker|title` per entry, with no-break spaces written `~`.
fn results(world: &World, variant: &str) -> Vec<Vec<String>> {
    resolution(world, variant)
        .queries
        .iter()
        .map(|q| match &q.result {
            QueryResult::Total(text) => vec![text.to_string()],
            QueryResult::Value(pieces) => {
                vec![folio_core::resolve::pieces_text(pieces).to_string()]
            }
            QueryResult::List(entries) => entries
                .iter()
                .map(|e| {
                    format!(
                        "{} {}|{}",
                        e.level,
                        e.marker.as_deref().unwrap_or("").replace('\u{a0}', "~"),
                        e.title_text().replace("\u{a0}", "~")
                    )
                })
                .collect(),
        })
        .collect()
}

/// The text of every paragraph a variant sets, with no-break spaces
/// written `~`.
fn paragraphs(world: &World, variant: &str) -> Vec<String> {
    folio::text(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', "~"))
        .collect()
}

fn diagnostics(world: &World, variant: &str) -> Vec<(Severity, String)> {
    folio::compile(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| (d.severity, d.message.to_string()))
        .collect()
}

const QUESTIONS: &str = "\
#element question(marks: int = 1) { kind: block }

Total: #total(question, \"marks\") marks.

#question(marks: 3)[A ball is thrown.]

#question(marks: 4, class: \"scheme-only\")[A bonus question.]

#question[A short one.]
";

/// SPEC §6.4: in a numbering group, the total is the same in every
/// variant, though one hides a question.
#[test]
fn a_total_is_the_same_in_every_variant_of_a_group() {
    let world = world(true, QUESTIONS);
    assert_eq!(results(&world, "exam"), [["8"]]);
    assert_eq!(results(&world, "markscheme"), [["8"]]);
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
    assert_eq!(paragraphs(&world, "exam")[0], "Total: 8 marks.");
}

/// Outside a group, a variant totals what it shows.
#[test]
fn outside_a_group_a_total_counts_what_the_variant_shows() {
    let world = world(false, QUESTIONS);
    assert_eq!(results(&world, "exam"), [["4"]]);
    assert_eq!(results(&world, "markscheme"), [["8"]]);
}

/// Floats sum to a float, shown with the language's decimal marker; a
/// field that is no number counts as 0, with a warning.
#[test]
fn totals_of_numbers_and_of_values_that_are_not() {
    let world = world_pl(
        "#element part(marks: number = none, note: str = none) { kind: block }\n\
         #total(part, \"marks\") i #total(part, \"note\")\n\n\
         #part(marks: 1.5)[A.]\n\n#part(marks: 2)[B.]\n\n#part(note: \"x\")[C.]\n",
    );
    assert_eq!(results(&world, "exam"), [["3,5"], ["0"]]);
    let found = diagnostics(&world, "exam");
    assert!(
        found.iter().any(|(s, m)| *s == Severity::Warning
            && m == "`note` of a `project.part` is not a number, so this total counts it as 0"),
        "{found:?}"
    );
}

/// #606: a total of a field the element does not have is 0, with a
/// warning that names a close field.
#[test]
fn a_total_of_a_field_the_element_lacks_is_warned_about() {
    let world = world(
        false,
        "#element part(marks: number = none) { kind: block }\n\
         #element tick(marks: number = none) {\n  kind: inline\n  body: none\n}\n\
         #element card() {\n  kind: block\n  body: slots(statement: blocks)\n}\n\
         #total(part, \"mark\") #total(figure, \"nothing\") #total(part, \"class\") \
         #total(part, \"body\") #total(tick, \"body\") #total(card, \"statement\")\n\n\
         #part(marks: 2)[A.]\n",
    );
    assert_eq!(
        results(&world, "exam"),
        [["0"], ["0"], ["0"], ["0"], ["0"], ["0"]]
    );
    let found = diagnostics(&world, "exam");
    let warned: Vec<&str> = found
        .iter()
        .filter(|(s, m)| *s == Severity::Warning && m.contains("so this total is 0"))
        .map(|(_, m)| m.as_str())
        .collect();
    assert_eq!(
        warned,
        [
            "`project.part` has no field `mark`, so this total is 0",
            "`figure` has no field `nothing`, so this total is 0",
            "`project.tick` has no field `body`, so this total is 0",
        ],
        "{found:?}"
    );
}

fn world_pl(text: &str) -> World {
    let manifest = manifest(false).replace("lang = \"en\"", "lang = \"pl\"");
    let mut world = bare(&manifest);
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

const DOCUMENT: &str = "\
#outline(heading)

#list-of(figure)

= Forces

#figure(caption: [Free-body diagram.])[A.]

== Friction

#figure(class: \"scheme-only\", caption: [Worked answer.])[B.]

#heading(class: \"scheme-only\")[Answers]

= Energy
";

/// SPEC §6.4: an outline and a figure list never mention what the
/// variant hides; each entry has its marker as the document shows it.
#[test]
fn outlines_and_figure_lists_list_what_the_variant_shows() {
    let world = world(false, DOCUMENT);
    assert_eq!(
        results(&world, "exam"),
        [
            vec!["1 1.~|Forces", "2 1.1.~|Friction", "1 2.~|Energy"],
            vec!["1 Figure~1: |Free-body diagram"],
        ]
    );
    assert_eq!(
        results(&world, "markscheme"),
        [
            vec![
                "1 1.~|Forces",
                "2 1.1.~|Friction",
                "1 2.~|Answers",
                "1 3.~|Energy"
            ],
            vec![
                "1 Figure~1: |Free-body diagram",
                "1 Figure~2: |Worked answer"
            ],
        ]
    );
}

/// An element is named bare, as the spec writes it; a string is an
/// error that says so.
#[test]
fn a_query_names_its_element_bare() {
    let world = world(false, "#outline(\"heading\")\n\n= A\n");
    let found = diagnostics(&world, "exam");
    assert!(
        found.iter().any(
            |(s, m)| *s == Severity::Error && m.contains("expected an element, found a string")
        ),
        "{found:?}"
    );
}

/// D-65-1: each entry is set as its own paragraph, its marker, title and
/// page: `1. Forces, 1`.
#[test]
fn entries_show_their_page() {
    let world = world(
        false,
        "#outline(heading)\n\n= Forces\n\n#figure(caption: [Ball.])[A.]\n\n\
         #heading(level: 2)[Friction]\n\n= Energy\n",
    );
    let text = paragraphs(&world, "exam");
    assert_eq!(
        &text[..3],
        ["1.~Forces, 1", "1.1.~Friction, 1", "2.~Energy, 1"],
        "{text:?}"
    );
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
}

/// Entries find the page their target starts on across a page break.
#[test]
fn entries_follow_their_targets_onto_later_pages() {
    let mut text = String::from("#outline(heading)\n\n= First\n\n");
    for _ in 0..60 {
        text.push_str("A paragraph long enough to fill a good part of a line of the page.\n\n");
    }
    text.push_str("= Second\n");
    let world = world(false, &text);
    let set = paragraphs(&world, "exam");
    assert_eq!(set[0], "1.~First, 1");
    let second = &set[1];
    assert!(
        second.starts_with("2.~Second, ") && !second.ends_with(", 1") && !second.ends_with("??"),
        "{second}"
    );
}

/// Each entry links to what it lists: by its label, or by a name made for
/// it; the PDF still claims PDF/UA-1.
#[test]
fn entries_are_links() {
    let world = world(
        false,
        "#doc(title: [Forces])\n\n#outline(heading)\n\n= Forces <sec:forces>\n\nText.\n\n= Energy\n\nMore.\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let pdf = compiled.output.clone().expect("a PDF");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
    assert_eq!(text.matches("/Subtype/Link").count(), 2);
    assert_eq!(text.matches("/S/Link").count(), 2);
    assert_eq!(text.matches("/Dest(sec:forces)").count(), 1);
    assert_eq!(text.matches("/Dest(entry 1)").count(), 1);
}

/// A total of decimals shows the decimal the marks add up to, not the
/// binary sum's noise.
#[test]
fn a_total_of_decimals_is_rounded() {
    let world = world(
        false,
        "#element part(marks: number = none) { kind: block }\n\
         #total(part, \"marks\")\n\n#part(marks: 0.1)[A.]\n\n#part(marks: 0.2)[B.]\n\n#part(marks: 1)[C.]\n",
    );
    assert_eq!(results(&world, "exam"), [["1.3"]]);
}

/// A title reads as the document shows it: a reference's text, no
/// footnote; an instance with neither a marker nor a title is not listed.
#[test]
fn titles_read_as_shown_and_empty_entries_are_left_out() {
    let world = world(
        false,
        "#list-of(figure)\n\n\
         #figure(caption: [Path#footnote[Air ignored.] of @fig:b])[A.] <fig:a>\n\n\
         #figure(caption: [Second])[B.] <fig:b>\n\n\
         #figure[]\n",
    );
    // The figure without a caption has no marker either.
    assert_eq!(
        results(&world, "exam"),
        [vec!["1 Figure~1: |Path of Figure~2", "1 Figure~2: |Second"]]
    );
}

/// D-65-2: an entry drops the full stop that ends its title, unless a
/// stylesheet keeps it with `title-stop: keep`; an ellipsis keeps its
/// stops.
#[test]
fn entries_drop_a_final_full_stop_unless_styled_to_keep_it() {
    let text = "#list-of(figure)\n\n#figure(caption: [Path of the ball.])[A.]\n\n\
                #figure(caption: [And so on...])[B.]\n";
    let world = world(false, text);
    assert_eq!(
        results(&world, "exam"),
        [vec![
            "1 Figure~1: |Path of the ball",
            "1 Figure~2: |And so on…"
        ]]
    );
    let mut kept = World::new(&manifest(false)).unwrap();
    kept.set_source(
        "styles/main.fsty",
        &format!("{STYLE}list-of {{ title-stop: keep; }}\n"),
    )
    .unwrap();
    kept.set_source("main.fol", text).unwrap();
    assert_eq!(
        results(&kept, "exam"),
        [vec![
            "1 Figure~1: |Path of the ball.",
            "1 Figure~2: |And so on…"
        ]]
    );
    assert!(
        diagnostics(&kept, "exam").is_empty(),
        "{:?}",
        diagnostics(&kept, "exam")
    );
}

/// #572: a title shows its formulas as a PDF bookmark reads them, so a
/// heading that is only a formula is listed too; the entry sets them in
/// the list's paragraph.
#[test]
fn titles_show_their_formulas() {
    let world = world(
        false,
        "#doc(title: [Energy])\n\n#outline(heading)\n\n= Alpha\n\n= Energy $E = m c^2$ here\n\n= $E = m c^2$\n\n= Omega\n",
    );
    assert_eq!(
        results(&world, "exam"),
        [vec![
            "1 1.~|Alpha",
            "1 2.~|Energy E = m c^2 here",
            "1 3.~|E = m c^2",
            "1 4.~|Omega"
        ]]
    );
    // Each entry sets its formulas as the heading does: the same objects,
    // math chunks, in the same places.
    // The document's title comes first.
    let text = paragraphs(&world, "exam");
    for i in 1..5 {
        assert_eq!(text[i], format!("{}, 1", text[i + 4]), "{text:?}");
    }
    assert!(text[3].contains('\u{FFFC}'), "{text:?}");
    let set = folio::text(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .unwrap();
    let chunks = |p: usize| {
        set.paragraphs[p]
            .objects
            .iter()
            .filter(|o| o.math.is_some())
            .count()
    };
    assert_eq!(chunks(3), chunks(7));
    assert!(chunks(3) > 0);
    // The PDF keeps the reading as the formulas' alternate descriptions
    // and the bookmarks, and claims PDF/UA-1.
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let pdf = String::from_utf8_lossy(compiled.output.as_deref().expect("a PDF")).into_owned();
    assert!(pdf.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
}

/// A formula's numbers read with the list's decimal marker.
#[test]
fn formulas_in_titles_read_numbers_in_the_lists_language() {
    let world = world_pl("#outline(heading)\n\n= Stała $g = 9.81$\n");
    assert_eq!(results(&world, "exam"), [vec!["1 1.~|Stała g = 9,81"]]);
}

/// An image in a title shows its `alt` text, or nothing with a warning at
/// the image.
#[test]
fn images_in_titles_show_their_alt_text() {
    let png: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/wave.png");
    let mut world = world(
        false,
        "#list-of(figure)\n\n\
         #figure(caption: [Wave #image(\"wave.png\", alt: \"sine curve\", width: 1em) shape])[A.]\n\n\
         #figure(caption: [Plain #image(\"wave.png\", width: 1em) shape])[B.]\n",
    );
    world.set_file("wave.png", png.to_vec()).unwrap();
    assert_eq!(
        results(&world, "exam"),
        [vec![
            "1 Figure~1: |Wave sine curve shape",
            "1 Figure~2: |Plain shape"
        ]]
    );
    let found = diagnostics(&world, "exam");
    let warnings: Vec<_> = found
        .iter()
        .filter(|(s, m)| *s == Severity::Warning && m.contains("has no `alt` text"))
        .collect();
    assert_eq!(warnings.len(), 1, "{found:?}");
}

/// #572, D-572-1: an entry made from a body of blocks shows its first
/// block, its own blocks set apart by spaces, and never the text of the
/// blocks after it.
#[test]
fn a_body_of_blocks_gives_its_first_block() {
    let world = world(
        false,
        "#element question() { kind: block }\n\
         #element part() { kind: block }\n\
         #element answer() { kind: block }\n\
         #outline(question)\n\n#list-of(figure)\n\n\
         #question[\n  State the law.\n\n  #part[Explain it.]\n\n  #part[Apply it.]\n\n  #answer[F = ma.]\n]\n\n\
         #figure[\n  - item one\n  - item two\n\n  Second paragraph.\n]\n",
    );
    assert_eq!(
        results(&world, "exam"),
        [vec!["1 |State the law"], vec!["1 |item one item two"]]
    );
}

/// D-572-1: a first block longer than 80 characters is cut at the last
/// space at or before the 80th, with an ellipsis; a heading is not.
#[test]
fn a_long_first_block_is_cut() {
    let long = "A ball of mass two kilograms is thrown vertically upwards from the top of a cliff that is forty metres high.";
    let world = world(
        false,
        &format!(
            "#element question() {{ kind: block }}\n#outline(question)\n\n#outline(heading)\n\n\
             #question[\n  {long}\n\n  More.\n]\n\n= {long}\n"
        ),
    );
    let results = results(&world, "exam");
    assert_eq!(
        results[0],
        ["1 |A ball of mass two kilograms is thrown vertically upwards from the top of a…"]
    );
    assert_eq!(
        results[1],
        [format!("1 1.~|{}", long.trim_end_matches('.'))]
    );
}

/// #572, SPEC §6.4: a heading shown as `hidden` or `space` keeps
/// its place on the page but has no entry, as it has no bookmark.
#[test]
fn hidden_and_answer_space_elements_have_no_entry() {
    let mut world = bare(&manifest(false));
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "{STYLE}.keep {{ display: hidden; }}\n.space {{ display: space; rule-lines: 2; }}\n\
                 @variant markscheme {{ .keep {{ display: block; }} .space {{ display: block; }} }}\n"
            ),
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#outline(heading)\n\n#list-of(figure)\n\n= Shown\n\n#heading(class: \"keep\")[Kept]\n\n\
             #figure(class: \"space\", caption: [Answer box])[A.]\n\n= Last\n",
        )
        .unwrap();
    assert_eq!(
        results(&world, "exam"),
        [vec!["1 1.~|Shown", "1 3.~|Last"], vec![]]
    );
    assert_eq!(
        results(&world, "markscheme"),
        [
            vec!["1 1.~|Shown", "1 2.~|Kept", "1 3.~|Last"],
            vec!["1 Figure~1: |Answer box"]
        ]
    );
}

/// A formula, code and an image's alt text stand where they are, without
/// spaces the text does not have.
#[test]
fn formulas_and_code_join_the_text_around_them() {
    let world = world(
        false,
        "#outline(heading)\n\n= Energy of $x$, the mass\n\n= Value ($g$)\n\n= Using `println!`\n",
    );
    assert_eq!(
        results(&world, "exam"),
        [vec![
            "1 1.~|Energy of x, the mass",
            "1 2.~|Value (g)",
            "1 3.~|Using println!"
        ]]
    );
}

/// D-572-1: a body of paragraphs gives its first; one without blocks is
/// cut too.
#[test]
fn a_body_of_paragraphs_gives_its_first() {
    let long = "word ".repeat(30);
    let world = world(
        false,
        &format!(
            "#element question() {{ kind: block }}\n#outline(question)\n\n\
             #question[\n  State the law.\n\n  Give its units.\n]\n\n\
             #question[\n  {long}\n\n  More.\n]\n"
        ),
    );
    let cut = format!("{}…", "word ".repeat(16).trim_end());
    assert_eq!(
        results(&world, "exam"),
        [vec!["1 |State the law".to_string(), format!("1 |{cut}")]]
    );
}

/// An image without alt text warns only where an entry lists it, and also
/// where its block was passed over because it showed nothing.
#[test]
fn images_without_alt_warn_only_for_listed_entries() {
    let png: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/wave.png");
    let warnings = |text: &str| {
        let mut world = world(false, text);
        world.set_file("wave.png", png.to_vec()).unwrap();
        diagnostics(&world, "exam")
            .into_iter()
            .filter(|(s, m)| *s == Severity::Warning && m.contains("has no `alt` text"))
            .count()
    };
    // A figure without a caption or a title is not listed.
    assert_eq!(
        warnings("#list-of(figure)\n\n#figure[#image(\"wave.png\", width: 1em)]\n"),
        0
    );
    // The image's block is passed over for the next.
    assert_eq!(
        warnings(
            "#element question() { kind: block }\n#outline(question)\n\n\
             #question[\n  #image(\"wave.png\", width: 1em)\n\n  Explain.\n]\n"
        ),
        1
    );
}

/// A figure whose caption is shown as `hidden` has neither marker nor
/// title to list.
#[test]
fn a_hidden_caption_gives_no_entry() {
    let mut world = bare(&manifest(false));
    world
        .set_source(
            "styles/main.fsty",
            &format!("{STYLE}figure > caption {{ display: hidden; }}\n"),
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#list-of(figure)\n\n#figure(caption: [Secret])[A.]\n",
        )
        .unwrap();
    assert_eq!(results(&world, "exam"), [Vec::<String>::new()]);
}

/// D-572-1: a formula counts as its reading, and a cut never falls inside
/// one; a title that ends in a formula and a full stop drops the stop.
#[test]
fn cuts_and_stops_around_formulas() {
    let words = "word ".repeat(15);
    let world = world(
        false,
        &format!(
            "#element question() {{ kind: block }}\n#outline(question)\n\n#outline(heading)\n\n\
             #question[\n  {words}$a + b + c$ more.\n\n  Next.\n]\n\n= Speed $v$.\n"
        ),
    );
    assert_eq!(
        results(&world, "exam"),
        [
            vec![format!("1 |{}…", words.trim_end())],
            vec!["1 1.~|Speed v".to_string()]
        ]
    );
}

/// D-572-1: where the cut falls in a word after a formula, or in a
/// formula, the title goes back to the last space before; an empty
/// formula shows nothing, so the next paragraph is the title.
#[test]
fn cuts_go_back_to_the_last_space_across_formulas() {
    let words = "word ".repeat(14);
    let long = "x".repeat(20);
    let world = world(
        false,
        &format!(
            "#element question() {{ kind: block }}\n#outline(question)\n\n\
             #question[\n  {words}pre$a$-{long}\n\n  Next.\n]\n\n\
             #question[\n  {words}pre$a + b + c + d$\n\n  Next.\n]\n\n\
             #question[\n  $ $\n\n  Real title.\n]\n"
        ),
    );
    let cut = format!("1 |{}…", words.trim_end());
    assert_eq!(
        results(&world, "exam"),
        [vec![cut.clone(), cut, "1 |Real title".to_string()]]
    );
}

/// A link in a title shows as it does in the document: its text, or else
/// its address (#815).
#[test]
fn a_link_in_a_title_shows_its_text_or_address() {
    let world = world(
        false,
        "#outline(heading)\n\n= See #link(\"https://a.org\")[the *notes*]\n\n\
         = Visit https://b.org\n",
    );
    assert_eq!(
        results(&world, "exam"),
        [vec!["1 1.~|See the notes", "1 2.~|Visit https://b.org"]]
    );
}
