//! Drawings laid out again to fit a smaller box than their own, for a
//! target that makes them smaller than layout does: a PowerPoint slide
//! taller than its page (SPEC §11.3). Their geometry is drawn smaller,
//! while their text, lines and symbols keep their size.

use super::*;
use crate::layout::StepHides;
use crate::layout::lines;
use crate::text::{collect_text, text};

/// The least share of its size a drawing's geometry is drawn at: below it,
/// its text has left it no room.
const LEAST: f64 = 0.1;

/// How far, in points, a drawing may reach past the box it is made for.
const NEAR: f64 = 0.01;

/// How much of the box, in points, it may leave free where more would fit.
const CLOSE: f64 = 0.2;

/// The drawing of an element instance as one build of a slide has it, to be
/// laid out at other sizes ([`refitted`]).
#[derive(Debug)]
pub struct Refit {
    /// The drawing, in the units of its layout.
    drawing: TextDrawing,
    labels: Vec<(usize, Option<Alone>)>,
    /// Its size in layout, and the warnings about it there.
    size: folio_component::Size,
    problems: Vec<Diagnostic>,
    /// Where it is written.
    pub span: folio_syntax::Span,
    /// What a step leaves out of it.
    hides: Option<StepHides>,
    location: Location,
}

/// The drawing of the element instance at `location` as `build` lays it out,
/// or its build of the step that `step` gives of a slide (counted from 0):
/// `None` where the build has none there, or one that shows the states of an
/// animation or a dynamic element, whose frames share one layout.
pub fn refitted(
    db: &dyn Db,
    build: Build<'_>,
    step: Option<(usize, u32)>,
    location: Location,
) -> Option<Refit> {
    let hides = step.and_then(|(slide, step)| StepHides::of(db, build, slide, step));
    let build = match step {
        Some((_, step)) => build.base(db).with_step(db, step),
        None => build,
    };
    let collected = collect_text(db, build).as_ref()?;
    let drawing = collected
        .paragraphs
        .iter()
        .flat_map(|p| p.objects.iter())
        .filter(|o| o.location == location)
        .find_map(|o| o.drawing.as_deref())?;
    if !drawing.states.is_empty() || drawing.follows_states() {
        return None;
    }
    let maths = &lines(db, build).as_ref()?.maths;
    let resolved = maths.drawing(location)?;
    let [ux, uy] = resolved.unit.map(|u| u.get());
    if !(ux > 0.0 && uy > 0.0) {
        return None;
    }
    let mut own = drawing.clone();
    own.unit = Abs::pt(ux);
    own.aspect = folio_component::Scalar::new(uy / ux);
    own.width = None;
    own.height = None;
    own.fraction = None;
    let text = text(db, build).as_ref()?;
    let props = &step_styled(db, build)?.properties;
    let mut metrics = FaceMetrics::new(fonts(db, build.project(db)));
    let cache = db.layout_cache();
    let labels = set_labels(&own, text, props, &mut metrics, maths, cache);
    let (_, problems) = lay_cached(&own, &labels, cache);
    let first = drawing.items.first();
    Some(Refit {
        size: resolved.size,
        problems,
        span: first.map_or(folio_syntax::Span::detached(), |i| i.span),
        drawing: own,
        labels,
        hides,
        location,
    })
}

impl Refit {
    fn at(&self, db: &dyn Db, share: f64) -> (LaidImage, Vec<Diagnostic>) {
        let mut drawing = self.drawing.clone();
        drawing.unit = drawing.unit * share;
        lay_cached(&drawing, &self.labels, db.layout_cache())
    }

    /// The largest share of its size its geometry can be drawn at for the
    /// whole drawing, `share` of its size at most, to fit a box that share
    /// of its own: `None` where its text leaves it no room.
    pub fn fit(&self, db: &dyn Db, share: f64) -> Option<f64> {
        let (width, height) = (self.size.width.to_pt(), self.size.height.to_pt());
        // How far it reaches past the box, less than nothing inside it.
        let over = |at: f64| {
            let size = self.at(db, at).0.metrics;
            let across = size.width.to_pt() - width * share;
            across.max(size.ascent.to_pt() - height * share)
        };
        let whole = over(share);
        if whole <= NEAR {
            return Some(share);
        }
        let least = over(LEAST);
        if least > NEAR || share <= LEAST {
            return None;
        }
        // Its text and lines add about as much at every size, so what is
        // over grows about evenly between a size that fits and one that
        // does not; every third try halves what is between them instead.
        let (mut fits, mut past) = ((LEAST, least), (share, whole));
        for turn in 1..=12 {
            if fits.1 > -CLOSE || past.0 - fits.0 < 1e-4 {
                break;
            }
            let part = match turn % 3 {
                0 => 0.5,
                _ => (-CLOSE / 2.0 - fits.1) / (past.1 - fits.1),
            };
            let at = fits.0 + (past.0 - fits.0) * part;
            match over(at) {
                reach if reach <= NEAR => fits = (at, reach),
                reach => past = (at, reach),
            }
        }
        Some(fits.0)
    }

    /// The drawing with its geometry `share` of its size, from the top-left
    /// corner of its box: its size, what it draws there, without what its
    /// step leaves out, and the warnings about it that its own layout does
    /// not give, such as a label no position is left free for.
    #[allow(clippy::type_complexity)]
    pub fn drawn(
        &self,
        db: &dyn Db,
        share: f64,
    ) -> (
        folio_component::Size,
        EcoVec<(Point, FragmentItem)>,
        Vec<Diagnostic>,
    ) {
        let (laid, mut problems) = self.at(db, share);
        problems.retain(|p| !self.problems.contains(p));
        let size = folio_component::Size::new(laid.metrics.width, laid.metrics.ascent);
        let down = Point::new(Abs::zero(), size.height);
        let items = laid.items.into_iter().map(|(at, item)| (at + down, item));
        let items = items.collect();
        let items = match &self.hides {
            Some(hides) => hides.leave_out(self.location, items),
            None => items,
        };
        (size, items, problems)
    }
}
