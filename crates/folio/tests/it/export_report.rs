//! The export report of DOCX and PPTX builds (SPEC §2.5, §11.2, #1002):
//! what a file could not say as Office says it, read from the same write
//! as the build's output, with where in the source each property was
//! first met.

use folio::{
    BuildKey, DirectReason, ExportReport, Name, ReportItem, ReportStyleKind, StyleOrigin, Target,
    World,
};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n";

const TEXT: &str = "#doc(title: [Forces])\n\n= Newton's laws\n\nOne.\n\n\
                    #figure(override: (break-before: \"page\"))[Two.]\n\nThree.\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n",
        )
        .unwrap();
    world.set_source("main.fol", TEXT).unwrap();
    world
}

fn key(target: Target) -> BuildKey {
    BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target,
    }
}

fn reports(world: &World) -> Vec<ExportReport> {
    folio::export_report(world, [Target::Pdf, Target::Docx, Target::Pptx].map(key)).unwrap()
}

/// Each item of a report, with the source text at its span, if any.
fn items(world: &World, report: &ExportReport) -> Vec<(ReportItem, Option<String>)> {
    report
        .items
        .iter()
        .map(|item| {
            let at = item.span.and_then(|span| {
                let location = folio::diag::locate(world, span.into())?;
                Some(TEXT[location.bytes].to_owned())
            });
            (item.item.clone(), at)
        })
        .collect()
}

#[test]
fn a_docx_build_reports_its_styles_overrides_and_fonts() {
    let world = world();
    let reports = reports(&world);
    // PDF has no export report.
    let targets: Vec<Target> = reports.iter().map(|r| r.build.target).collect();
    assert_eq!(targets, [Target::Docx, Target::Pptx]);
    let docx = items(&world, &reports[0]);

    // The content override, at the content it styles.
    let direct: Vec<_> = docx
        .iter()
        .filter_map(|(item, at)| match item {
            ReportItem::Direct {
                property,
                reason,
                count,
                ..
            } => Some((property.as_str(), *reason, *count, at.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(direct.len(), 1, "{docx:?}");
    let (property, reason, count, at) = direct[0];
    assert_eq!(
        (property, reason, count),
        ("break-before", DirectReason::ContentOverride, 1)
    );
    assert!(at.is_some_and(|at| at.contains("Two.")), "{at:?}");

    // The mapping report: every style is Folio's without a template.
    let styles: Vec<(&str, ReportStyleKind, StyleOrigin)> = docx
        .iter()
        .filter_map(|(item, at)| match item {
            ReportItem::Style {
                name, kind, origin, ..
            } => {
                assert!(at.is_none());
                Some((name.as_str(), *kind, *origin))
            }
            _ => None,
        })
        .collect();
    assert!(
        styles.contains(&("heading 1", ReportStyleKind::Paragraph, StyleOrigin::Folio)),
        "{styles:?}"
    );
    assert!(
        styles
            .iter()
            .all(|(.., origin)| *origin == StyleOrigin::Folio)
    );

    // The fonts recipients need (D-113-1: none is embedded yet).
    assert!(docx.iter().any(|(item, _)| matches!(
        item,
        ReportItem::Font { family, embedded: false } if family == "Source Serif 4"
    )));
}

#[test]
fn a_pptx_build_reports_its_fonts() {
    let world = world();
    let reports = reports(&world);
    let pptx = &reports[1];
    assert_eq!(pptx.build, key(Target::Pptx));
    assert!(pptx.items.iter().any(|item| matches!(
        &item.item,
        ReportItem::Font { family, embedded: false } if family == "Source Serif 4"
    )));
}

/// The report comes from the build's own write: compiling first and
/// reading the report after gives the same as reading it alone, and the
/// check's diagnostics are not repeated.
#[test]
fn the_report_follows_the_build() {
    let alone = reports(&world());
    let world = world();
    let notes = Name::new("notes").unwrap();
    let checked = folio::check(&world, Target::Docx, Some(&notes)).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(reports(&world), alone);
}

/// On a Word template, a style the template has is reported as reused
/// (the mapping report, SPEC §11.2, D-111-1).
#[test]
fn a_docx_template_s_styles_are_reported_as_reused() {
    let mut world = world();
    world
        .set_source(
            "styles/main.fsty",
            "doc { docx-template: \"../templates/school.dotx\"; }\n",
        )
        .unwrap();
    let template = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/corpus/wordtemplate/assets/school.dotx"
    ))
    .unwrap();
    world.set_file("templates/school.dotx", template).unwrap();
    let reports = reports(&world);
    let docx = reports
        .iter()
        .find(|r| r.build.target == Target::Docx)
        .unwrap();
    let reused: Vec<&str> = docx
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Style {
                name,
                origin: StyleOrigin::Template,
                ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert!(reused.contains(&"heading 1"), "{:?}", docx.items);
}

/// The animation coverage of a build of the acceptance lesson (SPEC §15),
/// slide by slide, with its sum.
fn lesson_coverage(variant: &str) -> (Vec<folio::Coverage>, folio::CoverageSummary) {
    lesson_coverage_with(variant, "")
}

/// [`lesson_coverage`], with `rules` added to the deck's stylesheet.
fn lesson_coverage_with(
    variant: &str,
    rules: &str,
) -> (Vec<folio::Coverage>, folio::CoverageSummary) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson");
    let mut loader = folio::loader::Loader::new(&dir).unwrap();
    let mut w = loader.world(World::builder()).unwrap();
    w.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut w, &mut warnings).unwrap();
    if !rules.is_empty() {
        let deck = std::fs::read_to_string(dir.join("styles/deck.fsty")).unwrap();
        w.set_source("styles/deck.fsty", &format!("{deck}\n{rules}\n"))
            .unwrap();
    }
    let key = BuildKey {
        variant: Some(Name::new(variant).unwrap()),
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(&w, [key]).unwrap();
    let report = &reports[0];
    let coverage = report
        .items
        .iter()
        .filter_map(|i| match &i.item {
            ReportItem::Animation(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    (coverage, report.coverage_summary().unwrap())
}

/// The effects of a deck's slides by class and preset, in sum.
fn effects(coverage: &[folio::Coverage]) -> Vec<(String, String, u32)> {
    let mut out: Vec<(String, String, u32)> = Vec::new();
    for effect in coverage.iter().flat_map(|c| &c.effects) {
        match out
            .iter_mut()
            .find(|(c, p, _)| *c == effect.class && *p == effect.preset)
        {
            Some(found) => found.2 += effect.count,
            None => out.push((effect.class.clone(), effect.preset.clone(), effect.count)),
        }
    }
    out.sort();
    out
}

/// The animation coverage of the acceptance lesson's PowerPoint deck
/// (#127) agrees with what PowerPoint read from it on Windows (the
/// comments of #127, 14 Dec 2026): 24 slides from 20, and 44 effects on
/// 14 slides beside the motion path of the projectile, which PowerPoint's
/// count of 51 effects on 15 slides takes as its seven segments.
#[test]
fn the_lesson_s_deck_reports_its_animation_coverage() {
    let (coverage, sum) = lesson_coverage("slides");
    assert_eq!(coverage.len(), 20);
    assert_eq!((sum.slides, sum.powerpoint_slides, sum.steps), (20, 24, 49));
    assert_eq!((sum.effects, sum.slides_with_effects), (44, 14));
    assert_eq!((sum.swaps, sum.motions, sum.flipbooks), (4, 1, 0));
    assert_eq!((sum.splits, sum.samples, sum.transitions), (2, 2, 20));
    let s = |class: &str, preset: &str, n: u32| (class.to_owned(), preset.to_owned(), n);
    assert_eq!(
        effects(&coverage),
        [
            s("emphasis", "Bold Reveal", 1),
            s("emphasis", "Change Font Color", 1),
            s("emphasis", "Grow/Shrink", 1),
            s("emphasis", "Pulse", 1),
            s("entrance", "Appear", 15),
            s("entrance", "Fade", 9),
            s("entrance", "Fly In", 3),
            s("entrance", "Wipe", 2),
            s("entrance", "Zoom", 6),
            s("exit", "Fade", 5),
        ]
    );

    // The slide whose steps move the body splits at each.
    let resolving = &coverage[5];
    assert_eq!(
        resolving.title.as_deref(),
        Some("Resolving the launch velocity")
    );
    assert_eq!(resolving.slides, 3);
    let splits: Vec<_> = resolving
        .splits
        .iter()
        .map(|s| (s.step, s.reason, s.object.as_deref()))
        .collect();
    assert_eq!(
        splits,
        [
            (2, folio::SplitReason::Moved, Some("the body")),
            (3, folio::SplitReason::Moved, Some("the body")),
        ]
    );
    // The projectile moves along a motion path; the plot that grows
    // beside it keeps its final state.
    let parabola = &coverage[10];
    assert_eq!(parabola.motions, 1);
    let still: Vec<_> = parabola
        .still
        .iter()
        .map(|s| (s.element.as_str(), s.reason))
        .collect();
    assert_eq!(still, [("animate", folio::StillReason::FinalState)]);
    // The explorer's live region has two sample slides; it and its sliders
    // show a static rendering.
    let explore = &coverage[13];
    assert_eq!((explore.slides, explore.samples), (3, 2));
    // PowerPoint numbers it after the two slides the splits before it add.
    assert_eq!((explore.slide, explore.powerpoint_slide), (14, 16));
    let still: Vec<_> = explore
        .still
        .iter()
        .map(|s| (s.element.as_str(), s.reason))
        .collect();
    assert_eq!(
        still,
        [
            ("slider", folio::StillReason::Fallback),
            ("slider", folio::StillReason::Fallback),
            ("live", folio::StillReason::Live),
        ]
    );
    // A countdown is its static fallback.
    assert!(
        coverage[1]
            .still
            .iter()
            .any(|s| s.element == "countdown" && s.reason == folio::StillReason::Fallback)
    );
    assert_eq!(coverage[0].transition.as_deref(), Some("Zoom"));
}

/// In the lesson's deck of editable shapes, the drawings and plots are
/// groups of DrawingML shapes, which PowerPoint animates whole as it does
/// pictures (#1402): the deck plays as the deck of pictures does, its
/// groups' changes swapped, not split, and only the steps that move the
/// body split.
#[test]
fn the_lesson_s_native_deck_animates_its_groups_whole() {
    let (coverage, sum) = lesson_coverage("native");
    assert_eq!((sum.slides, sum.powerpoint_slides), (20, 24));
    assert_eq!((sum.effects, sum.slides_with_effects), (44, 14));
    assert_eq!((sum.swaps, sum.splits, sum.motions), (4, 2, 0));
    assert!(coverage[4].splits.is_empty(), "{:?}", coverage[4]);
    let resolving = &coverage[5];
    assert_eq!(
        resolving.title.as_deref(),
        Some("Resolving the launch velocity")
    );
    let splits: Vec<_> = resolving
        .splits
        .iter()
        .map(|s| (s.step, s.reason, s.object.as_deref()))
        .collect();
    assert_eq!(
        splits,
        [
            (2, folio::SplitReason::Moved, Some("the body")),
            (3, folio::SplitReason::Moved, Some("the body")),
        ]
    );
}

/// With sampled frames, the projectile of the lesson's deck of editable
/// shapes plays as a slide per frame that PowerPoint moves on from by
/// itself (SPEC §10.3), while the plot that grows beside it, which has no
/// frames, still keeps its final state.
#[test]
fn the_lesson_s_frames_are_frame_slides_in_its_native_deck() {
    let (coverage, sum) = lesson_coverage_with("native", "animate.flight { animation-frames: 6; }");
    let parabola = &coverage[10];
    assert_eq!(parabola.title.as_deref(), Some("The path is a parabola"));
    assert!(parabola.frame_slides > 0, "{parabola:?}");
    assert_eq!(sum.frame_slides, parabola.frame_slides);
    assert_eq!(parabola.slides, parabola.frame_slides + 1);
    let still: Vec<_> = parabola
        .still
        .iter()
        .map(|s| (s.element.as_str(), s.reason))
        .collect();
    assert_eq!(still, [("animate", folio::StillReason::FinalState)]);
}
