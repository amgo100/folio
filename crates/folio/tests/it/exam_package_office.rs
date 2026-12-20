//! The exam package's Word and PowerPoint mappings (#1588, D-1562-6): its
//! Office outputs are the native exam's, byte for byte, with the same
//! diagnostics.

use folio::{Target, World};

use crate::exam_package::{FURNISHED, LINTED, full, world};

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

/// Every Office build of `main` alike with the native exam and the
/// package, in both languages: outputs and diagnostics.
fn same_in_office(main: &str, style: &str) {
    for lang in ["en", "pl"] {
        let native = full(&world(false, lang, main, style));
        let package = full(&world(true, lang, main, style));
        assert_eq!(native.len(), package.len());
        let mut office = 0;
        for (n, p) in native.iter().zip(&package) {
            if !(n.0.ends_with("Docx") || n.0.ends_with("Pptx")) {
                continue;
            }
            office += 1;
            assert_eq!(n.2, p.2, "{lang}: diagnostics of {}", n.0);
            assert!(n.1.is_some(), "{lang}: {} has no output", n.0);
            assert!(n.1 == p.1, "{lang}: the output of {} differs", n.0);
        }
        assert_eq!(office, 4, "{lang}: two variants, Word and PowerPoint");
    }
}

#[test]
fn the_package_s_office_outputs_are_the_native_exam_s() {
    same_in_office(DECK, "");
    same_in_office(LINTED, FURNISHED);
}

/// The mark scheme's deck has a slide per question, its answers on steps
/// and its notes for the marker as speaker notes, from the package too.
#[test]
fn the_package_s_mark_scheme_is_a_deck_of_questions() {
    let world = world(true, "en", DECK, "");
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
    let _: &World = &world;
}
