//! Table column widths on the page (#150): the edges of a grid's columns
//! where the page shows it, and the `column-tracks` a drag of one writes.

use folio_node::host::Host;

fn host(text: &str) -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", text).expect("a source");
    host
}

fn apply(text: &str, change: &serde_json::Value) -> String {
    let file = &change["files"][0];
    let start = file["range"]["start"].as_u64().unwrap() as usize;
    let end = file["range"]["end"].as_u64().unwrap() as usize;
    format!(
        "{}{}{}",
        &text[..start],
        file["text"].as_str().unwrap(),
        &text[end..]
    )
}

#[test]
fn a_column_edge_is_dragged_into_shares_of_the_grid() {
    let main = "Before.\n\n#grid(column-tracks: (1fr, 1fr))[\n  | a | b |\n  | c | d |\n]\n";
    let host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    // The grid, found by a point down the middle of the page.
    let columns = (0..170)
        .find_map(|i| host.table_columns(&pages, 0, 300.0, f64::from(i) * 5.0))
        .expect("a grid on the page");
    let edges: Vec<f64> = columns["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_f64().unwrap())
        .collect();
    assert_eq!(edges.len(), 3, "{columns}");
    let width = columns["width"].as_f64().unwrap();
    assert!((edges[2] - edges[0] - width).abs() < 1.0, "{columns}");
    assert!(
        (edges[1] - (edges[0] + edges[2]) / 2.0).abs() < 1.0,
        "{columns}"
    );
    assert!(host.table_columns(&pages, 0, 300.0, 1.0).is_none());
    let grid = columns["element"].as_u64().unwrap() as usize;
    let x = edges[0] + width / 4.0;
    let change = host.resize_column(&pages, grid, 0, 1, x).unwrap();
    assert_eq!(
        apply(main, &change),
        main.replace("(1fr, 1fr)", "(25%, 75%,)")
    );
    // Only an edge between two columns moves.
    assert!(host.resize_column(&pages, grid, 0, 0, x).is_err());
    assert!(host.resize_column(&pages, grid, 0, 2, x).is_err());
}

/// In a column and in a block that takes in the margin column, the edges
/// are those of the table as the page shows it (#1955, #851).
#[test]
fn the_edges_of_a_table_are_those_at_its_width_on_the_page() {
    let main = "#section(class: \"two\")[\n#grid(column-tracks: (1fr, 1fr))[\n  | a | b |\n]\n]\n\n\
                #section(class: \"wide\")[\n#grid(column-tracks: (1fr, 1fr))[\n  | c | d |\n]\n]\n";
    let mut host = Host::new(
        "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
         compiler = \"0.1.0-alpha.10\"\nstyles = [\"main.fsty\"]\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", main).expect("a source");
    let sheet = "page { page-size: 400pt 400pt; margin-top: 20pt; margin-inner: 50pt; \
                 margin-outer: 150pt; margin-column: outer, width 90pt, gap 10pt; }\n\
                 section.two { columns: 2; column-gap: 20pt; }\n\
                 section.wide { extend: outer; }\n";
    host.set_source("main.fsty", sheet).expect("a stylesheet");
    let pages = host.pages("pdf", None, None).expect("laid out");
    let mut found: Vec<Vec<f64>> = Vec::new();
    for y in 0..200 {
        if let Some(columns) = host.table_columns(&pages, 0, 60.0, f64::from(y) * 2.0) {
            let edges = columns["edges"].as_array().unwrap();
            let edges = edges.iter().map(|e| e.as_f64().unwrap().round()).collect();
            if !found.contains(&edges) {
                found.push(edges);
            }
        }
    }
    assert_eq!(found, [[50.0, 95.0, 140.0], [50.0, 200.0, 350.0]]);
}

/// The edges of a table whose padding differs on its sides, and of one that
/// goes on in the next column, where the pointer is.
#[test]
fn the_edges_of_a_padded_table_and_of_one_in_two_columns() {
    let rows: String = (0..30).map(|i| format!("  | a{i} | b{i} |\n")).collect();
    let main = format!(
        "#grid(class: \"padded\", column-tracks: (1fr, 1fr))[\n  | a | b |\n]\n\n\
         #section(class: \"two\")[\n#grid(column-tracks: (1fr, 1fr))[\n{rows}]\n]\n"
    );
    let mut host = Host::new(
        "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
         compiler = \"0.1.0-alpha.10\"\nstyles = [\"main.fsty\"]\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", &main).expect("a source");
    let sheet = "page { page-size: 300pt 500pt; margin-top: 20pt; margin-inner: 50pt; \
                 margin-outer: 50pt; }\n\
                 grid.padded { padding: 0pt 20pt 0pt 0pt; }\n\
                 section.two { columns: 2; column-gap: 20pt; }\n";
    host.set_source("main.fsty", sheet).expect("a stylesheet");
    let pages = host.pages("pdf", None, None).expect("laid out");
    let mut found: Vec<Vec<f64>> = Vec::new();
    for (x, y) in (0..200).flat_map(|y| [(60.0, y), (170.0, y)]) {
        if let Some(columns) = host.table_columns(&pages, 0, x, f64::from(y) * 2.0) {
            let edges = columns["edges"].as_array().unwrap();
            let edges = edges.iter().map(|e| e.as_f64().unwrap().round()).collect();
            if !found.contains(&edges) {
                found.push(edges);
            }
        }
    }
    assert_eq!(
        found,
        [
            [50.0, 140.0, 230.0],
            [50.0, 95.0, 140.0],
            [160.0, 205.0, 250.0]
        ]
    );
}
