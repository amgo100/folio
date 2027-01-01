//! Symbols at the points of a path (SPEC §9.2: `symbol`, `symbol-size`).

use kurbo::{BezPath, Point};

/// The kind of a symbol.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum SymbolKind {
    /// A disc.
    Circle,
    /// A square.
    Square,
    /// A square on its corner.
    Diamond,
    /// A triangle on its base.
    Triangle,
    /// A diagonal cross, stroked.
    Cross,
    /// An upright cross, stroked.
    Plus,
    /// A dot in a circle: the sign for a direction out of the page.
    CircledDot,
    /// A diagonal cross in a circle: the sign for a direction into the page.
    CircledCross,
}

impl SymbolKind {
    /// The kind a stylesheet names.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "circle" => Self::Circle,
            "square" => Self::Square,
            "diamond" => Self::Diamond,
            "triangle" => Self::Triangle,
            "cross" => Self::Cross,
            "plus" => Self::Plus,
            "circled-dot" => Self::CircledDot,
            "circled-cross" => Self::CircledCross,
            _ => return None,
        })
    }

    /// The names of every kind, for messages.
    pub const NAMES: [&str; 8] = [
        "circle",
        "square",
        "diamond",
        "triangle",
        "cross",
        "plus",
        "circled-dot",
        "circled-cross",
    ];

    /// Whether the symbol is filled; the others are stroked.
    pub fn filled(self) -> bool {
        !matches!(
            self,
            Self::Cross | Self::Plus | Self::CircledDot | Self::CircledCross
        )
    }

    /// Whether the symbol is a circle with a sign in it ([`sign`]).
    pub fn circled(self) -> bool {
        matches!(self, Self::CircledDot | Self::CircledCross)
    }
}

/// What a circled symbol `size` points across centred at `at` has in its
/// circle: a dot, which is filled, or a cross that reaches the circle, which
/// is stroked. `None` for any other symbol.
pub fn sign(kind: SymbolKind, at: Point, size: f64) -> Option<BezPath> {
    match kind {
        SymbolKind::CircledDot => Some(symbol(SymbolKind::Circle, at, size * 0.3)),
        SymbolKind::CircledCross => Some(symbol(
            SymbolKind::Cross,
            at,
            size * std::f64::consts::FRAC_1_SQRT_2,
        )),
        _ => None,
    }
}

/// A symbol `size` points across centred at `at`; the circle of a circled
/// one.
pub fn symbol(kind: SymbolKind, at: Point, size: f64) -> BezPath {
    let r = size / 2.0;
    let mut path = BezPath::new();
    let (x, y) = (at.x, at.y);
    match kind {
        SymbolKind::Circle | SymbolKind::CircledDot | SymbolKind::CircledCross => {
            return kurbo::Shape::to_path(&kurbo::Circle::new(at, r), 0.05);
        }
        SymbolKind::Square => {
            return kurbo::Shape::to_path(&kurbo::Rect::new(x - r, y - r, x + r, y + r), 0.05);
        }
        SymbolKind::Diamond => {
            path.move_to((x, y - r));
            path.line_to((x + r, y));
            path.line_to((x, y + r));
            path.line_to((x - r, y));
            path.close_path();
        }
        SymbolKind::Triangle => {
            path.move_to((x, y - r));
            path.line_to((x + r, y + r));
            path.line_to((x - r, y + r));
            path.close_path();
        }
        SymbolKind::Cross => {
            path.move_to((x - r, y - r));
            path.line_to((x + r, y + r));
            path.move_to((x - r, y + r));
            path.line_to((x + r, y - r));
        }
        SymbolKind::Plus => {
            path.move_to((x - r, y));
            path.line_to((x + r, y));
            path.move_to((x, y - r));
            path.line_to((x, y + r));
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_their_size() {
        for name in SymbolKind::NAMES {
            let kind = SymbolKind::from_name(name).unwrap();
            let path = symbol(kind, Point::new(5.0, 5.0), 4.0);
            let b = kurbo::Shape::bounding_box(&path);
            assert!((b.width() - 4.0).abs() < 1e-6, "{name}");
            assert!((b.height() - 4.0).abs() < 1e-6, "{name}");
            // What stands in a circle does not leave it.
            let sign = sign(kind, Point::new(5.0, 5.0), 4.0);
            assert_eq!(sign.is_some(), kind.circled(), "{name}");
            for p in sign.iter().flat_map(|s| s.elements()) {
                let end = p.end_point().unwrap_or(Point::new(5.0, 5.0));
                assert!(end.distance(Point::new(5.0, 5.0)) < 2.0 + 1e-6, "{name}");
            }
        }
    }
}
