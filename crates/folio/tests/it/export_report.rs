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
