//! The media component of Folio (SPEC §13.10): what a live slide shows
//! from outside the project. `#video` is an online video, which plays on
//! the slide in a live presentation, and `#camera` the live picture of a
//! camera of the presenting computer.
//!
//! A camera is a schema, a static fallback (its poster, or a box with its
//! description) and an embed with what its window needs to choose the
//! camera and show it. Which cameras there are only the window knows.
//!
//! A video's static half is its schema, a lint of its address, and its static
//! fallback: its poster, or a box with its description, as a picture that
//! opens the video's page. PDF, DOCX and PPTX show that, and so does an
//! editor's page.
//!
//! Its live half keeps whether the video plays or is paused, and gives the
//! windows of the presentation an embed (SPEC §10.5): the site and the
//! video's name on it, never an address, so a window opens the players of
//! the sites named here and nothing else ([`source`]).
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

pub mod affordances;
mod camera;
pub mod source;
mod video;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, ElementSchema, Instance,
    InstanceTree, LintDiagnostic, Name, RuntimeBehaviour, RuntimeDecl, StateDecl, Target, Value,
};

pub use self::camera::Camera;
pub use self::video::Video;

/// The component's name, which is also its namespace.
pub const NAME: &str = "media";
/// An online video.
pub const VIDEO: &str = "video";
/// The picture of a camera.
pub const CAMERA: &str = "camera";

/// The default stylesheet.
const SHEET: &str = include_str!("media.fsty");

/// The media component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Media;

impl Media {
    /// The media component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Media {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`media` is a component name"),
            version,
            // Static targets show the picture lowered into each instance
            // (SPEC §10.5), so each is the component's own mapping.
            [Target::Pdf, Target::Pptx, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = schemas();
        declarations.stylesheet = Some(EcoString::from(SHEET));
        declarations.runtime = EcoVec::from([
            RuntimeDecl::new(name(VIDEO)),
            RuntimeDecl::new(name(CAMERA)),
        ]);
        declarations.states = EcoVec::from([StateDecl::new(name(VIDEO), video::states())]);
        declarations.affordances = affordances::declarations();
        declarations.insert_entries = affordances::insert_entries();
        declarations
            .locale_strings
            .extend(affordances::locale_strings());
        declarations
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        match element {
            VIDEO => Some(&Video),
            CAMERA => Some(&Camera),
            _ => None,
        }
    }

    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        view.iter()
            .filter(|instance| instance.name.name.as_str() == VIDEO)
            .flat_map(video::lint)
            .collect()
    }
}

/// The schemas of the component's elements.
pub fn schemas() -> EcoVec<ElementSchema> {
    EcoVec::from([video::schema(), camera::schema()])
}

/// A name of the component's own.
fn name(text: &str) -> Name {
    Name::new(text).expect("the component's names are identifiers")
}

/// The text of a field that holds some.
fn string<'a>(fields: &'a Instance, field: &str) -> Option<&'a EcoString> {
    match fields.field(field) {
        Some(Value::Str(text)) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}
