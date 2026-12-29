//! `#camera`: the live picture of a camera of the presenting computer
//! (SPEC §13.10).

use ecow::{EcoString, EcoVec};
use folio_component::{
    Body, ContentKind, ElementKind, ElementSchema, Embed, FallbackPiece, FieldDecl, FieldType,
    Instance, RuntimeBehaviour, RuntimeSignature, StaticFallback, Target, Value,
};

use crate::{CAMERA, name, string};

/// The behaviour of a camera: it has no states, and its window does the
/// rest. The camera is on while the window shows its box.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Camera;

/// The schema of `#camera`.
pub(crate) fn schema() -> ElementSchema {
    let text = |field: &str| FieldDecl::with_default(name(field), FieldType::Str, Value::None);
    let flag =
        |field: &str| FieldDecl::with_default(name(field), FieldType::Bool, Value::Bool(false));
    let mut schema = ElementSchema::new(name(CAMERA), ElementKind::Block);
    schema.fields = [
        text("device"),
        text("alt"),
        text("poster"),
        flag("mirror"),
        flag("crop"),
    ]
    .into_iter()
    .collect();
    schema.positional = EcoVec::from([name("device")]);
    // The picture, which the core writes when it evaluates an instance
    // (SPEC §10.5).
    schema.body = Body::Content(ContentKind::Inline);
    schema
}

/// What the camera shows, in words.
fn words(fields: &Instance) -> EcoString {
    let given = string(fields, "alt").or_else(|| string(fields, "device"));
    given.cloned().unwrap_or_else(|| "Camera".into())
}

impl RuntimeBehaviour for Camera {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        // The arrows go on moving the deck after a click on the picture.
        RuntimeSignature::new().focus_by_tab(true)
    }

    fn fallback(&self, fields: &Instance, _: Target) -> StaticFallback {
        StaticFallback::new([FallbackPiece::Picture {
            file: name("poster"),
            alt: words(fields),
            link: None,
        }])
    }

    fn embed(&self, fields: &Instance) -> Option<Embed> {
        let flag =
            |field: &str| Value::Bool(matches!(fields.field(field), Some(Value::Bool(true))));
        let mut embed = Embed::new(name(CAMERA))
            .field(name("alt"), Value::Str(words(fields)))
            .field(name("mirror"), flag("mirror"))
            .field(name("crop"), flag("crop"));
        if let Some(device) = string(fields, "device") {
            embed = embed.field(name("device"), Value::Str(device.clone()));
        }
        Some(embed)
    }
}
