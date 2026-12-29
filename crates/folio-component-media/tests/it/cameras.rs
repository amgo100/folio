//! Cameras (SPEC §13.10): what a window is told, and the box on a static
//! target.

use folio::{Target, World};
use folio_component::{Instance, Location, Name, QualifiedName, RuntimeBehaviour, Value};
use folio_component_media::{CAMERA, Camera};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

pub(crate) fn camera(fields: &[(&str, Value)]) -> Instance {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("media"), name(CAMERA)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    instance
}

#[test]
fn a_window_is_told_which_camera_and_how_to_show_it() {
    let embed = |fields: &[(&str, Value)]| {
        let embed = Camera.embed(&camera(fields)).unwrap();
        assert_eq!(embed.kind.as_str(), "camera");
        let fields = embed.fields.into_iter();
        fields
            .map(|(name, value)| (name.as_str().to_owned(), value))
            .collect::<Vec<_>>()
    };
    let field = |name: &str, value: Value| (name.to_owned(), value);
    // Without a description it is called by its camera's name.
    assert_eq!(
        embed(&[
            ("device", Value::Str("document camera".into())),
            ("mirror", Value::Bool(true)),
        ]),
        [
            field("alt", Value::Str("document camera".into())),
            field("mirror", Value::Bool(true)),
            field("crop", Value::Bool(false)),
            field("device", Value::Str("document camera".into())),
        ]
    );
    assert_eq!(
        embed(&[]),
        [
            field("alt", Value::Str("Camera".into())),
            field("mirror", Value::Bool(false)),
            field("crop", Value::Bool(false)),
        ]
    );
}

#[test]
fn a_pdf_shows_a_box_with_the_description() {
    let mut world = World::new(
        "[components]\nmedia = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
         compiler = \"0.0.0\"\nlang = \"en-GB\"\n",
    )
    .unwrap();
    world
        .set_source("main.fol", "#camera(alt: \"The ripple tank\")\n")
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert_eq!(compiled.diagnostics.to_vec(), []);
    let pdf = compiled.output.expect("a PDF");
    let shown = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    assert!(shown.contains("The ripple tank"), "{shown}");
}
