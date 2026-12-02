//! The placement of labels (SPEC §9.3): each label tries a small set of
//! positions around its anchor, in order, and takes the first where it
//! overlaps neither the lines of the drawing nor a label placed before
//! it; a label with no free position is reported.

use kurbo::{Point, Rect, Size};

/// Where a label stands from its anchor, on the page.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Side {
    /// Centred on the anchor.
    Center,
    /// Above it, centred across.
    Above,
    /// Below it, centred across.
    Below,
    /// To its left, centred up and down.
    Left,
    /// To its right, centred up and down.
    Right,
    /// Above and to the left, by its corner.
    AboveLeft,
    /// Above and to the right, by its corner.
    AboveRight,
    /// Below and to the left, by its corner.
    BelowLeft,
    /// Below and to the right, by its corner.
    BelowRight,
}

impl Side {
    /// The side a stylesheet names.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "center" => Self::Center,
            "above" => Self::Above,
            "below" => Self::Below,
            "left" => Self::Left,
            "right" => Self::Right,
            "above-left" => Self::AboveLeft,
            "above-right" => Self::AboveRight,
            "below-left" => Self::BelowLeft,
            "below-right" => Self::BelowRight,
            _ => return None,
        })
    }

    /// The names of every side, for messages.
    pub const NAMES: [&str; 9] = [
        "center",
        "above",
        "below",
        "left",
        "right",
        "above-left",
        "above-right",
        "below-left",
        "below-right",
    ];

    /// The side across the anchor.
    pub fn opposite(self) -> Self {
        match self {
            Self::Center => Self::Center,
            Self::Above => Self::Below,
            Self::Below => Self::Above,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::AboveLeft => Self::BelowRight,
            Self::AboveRight => Self::BelowLeft,
            Self::BelowLeft => Self::AboveRight,
            Self::BelowRight => Self::AboveLeft,
        }
    }

    /// The positions to try for a label that prefers this side: the side,
    /// the one across, the two beside them, then the corners.
    pub fn candidates(self) -> Vec<Side> {
        use Side::*;
        let mut out = vec![self];
        let rest: &[Side] = match self {
            Center => &[Above, Below, Right, Left],
            Above | Below => &[Right, Left],
            Left | Right => &[Above, Below],
            AboveLeft | BelowRight => &[AboveRight, BelowLeft],
            AboveRight | BelowLeft => &[AboveLeft, BelowRight],
        };
        let after = [self.opposite()].into_iter().chain(rest.iter().copied());
        for side in after.chain([AboveRight, AboveLeft, BelowRight, BelowLeft]) {
            if !out.contains(&side) {
                out.push(side);
            }
        }
        out
    }

    /// The box of a label of `size` on this side of `anchor`, `gap` away.
    pub fn place(self, anchor: Point, size: Size, gap: f64) -> Rect {
        let (w, h) = (size.width, size.height);
        let (x, y) = (anchor.x, anchor.y);
        let origin = match self {
            Self::Center => Point::new(x - w / 2.0, y - h / 2.0),
            Self::Above => Point::new(x - w / 2.0, y - gap - h),
            Self::Below => Point::new(x - w / 2.0, y + gap),
            Self::Left => Point::new(x - gap - w, y - h / 2.0),
            Self::Right => Point::new(x + gap, y - h / 2.0),
            Self::AboveLeft => Point::new(x - gap - w, y - gap - h),
            Self::AboveRight => Point::new(x + gap, y - gap - h),
            Self::BelowLeft => Point::new(x - gap - w, y + gap),
            Self::BelowRight => Point::new(x + gap, y + gap),
        };
        Rect::from_origin_size(origin, size)
    }
}

/// A label to place.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelRequest {
    /// The point it labels.
    pub anchor: Point,
    /// Its size.
    pub size: Size,
    /// The positions to try, in order; the first is taken when none is
    /// free.
    pub sides: Vec<Side>,
    /// The space between it and its anchor.
    pub gap: f64,
}

/// A label placed.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Placed {
    /// Its box.
    pub rect: Rect,
    /// The side it took.
    pub side: Side,
    /// Whether it is free of the drawing's lines and of the labels placed
    /// before it: `false` for one that no position left free, which
    /// stands at its first position.
    pub free: bool,
}

/// Places `requests` in order, avoiding `obstacles` (straight pieces of
/// the drawing's lines, each with a clearance) and each other.
pub fn place_labels(requests: &[LabelRequest], obstacles: &[(Point, Point, f64)]) -> Vec<Placed> {
    let mut placed: Vec<Placed> = Vec::new();
    for request in requests {
        let fits = |rect: Rect| {
            // A hair less than touching is free, so that labels set flush
            // with each other or with a line do not count as overlapping.
            let inner = rect.inflate(-0.01, -0.01);
            obstacles
                .iter()
                .all(|(a, b, clear)| !segment_hits(*a, *b, inner.inflate(*clear, *clear)))
                && placed.iter().all(|p| !overlaps(p.rect, inner))
        };
        let first = request.sides.first().copied().unwrap_or(Side::Center);
        let found = request
            .sides
            .iter()
            .map(|side| (*side, side.place(request.anchor, request.size, request.gap)))
            .find(|(_, rect)| fits(*rect));
        placed.push(match found {
            Some((side, rect)) => Placed {
                rect,
                side,
                free: true,
            },
            None => Placed {
                rect: first.place(request.anchor, request.size, request.gap),
                side: first,
                free: false,
            },
        });
    }
    placed
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Whether the segment from `a` to `b` meets the inside of `rect`
/// (Liang–Barsky clipping).
fn segment_hits(a: Point, b: Point, rect: Rect) -> bool {
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-d.x, a.x - rect.x0),
        (d.x, rect.x1 - a.x),
        (-d.y, a.y - rect.y0),
        (d.y, rect.y1 - a.y),
    ] {
        if p == 0.0 {
            if q <= 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    t1 - t0 > 1e-9 || rect.contains(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(anchor: Point, sides: Vec<Side>) -> LabelRequest {
        LabelRequest {
            anchor,
            size: Size::new(10.0, 8.0),
            sides,
            gap: 2.0,
        }
    }

    #[test]
    fn takes_its_side_when_free() {
        let placed = place_labels(&[request(Point::ZERO, Side::Right.candidates())], &[]);
        assert!(placed[0].free);
        assert_eq!(placed[0].side, Side::Right);
        assert_eq!(placed[0].rect, Rect::new(2.0, -4.0, 12.0, 4.0));
    }

    #[test]
    fn moves_off_a_line() {
        // A vertical line through where the label would stand on the right.
        let line = (Point::new(6.0, -20.0), Point::new(6.0, 20.0), 0.5);
        let placed = place_labels(&[request(Point::ZERO, Side::Right.candidates())], &[line]);
        assert!(placed[0].free);
        assert_eq!(placed[0].side, Side::Left);
    }

    #[test]
    fn labels_avoid_each_other() {
        let requests = [
            request(Point::ZERO, vec![Side::Right, Side::Left]),
            request(Point::ZERO, vec![Side::Right, Side::Left]),
        ];
        let placed = place_labels(&requests, &[]);
        assert_eq!(placed[0].side, Side::Right);
        assert_eq!(placed[1].side, Side::Left);
        assert!(placed[1].free);
    }

    #[test]
    fn reports_a_label_with_no_room() {
        let requests = [
            request(Point::ZERO, vec![Side::Center]),
            request(Point::ZERO, vec![Side::Center]),
        ];
        let placed = place_labels(&requests, &[]);
        assert!(placed[0].free);
        assert!(!placed[1].free);
        assert_eq!(placed[1].rect, placed[0].rect);
    }

    #[test]
    fn candidates_start_with_the_side_and_its_opposite() {
        let c = Side::Below.candidates();
        assert_eq!(&c[..2], &[Side::Below, Side::Above]);
        assert_eq!(c.len(), 8);
        assert_eq!(Side::Center.candidates().len(), 9);
    }
}
