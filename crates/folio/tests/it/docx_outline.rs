//! The DOCX outline (SPEC §12.4, #153): each paragraph of the Word
//! document a DOCX build writes, with the Word style it receives and where
//! its text is written. It matches the export's style mapping: the styles
//! the outline names are the `w:pStyle` of the written document's
//! paragraphs, in order, with the names its `styles.xml` gives them.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use folio::docx_outline::docx_outline;
use folio::loader::Loader;
use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"pdf\", \"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", styles).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// A corpus project, read as `folio build` reads it.
fn project(name: &str) -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

/// The written document's and styles' XML.
fn written(world: &World, variant: &Name) -> (String, String) {
    let compiled = folio::compile(world, Target::Docx, Some(variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut data = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut data)
            .unwrap();
        data
    };
    (read("word/document.xml"), read("word/styles.xml"))
}

/// The style id of each paragraph of `document.xml`, in order (`Normal`
/// where it names none).
fn written_styles(document: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = document;
    while let Some(at) = rest.find("<w:p>").or_else(|| rest.find("<w:p ")) {
        let start = at + 4;
        rest = &rest[start..];
        // The paragraph's own properties come first, before its content
        // (and any text box anchored in it).
        let own = rest.split("</w:p>").next().unwrap_or(rest);
        let own = own.split("<w:r").next().unwrap_or(own);
        let id = own
            .split_once(r#"<w:pStyle w:val=""#)
            .and_then(|(_, r)| r.split_once('"'))
            .map_or("Normal", |(id, _)| id);
        out.push(id.to_owned());
    }
    out
}

/// The name `styles.xml` gives a style id.
fn written_name(styles: &str, id: &str) -> Option<String> {
    let start = styles.find(&format!(r#"w:styleId="{id}""#))?;
    let style = &styles[start..start + styles[start..].find("</w:style>")?];
    let (_, rest) = style.split_once(r#"<w:name w:val=""#)?;
    Some(rest.split_once('"')?.0.to_owned())
}

#[test]
fn paragraphs_have_their_word_style_text_and_source() {
    let text = "= Forces\n\nA body at rest.\n\n- Mind the units.\n\n#grid(column-tracks: 2)[\n| a | b |\n]\n";
    let world = world(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\nlist { export-name: \"Teacher note\"; }\n",
        text,
    );
    let notes = Name::new("notes").unwrap();
    let outline = docx_outline(&world, Some(&notes), None)
        .unwrap()
        .expect("an outline");
    let find = |t: &str| {
        outline
            .paragraphs
            .iter()
            .find(|p| p.text.contains(t))
            .unwrap_or_else(|| panic!("no paragraph {t}: {outline:#?}"))
    };
    let style = |id: &str| outline.styles.iter().find(|s| s.id == id).unwrap();

    let heading = find("Forces");
    assert_eq!(style(&heading.style).name, "Heading 1");
    assert_eq!(heading.depth, 0);
    let (path, bytes) = heading
        .source
        .clone()
        .expect("the heading's text is written");
    assert_eq!(path, "main.fol");
    assert!(text[bytes].contains("Forces"));

    let note = find("Mind the units.");
    assert_eq!(style(&note.style).name, "Teacher note");
    assert!(!style(&note.style).reused);

    let cell = outline
        .paragraphs
        .iter()
        .find(|p| p.text.trim() == "b")
        .unwrap_or_else(|| panic!("{outline:#?}"));
    assert_eq!(cell.depth, 1, "a table cell's paragraph is nested");
    let (_, bytes) = cell.source.clone().unwrap();
    assert!(text[bytes].contains('b'));
}

/// A table cell that is empty, or ends with a table, is written with an
/// empty paragraph at its end, which the outline lists too.
#[test]
fn cells_written_with_an_empty_paragraph_are_listed() {
    let text = "#grid(column-tracks: 2)[\n| a | |\n| #grid(column-tracks: 1)[| inner |] | d |\n]\n";
    let world = world("doc { font: \"Source Serif 4\"; }\n", text);
    let notes = Name::new("notes").unwrap();
    let outline = docx_outline(&world, Some(&notes), None)
        .unwrap()
        .expect("an outline");
    let (document, _) = written(&world, &notes);
    let ids: Vec<&str> = outline
        .paragraphs
        .iter()
        .map(|p| p.style.as_str())
        .collect();
    assert_eq!(ids, written_styles(&document), "{outline:#?}");
    let empty = outline
        .paragraphs
        .iter()
        .filter(|p| p.depth > 0 && p.text.is_empty())
        .count();
    assert!(empty >= 2, "{outline:#?}");
}

#[test]
fn the_outline_matches_the_written_style_mapping() {
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let variant = Name::new(variant).unwrap();
        let outline = docx_outline(&world, Some(&variant), None)
            .unwrap()
            .expect("an outline");
        let (document, styles) = written(&world, &variant);
        let ids: Vec<&str> = outline
            .paragraphs
            .iter()
            .map(|p| p.style.as_str())
            .collect();
        assert_eq!(ids, written_styles(&document), "{variant:?}");
        for style in &outline.styles {
            if let Some(name) = written_name(&styles, &style.id) {
                assert_eq!(
                    name.to_lowercase(),
                    style.name.to_lowercase(),
                    "{variant:?} {}",
                    style.id
                );
            }
        }
        assert!(
            outline.styles.iter().any(|s| s.name == "Question"),
            "{:?}",
            outline.styles
        );
        let sourced = outline
            .paragraphs
            .iter()
            .filter(|p| p.source.is_some())
            .count();
        let texted = outline
            .paragraphs
            .iter()
            .filter(|p| !p.text.trim().is_empty())
            .count();
        // Every paragraph with text says where it is written.
        assert_eq!(sourced, texted, "{variant:?}");
    }
}

/// On a Word template the outline names the template's own style ids and
/// marks the styles it reuses (SPEC §11.2, D-111-1).
#[test]
fn the_outline_follows_a_word_template() {
    let world = project("wordtemplate");
    for variant in ["worksheet", "answers"] {
        let variant = Name::new(variant).unwrap();
        let outline = docx_outline(&world, Some(&variant), None)
            .unwrap()
            .expect("an outline");
        let (document, styles) = written(&world, &variant);
        let ids: Vec<&str> = outline
            .paragraphs
            .iter()
            .map(|p| p.style.as_str())
            .collect();
        assert_eq!(ids, written_styles(&document), "{variant:?}");
        for style in &outline.styles {
            let name = written_name(&styles, &style.id)
                .unwrap_or_else(|| panic!("{variant:?}: {} is not written", style.id));
            if !style.reused {
                assert_eq!(name.to_lowercase(), style.name.to_lowercase());
            }
            // A style's base is named by its id in the file.
            if let Some(base) = &style.based_on {
                assert!(
                    written_name(&styles, base).is_some(),
                    "{variant:?}: {} is based on {base}, which is not written",
                    style.id
                );
            }
        }
        let heading = outline
            .styles
            .iter()
            .find(|s| s.name == "Heading 1")
            .unwrap_or_else(|| panic!("{:?}", outline.styles));
        if variant.as_str() == "worksheet" {
            assert_eq!(heading.id, "Kop1", "the template's own id");
            assert!(heading.reused);
        } else {
            assert_eq!(heading.id, "Heading1");
            assert!(!heading.reused);
        }
    }
}

/// The empty paragraph that balances a set of columns before another
/// master's page is one the outline lists too, after a table as well.
#[test]
fn the_paragraph_after_a_set_of_columns_is_listed() {
    for last in ["Two.", "#grid(column-tracks: 2)[\n| a | b |\n]"] {
        let text = format!(
            "#element notes() {{\n  kind: block\n  body: blocks\n}}\n\n\
             #notes(class: \"two\")[\nOne.\n\n{last}\n]\n\n#notes(class: \"wide\")[Wide.]\n"
        );
        let mut world = World::new(
            "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
             compiler = \"0.0.0\"\nstyles = [\"styles/main.fsty\"]\n\n\
             [variants.notes]\ntargets = [\"docx\"]\n",
        )
        .unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        let styles = "doc { font: \"Source Serif 4\"; }\n.two { columns: 2; }\n\
                      .wide { break-before: page(wide); }\npage.wide { page-size: A5; }\n";
        world.set_source("styles/main.fsty", styles).unwrap();
        world.set_source("main.fol", &text).unwrap();
        let notes = Name::new("notes").unwrap();
        let outline = docx_outline(&world, Some(&notes), None)
            .unwrap()
            .expect("an outline");
        let (document, _) = written(&world, &notes);
        assert!(document.contains("w:line=\"20\""), "{document}");
        let ids: Vec<&str> = (outline.paragraphs.iter())
            .map(|p| p.style.as_str())
            .collect();
        assert_eq!(ids, written_styles(&document), "{last}");
    }
}
