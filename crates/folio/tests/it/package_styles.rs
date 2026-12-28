//! The stylesheets of packages (SPEC §3.4, §11.3): errors shown in their
//! files (D-2048-1), a default stylesheet of several files and optional ones
//! a project lists (D-2046-1), and page masters, slide masters and layouts
//! that a package defines (D-2047-1).

use folio::style_edit::{self, MasterTarget, StyleEditError};
use folio::{Target, World};
use folio_component::{Color, Value};

use folio::style::NodeName;

const PACKAGE: &str = "\
[package]
name = \"@school/theme\"
version = \"1.0.0\"
folio-component = \"1\"
edition = \"2027\"
style = [\"styles/base.fsty\", \"styles/deck.fsty\"]
optional-styles = [\"styles/access.fsty\"]
";

const LIB: &str = "#element callout() {\n  kind: block\n}\n";

const BASE: &str = "$ink: #102030;\ncallout { color: $ink; background: #111111; }\n";

const DECK: &str = "\
callout { background: #222222; }
strong { color: $ink; }
page { page-size: 300pt 200pt; }
slide-master \"Theme\" { slide-size: 400pt 300pt; background: $ink; }
slide-layout \"Plain\" { title: area(5%, 5%, 90%, 10%); body: area(5%, 20%, 90%, 70%); }
slide-layout \"Low\" { title: area(5%, 45%, 90%, 10%); body: area(5%, 60%, 90%, 30%); }
";

const ACCESS: &str = "$ink: #000000;\ncallout { background: #ffffff; }\n";

const MAIN: &str = "#callout[Text] *bold*\n";

/// A project in variants `plain` and `access`, the second with `overlay`
/// for its `styles`; `files` replace or add to its files.
fn world(styles: &str, overlay: &str, files: &[(&str, &str)]) -> World {
    world_with("", styles, overlay, files)
}

/// [`world`] with more lines under `[components]`.
fn world_with(components: &str, styles: &str, overlay: &str, files: &[(&str, &str)]) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [{styles}]\n\n\
         [variants.plain]\ntargets = [\"pdf\"]\n\n\
         [variants.access]\ntargets = [\"pdf\"]\nstyles = [{overlay}]\n\n\
         [components]\n\"@school/theme\" = {{ path = \"theme\" }}\n{components}"
    );
    let mut all = vec![
        ("theme/folio-package.toml", PACKAGE),
        ("theme/lib.fol", LIB),
        ("theme/styles/base.fsty", BASE),
        ("theme/styles/deck.fsty", DECK),
        ("theme/styles/access.fsty", ACCESS),
        ("main.fol", MAIN),
        ("main.fsty", ""),
    ];
    for (path, text) in files {
        all.retain(|(p, _)| p != path);
        all.push((path, text));
    }
    let mut world = World::new(&manifest).unwrap();
    for (path, text) in all {
        if path.ends_with(".toml") {
            world.set_file(path, text.as_bytes().to_vec()).unwrap();
        } else {
            world.set_source(path, text).unwrap();
        }
    }
    world
}

/// The problems of a variant's build but the lock's: file, line and column,
/// then the message and hints.
fn problems(world: &World, variant: &str) -> Vec<String> {
    let name = folio::Name::new(variant).unwrap();
    let checked = folio::check(world, Target::Pdf, Some(&name)).unwrap();
    let snapshot = world.snapshot();
    checked
        .diagnostics
        .iter()
        .filter(|d| d.code.as_ref().is_none_or(|c| c != "package-pin"))
        .map(|d| {
            let mut text = match folio::diag::resolve(&snapshot, d).location {
                Some(l) => format!("{}:{}:{}: ", l.path, l.start.line, l.start.column),
                None => String::new(),
            };
            text.push_str(&d.message);
            for hint in &d.hints {
                text.push_str(" | ");
                text.push_str(hint);
            }
            text
        })
        .collect()
}

/// The value of a property of the first element of a name in a variant.
fn value(world: &World, variant: &str, element: &str, property: &str) -> Value {
    let name = folio::Name::new(variant).unwrap();
    let styled = folio::styles(world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let nodes = styled.nodes();
    let node = nodes
        .iter()
        .find(|n| matches!(&n.name, NodeName::Element(q) if q.name.as_str() == element))
        .unwrap_or_else(|| panic!("no `{element}`"));
    styled.value(node, property).cloned().unwrap()
}

fn colour(world: &World, variant: &str, element: &str, property: &str) -> Color {
    match value(world, variant, element, property) {
        Value::Color(c) => c,
        other => panic!("{other:?}"),
    }
}

fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color::rgb(r, g, b)
}

/// #2048: an error is shown in the package's file, and a syntax error
/// leaves out the declaration it is in, not the sheet.
#[test]
fn an_error_is_shown_in_the_packages_file() {
    let base = "$ink: #102030;\nstrong { unit-frm: 3; }\nemph { color: ; }\n\
                callout { color: $ink; background: #111111; }\n";
    let world = world("", "", &[("theme/styles/base.fsty", base)]);
    assert_eq!(
        problems(&world, "plain"),
        [
            "theme/styles/base.fsty:3:14: expected value",
            "theme/styles/base.fsty:2:10: unknown property `unit-frm`",
        ]
    );
    assert_eq!(colour(&world, "plain", "callout", "color"), rgb(0x10_20_30));
}

/// The files of a list apply in the order written, and share their tokens.
#[test]
fn a_default_stylesheet_may_be_several_files() {
    let w = world("", "", &[]);
    assert_eq!(problems(&w, "plain"), [""; 0]);
    assert_eq!(
        colour(&w, "plain", "callout", "background"),
        rgb(0x22_22_22)
    );
    assert_eq!(colour(&w, "plain", "strong", "color"), rgb(0x10_20_30));
    let turned = PACKAGE.replace(
        "\"styles/base.fsty\", \"styles/deck.fsty\"",
        "\"styles/deck.fsty\", \"styles/base.fsty\"",
    );
    let w = world("", "", &[("theme/folio-package.toml", &turned)]);
    assert_eq!(
        colour(&w, "plain", "callout", "background"),
        rgb(0x11_11_11)
    );
}

/// An optional sheet applies only where it is listed, by the package's name
/// or its path in the project, at the origin of the list, with its names
/// resolved in the package.
#[test]
fn an_optional_stylesheet_applies_where_it_is_listed() {
    for path in [
        "\"@school/theme/styles/access.fsty\"",
        "\"theme/styles/access.fsty\"",
    ] {
        let w = world("\"main.fsty\"", path, &[]);
        assert_eq!(problems(&w, "plain"), [""; 0]);
        assert_eq!(problems(&w, "access"), [""; 0]);
        assert_eq!(colour(&w, "plain", "callout", "color"), rgb(0x10_20_30));
        // Its token is the package's: every sheet of the package sees it.
        assert_eq!(colour(&w, "access", "callout", "color"), rgb(0));
        assert_eq!(colour(&w, "access", "strong", "color"), rgb(0));
        assert_eq!(
            colour(&w, "access", "callout", "background"),
            rgb(0xff_ff_ff)
        );
    }
    // It stands where the list has it among the project's sheets, and so
    // does the token it defines.
    let main = "$ink: #aa0000;\ncallout { background: #333333; }\nemph { color: $ink; }\n";
    let access = "\"@school/theme/styles/access.fsty\"";
    let files = [("main.fsty", main), ("main.fol", "#callout[Text] _emph_\n")];
    let w = world(&format!("{access}, \"main.fsty\""), "", &files);
    assert_eq!(
        colour(&w, "plain", "callout", "background"),
        rgb(0x33_33_33)
    );
    assert_eq!(colour(&w, "plain", "emph", "color"), rgb(0xaa_00_00));
    let w = world(&format!("\"main.fsty\", {access}"), "", &files);
    assert_eq!(
        colour(&w, "plain", "callout", "background"),
        rgb(0xff_ff_ff)
    );
    assert_eq!(colour(&w, "plain", "emph", "color"), rgb(0));
}

/// A token an optional sheet defines does not reach another component,
/// whose own of that name the project's definition alone replaces.
#[test]
fn an_optional_stylesheets_tokens_reach_no_other_component() {
    let other = "[package]\nname = \"@school/other\"\nversion = \"1.0.0\"\n\
                 folio-component = \"1\"\nedition = \"2027\"\nstyle = \"a.fsty\"\n";
    let files = [
        ("other/folio-package.toml", other),
        ("other/lib.fol", "#element box2() {\n  kind: block\n}\n"),
        ("other/a.fsty", "$ink: #0000ff;\nbox2 { color: $ink; }\n"),
        ("main.fol", "#box2[Text]\n\n#callout[Text]\n"),
        ("main.fsty", "$ink: #aa0000;\n"),
    ];
    let access = "\"@school/theme/styles/access.fsty\"";
    let declared = "\"@school/other\" = { path = \"other\" }\n";
    let w = world_with(declared, access, "", &files);
    assert_eq!(problems(&w, "plain"), [""; 0]);
    assert_eq!(colour(&w, "plain", "callout", "color"), rgb(0));
    assert_eq!(colour(&w, "plain", "box2", "color"), rgb(0x00_00_ff));
    let w = world_with(declared, &format!("\"main.fsty\", {access}"), "", &files);
    assert_eq!(colour(&w, "plain", "callout", "color"), rgb(0));
    assert_eq!(colour(&w, "plain", "box2", "color"), rgb(0xaa_00_00));
}

/// Adding an optional sheet to the list, and editing it, reach the pages of
/// a world that compiled before.
#[test]
fn an_edit_of_an_optional_stylesheet_is_read() {
    let mut w = world("", "\"@school/theme/styles/access.fsty\"", &[]);
    assert_eq!(colour(&w, "access", "callout", "color"), rgb(0));
    w.set_source("theme/styles/access.fsty", "$ink: #00ff00;\n")
        .unwrap();
    assert_eq!(colour(&w, "access", "callout", "color"), rgb(0x00_ff_00));
    assert_eq!(colour(&w, "plain", "callout", "color"), rgb(0x10_20_30));
}

#[test]
fn a_wrong_stylesheet_is_an_error_where_it_is_listed() {
    let w = world("\"@school/theme/styles/acess.fsty\"", "", &[]);
    assert_eq!(
        problems(&w, "plain"),
        [
            "folio.toml:6:11: package `@school/theme` offers no stylesheet `styles/acess.fsty` | \
             it offers `@school/theme/styles/access.fsty`"
        ]
    );
    let w = world("\"@school/theme/styles/base.fsty\"", "", &[]);
    assert_eq!(
        problems(&w, "plain"),
        [
            "folio.toml:6:11: `styles/base.fsty` is in the default stylesheet of package \
             `@school/theme` | every build of a project that declares the package reads it; take \
             it out"
        ]
    );
    let w = world("\"@school/other/a.fsty\"", "", &[]);
    assert_eq!(
        problems(&w, "plain"),
        [
            "folio.toml:6:11: `@school/other/a.fsty` is a stylesheet of a package that the \
             project does not declare | declare the package in `[components]` of folio.toml"
        ]
    );
    // An optional sheet the package lacks, though no project lists it.
    let gone = PACKAGE.replace("styles/access.fsty", "styles/gone.fsty");
    let w = world("", "", &[("theme/folio-package.toml", &gone)]);
    assert!(
        problems(&w, "plain")[0].ends_with("has no stylesheet `styles/gone.fsty`"),
        "{:?}",
        problems(&w, "plain")
    );
    // A sheet in both lists.
    let both = PACKAGE.replace(
        "optional-styles = [",
        "optional-styles = [\"styles/base.fsty\", ",
    );
    let w = world("", "", &[("theme/folio-package.toml", &both)]);
    assert!(
        problems(&w, "plain")[0].starts_with("theme/folio-package.toml:7:20: "),
        "{:?}",
        problems(&w, "plain")
    );
    // An import.
    let base = "@import \"deck.fsty\";\n";
    let w = world("", "", &[("theme/styles/base.fsty", base)]);
    assert!(
        problems(&w, "plain")
            .iter()
            .any(|p| p.starts_with("theme/styles/base.fsty:1:")),
        "{:?}",
        problems(&w, "plain")
    );
}

#[test]
fn a_stylesheet_cannot_import_a_packages_file() {
    for path in ["@school/theme/styles/access.fsty", "@other/x.fsty"] {
        let sheet = format!("\n@import \"{path}\";\n");
        let w = world("\"main.fsty\"", "", &[("main.fsty", &sheet)]);
        let found = problems(&w, "plain");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with(&format!(
                "main.fsty:2:9: `{path}` is a file of a package, which a stylesheet cannot import"
            )),
            "{found:?}"
        );
        assert!(found[0].contains("in the `styles`"), "{found:?}");
    }
}

const SLIDES: &str = "#slide[\n  = One\n\n  Text\n]\n";

/// The deck's master, the width of its slides and its background, and the
/// layouts' names and the tops of their first areas, in the deck's order.
type Deck = (Option<String>, f64, Option<Color>, Vec<(String, f64)>);

fn deck(world: &World) -> Deck {
    let name = folio::Name::new("plain").unwrap();
    let slides = folio::slides(world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let styled = folio::styles(world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let styles = &styled.slides;
    let master = styles
        .masters
        .iter()
        .find(|m| Some(&m.name) == slides.master.as_ref());
    (
        slides.master.as_ref().map(|m| m.to_string()),
        slides.size.width.to_pt(),
        master.and_then(|m| m.background()),
        styles
            .layouts
            .iter()
            .map(|l| (l.name.to_string(), l.areas[0].y.get()))
            .collect(),
    )
}

/// #2047: a package's page rules, slide masters and layouts are the
/// deck's, their tokens the package's.
#[test]
fn a_package_defines_masters_and_layouts() {
    let w = world("", "", &[("main.fol", SLIDES)]);
    assert_eq!(problems(&w, "plain"), [""; 0]);
    assert_eq!(
        deck(&w),
        (
            Some("Theme".into()),
            400.0,
            Some(rgb(0x10_20_30)),
            vec![("Plain".into(), 0.05), ("Low".into(), 0.45)]
        )
    );
    // A page master.
    let w = world("", "", &[]);
    let name = folio::Name::new("plain").unwrap();
    let pages = folio::pages(&w, Target::Pdf, Some(&name)).unwrap().unwrap();
    assert_eq!(pages.pages[0].fragment.size.width.to_pt(), 300.0);
}

/// The project's of the same name replace a package's whole; its own
/// others stand beside them, the deck's master and first layout the
/// project's.
#[test]
fn the_projects_masters_replace_a_packages() {
    let main = "slide-master \"Theme\" { background: #ffff00; }\n\
                slide-layout \"Low\" { body: area(5%, 30%, 90%, 60%); }\n";
    let files = [("main.fol", SLIDES), ("main.fsty", main)];
    let w = world("\"main.fsty\"", "", &files);
    assert_eq!(problems(&w, "plain"), [""; 0]);
    let (master, width, background, layouts) = deck(&w);
    assert_eq!(master.as_deref(), Some("Theme"));
    // Its size is not the package's master's.
    assert!((width - 400.0).abs() > 1.0);
    assert_eq!(background, Some(rgb(0xff_ff_00)));
    assert_eq!(layouts, [("Low".into(), 0.3), ("Plain".into(), 0.05)]);

    let own = "slide-master \"Own\" { slide-size: 4:3; }\n";
    let w = world(
        "\"main.fsty\"",
        "",
        &[("main.fol", SLIDES), ("main.fsty", own)],
    );
    assert_eq!(deck(&w).0.as_deref(), Some("Own"));
}

/// The master editor lists a package's masters with its name, and changes
/// none of them.
#[test]
fn the_master_editor_leaves_a_packages_masters_alone() {
    let w = world("\"main.fsty\"", "", &[("main.fol", SLIDES)]);
    let masters = style_edit::masters(&w);
    let slide = MasterTarget::Slide {
        name: "Theme".into(),
        placeholder: None,
    };
    assert!(
        format!("{masters:?}").contains("package: Some(\"@school/theme\")"),
        "{masters:#?}"
    );
    // One that only a variant defines again is still the others'.
    let overlay = [
        ("main.fol", SLIDES),
        (
            "over.fsty",
            "slide-master \"Theme\" { background: white; }\n",
        ),
    ];
    let over = world("\"main.fsty\"", "\"over.fsty\"", &overlay);
    assert_eq!(style_edit::masters(&over).slides[0].rules.len(), 2);
    let refused =
        style_edit::set_master_property(&w, None, &slide, "background", Some("white")).unwrap_err();
    assert!(
        matches!(&refused, StyleEditError::PackageMaster(name, package)
            if name == "Theme" && package == "@school/theme"),
        "{refused:?}"
    );
}
