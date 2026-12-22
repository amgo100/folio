//! The hasher for hashes kept in memory ([`Fx`]), below the stages that
//! use it, so that style and layout share it without depending on each
//! other.

use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;

/// A hash map for lookups on hot paths: foldhash, several times faster
/// than std's SipHash on short keys, seeded at random for each map as
/// std's maps are, as `eval::value`'s key index is (#841). Its `fast`
/// variant resists only crafted collisions that do not depend on the seed;
/// keys from a document can at worst slow that document's own build, as a
/// large document can. Like a std map, it is never iterated where the
/// order could reach an output (#647).
pub(crate) type FastMap<K, V> = std::collections::HashMap<K, V, foldhash::fast::RandomState>;

/// A hasher for the 64-bit hashes that stand for a script's values, its
/// closures and its calls (`eval::value::LazyHash`): foldhash's `quality`
/// variant, several times faster than SipHash on the short writes values
/// make, and as unlikely to collide by chance.
///
/// Its key is chosen once per process, at random as far as foldhash finds
/// entropy: on a native target a script cannot be written to make values
/// collide, which would let its calls go uncounted against the limits of
/// evaluation; a WebAssembly module, which has no clock or address
/// randomisation, may get the same key each time it starts, as SipHash
/// with its fixed key did everywhere. Every hash of one process agrees, and
/// two processes' may not: such a hash is only compared within a process,
/// and never reaches an output or an order that shows (SPEC §2.4).
pub(crate) fn keyed() -> impl Hasher {
    static KEY: OnceLock<foldhash::quality::RandomState> = OnceLock::new();
    KEY.get_or_init(Default::default).build_hasher()
}

/// A fast hasher for hashes kept in memory, such as change detection and
/// lookup keys, never written out: each word is mixed in by a rotation,
/// an exclusive or and a multiplication by an odd constant, as rustc's
/// `FxHasher` does, from a state that is not zero. Each step is a
/// bijection of the state for a given word and of the word for a given
/// state, so two inputs of the same shape that differ in one word always
/// hash differently; bytes are mixed in with their length, so byte strings
/// of different lengths do not run together.
#[derive(Debug, Copy, Clone)]
pub(crate) struct Fx(u64);

impl Default for Fx {
    fn default() -> Self {
        Self(0x243f_6a88_85a3_08d3)
    }
}

impl Fx {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(Self::K);
    }
}

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        self.mix(bytes.len() as u64);
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.mix(u64::from_le_bytes(chunk.try_into().expect("eight bytes")));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut word = [0; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.mix(u64::from_le_bytes(word));
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.mix(u64::from(n));
    }

    fn write_u16(&mut self, n: u16) {
        self.mix(u64::from(n));
    }

    fn write_u32(&mut self, n: u32) {
        self.mix(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.mix(n);
    }

    fn write_usize(&mut self, n: usize) {
        self.mix(n as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyed_hashers_of_one_process_agree() {
        let hash = |bytes: &[u8]| {
            let mut hasher = keyed();
            hasher.write(bytes);
            hasher.finish()
        };
        assert_eq!(hash(b"marks"), hash(b"marks"));
        let here = hash(b"marks");
        let there = std::thread::spawn(move || {
            let mut hasher = keyed();
            hasher.write(b"marks");
            hasher.finish()
        });
        assert_eq!(there.join().unwrap(), here);
        assert_ne!(hash(b"marks"), hash(b"parts"));
    }
}
