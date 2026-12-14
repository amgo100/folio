//! Property tests: undo and redo restore the text byte for byte.

use folio_edit::Buffer;
use proptest::prelude::*;

use crate::{open, schemas};

/// One edit of a random kind at a random place.
#[derive(Debug, Clone)]
enum Op {
    Source(usize, usize, String),
    Text(usize, String),
    Split(usize),
}

fn op() -> impl Strategy<Value = Op> {
    let text = "[a-z #*_\\[\\]$=\\-+\\\\ż.]{0,6}";
    prop_oneof![
        (any::<usize>(), 0usize..8, text).prop_map(|(a, n, t)| Op::Source(a, n, t)),
        (any::<usize>(), text).prop_map(|(a, t)| Op::Text(a, t)),
        any::<usize>().prop_map(Op::Split),
    ]
}

/// A char boundary of `text` picked by `seed`.
fn boundary(text: &str, seed: usize) -> usize {
    let bounds: Vec<usize> = (0..=text.len())
        .filter(|&i| text.is_char_boundary(i))
        .collect();
    bounds[seed % bounds.len()]
}

fn run(buffer: &mut Buffer, op: &Op) {
    let text = buffer.text().to_owned();
    // Refused operations are fine: they must leave the text as it was.
    let _ = buffer.transact(&schemas(), "op", |tx| match op {
        Op::Source(at, len, t) => {
            let start = boundary(&text, *at);
            let end = boundary(&text[start..], *len % (text.len() - start + 1)) + start;
            tx.edit_source(start..end, t)
        }
        Op::Text(at, t) => tx.insert_text(boundary(&text, *at), t),
        Op::Split(at) => tx.split_block(boundary(&text, *at)),
    });
}

proptest! {
    #[test]
    fn undo_and_redo_are_exact(
        start in "[a-z #*_\\[\\]\n=\\-]{0,30}",
        ops in proptest::collection::vec(op(), 1..12),
    ) {
        let mut buffer = open(&start);
        let mut texts = vec![buffer.text().to_owned()];
        for op in &ops {
            let before = buffer.text().to_owned();
            let steps = buffer.can_undo();
            run(&mut buffer, op);
            if buffer.text() != before || buffer.can_undo() != steps {
                texts.push(buffer.text().to_owned());
            }
        }
        let end = buffer.text().to_owned();
        for text in texts.iter().rev().skip(1) {
            buffer.undo().unwrap();
            prop_assert_eq!(buffer.text(), text.as_str());
        }
        prop_assert!(!buffer.can_undo());
        prop_assert!(!buffer.is_modified());
        for text in texts.iter().skip(1) {
            buffer.redo().unwrap();
            prop_assert_eq!(buffer.text(), text.as_str());
        }
        prop_assert_eq!(buffer.text(), end.as_str());
        // A fresh parse of the text agrees with the incrementally edited tree.
        prop_assert!(buffer.source().root().spanless_eq(&folio_syntax::parse(&end)));
    }
}
