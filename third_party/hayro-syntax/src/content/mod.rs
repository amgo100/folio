/*!
PDF content operators.

This module provides facilities to read and interpret PDF content streams using
high-level types.

```
use hayro_syntax::object::Number;
use hayro_syntax::content::*;
use hayro_syntax::content::ops::*;

let content_stream = b"1 0 0 -1 0 200 cm
0 1.0 0 rg
0 0 m
200 0 l
200 200 l
0 200 l
h
f";

let mut iter = TypedIter::new(content_stream);
assert!(matches!(iter.next(), Some(TypedInstruction::Transform(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::NonStrokeColorDeviceRgb(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::MoveTo(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::LineTo(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::LineTo(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::LineTo(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::ClosePath(_))));
assert!(matches!(iter.next(), Some(TypedInstruction::FillPathNonZero(_))));
```
*/

// Folio: the search for the end of an inline image is bounded (`Search`).

#[allow(missing_docs)]
pub mod ops;

use crate::Limits;
use crate::content::ops::TypedInstruction;
use crate::object;
use crate::object::dict::InlineImageDict;
use crate::object::name::{Name, skip_name_like};
use crate::object::{Array, Null, Number, Object, Stream};
use crate::reader::Reader;
use crate::reader::{Readable, ReaderContext, ReaderExt, Skippable};
use crate::trivia::is_white_space_character;
use core::array;
use core::fmt::{Debug, Formatter};
use core::ops::Deref;
use smallvec::SmallVec;

// 6 operands are used for example for ctm or cubic curves,
// but anything above should be pretty rare (only for example for
// DeviceN color spaces, or invalid PDF files). So we settle on 10.
const OPERANDS_THRESHOLD: usize = 10;

impl Debug for Operator<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0.as_str())
    }
}

/// A content stream operator.
#[derive(Clone, PartialEq)]
pub struct Operator<'a>(Name<'a>);

impl Deref for Operator<'_> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl Skippable for Operator<'_> {
    fn skip(r: &mut Reader<'_>, _: bool) -> Option<()> {
        skip_name_like(r, false).map(|_| ())
    }
}

impl<'a> Readable<'a> for Operator<'a> {
    fn read(r: &mut Reader<'a>, _: &ReaderContext<'a>) -> Option<Self> {
        let start = r.offset();
        skip_name_like(r, false)?;
        let end = r.offset();
        let data = r.range(start..end)?;

        if data.is_empty() {
            return None;
        }

        Some(Self(Name::new(data)?))
    }
}

/// How deep the search for the end of an inline image reads other inline
/// images that follow it; one deeper ends at its first `EI` (Folio).
const MAX_LOOK_AHEAD: u32 = 8;

/// What reading an operator or a dictionary in that search counts as, in
/// bytes, besides its own (Folio).
const LOOK_COST: u64 = 4096;

/// Searches of a content stream from ever later offsets, each of which reads
/// a byte only once (Folio).
#[derive(Clone)]
struct Next {
    /// Whether the data at an offset is what is looked for.
    is: fn(&[u8]) -> bool,
    /// The last find, or else where the search got to.
    at: usize,
    found: bool,
    /// How many bytes it has read.
    read: u64,
}

impl Next {
    fn new(is: fn(&[u8]) -> bool) -> Self {
        Self {
            is,
            at: 0,
            found: false,
            read: 0,
        }
    }

    /// The first offset in `start..end` with what is looked for. `start` may
    /// not be before that of an earlier call.
    fn find(&mut self, data: &[u8], start: usize, end: usize) -> Option<usize> {
        if self.at < start {
            self.at = start;
            self.found = false;
        }
        let end = end.min(data.len());
        while !self.found && self.at < end {
            self.read += 1;
            if (self.is)(&data[self.at..]) {
                self.found = true;
            } else {
                self.at += 1;
            }
        }
        (self.found && self.at < end).then_some(self.at)
    }

    /// Starts the next search at `start` or after.
    fn pass(&mut self, start: usize) {
        if self.at < start {
            self.at = start;
            self.found = false;
        }
    }
}

/// What the searches for the ends of a stream's inline images have found
/// (Folio).
#[derive(Clone)]
struct Search {
    /// The `EI` an image may end at.
    end: Next,
    /// The first `EI` after that.
    end_after: Next,
    /// The first byte that is not ASCII after it.
    binary: Next,
    /// The first `EI` after that byte.
    end_binary: Next,
    /// The first `BI` after the image, and the last that was followed by a
    /// dictionary.
    image: Next,
    valid_image: Option<usize>,
}

impl Default for Search {
    fn default() -> Self {
        let end: fn(&[u8]) -> bool = |data| data.starts_with(b"EI");
        Self {
            end: Next::new(end),
            end_after: Next::new(end),
            binary: Next::new(|data| data.first().is_some_and(|byte| !byte.is_ascii())),
            end_binary: Next::new(end),
            image: Next::new(|data| data.starts_with(b"BI")),
            valid_image: None,
        }
    }
}

impl Search {
    /// How many bytes the searches have read.
    fn read(&self) -> u64 {
        [
            &self.end,
            &self.end_after,
            &self.binary,
            &self.end_binary,
            &self.image,
        ]
        .iter()
        .map(|next| next.read)
        .sum()
    }
}

/// An iterator over operators in the PDF content streams, providing raw access to the instructions.
#[derive(Clone)]
pub struct UntypedIter<'a> {
    reader: Reader<'a>,
    stack: Stack<'a>,
    operator: Option<Operator<'a>>,
    // Folio: what finding the ends of inline images may take, and has found.
    limits: Limits,
    search: Search,
    depth: u32,
}

impl<'a> UntypedIter<'a> {
    /// Create a new untyped iterator.
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            reader: Reader::new(data),
            stack: Stack::new(),
            operator: None,
            limits: Limits::NONE,
            search: Search::default(),
            depth: 0,
        }
    }

    /// An iterator that counts what it reads to find the ends of inline
    /// images towards a file's limits, and ends when that is more than the
    /// file may take (Folio).
    pub(crate) fn limited(data: &'a [u8], limits: Limits) -> Self {
        Self {
            limits,
            ..Self::new(data)
        }
    }

    /// Whether an inline image ends at an `EI` before the offset `start`
    /// (Folio).
    ///
    /// Note that there is a possibility that the encoded stream data
    /// contains the "EI" operator as part of the data, in which case we
    /// cannot confidently know whether we have hit the actual end of the
    /// stream. See also <https://github.com/pdf-association/pdf-issues/issues/543>
    /// PDF 2.0 does have a `/Length` attribute we can read, but since it's relatively
    /// new we don't bother trying to read it.
    ///
    /// The release searched the rest of the stream for each `EI`; here every
    /// search goes on from where the last one ended.
    fn ends_here(&mut self, start: usize) -> bool {
        let data = self.reader.data;

        let Some(next_end) = self.search.end_after.find(data, start, usize::MAX) else {
            return true;
        };
        // Possibly another inline image, if so, the previously found "EI"
        // is indeed the end of data.
        if self.next_image(start, next_end).is_some() {
            return true;
        }
        // If there is any binary data in-between, we for sure
        // have not reached the end.
        if self.search.binary.find(data, start, next_end).is_some() {
            return false;
        }
        // Otherwise, the only possibility that we reached an "EI", even though
        // the previous one was valid, is that it's part of a string in the
        // content stream that follows the inline image.
        if !self.content_follows(start) {
            return false;
        }
        // And there may be no binary data before any later "EI" either, up to
        // the next inline image.
        let end = self.next_image(start, usize::MAX).unwrap_or(usize::MAX);
        match self.search.binary.find(data, start, end) {
            Some(binary) => self.search.end_binary.find(data, binary, end).is_none(),
            None => true,
        }
    }

    /// The first inline image with a dictionary that starts in
    /// `start..end` (Folio).
    fn next_image(&mut self, start: usize, end: usize) -> Option<usize> {
        let mut from = start;
        loop {
            let at = self.search.image.find(self.reader.data, from, end)?;
            if self.search.valid_image != Some(at) {
                let mut reader = Reader::new(self.reader.data.get(at + 2..)?);
                let valid = reader
                    .read_without_context::<InlineImageDict<'_>>()
                    .is_some();
                if !self.limits.charge(LOOK_COST + 4 * reader.scanned()) {
                    return None;
                }
                if !valid {
                    from = at + 1;
                    // Not looked at again.
                    self.search.image.pass(from);
                    continue;
                }
                self.search.valid_image = Some(at);
            }
            return Some(at);
        }
    }

    /// Whether the data from `start` on reads as a content stream: it should
    /// be valid to interpret it as one, and there should be at least one
    /// text-related operator that can be parsed correctly (Folio).
    fn content_follows(&self, start: usize) -> bool {
        // An inline image in what follows is searched for its end too.
        if self.depth >= MAX_LOOK_AHEAD {
            return true;
        }
        let Some(tail) = self.reader.data.get(start..) else {
            return false;
        };
        let mut iter = TypedIter::limited(tail, self.limits.clone());
        iter.untyped.depth = self.depth + 1;
        let mut counter = 0;
        let mut scanned = 0;

        loop {
            let found = match iter.next() {
                None => Some(false),
                // If we have read more than 20 valid operators, it should be
                // safe to assume that we are in a content stream, so abort
                // early. The only situation where this could reasonably
                // be violated is if we have 20 subsequent instances of
                // q/Q in the image data, which seems very unlikely.
                Some(_) if counter >= 20 => Some(true),
                // Now it should be safe to assume that the
                // previous `EI` was the correct one.
                Some(
                    TypedInstruction::NextLineAndShowText(_)
                    | TypedInstruction::ShowText(_)
                    | TypedInstruction::ShowTexts(_)
                    | TypedInstruction::ShowTextWithParameters(_),
                ) => Some(true),
                Some(_) => None,
            };
            counter += 1;

            let now = iter.untyped.reader.scanned() + iter.untyped.search.read();
            if !self.limits.charge(LOOK_COST + now.saturating_sub(scanned)) {
                return false;
            }
            scanned = now;
            if let Some(found) = found {
                return found;
            }
        }
    }

    /// Create a new empty untyped iterator.
    pub fn empty() -> Self {
        Self {
            reader: Reader::new(&[]),
            stack: Stack::new(),
            operator: None,
            limits: Limits::NONE,
            search: Search::default(),
            depth: 0,
        }
    }

    /// Return the next instruction.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<Instruction<'_, 'a>> {
        self.stack.clear();
        self.operator = None;

        self.reader.skip_white_spaces_and_comments();

        while !self.reader.at_end() {
            // I believe booleans/null never appear as an operator?
            if matches!(
                self.reader.peek_byte()?,
                b'/' | b'.' | b'+' | b'-' | b'0'..=b'9' | b'[' | b'<' | b'('
            ) {
                // See issue 994. In all sane scenarios, if the next byte is a number
                // it has to be an operand (a number). However, it's possible that
                // the number is followed by a regular character, in which case it
                // should behave more like an operator (even though there exists
                // no operator that starts with a number). In order to preserve
                // similar behavior to Acrobat and Chromium, we try to consume
                // such an operator and then simply skip it.
                if let Some(object) = self.reader.read_without_context::<Object<'_>>() {
                    self.stack.push(object)?;
                } else if self.reader.read_without_context::<Operator<'_>>().is_some() {
                    self.stack.clear();
                } else {
                    return None;
                }
            } else {
                let operator = match self.reader.read_without_context::<Operator<'_>>() {
                    Some(o) => o,
                    None => {
                        warn!("failed to read operator in content stream");

                        self.reader.jump_to_end();
                        return None;
                    }
                };

                // Inline images need special casing...
                if operator.as_ref() == b"BI" {
                    // The ID operator will already be consumed by this.
                    let inline_dict = self.reader.read_without_context::<InlineImageDict<'_>>()?;
                    let dict = inline_dict.get_dict().clone();

                    // One whitespace after "ID".
                    self.reader.read_white_space()?;

                    let stream_data = self.reader.tail()?;
                    let start_offset = self.reader.offset();

                    'outer: while let Some(at) =
                        self.search
                            .end
                            .find(self.reader.data, self.reader.offset(), usize::MAX)
                    {
                        self.reader.read_bytes(at - self.reader.offset())?;

                        if self.reader.peek_bytes(2) == Some(b"EI") {
                            // If the following character is not a whitespace character, then we are in a ASCII-85 stream.
                            if self
                                .reader
                                .peek_bytes(3)
                                .is_some_and(|b| !is_white_space_character(b[2]))
                            {
                                self.reader.read_bytes(3)?;

                                continue;
                            }

                            let end_offset = self.reader.offset() - start_offset;
                            let image_data = &stream_data[..end_offset];

                            let stream = Stream::new(image_data, dict.clone());

                            // Folio: `ends_here`, in time linear in the
                            // stream's length but for the operators it reads.
                            let after = self.reader.offset() + 2;
                            if !self.ends_here(after) {
                                if self.limits.reached().is_some() {
                                    self.reader.jump_to_end();
                                    return None;
                                }
                                self.reader.read_bytes(2)?;
                                continue 'outer;
                            }

                            self.stack.push(Object::Stream(stream))?;

                            self.reader.read_bytes(2)?;
                            self.reader.skip_white_spaces();

                            break;
                        }
                    }
                }

                self.operator = Some(operator);
                return Some(Instruction {
                    operands: &self.stack,
                    operator: self.operator.as_ref().unwrap(),
                });
            }

            self.reader.skip_white_spaces_and_comments();
        }

        None
    }
}

/// An iterator over PDF content streams that provide access to the instructions
/// in a typed fashion.
#[derive(Clone)]
pub struct TypedIter<'a> {
    untyped: UntypedIter<'a>,
}

impl<'a> TypedIter<'a> {
    /// Create a new typed iterator.
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            untyped: UntypedIter::new(data),
        }
    }

    /// Create a new typed iterator that counts what it reads to find the
    /// ends of inline images towards a file's limits (Folio).
    pub fn limited(data: &'a [u8], limits: Limits) -> Self {
        Self {
            untyped: UntypedIter::limited(data, limits),
        }
    }

    pub(crate) fn from_untyped(untyped: UntypedIter<'a>) -> Self {
        Self { untyped }
    }

    /// Return the next typed instruction.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<TypedInstruction<'_, 'a>> {
        let op = self.untyped.next()?;
        // TODO: Explore whether dispatching can be made more efficient.
        match TypedInstruction::dispatch(&op) {
            Some(op) => Some(op),
            // In case this returns `None`, the content stream is invalid. In case a path-drawing
            // operator was used, let's abort completely, otherwise we might end up drawing random stuff.
            // However, for other operators it could be worth it to just skip it but keep attempting
            // to read other content operators.
            None => {
                if [
                    &b"m"[..],
                    &b"l"[..],
                    &b"c"[..],
                    &b"v"[..],
                    &b"y"[..],
                    &b"h"[..],
                    &b"re"[..],
                ]
                .contains(&op.operator.0.deref())
                {
                    None
                } else {
                    Some(TypedInstruction::Fallback(op.operator))
                }
            }
        }
    }
}

/// An instruction (= operator and its operands) in a content stream.
pub struct Instruction<'b, 'a> {
    /// The stack containing the operands.
    pub operands: &'b Stack<'a>,
    /// The actual operator.
    pub operator: &'b Operator<'a>,
}

impl<'b, 'a> Instruction<'b, 'a> {
    /// An iterator over the operands of the instruction.
    pub fn operands(&self) -> OperandIterator<'b, 'a> {
        OperandIterator::new(self.operands)
    }
}

/// A stack holding the arguments of an operator.
pub struct Stack<'a> {
    // TODO: Explore using an object pool to avoid repeatedly
    // allocating/deallocating objects.
    data: [Object<'a>; OPERANDS_THRESHOLD],
    len: usize,
}

impl<'a> Default for Stack<'a> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> Stack<'a> {
    /// Create a new, empty stack.
    pub fn new() -> Self {
        Self {
            data: array::from_fn(|_| Object::Null(Null)),
            len: 0,
        }
    }

    fn push(&mut self, operand: Object<'a>) -> Option<()> {
        if self.len >= OPERANDS_THRESHOLD {
            return None;
        }

        self.data[self.len] = operand;
        self.len += 1;
        Some(())
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn len(&self) -> usize {
        self.len
    }

    fn as_slice(&self) -> &[Object<'a>] {
        &self.data[..self.len]
    }

    fn get<'b, T>(&'b self, index: usize) -> Option<T>
    where
        T: Operand<'b, 'a>,
    {
        self.as_slice().get(index).and_then(T::from_object)
    }

    fn get_all<'b, T>(&'b self) -> Option<SmallVec<[T; OPERANDS_THRESHOLD]>>
    where
        T: Operand<'b, 'a>,
    {
        let mut operands = SmallVec::new();

        for op in self.as_slice() {
            let converted = T::from_object(op)?;
            operands.push(converted);
        }

        Some(operands)
    }
}

impl Debug for Stack<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

impl Clone for Stack<'_> {
    fn clone(&self) -> Self {
        let mut stack = Self::new();
        for item in self.as_slice() {
            stack.push(item.clone()).unwrap();
        }
        stack
    }
}

impl PartialEq for Stack<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

trait Operand<'b, 'a>: Sized {
    fn from_object(object: &'b Object<'a>) -> Option<Self>;
}

impl<'b, 'a> Operand<'b, 'a> for Number {
    fn from_object(object: &'b Object<'a>) -> Option<Self> {
        match object {
            Object::Number(n) => Some(*n),
            _ => None,
        }
    }
}

impl<'b, 'a> Operand<'b, 'a> for &'b object::String<'a> {
    fn from_object(object: &'b Object<'a>) -> Option<Self> {
        match object {
            Object::String(s) => Some(s),
            _ => None,
        }
    }
}

impl<'b, 'a> Operand<'b, 'a> for &'b Name<'a> {
    fn from_object(object: &'b Object<'a>) -> Option<Self> {
        match object {
            Object::Name(n) => Some(n),
            _ => None,
        }
    }
}

impl<'b, 'a> Operand<'b, 'a> for &'b Array<'a> {
    fn from_object(object: &'b Object<'a>) -> Option<Self> {
        match object {
            Object::Array(a) => Some(a),
            _ => None,
        }
    }
}

impl<'b, 'a> Operand<'b, 'a> for &'b Stream<'a> {
    fn from_object(object: &'b Object<'a>) -> Option<Self> {
        match object {
            Object::Stream(s) => Some(s),
            _ => None,
        }
    }
}

impl<'b, 'a> Operand<'b, 'a> for &'b Object<'a> {
    fn from_object(object: &'b Object<'a>) -> Option<Self> {
        Some(object)
    }
}

/// An iterator over the operands of an operator.
pub struct OperandIterator<'b, 'a> {
    stack: &'b Stack<'a>,
    cur_index: usize,
}

impl<'b, 'a> OperandIterator<'b, 'a> {
    fn new(stack: &'b Stack<'a>) -> Self {
        Self {
            stack,
            cur_index: 0,
        }
    }
}

impl<'b, 'a> Iterator for OperandIterator<'b, 'a> {
    type Item = &'b Object<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.stack.as_slice().get(self.cur_index) {
            self.cur_index += 1;

            Some(item)
        } else {
            None
        }
    }
}

pub(crate) trait OperatorTrait<'b, 'a>: Sized {
    const OPERATOR: &'static str;

    fn from_stack(stack: &'b Stack<'a>) -> Option<Self>;
}

mod macros {
    macro_rules! op_impl {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr, $n:expr, |$stack:ident : $stack_ty:ty| $body:block) => {
            impl<'b, 'a> OperatorTrait<'b, 'a> for $t$(<$($l),+>)? {
                const OPERATOR: &'static str = $e;

                #[inline(always)]
                fn from_stack($stack: $stack_ty) -> Option<Self> {
                    $body.or_else(|| {
                        warn!("failed to convert operands for operator {}", Self::OPERATOR);

                        None
                    })
                }
            }

            impl<'b, 'a> From<$t$(<$($l),+>)?> for TypedInstruction<'b, 'a> {
                fn from(value: $t$(<$($l),+>)?) -> Self {
                    TypedInstruction::$t(value)
                }
            }

            impl<'b, 'a> TryFrom<TypedInstruction<'b, 'a>> for $t$(<$($l),+>)? {
                type Error = ();

                fn try_from(value: TypedInstruction<'b, 'a>) -> core::result::Result<Self, Self::Error> {
                    match value {
                        TypedInstruction::$t(e) => Ok(e),
                        _ => Err(())
                    }
                }
            }
        };
    }

    // The `shift` parameter will always be 0 in valid PDFs. The purpose of the parameter is
    // so that in case there are garbage operands in the content stream, we prefer to use
    // the operands that are closer to the operator instead of the values at the bottom
    // of the stack.

    macro_rules! op0 {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, 0, |_stack: &'b Stack<'a>| {
                Some(Self)
            });
        }
    }

    macro_rules! op1 {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, 1, |stack: &'b Stack<'a>| {
                let shift = stack.len().saturating_sub(1);
                Some(Self(stack.get(0 + shift)?))
            });
        }
    }

    macro_rules! op_all {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, u8::MAX as usize, |stack: &'b Stack<'a>| {
                Some(Self(stack.get_all()?))
            });
        }
    }

    macro_rules! op2 {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, 2, |stack: &'b Stack<'a>| {
                let shift = stack.len().saturating_sub(2);
                Some(Self(stack.get(0 + shift)?, stack.get(1 + shift)?))
            });
        }
    }

    macro_rules! op3 {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, 3, |stack: &'b Stack<'a>| {
                let shift = stack.len().saturating_sub(3);
                Some(Self(stack.get(0 + shift)?, stack.get(1 + shift)?,
                stack.get(2 + shift)?))
            });
        }
    }

    macro_rules! op4 {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, 4, |stack: &'b Stack<'a>| {
               let shift = stack.len().saturating_sub(4);
            Some(Self(stack.get(0 + shift)?, stack.get(1 + shift)?,
            stack.get(2 + shift)?, stack.get(3 + shift)?))
            });
        }
    }

    macro_rules! op6 {
        ($t:ident $(<$($l:lifetime),+>)?, $e:expr) => {
            crate::content::macros::op_impl!($t$(<$($l),+>)?, $e, 6, |stack: &'b Stack<'a>| {
                let shift = stack.len().saturating_sub(6);
            Some(Self(stack.get(0 + shift)?, stack.get(1 + shift)?,
            stack.get(2 + shift)?, stack.get(3 + shift)?,
            stack.get(4 + shift)?, stack.get(5 + shift)?))
            });
        }
    }

    pub(crate) use op_all;
    pub(crate) use op_impl;
    pub(crate) use op0;
    pub(crate) use op1;
    pub(crate) use op2;
    pub(crate) use op3;
    pub(crate) use op4;
    pub(crate) use op6;
}
