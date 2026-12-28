//! A build's formulas by their element instance, for the Word and
//! PowerPoint writers, which ask for a block's own at every block of a
//! document (#1999).

use std::collections::HashMap;

use folio_component::Location;
use folio_core::text::TextMath;

/// The formulas of a build by location, looked up in one step however many
/// there are.
pub(crate) struct Formulas<'a> {
    maths: &'a [TextMath],
    /// The indices in `maths` of the formulas at each location, ascending.
    at: HashMap<Location, Vec<usize>>,
    /// The formulas beside which the markers of a paragraph stand
    /// ([`TextMath::lead`]), with that paragraph.
    led: Vec<(usize, &'a TextMath)>,
}

impl<'a> Formulas<'a> {
    pub(crate) fn new(maths: &'a [TextMath]) -> Self {
        let mut at: HashMap<Location, Vec<usize>> = HashMap::new();
        for (index, math) in maths.iter().enumerate() {
            at.entry(math.location).or_default().push(index);
        }
        let led = maths.iter().filter_map(|math| Some((math.lead?, math)));
        Self {
            maths,
            at,
            led: led.collect(),
        }
    }

    /// The formulas beside which the markers of a paragraph stand, each
    /// with that paragraph's index, in document order.
    pub(crate) fn led(&self) -> &[(usize, &'a TextMath)] {
        &self.led
    }

    /// The formulas at `location` with their indices, in document order.
    pub(crate) fn at(&self, location: Location) -> impl Iterator<Item = (usize, &'a TextMath)> {
        let indices = self.at.get(&location).map_or(&[][..], Vec::as_slice);
        indices.iter().map(|&index| (index, &self.maths[index]))
    }

    /// The displays at `location` with their indices, in document order.
    pub(crate) fn displays(
        &self,
        location: Location,
    ) -> impl Iterator<Item = (usize, &'a TextMath)> {
        self.at(location).filter(|(_, math)| math.display)
    }

    /// The first display at `location`.
    pub(crate) fn display(&self, location: Location) -> Option<&'a TextMath> {
        self.displays(location).next().map(|(_, math)| math)
    }
}
