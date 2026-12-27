//! Tests of the leak check: the projects and helpers that they share.

use ecow::EcoString;
use folio_component::{Location, Name, Target};
use folio_core::db::{Build, Db};
use folio_core::eval::{Element, Node, Value};
use folio_core::fonts::fonts;
use folio_core::layout::pages;
use folio_core::model::document;
use folio_pdf::{Role, Tag};

use crate::World;
use crate::pipeline::{FontTable, pdf_input};

use super::fields::contents;
use super::found::Found;
use super::hidden::Hidden;
use super::provenance::provenance;
use super::search::search;

mod deck;
mod docx;
mod live;
mod pdf;
mod search;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                        [components]\nexam = {}\n";

/// The answer the exam hides.
const ANSWER: &str = "The speed is nineteen point six metres per second downwards";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "paper.fsty",
            "figure.answer { display: none; }\n\
             @variant markscheme { figure.answer { display: block; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces])\n\n= Question one\n\n\
                 A ball is dropped from rest. Find its speed $v = g t$ after two seconds.\n\n\
                 #figure(class: \"answer\")[{ANSWER}.]\n"
            ),
        )
        .unwrap();
    world
}

/// The location of the first `figure` of an element's tree.
fn figure(element: &Element) -> Option<Location> {
    if element.name.name.as_str() == "figure" {
        return Some(element.location);
    }
    element.fields.iter().find_map(|(_, value)| match value {
        Value::Content(content) => content.nodes().iter().find_map(|node| match node {
            Node::Element(inner) => figure(inner),
            _ => None,
        }),
        _ => None,
    })
}

/// Runs `test` on the exam build of [`world`], its hidden content,
/// the location of the hidden answer, and the writer's input.
fn exam(test: impl FnOnce(&dyn Db, Build<'_>, &Hidden, Location, PdfInputCopy)) {
    let world = world();
    let db = world.db();
    let variant = Name::new("exam").unwrap();
    let build = Build::new(db, world.project(), Target::Pdf, Some(variant));
    let hidden = Hidden::of(db, build).unwrap();
    let doc = document(db, build.project(db), build.variant(db).clone(), None)
        .as_ref()
        .unwrap();
    let answer = figure(&doc.root).unwrap();
    assert!(hidden.locations.contains(&answer));
    let input = pdf_input(db, build).clone().unwrap();
    test(db, build, &hidden, answer, input);
}

type PdfInputCopy = crate::pipeline::PdfInput;

/// The leaks that provenance and the text search find in a build
/// whose writer's input `input` is.
fn leaks_of(
    db: &dyn Db,
    build: Build<'_>,
    hidden: &Hidden,
    input: &PdfInputCopy,
) -> Vec<(EcoString, Option<EcoString>)> {
    let pages = pages(db, build).as_ref().unwrap();
    let fonts = FontTable(fonts(db, build.project(db)));
    let document = input.document(pages, &fonts);
    let mut found = Found::new(Some("exam"));
    provenance(hidden, &document, &mut found);
    let written = folio_pdf::write(&document).unwrap();
    let extracted = folio_pdf::extract_text(&written.bytes).unwrap();
    search(hidden, &extracted, &[], &mut found);
    found
        .diagnostics
        .iter()
        .map(|d| (d.message.clone(), d.code.clone()))
        .collect()
}

fn codes(found: &[(EcoString, Option<EcoString>)]) -> Vec<&str> {
    let mut codes: Vec<&str> = found.iter().filter_map(|(_, c)| c.as_deref()).collect();
    codes.sort_unstable();
    codes
}

/// The first node of a role in a structure.
fn find(tag: &mut Tag, role: Role) -> Option<&mut Tag> {
    if tag.role == role {
        return Some(tag);
    }
    tag.children.iter_mut().find_map(|child| find(child, role))
}

/// The leaks provenance finds in a build whose writer's input `input`
/// is.
fn by_provenance(
    db: &dyn Db,
    build: Build<'_>,
    hidden: &Hidden,
    input: &PdfInputCopy,
) -> Vec<EcoString> {
    let pages = pages(db, build).as_ref().unwrap();
    let fonts = FontTable(fonts(db, build.project(db)));
    let mut found = Found::new(Some("exam"));
    provenance(hidden, &input.document(pages, &fonts), &mut found);
    found
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect()
}

/// The location of the first element named `name` in an element's
/// tree.
fn named(element: &Element, name: &str) -> Option<Location> {
    if element.name.name.as_str() == name {
        return Some(element.location);
    }
    contents(element).into_iter().find_map(|content| {
        content.nodes().iter().find_map(|node| match node {
            Node::Element(inner) => named(inner, name),
            _ => None,
        })
    })
}

/// The hidden passages of the exam build of a paper.
fn passages(style: &str, main: &str) -> Vec<EcoString> {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("paper.fsty", style).unwrap();
    world.set_source("main.fol", main).unwrap();
    let db = world.db();
    let build = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, build).unwrap();
    hidden.passages.into_iter().map(|p| p.text).collect()
}
