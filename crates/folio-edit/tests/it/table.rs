//! The table commands' operations on a grid's pipe rows: rows and
//! columns inserted and deleted, `column-tracks` kept in step and the
//! pipes aligned, each with undo back to the bytes before.

use folio_edit::{Buffer, EditError, Transaction};

use crate::{open, schemas};

fn check(
    text: &str,
    expected: &str,
    f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
) {
    let mut buffer = open(text);
    buffer.transact(&schemas(), "test", f).unwrap();
    assert_eq!(buffer.text(), expected);
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), text);
}

fn refused(text: &str, f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>) -> EditError {
    let mut buffer: Buffer = open(text);
    let error = buffer.transact(&schemas(), "test", f).unwrap_err();
    assert_eq!(buffer.text(), text);
    error
}

const GRID: &str =
    "#grid(column-tracks: (auto, 1fr))[\n  | Length | Period |\n  |---|---|\n  | 1.2 | 2.2 |\n]\n";

#[test]
fn a_row_goes_below_or_above_with_aligned_pipes() {
    let at = GRID.find("1.2").unwrap();
    let mut buffer = open(GRID);
    buffer
        .transact(&schemas(), "test", |tx| tx.insert_row(at, true))
        .unwrap();
    let below = buffer.text().to_string();
    let lines: Vec<&str> = below.lines().collect();
    assert_eq!(lines.len(), 6, "{below}");
    assert!(lines[3].contains("1.2"), "{below}");
    assert!(lines[4].trim_start().starts_with('|'), "{below}");
    assert!(
        lines[4].chars().filter(|&c| c == '|').count() == 3,
        "{below}"
    );
    assert!(
        lines[4].trim_matches(|c| c == ' ' || c == '|').is_empty(),
        "{below}"
    );
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), GRID);
    buffer
        .transact(&schemas(), "test", |tx| tx.insert_row(at, false))
        .unwrap();
    let above: Vec<String> = buffer.text().lines().map(str::to_owned).collect();
    assert!(above[4].contains("1.2"), "{above:?}");
    assert!(
        above[3].trim_matches(|c| c == ' ' || c == '|').is_empty(),
        "{above:?}"
    );
}

#[test]
fn a_row_is_deleted_with_its_line() {
    let at = GRID.find("1.2").unwrap();
    check(
        GRID,
        "#grid(column-tracks: (auto, 1fr))[\n  | Length | Period |\n  |---|---|\n]\n",
        |tx| tx.delete_row(at),
    );
    // The `|---|` line is no row to delete.
    let line = GRID.find("---").unwrap();
    assert_eq!(
        refused(GRID, |tx| tx.delete_row(line)),
        EditError::NotInTable(line)
    );
}

#[test]
fn a_column_goes_into_every_row_and_the_tracks() {
    let at = GRID.find("Period").unwrap();
    let mut buffer = open(GRID);
    buffer
        .transact(&schemas(), "test", |tx| tx.insert_column(at, true))
        .unwrap();
    let text = buffer.text().to_string();
    assert!(text.contains("(auto, 1fr, auto)"), "{text}");
    for line in text.lines().filter(|l| l.trim_start().starts_with('|')) {
        assert_eq!(line.matches('|').count(), 4, "{text}");
    }
    assert_eq!(text.matches("---").count(), 3, "{text}");
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), GRID);
    // Left of the first column, and the count of a number of tracks.
    let counted = "#grid(column-tracks: 2)[\n  | a | b |\n]\n";
    check(
        counted,
        "#grid(column-tracks: 3)[\n  || a | b |\n]\n",
        |tx| tx.insert_column(counted.find("| a").unwrap() + 2, false),
    );
}

#[test]
fn a_column_is_deleted_from_every_row_and_the_tracks() {
    let at = GRID.find("Length").unwrap();
    check(
        GRID,
        "#grid(column-tracks: (1fr,))[\n  | Period |\n  |---|\n  | 2.2    |\n]\n",
        |tx| tx.delete_column(at),
    );
    let at = GRID.find("2.2").unwrap();
    check(
        GRID,
        "#grid(column-tracks: (auto,))[\n  | Length |\n  |---|\n  | 1.2    |\n]\n",
        |tx| tx.delete_column(at),
    );
    // A grid's last column stays.
    let one = "#grid[\n  | a |\n]\n";
    let at = one.find(" a").unwrap() + 1;
    assert!(matches!(
        refused(one, |tx| tx.delete_column(at)),
        EditError::TableSpans(_)
    ));
}

#[test]
fn rows_in_loops_and_spanning_cells_are_refused() {
    let looped = "#grid[\n  | a | b |\n  #for x in (1, 2) [\n    | #x | y |\n  ]\n]\n";
    let at = looped.find("#x").unwrap() + 1;
    assert_eq!(
        refused(looped, |tx| tx.insert_row(at, true)),
        EditError::NotInTable(at)
    );
    // A column reaches the loop's row too: it is written once for every run.
    let mut buffer = open(looped);
    buffer
        .transact(&schemas(), "test", |tx| {
            tx.insert_column(looped.find('b').unwrap(), true)
        })
        .unwrap();
    assert!(buffer.text().contains("| #x | y ||"), "{}", buffer.text());
    let spans = "#grid[\n  | #cell(colspan: 2)[a] |\n  | b | c |\n]\n";
    let at = spans.find(" c").unwrap() + 1;
    assert!(matches!(
        refused(spans, |tx| tx.insert_column(at, true)),
        EditError::TableSpans(_)
    ));
    let outside = "Plain text.";
    assert_eq!(
        refused(outside, |tx| tx.insert_row(2, true)),
        EditError::NotInTable(2)
    );
}

#[test]
fn a_row_with_one_pipe_has_no_columns_to_change() {
    let text = "#grid(column-tracks: 1)[\n  | a\n]\n";
    let at = text.find('a').unwrap();
    for right in [Some(true), Some(false), None] {
        let error = refused(text, |tx| match right {
            Some(right) => tx.insert_column(at, right),
            None => tx.delete_column(at),
        });
        assert!(
            matches!(error, EditError::TableSpans(_) | EditError::NotInTable(_)),
            "{error:?}"
        );
    }
}
