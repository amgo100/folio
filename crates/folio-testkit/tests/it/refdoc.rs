//! The generated documents (SPEC §14.1): they compile without errors, have
//! their make-up, and fill the pages they are meant to; and the generated
//! exam paper compiles as a paper and its mark scheme without a diagnostic.

use folio::{BuildMode, Name, Target, World, span_map};
use folio_testkit::refdoc::{self, Edit, Spec};

/// Compiles a generated document and returns its number of pages, and the
/// pages that show the first and the last data row of its first long
/// table, if it has one.
fn pages(spec: &Spec) -> (usize, Option<(usize, usize)>) {
    let project = refdoc::generate(spec);
    let world = project.world(BuildMode::Ci);
    assert_eq!(world.builds(), [(None, Target::Pdf)]);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let laid = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let long = long_table(&project.sources["main.fol"]).map(|[first, last]| {
        let fragments: Vec<_> = laid.pages.iter().map(|p| &p.fragment).collect();
        let index = span_map::Index::new(&world, &fragments);
        let page = |row: std::ops::Range<usize>| {
            index
                .find("main.fol", row)
                .iter()
                .find(|f| f.glyphs)
                .expect("the row is shown")
                .page
        };
        (page(first), page(last))
    });
    (laid.pages.len(), long)
}

/// The byte ranges of the first and the last data row of the first long
/// table of a generated document's markup.
fn long_table(text: &str) -> Option<[std::ops::Range<usize>; 2]> {
    let last = format!("\n  | {} | ", refdoc::LONG_TABLE_ROWS);
    let end = text.find(&last)? + 1;
    let grid = text[..end].rfind("#grid(")?;
    let first = grid + text[grid..].find("\n  | 1 | ")? + 1;
    let line = |start: usize| start..start + text[start..].find('\n').unwrap_or(0);
    Some([line(first), line(end)])
}

#[test]
fn make_up() {
    let spec = Spec::M0_EXIT;
    assert_eq!(
        spec,
        Spec {
            pages: 10,
            figures: 3,
            equations: 40,
            tables: 2,
            footnotes: 6
        }
    );
    let project = refdoc::generate(&spec);
    assert_eq!(
        project,
        refdoc::generate(&spec),
        "generation is deterministic"
    );
    let main = &project.sources["main.fol"];
    let figures = main.matches("\n#figure[").count() + main.matches("\n#figure(class: ").count();
    assert_eq!(figures, spec.figures);
    // Some figures float to the top or foot of a page (SPEC §7.5).
    assert!(
        main.contains("#figure(class: \"top\")["),
        "a figure at the top"
    );
    assert!(
        main.contains("#figure(class: \"bottom\")["),
        "a figure at the foot"
    );
    assert_eq!(main.matches("#footnote[").count(), spec.footnotes);
    assert_eq!(main.matches("\n$ ").count(), spec.equations);
    assert_eq!(main.matches("\n#grid(").count(), spec.tables);
    assert!(long_table(main).is_some(), "a table longer than a page");
    assert_eq!(refdoc::generate(&Spec::REFERENCE).name, "reference");
}

#[test]
fn fills_its_pages() {
    // Within a tenth either way, so that small changes to layout do not
    // need the generator re-tuned. The reference document is checked by
    // `folio-wall`, which builds it optimised.
    for target in [2, 10] {
        let (got, long) = pages(&Spec::pages(target));
        let slack = target.div_ceil(10);
        assert!(
            got.abs_diff(target) <= slack,
            "a document meant for {target} pages has {got}: re-tune refdoc::CHARS_PER_PAGE"
        );
        // A long table breaks across pages.
        if let Some((first, last)) = long {
            assert!(first < last, "the long table is on page {first} alone");
        }
    }
}

#[test]
fn variants() {
    let spec = Spec::pages(2);
    let project = refdoc::generate_variants(&spec);
    assert_eq!(project.name, "refdoc-2-variants");
    // Without the answers, the document is `generate`'s.
    let plain = refdoc::generate(&spec);
    let main = &project.sources["main.fol"];
    let without: String = main
        .split_inclusive("\n\n")
        .filter(|chunk| !chunk.starts_with("#if variant"))
        .collect();
    assert_eq!(without, plain.sources["main.fol"]);
    assert_eq!(
        project.sources["main.fol"]
            .matches("#if variant != \"exam\"")
            .count(),
        spec.pages
    );
    let world = project.world(BuildMode::Ci);
    let builds = world.builds();
    let names: Vec<_> = builds
        .iter()
        .map(|(v, t)| (v.as_ref().map(|v| v.to_string()), *t))
        .collect();
    let expected: Vec<_> = refdoc::VARIANTS
        .iter()
        .map(|v| (Some(v.to_string()), Target::Pdf))
        .collect();
    assert_eq!(names, expected);
    let mut lengths = Vec::new();
    for output in folio::compile_builds(&world, builds) {
        let compiled = output.result.unwrap();
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.is_error())
            .map(|d| d.message.to_string())
            .collect();
        assert!(errors.is_empty(), "{:?}: {errors:?}", output.variant);
        let text = folio::text(&world, Target::Pdf, output.variant.as_ref())
            .unwrap()
            .unwrap();
        lengths.push(text.paragraphs.len());
    }
    // The exam hides the answers that the other two show.
    assert_eq!(lengths[0] + spec.pages, lengths[1]);
    assert_eq!(lengths[1], lengths[2]);
}

#[test]
fn edits() {
    let project = refdoc::generate(&Spec::M0_EXIT);
    let word = Edit::word(&project);
    assert_eq!(&project.sources[&word.path][word.range.clone()], "The");
    let style = Edit::style(&project);
    assert_eq!(&project.sources[&style.path][style.range.clone()], "11pt");
    let mut world = project.world(BuildMode::Ci);
    for edit in [word, style] {
        world
            .edit_source(&edit.path, edit.range, edit.with)
            .unwrap();
        let pages = folio::pages(&world, Target::Pdf, None).unwrap();
        assert!(pages.is_some_and(|p| !p.pages.is_empty()));
    }
}

/// Compiles every build of a world and returns the diagnostics of each.
fn diagnostics(world: &World) -> Vec<(Option<Name>, Vec<String>)> {
    folio::compile_builds(world, world.builds())
        .into_iter()
        .map(|output| {
            let compiled = output.result.unwrap();
            assert!(compiled.output.is_some(), "{:?} is written", output.variant);
            let messages = compiled
                .diagnostics
                .iter()
                .map(|d| format!("{:?}: {}", d.severity, d.message))
                .collect();
            (output.variant, messages)
        })
        .collect()
}

#[test]
fn paper() {
    let project = refdoc::generate_paper(4);
    assert_eq!(project.name, "paper-4");
    assert_eq!(
        project,
        refdoc::generate_paper(4),
        "generation is deterministic"
    );
    let main = &project.sources["main.fol"];
    assert_eq!(main.matches("\n#question").count(), 4);
    for feature in [
        "#grid(",
        "#answer(lines:",
        "#answer[",
        "#info(",
        "class: \"examiner\"",
        "\n  $ ",
    ] {
        assert!(main.contains(feature), "the paper has {feature}");
    }
    // A CI build, which runs the leak check (SPEC §6.4) in every compile.
    let world = project.world(BuildMode::Ci);
    let names: Vec<_> = world
        .builds()
        .into_iter()
        .map(|(v, t)| (v.map(|v| v.to_string()), t))
        .collect();
    let expected: Vec<_> = refdoc::PAPER_VARIANTS
        .iter()
        .map(|v| (Some(v.to_string()), Target::Pdf))
        .collect();
    assert_eq!(names, expected);
    for (variant, messages) in diagnostics(&world) {
        assert!(messages.is_empty(), "{variant:?}: {messages:?}");
    }
    // The paper shows answer space where the mark scheme shows answers.
    let exam = Name::new("exam").unwrap();
    let markscheme = Name::new("markscheme").unwrap();
    let text = |variant: &Name| {
        folio::text(&world, Target::Pdf, Some(variant))
            .unwrap()
            .unwrap()
            .paragraphs
            .len()
    };
    assert!(text(&exam) < text(&markscheme));
}

/// The paper the benchmarks compile, which reaches later sections and
/// references than [`paper`]'s, compiles without a diagnostic.
#[test]
fn benchmarked_paper() {
    let world = refdoc::generate_paper(refdoc::PAPER_QUESTIONS).world(BuildMode::Ci);
    for (variant, messages) in diagnostics(&world) {
        assert!(messages.is_empty(), "{variant:?}: {messages:?}");
    }
}
