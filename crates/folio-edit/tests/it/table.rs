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
    // A list sets its rows once for each instance.
    let listed = "#grid[\n  #list-of(question)[\n    | x | y |\n  ]\n]\n";
    let at = listed.find("x |").unwrap() + 1;
    assert_eq!(
        refused(listed, |tx| tx.insert_row(at, true)),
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

const CELLS: &str =
    "#grid(column-tracks: 3)[\n  | a | b | c |\n  | d | e | f |\n  | g | h | i |\n]\n";

fn merged(text: &str, from: &str, to: &str) -> String {
    let find = |s: &str| {
        text.find(&format!("| {s}"))
            .map_or_else(|| text.find(s).unwrap(), |i| i + 2)
    };
    let (start, end) = (find(from), find(to));
    let mut buffer = open(text);
    buffer
        .transact(&schemas(), "test", |tx| tx.merge_cells(start, end))
        .unwrap();
    let out = buffer.text().to_string();
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), text);
    out
}

fn split(text: &str, at: &str) -> String {
    let at = text
        .find(&format!("| {at}"))
        .map_or_else(|| text.find(at).unwrap(), |i| i + 2);
    let mut buffer = open(text);
    buffer
        .transact(&schemas(), "test", |tx| tx.split_cell(at))
        .unwrap();
    let out = buffer.text().to_string();
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), text);
    out
}

fn squeeze(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn cells_in_a_row_merge_into_one_that_spans_them() {
    let out = merged(CELLS, "a", "b");
    assert_eq!(
        squeeze(&out),
        "#grid(column-tracks: 3)[\n| #cell(colspan: 2)[a b] | c |\n| d | e | f |\n| g | h | i |\n]"
    );
    assert_eq!(
        squeeze(&split(&out, "#cell")),
        squeeze(&CELLS.replace("| b |", "| |").replace("| a |", "| a b |"))
    );
}

#[test]
fn a_rectangle_of_cells_merges_and_splits_back_into_places() {
    let out = merged(CELLS, "e", "i");
    assert_eq!(
        squeeze(&out),
        "#grid(column-tracks: 3)[\n| a | b | c |\n| d | #cell(colspan: 2, rowspan: 2)[e f h i] |\n| g |\n]"
    );
    assert_eq!(
        squeeze(&split(&out, "#cell")),
        "#grid(column-tracks: 3)[\n| a | b | c |\n| d | e f h i | |\n| g | | |\n]"
    );
}

#[test]
fn a_merge_grows_to_take_in_the_cells_it_cuts() {
    let spanning = merged(CELLS, "b", "f");
    assert_eq!(
        squeeze(&spanning),
        "#grid(column-tracks: 3)[\n| a | #cell(colspan: 2, rowspan: 2)[b c e f] |\n| d |\n| g | h | i |\n]"
    );
    // From `a` to the spanning cell: every place of the first two rows.
    let out = merged(&spanning, "a", "#cell");
    assert_eq!(
        squeeze(&out),
        "#grid(column-tracks: 3)[\n| #cell(colspan: 3, rowspan: 2)[a b c e f d] |\n|\n| g | h | i |\n]"
    );
}

#[test]
fn a_cell_of_one_place_or_across_runs_is_refused() {
    let at = CELLS.find("| e").unwrap() + 2;
    assert!(matches!(
        refused(CELLS, |tx| tx.split_cell(at)),
        EditError::TableCells(_)
    ));
    assert!(matches!(
        refused(CELLS, |tx| tx.merge_cells(at, at)),
        EditError::TableCells(_)
    ));
    let runs = "#grid[\n  | a | b |\n\n  | c | d |\n]\n";
    let (a, d) = (runs.find("| a").unwrap() + 2, runs.find("| d").unwrap() + 2);
    let error = refused(runs, |tx| tx.merge_cells(a, d));
    assert!(matches!(error, EditError::TableCells(_)), "{error:?}");
    let computed = "#grid[\n  | #cell(colspan: n)[a] | b |\n]\n";
    let b = computed.find('b').unwrap();
    assert!(matches!(
        refused(computed, |tx| tx.merge_cells(b, b + 1)),
        EditError::TableCells(_)
    ));
}

#[test]
fn a_spanning_cell_keeps_its_other_fields() {
    let text = "#grid[\n  | #cell(fill: red, colspan: 2)[x] |\n  | a | b |\n]\n";
    let out = split(text, "x");
    assert!(squeeze(&out).contains("| #cell(fill: red)[x] | |"), "{out}");
}

#[test]
fn text_is_typed_into_an_empty_cell() {
    // One space in, where the empty cell's caret stop stands (#160).
    let text = "#grid(column-tracks: (auto, auto))[\n  | a |   |\n  |   |   |\n]\n";
    let at = text.find("a |").unwrap() + 4;
    check(text, &text.replacen("| a |   |", "| a | Q  |", 1), |tx| {
        tx.insert_text(at, "Q")
    });
    let at = text.find("\n  |   |").unwrap() + 5;
    check(text, &text.replacen("\n  |   |", "\n  | b  |", 1), |tx| {
        tx.insert_text(at, "b")
    });
    // Markup's syntax is still escaped there.
    check(text, &text.replacen("| a |   |", "| a | \\#  |", 1), |tx| {
        tx.insert_text(text.find("a |").unwrap() + 4, "#")
    });
    // Text after a row's last pipe would be a cell of its own: refused.
    let end = text.find("|   |\n").unwrap() + 5;
    refused(text, |tx| tx.insert_text(end, "x"));
}

/// A grid whose rows are written without a closing pipe: the text after a
/// row's last pipe is a cell too, as the parser reads it.
const OPEN: &str = "#grid[\n  | a | b | c\n  |---|---|---\n  | d | e | f\n]\n";

#[test]
fn rows_without_a_closing_pipe_count_their_last_cell() {
    let at = OPEN.find('c').unwrap();
    check(
        OPEN,
        "#grid[\n  | a | b |\n  |---|---|\n  | d | e |\n]\n",
        |tx| tx.delete_column(at),
    );
    let at = OPEN.find('b').unwrap();
    check(
        OPEN,
        "#grid[\n  | a | c\n  |---|---\n  | d | f\n]\n",
        |tx| tx.delete_column(at),
    );
    let at = OPEN.find('c').unwrap();
    check(
        OPEN,
        "#grid[\n  | a | b | c ||\n  |---|---|---|---|\n  | d | e | f ||\n]\n",
        |tx| tx.insert_column(at, true),
    );
    check(
        OPEN,
        "#grid[\n  | a | b || c\n  |---|---|---|---\n  | d | e || f\n]\n",
        |tx| tx.insert_column(at, false),
    );
    check(
        OPEN,
        "#grid[\n  | a | b | c\n  |   |   |   |\n  |---|---|---\n  | d | e | f\n]\n",
        |tx| tx.insert_row(at, true),
    );
    // Rows written either way in one grid.
    let mixed = "#grid[\n  | a | b | c |\n  | d | e | f\n]\n";
    let at = mixed.find('f').unwrap();
    check(mixed, "#grid[\n  | a | b |\n  | d | e |\n]\n", |tx| {
        tx.delete_column(at)
    });
    check(
        mixed,
        "#grid[\n  | a | b | c ||\n  | d | e | f ||\n]\n",
        |tx| tx.insert_column(at, true),
    );
    // A label alone after the last pipe is the row's last cell's, not a
    // cell of its own, and stays with it.
    let labelled = "#grid[\n  | a | b |\n  | Total | 5 | <t>\n]\n";
    let at = labelled.find('5').unwrap();
    check(
        labelled,
        "#grid[\n  | a     || b |\n  | Total || 5 | <t>\n]\n",
        |tx| tx.insert_column(at, false),
    );
    assert!(matches!(
        refused(labelled, |tx| tx.insert_column(at, true)),
        EditError::TableSpans(_)
    ));
    assert!(matches!(
        refused(labelled, |tx| tx.delete_column(at)),
        EditError::TableSpans(_)
    ));
    let at = labelled.find("Total").unwrap();
    check(labelled, "#grid[\n  | b |\n  | 5 | <t>\n]\n", |tx| {
        tx.delete_column(at)
    });
    // A comment that ends an open row stays where it is written.
    let commented = "#grid[\n  | a | b | c // note\n  | d | e | f\n]\n";
    let at = commented.find('c').unwrap();
    check(
        commented,
        "#grid[\n  | a | b | // note\n  | d | e |\n]\n",
        |tx| tx.delete_column(at),
    );
    check(
        commented,
        "#grid[\n  | a | b | c || // note\n  | d | e | f ||\n]\n",
        |tx| tx.insert_column(at, true),
    );
    let labelled = "#grid[\n  | a | b |\n  | Total | 5 | <t> // sum\n]\n";
    let at = labelled.find('5').unwrap();
    assert!(matches!(
        refused(labelled, |tx| tx.insert_column(at, true)),
        EditError::TableSpans(_)
    ));
    let blank = "#grid[\n  | a || b\n  | c | d | e\n]\n";
    let at = blank.find('b').unwrap();
    check(blank, "#grid[\n  | a |   |\n  | c | d |\n]\n", |tx| {
        tx.delete_column(at)
    });
    // An open grid of one column is still a grid of one column.
    let single = "#grid[\n  | a\n  | b\n]\n";
    let at = single.find('a').unwrap();
    check(single, "#grid[\n  | a ||\n  | b ||\n]\n", |tx| {
        tx.insert_column(at, true)
    });
    check(single, "#grid[\n  | a\n  |   |\n  | b\n]\n", |tx| {
        tx.insert_row(at, true)
    });
}
