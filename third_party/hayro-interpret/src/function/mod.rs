//! PDF functions.
//!
//! PDF has the concept of functions, representing objects that take a certain number of values
//! as input, do some processing on them and then return some output.

mod type0;
mod type2;
mod type3;
mod type4;

use crate::function::type0::Type0;
use crate::function::type2::Type2;
use crate::function::type3::Type3;
use crate::function::type4::Type4;
use hayro_syntax::Limits;
use hayro_syntax::object::Dict;
use hayro_syntax::object::dict::keys::{DOMAIN, FUNCTION_TYPE, RANGE};
use hayro_syntax::object::{Object, dict_or_stream};
use smallvec::SmallVec;
use std::sync::Arc;

/// The input/output type of functions.
pub(crate) type Values = SmallVec<[f32; 4]>;
type TupleVec = SmallVec<[(f32, f32); 4]>;

#[derive(Debug)]
enum FunctionType {
    Type0(Type0),
    Type2(Type2),
    Type3(Type3),
    Type4(Type4),
}

/// How deeply stitching functions, and the procedures of a calculator
/// function, may nest (Folio).
pub(super) const MAX_DEPTH: u32 = 32;

/// A PDF function.
#[derive(Debug, Clone)]
pub struct Function(Arc<FunctionType>, Limits);

impl Function {
    /// Create a new function.
    pub fn new(obj: &Object<'_>) -> Option<Self> {
        Self::new_at(obj, 0)
    }

    // Folio: a function `depth` stitching functions deep. The functions a
    // stitching function names are read through references, which nothing
    // else limits; ones nested more deeply than `MAX_DEPTH` are not read,
    // and each function is charged for, as they can name each other many
    // times over.
    fn new_at(obj: &Object<'_>, depth: u32) -> Option<Self> {
        let (dict, stream) = dict_or_stream(obj)?;

        if depth > MAX_DEPTH {
            warn!("functions are nested too deeply");

            return None;
        }

        if !dict.charge(2048) {
            return None;
        }

        let function_type = match dict.get::<u8>(FUNCTION_TYPE)? {
            0 => FunctionType::Type0(Type0::new(stream?)?),
            2 => FunctionType::Type2(Type2::new(dict)?),
            3 => FunctionType::Type3(Type3::new(dict, depth)?),
            4 => FunctionType::Type4(Type4::new(stream?)?),
            _ => return None,
        };

        Some(Self(Arc::new(function_type), dict.limits()))
    }

    /// Evaluate the function with the given input.
    pub fn eval(&self, input: Values) -> Option<Values> {
        // Folio: each evaluation is charged for by what it computes, as a
        // file can have a long one done for every pixel.
        let cost = match self.0.as_ref() {
            FunctionType::Type0(t0) => t0.cost(),
            FunctionType::Type2(t2) => t2.cost(),
            FunctionType::Type3(_) => 16,
            FunctionType::Type4(t4) => t4.cost(),
        };
        if !self.1.charge(cost) {
            return None;
        }

        match self.0.as_ref() {
            FunctionType::Type0(t0) => t0.eval(input),
            FunctionType::Type2(t2) => Some(t2.eval(*input.first()?)),
            FunctionType::Type3(t3) => t3.eval(*input.first()?),
            FunctionType::Type4(t4) => Some(t4.eval(input)?),
        }
    }
}

/// Charges for the `numbers` that a function reads from its dictionary and
/// keeps; `false` when they are more than reading the file may take (Folio).
fn keeps(dict: &Dict<'_>, numbers: usize) -> bool {
    dict.charge(numbers as u64 * 32)
}

#[derive(Debug, Clone)]
struct Clamper {
    domain: TupleVec,
    range: Option<TupleVec>,
}

impl Clamper {
    fn new(dict: &Dict<'_>) -> Option<Self> {
        let domain = dict.get::<TupleVec>(DOMAIN)?;
        let range = dict.get::<TupleVec>(RANGE);
        // Folio: both are kept.
        if !keeps(
            dict,
            2 * (domain.len() + range.as_ref().map_or(0, |r| r.len())),
        ) {
            return None;
        }

        Some(Self { domain, range })
    }

    fn clamp_input(&self, input: &mut [f32]) {
        if input.len() != self.domain.len() {
            warn!("the domain of the function didn't match the input arguments");
        }

        for ((min, max), val) in self.domain.iter().zip(input.iter_mut()) {
            *val = val.min(*max).max(*min);
        }
    }

    fn clamp_output(&self, output: &mut [f32]) {
        if let Some(range) = &self.range {
            if range.len() != output.len() {
                warn!("the range of the function didn't match the output arguments");
            }

            for ((min, max), val) in range.iter().zip(output.iter_mut()) {
                *val = val.min(*max).max(*min);
            }
        }
    }
}

/// Linearly interpolate the value `x`, assuming that it lies within the range `x_min` and `x_max`,
/// to the range `y_min` and `y_max`.
pub(crate) fn interpolate(x: f32, x_min: f32, x_max: f32, y_min: f32, y_max: f32) -> f32 {
    y_min + (x - x_min) * (y_max - y_min) / (x_max - x_min)
}
