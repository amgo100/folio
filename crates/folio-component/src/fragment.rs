//! Fragments: what layout produces (SPEC §1.5, §3.3, §7.1).
//!
//! A layout container builds fragments of the parts the core lays out for
//! it ([`crate::container`]); the regions it fills are published there, from
//! what the page builder uses (D-587-1).

use ecow::EcoVec;

use crate::draw::Shape;
use crate::geom::{Abs, Point, Size};
use crate::image::Image;
use crate::text::{GlyphRun, Location, SourceRef};

/// A positioned box produced by layout. Pages and slides are fragments.
///
/// Besides its content, a fragment carries what the page builder needs to
/// place it in a flow: its baselines, so that surrounding text can snap to
/// the baseline grid, and its keep and break constraints across its lower
/// boundary (SPEC §3.3).
///
/// Like its glyphs and shapes, a fragment names the source node it is the
/// box of, so the span map leads from any box on a page back to source
/// (SPEC §1.5, §12.2).
///
/// It is `#[non_exhaustive]`, so that a field added later breaks no code
/// outside this crate: build one with [`Fragment::new`] (D-62-4).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Fragment {
    /// The size of the box.
    pub size: Size,
    /// The source node whose box this is: the element of a block, or
    /// [`SourceRef::DETACHED`] for a box that no node makes.
    pub source: SourceRef,
    /// Which instance of the element made from `source` the box is: with
    /// `source`, the instance's [`Location`]. The boxes of an element's
    /// parts carry the element's location. `0` for a box that no node
    /// makes.
    pub instance: u64,
    /// The content, positioned relative to the top-left corner, in painting
    /// order.
    pub items: EcoVec<(Point, FragmentItem)>,
    /// The distance from the top to the first baseline. A fragment without
    /// lines of text has its baselines at its bottom edge.
    pub first_baseline: Abs,
    /// The distance from the top to the last baseline.
    pub last_baseline: Abs,
    /// Whether the page builder must keep this fragment on the same page or
    /// in the same region as the next block.
    pub keep_with_next: bool,
    /// The cost of a break directly after this fragment: positive values
    /// discourage the break, negative values encourage it, and zero is
    /// neutral. Keeps and break penalties are costs, not hard rules (SPEC
    /// §7.2).
    pub break_penalty_after: i32,
    /// Whether the box is a copy of content shown elsewhere, such as the
    /// header rows of a table set again at the top of a page (SPEC §7.4):
    /// writers that tag output by meaning mark it as an artifact, not
    /// content, so its structure holds the content once (§11.1).
    pub artifact: bool,
    /// Whether a layout container set its flow as one column though its
    /// element asks for several (`OfficeColumns::count`): the writers of
    /// Word and PowerPoint files, which set columns themselves, then set
    /// that element's content as one column too (SPEC §13.2, D-1344-3). It
    /// changes nothing of what the box shows.
    pub one_column: bool,
    /// For a picture sized in its line (SPEC §7.2, D-1866-1), the lines it
    /// was sized in, from which a writer lays it out again as the page has
    /// it; `None` for any other box.
    pub line: Option<PictureLine>,
}

/// The lines a picture whose width can be a part of theirs was sized in
/// (SPEC §7.2, D-1866-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct PictureLine {
    /// How wide the lines are that its `width` is a part of.
    pub of: Abs,
    /// How wide the lines are that give it the size it has: as `of`, but
    /// less where it had less room than its part, as in a float beside
    /// text (§7.7).
    pub sized: Abs,
}

impl PictureLine {
    /// The lines of a picture as wide as its part of lines `of` wide.
    pub fn new(of: Abs) -> Self {
        Self { of, sized: of }
    }

    /// The same for one that has the size it takes in lines `sized` wide.
    pub fn sized(self, sized: Abs) -> Self {
        Self { sized, ..self }
    }
}

impl Fragment {
    /// An empty fragment of a size, with its baselines at the bottom edge,
    /// no keep or break constraints, and no source node.
    pub fn new(size: Size) -> Self {
        Self {
            size,
            source: SourceRef::DETACHED,
            instance: 0,
            items: EcoVec::new(),
            first_baseline: size.height,
            last_baseline: size.height,
            keep_with_next: false,
            break_penalty_after: 0,
            artifact: false,
            one_column: false,
            line: None,
        }
    }

    /// The same fragment as a set its container laid out as one column
    /// though its element asks for several ([`Fragment::one_column`]).
    pub fn with_one_column(mut self) -> Self {
        self.one_column = true;
        self
    }

    /// The same fragment as the box of an element instance. A component
    /// names the instance it lays out by the location the core gives it
    /// (SPEC §3.3), so that each box names one instance.
    pub fn with_location(mut self, location: Location) -> Self {
        self.source = location.source;
        self.instance = location.instance;
        self
    }

    /// The location of the element instance whose box this is, or
    /// [`Location::DETACHED`] for a box that no node makes.
    pub fn location(&self) -> Location {
        Location {
            source: self.source,
            instance: self.instance,
        }
    }

    /// Adds an item on top of the existing ones.
    pub fn push(&mut self, pos: Point, item: FragmentItem) {
        self.items.push((pos, item));
    }

    /// Adds another fragment as a group on top of the existing items.
    pub fn push_fragment(&mut self, pos: Point, fragment: Fragment) {
        self.push(pos, FragmentItem::Group(fragment));
    }
}

/// One item of a fragment.
///
/// It is `#[non_exhaustive]`, so that a kind of item added later breaks no
/// code outside this crate: a `match` on it needs a `_` arm (D-587-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum FragmentItem {
    /// A nested fragment, positioned by its top-left corner.
    Group(Fragment),
    /// A run of glyphs, positioned by the start of its baseline.
    Text(GlyphRun),
    /// A shape, positioned by the origin of its path. Outside this crate
    /// it is built with [`FragmentItem::shape`] and matched with `..`, so
    /// that a field added later breaks no code (D-587-1).
    #[non_exhaustive]
    Shape {
        /// The shape.
        shape: Shape,
        /// The source node the shape came from.
        source: SourceRef,
    },
    /// The box of content that is not text, such as inline maths, an
    /// image or a display (SPEC §7.2, §8.2), positioned by its top-left
    /// corner. Layout reserves its space; what it shows is drawn by the
    /// stage that lays its content out, and a writer draws an object
    /// whose content is not laid out yet as an empty frame.
    Object(ObjectBox),
    /// An image, scaled to its box, positioned by its top-left corner
    /// (SPEC §7.2, §11.1).
    Image(ImageBox),
}

impl FragmentItem {
    /// A shape item: `shape`, from the source node `source`.
    pub fn shape(shape: Shape, source: SourceRef) -> Self {
        Self::Shape { shape, source }
    }
}

/// The box of an object (SPEC §7.2): content that is not text, laid out by
/// its own stage and placed by layout like a glyph in a line or a block in
/// the flow.
///
/// It is `#[non_exhaustive]`, so that a field added later breaks no code
/// outside this crate: build one with [`ObjectBox::new`] (D-587-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ObjectBox {
    /// Its size.
    pub size: Size,
    /// Its baseline, from its top: where it sits on the baseline of the
    /// line it is in. The height of a block object.
    pub baseline: Abs,
    /// The element instance it is the box of; its source is the element's
    /// node, as glyphs and shapes name theirs.
    pub location: Location,
}

impl ObjectBox {
    /// The box of an element instance: its size, and its baseline from its
    /// top.
    pub fn new(size: Size, baseline: Abs, location: Location) -> Self {
        Self {
            size,
            baseline,
            location,
        }
    }
}

/// An image as layout places it: the image file, drawn in its box.
///
/// Its box is `size` large. The whole image is drawn `view_size` large
/// with its top-left corner `view` from the box's: the box itself where
/// the image fills it, a larger rectangle that the box crops where it
/// covers the box, a smaller one inside it where it is contained in it
/// (`object-fit`, SPEC §7.2). The box clips what is drawn, its corners
/// rounded by `radii` (`border-radius`): top-left, top-right,
/// bottom-right, bottom-left.
///
/// It is `#[non_exhaustive]`, so that a field added later breaks no code
/// outside this crate: build one with [`ImageBox::new`] (D-587-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ImageBox {
    /// The size of its box.
    pub size: Size,
    /// The image.
    pub image: Image,
    /// The element instance it shows (an `image`); its source is the
    /// element's node, as glyphs and shapes name theirs.
    pub location: Location,
    /// Where the whole image's top-left corner is drawn, from the box's.
    pub view: Point,
    /// The size the whole image is drawn at.
    pub view_size: Size,
    /// The radii of the box's corners, which clip the image.
    pub radii: [Abs; 4],
}

impl ImageBox {
    /// Whether the image is drawn other than filling its square box: cropped,
    /// set inside it or clipped to rounded corners.
    pub fn clips(&self) -> bool {
        self.view != Point::zero()
            || self.view_size != self.size
            || self.radii.iter().any(|r| *r != Abs::zero())
    }

    /// The image drawn `view_size` large at `view` in its box, as
    /// `object-fit` places it.
    pub fn with_view(mut self, view: Point, view_size: Size) -> Self {
        self.view = view;
        self.view_size = view_size;
        self
    }

    /// The box's corners rounded by `radii`, which clip the image.
    pub fn with_radii(mut self, radii: [Abs; 4]) -> Self {
        self.radii = radii;
        self
    }

    /// The box and the image drawn in it scaled by `k`, as a picture of
    /// a slide or a box scaled whole is.
    pub fn scaled(mut self, k: f64) -> Self {
        let size = |s: Size| Size::new(s.width * k, s.height * k);
        self.size = size(self.size);
        self.view = Point::new(self.view.x * k, self.view.y * k);
        self.view_size = size(self.view_size);
        self.radii = self.radii.map(|r| r * k);
        self
    }
}

impl ImageBox {
    /// An image drawn at a size, as the element instance that shows it.
    pub fn new(size: Size, image: Image, location: Location) -> Self {
        Self {
            size,
            image,
            location,
            view: Point::zero(),
            view_size: size,
            radii: [Abs::zero(); 4],
        }
    }
}
