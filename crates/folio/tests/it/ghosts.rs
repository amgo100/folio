//! What a variant hides, faded in on its pages for an editor (SPEC §12.4,
//! D-153-1): kept where it stands, painted faded, counted nowhere, and
//! never in the variant's own build.

use folio::ghosts::{GHOST_OPACITY, ghost_pages};
use folio::{Fragment, FragmentItem, Name, Target, World};

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

/// Each glyph run's text on the pages with its fill's opacity, and each
/// shape as `-` with its paint's, in painting order.
fn runs(pages: &[&Fragment]) -> Vec<(String, u8)> {
    fn walk(fragment: &Fragment, out: &mut Vec<(String, u8)>) {
        for (_, item) in fragment.items.iter() {
            match item {
                FragmentItem::Group(inner) => walk(inner, out),
                FragmentItem::Text(run) => {
                    let text: String = run
                        .glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect();
                    let folio_component::Paint::Solid(color) = run.fill;
                    out.push((text, color.a));
                }
                FragmentItem::Shape { shape, .. } => {
                    let paint = shape
                        .fill
                        .as_ref()
                        .or(shape.stroke.as_ref().map(|stroke| &stroke.paint));
                    let Some(folio_component::Paint::Solid(color)) = paint else {
                        continue;
                    };
                    out.push(("-".into(), color.a));
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for page in pages {
        walk(page, &mut out);
    }
    out
}

const STYLE: &str = "heading { numbering: \"1.\"; }\nheading.extra { display: none; }\n\
                     @variant exam { figure.note { display: hidden; } }\n\
                     figure.draft { display: none; }\n\
                     figure.key { display: none; }\n\
                     @variant markscheme { figure.key { display: placeholder(\"[key]\"); } }\n\
                     @variant markscheme { heading.extra { display: block; } }\n";

const TEXT: &str = "= First\n\n#heading(class: \"extra\")[Extra]\n\n= Last\n\n\
                    The range is #in-variant(\"markscheme\")[seven $1/2$] here.\n\n\
                    #figure(class: \"note\")[Hidden note]\n\n\
                    #figure(class: \"draft\")[Draft]\n\n\
                    #figure(class: \"key\")[Secret key]\n";

#[test]
fn what_a_variant_hides_is_faded_in_and_counted_nowhere() {
    let world = world(STYLE, TEXT);
    let exam = name("exam");
    let ghosts = ghost_pages(&world, Target::Pdf, Some(&exam), None)
        .unwrap()
        .unwrap();
    let fragments: Vec<&Fragment> = ghosts.pages.pages.iter().map(|p| &p.fragment).collect();
    let runs = runs(&fragments);
    let faded = u8::try_from((255 * GHOST_OPACITY + 50) / 100).unwrap();
    // The heading the exam leaves out is there, faded, without a number:
    // the heading after it keeps the exam's. An inline element fades
    // alone, its run split around it, with the formula in it and its
    // fraction's rule, and what `display: hidden` keeps
    // the space of is drawn in it. The draft no variant shows, and the
    // key the mark scheme shows only a placeholder of, stay out.
    let expected: Vec<(String, u8)> = [
        ("1.\u{a0}First", 255),
        ("Extra", faded),
        ("2.\u{a0}Last", 255),
        ("The range is ", 255),
        ("seven ", faded),
        ("1", faded),
        ("2", faded),
        ("-", faded),
        (" here.", 255),
        ("Hidden note", faded),
    ]
    .into_iter()
    .map(|(t, a)| (t.to_string(), a))
    .collect();
    assert_eq!(runs, expected);
    assert_eq!(ghosts.ghosts.len(), 3);
    // The exam's own pages leave all of it out.
    let pages = folio::pages(&world, Target::Pdf, Some(&exam))
        .unwrap()
        .unwrap();
    let fragments: Vec<&Fragment> = pages.pages.iter().map(|p| &p.fragment).collect();
    let own = self::runs(&fragments);
    assert!(
        own.iter().all(|(t, a)| !t.contains("Extra")
            && !t.contains("seven")
            && !t.contains("Hidden")
            && *a == 255),
        "{own:?}"
    );
}

/// A variant that hides only what no variant shows has nothing to fade:
/// what every variant leaves out, such as a draft, stays out.
#[test]
fn a_variant_that_hides_nothing_fades_nothing() {
    let world = world(STYLE, TEXT);
    let markscheme = name("markscheme");
    let ghosts = ghost_pages(&world, Target::Pdf, Some(&markscheme), None)
        .unwrap()
        .unwrap();
    assert!(ghosts.ghosts.is_empty());
    let fragments: Vec<&Fragment> = ghosts.pages.pages.iter().map(|p| &p.fragment).collect();
    let runs = runs(&fragments);
    assert!(runs.iter().all(|(_, a)| *a == 255), "{runs:?}");
    assert!(runs.iter().all(|(t, _)| !t.contains("Draft")), "{runs:?}");
}
