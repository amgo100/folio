use crate::function::{Clamper, TupleVec, Values, interpolate, keeps};
use hayro_syntax::bit_reader::BitReader;
use hayro_syntax::object::Array;
use hayro_syntax::object::Stream;
use hayro_syntax::object::dict::keys::{BITS_PER_SAMPLE, DECODE, ENCODE, SIZE};
use smallvec::{SmallVec, ToSmallVec, smallvec};

/// A type 0 function (sampled function).
#[derive(Debug)]
pub(crate) struct Type0 {
    sizes: IntVec,
    table: Table,
    clamper: Clamper,
    range: TupleVec,
    bits_per_sample: u8,
    encode: TupleVec,
    decode: TupleVec,
}

impl Type0 {
    /// Create a new type 0 function.
    pub(crate) fn new(stream: &Stream<'_>) -> Option<Self> {
        let dict = stream.dict();
        let bits_per_sample = dict.get::<u8>(BITS_PER_SAMPLE)?;

        if !matches!(bits_per_sample, 1 | 2 | 4 | 8 | 16 | 24 | 32) {
            error!("invalid bits per sample: {bits_per_sample}");

            return None;
        }

        let clamper = Clamper::new(dict)?;
        let range = clamper.range.clone()?;

        if range.is_empty() {
            warn!("encountered Type0 function with invalid range length 0.");

            return None;
        }

        let sizes = dict
            .get::<Array<'_>>(SIZE)?
            .iter::<u32>()
            .collect::<IntVec>();

        let encode = dict.get::<TupleVec>(ENCODE).unwrap_or(
            sizes
                .iter()
                .map(|s| (0.0, (s.saturating_sub(1)) as f32))
                .collect(),
        );

        let decode = dict.get::<TupleVec>(DECODE).unwrap_or(range.clone());

        // Folio: a function of more inputs than a number has bits could not
        // have its samples.
        if sizes.len() > 32 || !keeps(dict, 2 * (encode.len() + decode.len())) {
            return None;
        }

        // Folio: only the samples the function has are read, however much data
        // follows them, and they are kept in one list, which takes four bytes
        // a sample rather than a map's hundred.
        let num_expected_entries = sizes
            .iter()
            .try_fold(range.len(), |i1, i2| i1.checked_mul(*i2 as usize))?;

        let data = {
            let decoded = stream.decoded().ok()?;
            let num_samples = (decoded.len().saturating_mul(8) / usize::from(bits_per_sample))
                .min(num_expected_entries);

            if !dict.charge(num_samples as u64 * 4) {
                return None;
            }

            let mut buf = Vec::with_capacity(num_samples);
            let mut reader = BitReader::new(&decoded);

            while buf.len() < num_samples
                && let Some(data) = reader.read(bits_per_sample)
            {
                buf.push(data);
            }

            buf
        };

        if data.len() != num_expected_entries {
            warn!("Type0 function didn't have the expected number of sample entries.");
        }

        let table = Table {
            data,
            sizes: sizes.clone(),
            n: range.len(),
        };

        Some(Self {
            sizes,
            clamper,
            range,
            bits_per_sample,
            table,
            encode,
            decode,
        })
    }

    /// What an evaluation costs: a step for every corner of a cell of the
    /// grid (Folio).
    pub(super) fn cost(&self) -> u64 {
        let inputs = self.sizes.len() as u64;
        let step = 1 + inputs / 4 + self.range.len() as u64 / 8;
        step.saturating_mul(1 << inputs)
    }

    /// Evaluate a type 0 function with the given input.
    pub(crate) fn eval(&self, mut input: Values) -> Option<Values> {
        if input.len() != self.sizes.len() {
            warn!("wrong number of arguments for sampled function");

            return None;
        }

        self.clamper.clamp_input(&mut input);

        let mut key = input;

        for (((x, domain), encode), size) in key
            .iter_mut()
            .zip(self.clamper.domain.iter())
            .zip(self.encode.iter())
            .zip(self.sizes.iter())
        {
            *x = interpolate(*x, domain.0, domain.1, encode.0, encode.1);
            *x = x.max(0.0).min(*size as f32 - 1.0);
        }

        let in_prev = key.iter().map(|v| v.floor() as u32).collect::<IntVec>();
        let in_next = key.iter().map(|v| v.ceil() as u32).collect::<IntVec>();

        let interpolator = Interpolator::new(
            key.clone().to_smallvec(),
            in_prev,
            in_next,
            self.range.len(),
        );

        let interpolated = interpolator.interpolate(&self.table)?;

        let mut out = interpolated
            .iter()
            .zip(self.decode.iter())
            .map(|(x, decode)| {
                interpolate(
                    *x,
                    0.0,
                    (2_u32.pow(self.bits_per_sample as u32) - 1) as f32,
                    decode.0,
                    decode.1,
                )
            })
            .collect::<SmallVec<_>>();

        self.clamper.clamp_output(&mut out);

        Some(out)
    }
}

type FloatVec = SmallVec<[f32; 4]>;
type IntVec = SmallVec<[u32; 4]>;

// See <https://github.com/apache/pdfbox/blob/bb778d4784f354c36ce032e91a0cee2169a4c598/pdfbox/src/main/java/org/apache/pdfbox/pdmodel/common/function/PDFunctionType0.java#L252>
struct Interpolator {
    input: FloatVec,
    in_prev: IntVec,
    in_next: IntVec,
    out_len: usize,
}

impl Interpolator {
    fn new(input: FloatVec, in_prev: IntVec, in_next: IntVec, out_len: usize) -> Self {
        Self {
            input,
            in_prev,
            in_next,
            out_len,
        }
    }

    fn interpolate(&self, table: &Table) -> Option<FloatVec> {
        self.interpolate_inner(smallvec![0; self.input.len()], 0, table)
    }

    fn interpolate_inner(&self, mut coord: IntVec, step: usize, table: &Table) -> Option<FloatVec> {
        if step == self.input.len() - 1 {
            if self.in_prev[step] == self.in_next[step] {
                coord[step] = self.in_prev[step];

                Some(table.get(&coord)?.iter().map(|n| *n as f32).collect())
            } else {
                coord[step] = self.in_prev[step];
                let val1 = table.get(&coord)?;
                coord[step] = self.in_next[step];
                let val2 = table.get(&coord)?;
                let mut out = smallvec![0.0; self.out_len];

                for i in 0..self.out_len {
                    out[i] = interpolate(
                        self.input[step],
                        self.in_prev[step] as f32,
                        self.in_next[step] as f32,
                        val1[i] as f32,
                        val2[i] as f32,
                    );
                }

                Some(out)
            }
        } else if self.in_prev[step] == self.in_next[step] {
            coord[step] = self.in_prev[step];
            self.interpolate_inner(coord, step + 1, table)
        } else {
            coord[step] = self.in_prev[step];
            let val1 = self.interpolate_inner(coord.clone(), step + 1, table)?;
            coord[step] = self.in_next[step];
            let val2 = self.interpolate_inner(coord, step + 1, table)?;

            let mut out = smallvec![0.0; self.out_len];

            for i in 0..self.out_len {
                out[i] = interpolate(
                    self.input[step],
                    self.in_prev[step] as f32,
                    self.in_next[step] as f32,
                    val1[i],
                    val2[i],
                );
            }

            Some(out)
        }
    }
}

/// The samples of a function (Folio): `n` values for each point of its
/// grid, whose first dimension varies fastest.
#[derive(Debug)]
struct Table {
    data: Vec<u32>,
    sizes: IntVec,
    n: usize,
}

impl Table {
    /// The values at a point of the grid, or `None` past the data.
    fn get(&self, point: &[u32]) -> Option<&[u32]> {
        let mut index = 0_usize;
        let mut stride = 1_usize;
        for (at, size) in point.iter().zip(&self.sizes) {
            index = index.checked_add((*at as usize).checked_mul(stride)?)?;
            stride = stride.checked_mul(*size as usize)?;
        }
        let start = index.checked_mul(self.n)?;
        self.data.get(start..start.checked_add(self.n)?)
    }
}
