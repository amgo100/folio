//! Table column widths on the page (#150): the edges of a grid's columns
//! where the page shows it, and the `column-tracks` a drag of one writes.

use folio_node::host::Host;

fn host(text: &str) -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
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
