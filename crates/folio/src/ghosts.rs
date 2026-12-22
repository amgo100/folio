//! What a variant hides, shown faded on its pages for an editor (SPEC
//! §12.4, D-153-1).
//!
//! The pages are those of the build that keeps what the variant leaves
//! out ([`Build::with_ghosts`]): an element that `display: none` leaves
//! out, whose content `display: hidden` or `display: space` leaves
//! out, or that a variant condition does not show, is laid out where it
//! stands with its content (an answer in place of its answer space), and
//! everything it draws is painted at [`GHOST_OPACITY`] per cent of its
//! opacity. Numbers and references are those of the variant's own build,
//! so a kept element is counted nowhere. The pages are never written to a file and the leak check
//! never reads them: they are an editor's view, which shows the hidden
//! content on purpose.

use std::collections::HashSet;

use folio_component::{Color, Fragment, FragmentItem, GlyphRun, Location, Paint, Shape, SourceRef};
use folio_core::db::Build;
use folio_core::layout::Pages;
use folio_core::style::StyledNode;
use folio_core::text::Text;

use crate::{Failed, Name, Target, World, stage};

/// How opaque what a variant hides is drawn, in per cent of its own
/// opacity.
pub const GHOST_OPACITY: u16 = 35;

/// The pages of a build with what its variant hides faded in.
#[derive(Debug, Clone)]
pub struct GhostPages {
    /// The pages, with what the variant hides painted faded.
    pub pages: Pages,
    /// The elements kept that the variant hides, outer ones before inner
    /// ones ([`folio_core::pipeline::Selected::ghosts`]).
    pub ghosts: Vec<Location>,
    /// The text they set, with what the variant hides.
    pub text: Text,
}

/// The pages of a version of a variant for a target with what the variant
/// hides faded in ([`GhostPages`]), or `None` when the build fails before
/// layout. Fails as [`crate::pages_versioned`] does.
pub fn ghost_pages(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Option<GhostPages>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        )
        .with_ghosts(db);
        let selected = folio_core::pipeline::select(db, build).as_ref()?;
        let mut pages = folio_core::layout::pages(db, build).clone()?;
        let ghosts: Vec<Location> = selected.ghosts.iter().copied().collect();
        let mut kept = Kept::default();
        collect(
            &selected.styled.root,
            &ghosts.iter().copied().collect(),
            false,
            &mut kept,
        );
        let shown = std::mem::take(&mut kept.shown);
        kept.sources.retain(|source| !shown.contains(source));
        if !kept.locations.is_empty() {
            for page in pages.pages.make_mut() {
                fade_fragment(&mut page.fragment, &kept, false);
            }
        }
        let text = folio_core::text::text(db, build).clone()?;
        Some(GhostPages {
            pages,
            ghosts,
            text,
        })
    })
}

/// The nodes kept that the variant hides, and those under them.
#[derive(Default)]
struct Kept {
    /// Their instances.
    locations: HashSet<Location>,
    /// Their source nodes, which shapes name without their instance, less
    /// those of nodes the variant shows: a shape of a node one of whose
    /// instances is shown keeps its paint.
    sources: HashSet<SourceRef>,
    /// The source nodes of the nodes the variant shows.
    shown: HashSet<SourceRef>,
    /// The instances of the nodes the variant shows.
    instances: HashSet<Location>,
}

/// Collects the nodes in or under one of `roots`.
fn collect(node: &StyledNode, roots: &HashSet<Location>, inside: bool, out: &mut Kept) {
    let inside = inside || roots.contains(&node.location);
    if node.location != Location::DETACHED {
        if inside {
            out.locations.insert(node.location);
            out.sources.insert(node.location.source);
        } else {
            out.shown.insert(node.location.source);
            out.instances.insert(node.location);
        }
    }
    for child in &node.children {
        collect(child, roots, inside, out);
    }
}

/// Fades what a fragment draws for the instances in `kept`: all of it
/// where `faded`, or the fragment is one of them, but for what a shown
/// element sets in it, as a run-in heading does in the paragraph it starts
/// (SPEC §7.2).
fn fade_fragment(fragment: &mut Fragment, kept: &Kept, faded: bool) {
    let own = Location {
        source: fragment.source,
        instance: fragment.instance,
    };
    let faded = kept.locations.contains(&own) || faded && !kept.instances.contains(&own);
    let mut items = Vec::with_capacity(fragment.items.len());
    let mut changed = false;
    for (pos, item) in fragment.items.iter() {
        let mut item = item.clone();
        match &mut item {
            FragmentItem::Group(inner) => {
                let before = inner.clone();
                fade_fragment(inner, kept, faded);
                changed |= *inner != before;
            }
            FragmentItem::Text(run) if faded => {
                fade_paint(&mut run.fill);
                changed = true;
            }
            FragmentItem::Text(run) => {
                // An inline element the variant hides fades its glyphs
                // alone: the run is split where it starts and ends.
                if let Some(pieces) = split(run, kept) {
                    changed = true;
                    for (dx, piece) in pieces {
                        let mut at = *pos;
                        at.x += dx;
                        items.push((at, FragmentItem::Text(piece)));
                    }
                    continue;
                }
            }
            // A shape names its node, not its instance: one that an
            // inline element kept draws, such as an underline, fades with
            // its glyphs.
            FragmentItem::Shape { shape, source, .. } if faded || kept.sources.contains(source) => {
                fade_shape(shape);
                changed = true;
            }
            // Images and objects keep their paint: an editor marks them
            // by their boxes, as the overlay of their element does.
            _ => {}
        }
        items.push((*pos, item));
    }
    if changed {
        fragment.items = items.into_iter().collect();
    }
}

/// `run` split where its glyphs pass between instances that are kept and
/// those that are not, with the kept pieces faded and each piece's offset
/// from the run's start; `None` when no glyph of it is kept.
fn split(run: &GlyphRun, kept: &Kept) -> Option<Vec<(folio_component::Abs, GlyphRun)>> {
    let ghost = |i: usize| kept.locations.contains(&run.instance(i));
    if !(0..run.glyphs.len()).any(ghost) {
        return None;
    }
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut dx = folio_component::Abs::zero();
    let mut offset = folio_component::Abs::zero();
    for i in 1..=run.glyphs.len() {
        if i < run.glyphs.len() && ghost(i) == ghost(start) {
            continue;
        }
        let mut piece = run.clone();
        piece.glyphs = run.glyphs[start..i].iter().cloned().collect();
        // The instance of the piece's first glyph, then each change in it.
        let mut instances: Vec<(u32, Location)> = Vec::new();
        for &(first, location) in run.instances.iter() {
            let Some(index) = (first as usize).checked_sub(start) else {
                instances.clear();
                instances.push((0, location));
                continue;
            };
            if first as usize >= i {
                break;
            }
            instances.retain(|&(at, _)| at as usize != index);
            instances.push((index as u32, location));
        }
        piece.instances = instances.into_iter().collect();
        if ghost(start) {
            fade_paint(&mut piece.fill);
        }
        for glyph in &run.glyphs[start..i] {
            dx += glyph.x_advance.at(run.size);
        }
        pieces.push((offset, piece));
        offset = dx;
        start = i;
    }
    Some(pieces)
}

fn fade_shape(shape: &mut Shape) {
    if let Some(fill) = &mut shape.fill {
        fade_paint(fill);
    }
    if let Some(stroke) = &mut shape.stroke {
        fade_paint(&mut stroke.paint);
    }
}

fn fade_paint(paint: &mut Paint) {
    match paint {
        Paint::Solid(color) => *color = fade(*color),
    }
}

/// A colour at [`GHOST_OPACITY`] per cent of its opacity.
fn fade(color: Color) -> Color {
    let a = (u16::from(color.a) * GHOST_OPACITY + 50) / 100;
    Color {
        a: u8::try_from(a).unwrap_or(u8::MAX),
        ..color
    }
}
