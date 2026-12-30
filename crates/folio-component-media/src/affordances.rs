//! The media elements' editor affordances (SPEC §3.2, §12.4): the forms of
//! an editor's inspector, and its insert menu's entries.

use ecow::EcoVec;
use folio_component::{
    AffordanceDecl, FieldAffordance, InsertCall, InsertEntry, LocaleString, Widget,
};

use crate::{CAMERA, VIDEO, name};

/// The words of the forms and the insert menu: key, English and Polish.
const WORDS: [(&str, &str, &str); 11] = [
    ("form-url", "Address", "Adres"),
    ("form-alt", "Description", "Opis"),
    ("form-poster", "Poster image", "Obraz przed startem"),
    ("form-from", "From", "Od"),
    ("form-to", "To", "Do"),
    ("form-start", "Starts", "Start"),
    ("form-device", "Camera's name", "Nazwa kamery"),
    ("form-mirror", "Mirrored", "Odbicie lustrzane"),
    ("form-crop", "Fill the box", "Wypełnij pole"),
    ("insert-video", "Online video", "Film z internetu"),
    ("insert-camera", "Live camera", "Obraz z kamery"),
];

/// The affordances of the elements.
pub fn declarations() -> EcoVec<AffordanceDecl> {
    let field = |field: &str, widget| {
        FieldAffordance::new(name(field), widget).labelled(name(&format!("form-{field}")))
    };
    let video = AffordanceDecl::new(name(VIDEO))
        .with_field(field("url", Widget::Text))
        .with_field(field("alt", Widget::Text))
        .with_field(field("poster", Widget::Text))
        .with_field(field("from", Widget::Auto))
        .with_field(field("to", Widget::Auto))
        .with_field(field("start", Widget::Auto));
    let camera = AffordanceDecl::new(name(CAMERA))
        .with_field(field("device", Widget::Text))
        .with_field(field("alt", Widget::Text))
        .with_field(field("poster", Widget::Text))
        .with_field(field("mirror", Widget::Auto))
        .with_field(field("crop", Widget::Auto));
    EcoVec::from([video, camera])
}

/// The entries of the insert menu.
pub fn insert_entries() -> EcoVec<InsertEntry> {
    let video = InsertEntry::new(
        name(VIDEO),
        name("insert-video"),
        InsertCall::new(name(VIDEO))
            .field(
                name("url"),
                "\"https://www.youtube.com/watch?v=aqz-KE-bpKQ\"",
            )
            .field(name("alt"), "\"Video\"")
            // The body is the picture the core writes (SPEC §10.5).
            .empty_body(),
    );
    let camera = InsertEntry::new(
        name(CAMERA),
        name("insert-camera"),
        InsertCall::new(name(CAMERA))
            .field(name("alt"), "\"Camera\"")
            .empty_body(),
    );
    EcoVec::from([video, camera])
}

/// The words of the forms and the insert menu, in English and Polish.
pub fn locale_strings() -> EcoVec<LocaleString> {
    WORDS
        .iter()
        .flat_map(|(key, en, pl)| {
            [
                LocaleString::new("en", name(key), *en),
                LocaleString::new("pl", name(key), *pl),
            ]
        })
        .collect()
}
