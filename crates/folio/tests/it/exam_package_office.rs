//! The exam package's Word and PowerPoint mappings (#1588, D-1562-6): its
//! Office outputs' text and diagnostics are the golden ones.

use folio::Target;

use crate::exam_package::{golden, rendered, world};

/// A paper with every element of the exam on a slide: questions with
/// parts, answers with mark codes, notes for the marker and the total.
const DECK: &str = "\
= Forces

Total: #exam.total-marks() marks.

#question(marks: 3)[
  A ball is dropped from rest.
  #part(marks: 1)[State its acceleration. #answer(lines: 1)[#mark(\"B1\") $9.8 m/s^2$]]
  #part(marks: 2)[
    Find its speed after 2 s.
    #answer(lines: 2)[#mark(\"M1\") $v = g t$ #mark(\"A1\") 19.6 m/s]
    #markscheme-note[Accept 20 m/s.]
  ]
]

#question(marks: 1)[
  Name the unit of force. #answer(lines: 1)[newton]
  #markscheme-note[Do not accept N alone.]
]
";

/// Every build of the deck, in both languages, is the golden one; its
/// Word and PowerPoint builds each wrote a file.
#[test]
fn the_package_s_office_outputs_are_the_golden_ones() {
    for lang in ["en", "pl"] {
        let text = rendered(&world(lang, DECK, ""));
        for key in ["Docx", "Pptx"] {
            let builds = text.matches(&format!("{key}\n")).count();
            assert_eq!(builds, 2, "{lang}: two variants of {key}\n{text}");
        }
        golden(&format!("office-{lang}.txt"), &text);
    }
}

/// The mark scheme's deck has a slide per question, its answers on steps
/// and its notes for the marker as speaker notes.
#[test]
fn the_package_s_mark_scheme_is_a_deck_of_questions() {
    let world = world("en", DECK, "");
    let markscheme = folio::Name::new("markscheme").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&markscheme)).unwrap();
    let text = folio_ooxml::extract::extract_text(compiled.output.as_ref().unwrap())
        .unwrap()
        .pages
        .join("\n");
    for expected in [
        "Question 1",
        "State its acceleration.",
        "19.6 m/s",
        "Accept 20 m/s.",
        "Name the unit of force.",
        "Do not accept N alone.",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
}
