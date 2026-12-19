//! Dragging and resizing a float (#150): the places a page offers it, and
//! the change a drop or a resize makes, a layout hint in local mode.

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

const MAIN: &str = "Before.\n\n#figure(caption: [A box])[Boxed text.]\n\nAfter.\n";

#[test]
fn a_float_is_dropped_on_its_targets_and_resized() {
    let mut host = host(MAIN);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let figure = elements
        .iter()
        .position(|e| e.name == "figure")
        .expect("a figure");
    let paragraph = elements.iter().position(|e| e.name == "paragraph").unwrap();
    assert!(pages.float_targets(0, paragraph).is_empty());
    let targets = pages.float_targets(0, figure);
    let sets: Vec<String> = targets.iter().map(|t| t["set"].to_string()).collect();
    assert_eq!(
        sets,
        [
            r#"[["placement","top"]]"#,
            r#"[["placement","bottom"]]"#,
            r#"[["placement","wrap"],["side","left"]]"#,
            r#"[["placement","wrap"],["side","right"]]"#,
        ],
        "no margin column, no margin target"
    );

    let set = |p: &str, v: &str| vec![(p.to_string(), Some(v.to_string()))];
    let change = host
        .format_float(&pages, figure, &set("placement", "top"))
        .unwrap();
    let text = apply(MAIN, &change);
    assert_eq!(
        text,
        "Before.\n\n#figure(caption: [A box], placement: \"top\")[Boxed text.]\n\nAfter.\n"
    );
    assert_eq!(
        host.world().source("main.fol").unwrap().text(),
        MAIN,
        "the project is as it was"
    );

    // Two properties in one change.
    let pages = host.pages("pdf", None, None).expect("laid out again");
    let both = vec![
        ("placement".to_string(), Some("wrap".to_string())),
        ("side".to_string(), Some("left".to_string())),
    ];
    let change = host.format_float(&pages, figure, &both).unwrap();
    assert_eq!(change["files"].as_array().unwrap().len(), 1);
    assert_eq!(
        apply(MAIN, &change),
        "Before.\n\n#figure(caption: [A box], placement: \"wrap\", side: \"left\")[Boxed text.]\n\nAfter.\n"
    );

    // A resize to a third of the body.
    let pages = host.pages("pdf", None, None).expect("laid out again");
    let body = pages.float_targets(0, figure)[0]["width"].as_f64().unwrap();
    let change = host.resize_float(&pages, figure, 0, body / 3.0).unwrap();
    assert!(apply(MAIN, &change).contains("width: 33%"), "{change}");

    // Stale pages are refused.
    host.set_source("main.fol", &format!("{MAIN}\nMore.\n"))
        .unwrap();
    assert!(
        host.format_float(&pages, figure, &set("placement", "top"))
            .is_err()
    );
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
fn in_strict_mode_a_drop_writes_the_floats_id_rule() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"main.fsty\"]\n\n[formatting]\nmode = \"strict\"\n\
                    overrides-sheet = \"overrides.fsty\"\n";
    let mut host = Host::new(manifest, None).unwrap();
    host.set_source("main.fol", MAIN).unwrap();
    host.set_source("main.fsty", "").unwrap();
    host.set_source("overrides.fsty", "").unwrap();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let figure = elements.iter().position(|e| e.name == "figure").unwrap();
    let both = vec![
        ("placement".to_string(), Some("wrap".to_string())),
        ("side".to_string(), Some("right".to_string())),
    ];
    let change = host.format_float(&pages, figure, &both).unwrap();
    let files = change["files"].as_array().unwrap();
    let sheet = files
        .iter()
        .find(|f| f["path"] == "overrides.fsty")
        .expect("the sheet");
    let text = sheet["text"].as_str().unwrap();
    assert!(
        text.contains("placement: wrap;") && text.contains("side: right;"),
        "{text}"
    );
    let label = change["label"].as_str().expect("a generated label");
    assert!(text.contains(&format!("#{{{label}}}")), "{text}");
    let content = files
        .iter()
        .find(|f| f["path"] == "main.fol")
        .expect("the label");
    assert!(
        content["text"].as_str().unwrap().contains(label),
        "{content}"
    );
    assert_eq!(host.world().source("overrides.fsty").unwrap().text(), "");
}
