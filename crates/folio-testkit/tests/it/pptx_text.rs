//! No text of a deck's blocks goes missing from its slides (#1772): the
//! words of their paragraphs in every PowerPoint build of the corpus are in
//! the written file. Footnotes, which PowerPoint does not get, and what is in
//! no block, such as the labels of a drawing that a picture shows, are not
//! asked for. Both Office modes are checked (SPEC §11.5).

use std::collections::HashSet;

use folio::{BuildMode, OfficeMode, Target, TextBlock, TextFlow};
use folio_testkit::corpus;

/// The words of a text, without the objects set in it.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

/// The paragraphs a block holds, by their index.
fn paragraphs(block: &TextBlock, out: &mut Vec<usize>) {
    for child in &block.children {
        match child {
            TextFlow::Paragraph(index) => out.push(*index),
            TextFlow::Block(child) => paragraphs(child, out),
        }
    }
}

#[test]
fn every_word_of_a_deck_is_in_its_file() {
    let mut missing = Vec::new();
    let mut checked = 0;
    let modes = [OfficeMode::MatchPdf, OfficeMode::Editable];
    for (project, mode) in corpus::projects()
        .into_iter()
        .flat_map(|project| modes.map(|mode| (project.clone(), mode)))
    {
        // An easy-to-edit deck holds a dynamic element as one picture, its
        // words with it.
        if project.name == "timers" && mode == OfficeMode::Editable {
            continue;
        }
        let mut world = project.world(BuildMode::Ci);
        world.set_office_mode(mode);
        let builds = world.builds();
        for (variant, _) in builds.iter().filter(|(_, target)| *target == Target::Pptx) {
            let variant = variant.as_ref();
            let compiled = folio::compile(&world, Target::Pptx, variant).unwrap();
            let bytes = compiled.output.expect("a deck");
            let file = folio_ooxml::extract::extract_text(&bytes).expect("a package");
            let written: HashSet<String> = file
                .pages
                .iter()
                .chain(&file.strings)
                .flat_map(|text| words(text))
                .collect();
            let text = folio::text(&world, Target::Pptx, variant).unwrap();
            let text = text.expect("a styled document");
            let mut held = Vec::new();
            paragraphs(&text.root, &mut held);
            for index in held {
                let text = &text.paragraphs[index].shaped.paragraph.text;
                // PowerPoint numbers the items of a list itself.
                let text =
                    text.split_once(".\u{a0}")
                        .map_or(&**text, |(number, rest)| {
                            match number.bytes().all(|b| b.is_ascii_digit()) {
                                true => rest,
                                false => text,
                            }
                        });
                let lost: Vec<String> = words(text).filter(|w| !written.contains(w)).collect();
                checked += 1;
                if !lost.is_empty() {
                    missing.push(format!(
                        "{} ({}): {lost:?} of {text:?}",
                        project.build_name(variant),
                        mode.as_str()
                    ));
                }
            }
        }
    }
    assert!(checked > 0, "the corpus has decks");
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}
