//! The frame of a page master in the text stage (SPEC §7.1, D-1637-1): its
//! primitives with their looks resolved, and its labels set in fonts.

use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{ElementKind, Name, QualifiedName};

use super::{BackdropItem, FurnitureKey, Text, draw, furniture_text};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element};
use crate::locate::Origin;
use crate::pipeline::{resolution, step_styled};
use crate::style::{ComputedStyle, PageFrame, Turn};

/// A page master's frame in a build.
#[salsa::interned(debug)]
pub(crate) struct FrameKey<'db> {
    #[returns(copy)]
    build: Build<'db>,
    #[returns(ref)]
    frame: Arc<PageFrame>,
}

/// The frame of a page master (SPEC §7.1) as layout places it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextFrame {
    /// Its primitives, in the order they are written.
    pub items: EcoVec<TextFrameItem>,
}

/// A primitive of a page master's frame.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextFrameItem {
    /// The primitive, its geometry on the page or its body.
    pub item: BackdropItem,
    /// Whether its coordinates are of the body rather than the page.
    pub body: bool,
    /// The name its bounding box is reserved under (`region:`).
    pub region: Option<EcoString>,
    /// Its text, for a label.
    pub label: Option<TextFrameLabel>,
}

/// A label of a page master's frame.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextFrameLabel {
    /// Its text.
    pub text: EcoString,
    /// How it is turned.
    pub turn: Turn,
    /// Its style.
    pub style: ComputedStyle,
    /// Its text set in fonts and shaped, a paragraph; `None` for a text of
    /// nothing.
    pub set: Option<Text>,
}

/// The frame of a page master with the looks of its primitives and the
/// text of its labels. `None` when the document could not be styled.
#[salsa::tracked(returns(ref))]
pub(crate) fn text_frame<'db>(db: &'db dyn Db, key: FrameKey<'db>) -> Option<TextFrame> {
    let build = key.build(db);
    let styled = step_styled(db, build)?;
    let resolution = resolution(db, build)?;
    let root = crate::pipeline::selected_root(db, build)?;
    let mut collector = super::collector(
        db,
        build,
        styled,
        resolution,
        std::collections::HashMap::new(),
    );
    let mut items = EcoVec::new();
    for drawn in &key.frame(db).items {
        let element = QualifiedName::unqualified(drawn.name.clone());
        let primitive = Element {
            name: element.clone(),
            kind: ElementKind::Block,
            fields: eval::Dict::new(),
            label: None,
            span: drawn.span,
            location: root.location,
            origin: Origin::ROOT,
        };
        let look = collector.look(&primitive, &drawn.style, Some(drawn.nth));
        if draw::reaches_far(&drawn.geometry) {
            diag::report(
                db,
                Diagnostic::warning(
                    drawn.span,
                    "this primitive of a page's frame reaches far outside the page, and is \
                     left out where it would make the drawing more than 14400pt across",
                )
                .with_hint("keep its coordinates on the page, between 0% and 100%"),
            );
        }
        let label = drawn.label.as_ref().map(|(text, turn)| {
            let part = Name::new("label").expect("an identifier");
            let set = (!text.trim().is_empty())
                .then(|| {
                    let key =
                        FurnitureKey::new(db, build, drawn.style.clone(), Some(part), text.clone());
                    furniture_text(db, key).clone()
                })
                .flatten();
            if let Some(set) = &set {
                crate::fonts::check_label(db, build, &styled.properties, set, drawn.span);
            }
            TextFrameLabel {
                text: text.clone(),
                turn: *turn,
                style: drawn.style.clone(),
                set,
            }
        });
        items.push(TextFrameItem {
            item: BackdropItem {
                geometry: drawn.geometry.clone(),
                look,
                span: drawn.span,
                location: root.location,
                element,
                classes: drawn.classes.clone(),
            },
            body: drawn.body,
            region: drawn.region.clone(),
            label,
        });
    }
    Some(TextFrame { items })
}
