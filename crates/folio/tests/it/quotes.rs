//! Quotation marks where content is read as plain text (SPEC §7.2,
//! D-1858-1): the entries of contents lists, references' supplements,
//! speaker notes, descriptions and labels show the marks the text they
//! read shows, in its language.

use std::io::{Cursor, Read};

use folio::{QueryResult, Target, World};

const STYLE: &str = "doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                     slide-master \"M\" { slide-size: 16:9; }\n\
                     .pl { lang: \"pl\"; }\n.en { lang: \"en\"; }\n";

fn world(lang: &str, style: &str, text: &str) -> World {
    let mut world = World::new(&format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"main.fsty\"]\n\n\
         [components]\ninputs = {{}}\n"
    ))
    .unwrap();
    world
        .set_source("main.fsty", &format!("{STYLE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// What each `#outline`, `#list-of` and value of an entry shows, an entry
/// of a list as its title.
#[track_caller]
fn lists(world: &World) -> Vec<Vec<String>> {
    let resolution = folio::resolve(world, Target::Pdf, None).unwrap().unwrap();
    let lists = resolution.queries.iter().map(|q| match &q.result {
        QueryResult::List(entries) => entries.iter().map(|e| e.title_text().into()).collect(),
        QueryResult::Value(pieces) => vec![folio_core::resolve::pieces_text(pieces).into()],
        QueryResult::Total(text) => vec![text.to_string()],
    });
    lists.collect()
}

/// The text of each paragraph the build shows.
fn paragraphs(world: &World) -> Vec<String> {
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    text.paragraphs
        .iter()
        .map(|p| p.shaped.paragraph.text.to_string())
        .collect()
}

/// The parts of an Office file, joined.
fn office(world: &World, target: Target, part: &str) -> String {
    let compiled = folio::compile(world, target, None).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(compiled.output.unwrap().to_vec())).unwrap();
    let mut text = String::new();
    let mut file = archive
        .by_name(part)
        .unwrap_or_else(|e| panic!("{part}: {e}, {:?}", compiled.diagnostics));
    file.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn entries_show_the_marks_of_what_they_list() {
    let text = "#outline(heading)\n\n#list-of(figure)\n\n\
                = The \"first\" law\n\n\
                = \"Maths $x$\" and (\"brackets\")\n\n\
                = \"The 'inner' one\"#footnote[Note.] isn't\n\n\
                = A _\"slanted\"_ \"*bold*\" end\n\n\
                #figure(caption: [A \"good\" one])[Body]\n";
    let world = world("en", "", text);
    assert_eq!(
        lists(&world),
        [
            vec![
                "The “first” law",
                "“Maths x” and (“brackets”)",
                "“The ‘inner’ one” isn’t",
                "A “slanted” “bold” end",
            ],
            vec!["A “good” one"],
        ]
    );
    // As the headings themselves, in PDF and in Word.
    let shown = paragraphs(&world);
    assert_eq!(
        shown.iter().filter(|p| p.contains("“first”")).count(),
        2,
        "{shown:?}"
    );
    let document = office(&world, Target::Docx, "word/document.xml");
    assert_eq!(document.matches("“first”").count(), 2, "{document}");
    assert!(!document.contains("&quot;first"), "{document}");

    let polish = self::world("pl", "", text);
    assert_eq!(lists(&polish)[0][0], "The „first” law");
    assert_eq!(lists(&polish)[0][1], "„Maths x” and („brackets”)");
}

/// An entry's marks are its text's, not the list's.
#[test]
fn entries_keep_the_language_of_their_text() {
    let world = world(
        "en",
        "figure > caption { lang: \"de\"; }\n",
        "#outline(heading)\n\n#list-of(figure)\n\n\
         = An \"English\" one\n\n\
         #section(class: \"pl\")[= Zasada \"pierwsza\" i #styled(lang: \"en\")[the \"first\"] \"law\"]\n\n\
         #figure(caption: [Ein \"Bild\"])[Body]\n",
    );
    assert_eq!(
        lists(&world),
        [
            vec!["An “English” one", "Zasada „pierwsza” i the “first” „law”",],
            vec!["Ein „Bild“"],
        ]
    );
}

/// The fields an entry places, and supplements, which a layout pass writes
/// again where they hold a page.
#[test]
fn fields_and_supplements_show_marks() {
    let world = world(
        "pl",
        "",
        "#list-of(figure)[#field(\"caption\")]\n\n\
         #figure(caption: [Rys. \"A\", #ref(<b>, form: \"page\")])[Body] <a>\n\n\
         #figure(caption: [B])[Body] <b>\n\n\
         #ref(<a>, supplement: [Zob. \"rys.\"]) i \
         #ref(<a>, supplement: [Zob. \"rys.\" #ref(<b>, form: \"page\")])\n",
    );
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.pages.len(), 1);
    let shown = paragraphs(&world).join("\n").replace('\u{a0}', " ");
    assert_eq!(lists(&world), [["Rys. „A”, s.\u{a0}1"], ["B"]]);
    assert!(!shown.contains('"'), "{shown}");
    assert_eq!(shown.matches("„A”").count(), 2, "{shown}");
    assert_eq!(shown.matches("Zob. „rys.”").count(), 2, "{shown}");
}

#[test]
fn speaker_notes_show_marks_in_powerpoint_and_live() {
    let world = world(
        "en",
        "heading { slide-role: title; }\n",
        "#slide[\n  == The \"law\"\n\n  Text.\n\n  \
         #speaker[Say \"hello $x$\" now.\n\nType \"run `x`\" now.\n\n#styled(class: \"pl\")[Powiedz \"tak\".]]\n]\n",
    );
    let notes = office(&world, Target::Pptx, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("Say “hello x” now."), "{notes}");
    assert!(notes.contains("Powiedz „tak”."), "{notes}");
    // Notes in PowerPoint leave code out, but not the quotation's end.
    assert!(notes.contains("Type “run ” now."), "{notes}");
    let outline = folio::live::outline(&world, None).unwrap().unwrap();
    assert_eq!(outline.slides[0].title.as_deref(), Some("The “law”"));
    assert_eq!(
        outline.slides[0].notes,
        ["Say “hello x” now.", "Type “run x” now.", "Powiedz „tak”."]
    );
}

/// The description of a handout's slide left the marks out.
#[test]
fn a_handout_slide_is_described_with_marks() {
    let world = world(
        "en",
        "doc { presentation: handout; }\n",
        "#slide[\n  == The \"law of $x$\" and \"so *on*\"\n\n  Text.\n]\n",
    );
    let pdf = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .output
        .unwrap();
    let strings = folio_pdf::extract_text(&pdf).unwrap().strings.join("\n");
    assert!(strings.contains("The “law of ” and “so on”"), "{strings}");
}

/// A field that labels a template's drawing.
#[test]
fn a_drawings_label_shows_marks() {
    let world = world(
        "pl",
        "",
        "#element task(law: content = none) {\n  kind: block\n  body: blocks\n}\n\n\
         #task(law: [Prawo \"nowe\"])[Tekst.]\n",
    );
    let mut world = world;
    world
        .set_source(
            "main.fsty",
            "task { render { stack(shape(circle((0, 0), 1), label: field(law))); body: slot(body) } }\n",
        )
        .unwrap();
    let shown = paragraphs(&world).join("\n");
    assert!(shown.contains("Prawo „nowe”"), "{shown}");
}

/// The name of an input for screen readers.
#[test]
fn an_inputs_name_shows_marks() {
    let world = world(
        "en",
        "",
        "#slide[\n  #toggle(\"t\", label: [The \"big $v$\"])\n]\n",
    );
    let dynamics = folio::live::Dynamics::new(&world, None, |i| {
        Ok(folio::live::slide(&world, None, i)?.map(Into::into))
    })
    .unwrap();
    let mut session = dynamics.session();
    session.start();
    let names: Vec<_> = session.mirror().into_iter().map(|m| m.label).collect();
    assert_eq!(names, [Some("The “big ”".into())]);
}

/// What stands inside or beside the line that a mark is read in starts and
/// ends texts of its own: a note, an item, a reference's supplement.
#[test]
fn texts_inside_notes_start_anew() {
    let world = world(
        "en",
        "remark { slide-role: notes; }\n",
        "#element remark() {\n  kind: note\n  body: blocks\n}\n\n\
         #slide[\n  = Title <l>\n\n  \
         #speaker[See #ref(<l>, supplement: [\"Law\"])\".\n\n\
         Then#footnote[\"Quoted\" note] \"x\".]\n  \
         #remark[- \"One\"\n- \"Two\"]\n]\n",
    );
    let notes = office(&world, Target::Pptx, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("See “Law””."), "{notes}");
    assert!(notes.contains("Then“Quoted” note “x”."), "{notes}");
    assert!(notes.contains("“One”“Two”"), "{notes}");
}
