//! Dragging a float and resizing an image (#150): the places a page offers
//! a float, and the change a drop or a resize makes, a layout hint in local
//! mode, an id rule in strict mode.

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

const MAIN: &str = "Before.\n\n#figure(caption: [A box])[Boxed text.]\n\nAfter.\n";

#[test]
fn a_float_is_dropped_on_its_targets_and_resized() {
    let host = host(MAIN);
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
        "no margin target while layout keeps such floats in the flow"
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

    // Stale pages are refused.
    let mut host = host;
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
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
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

#[test]
fn an_image_is_resized_by_a_share_of_its_box() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'><rect width='100' height='50'/></svg>";
    let main = "#figure(caption: [A shape])[#image(\"a.svg\", width: 50%)]\n";
    let mut host = host(main);
    host.set_file("a.svg", svg.to_vec()).unwrap();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let image = elements
        .iter()
        .position(|e| e.name == "image")
        .expect("an image");
    let figure = elements.iter().position(|e| e.name == "figure").unwrap();
    // A figure does not read `width`; its image does.
    assert!(host.resize_object(&pages, figure, 0, 100.0).is_err());
    let body = pages.float_targets(0, figure)[0]["width"].as_f64().unwrap();
    let change = host.resize_object(&pages, image, 0, body / 4.0).unwrap();
    assert_eq!(
        apply(main, &change),
        "#figure(caption: [A shape])[#image(\"a.svg\", width: 25%)]\n"
    );
}

/// In a `wrap` figure, which is as wide as its picture, the share is of the
/// body, as layout takes it (D-1866-2).
#[test]
fn an_image_beside_text_is_resized_by_a_share_of_the_body() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'><rect width='100' height='50'/></svg>";
    let figure = "Text beside it.\n\n#figure(placement: \"wrap\")[#image(\"a.svg\", width: 50%)]\n\nMore text.\n";
    let main = &format!(
        "#element box() {{\n  kind: block\n  body: blocks\n}}\n\n#box(class: \"in\")[\n{figure}]\n"
    );
    // The figure's own width and padding are part of what is there.
    for (sheet, part, less) in [
        ("", 1.0, 0.0),
        // In columns a `wrap` figure stays in the flow.
        (".in { columns: 2; column-gap: 20pt; }", 0.5, 10.0),
        (".in { padding: 0pt 50pt; }", 1.0, 100.0),
        ("figure { width: 1/2; }", 0.5, 0.0),
        ("figure { padding: 0pt 40pt; }", 1.0, 80.0),
    ] {
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nstyles = [\"main.fsty\"]\n\n\
                        [components]\nmulticol = {}\n";
        let mut host = Host::new(manifest, None).unwrap();
        host.set_source("main.fol", main).unwrap();
        host.set_source("main.fsty", sheet).unwrap();
        host.set_file("a.svg", svg.to_vec()).unwrap();
        let pages = host.pages("pdf", None, None).expect("laid out");
        let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
        let image = elements.iter().position(|e| e.name == "image").unwrap();
        let figure = elements.iter().position(|e| e.name == "figure").unwrap();
        let body = pages.float_targets(0, figure)[0]["width"].as_f64().unwrap();
        let line = body * part - less;
        let change = host.resize_object(&pages, image, 0, line / 4.0).unwrap();
        assert_eq!(apply(main, &change), main.replace("50%", "25%"), "{sheet}");
    }
}

#[test]
fn in_strict_mode_a_resize_writes_the_calls_own_width() {
    // A sizing hint stays the call's own in strict mode (§5.5).
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'><rect width='100' height='50'/></svg>";
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
                    styles = [\"main.fsty\"]\n\n[formatting]\nmode = \"strict\"\n\
                    overrides-sheet = \"overrides.fsty\"\n";
    let main = "#figure(caption: [A shape])[#image(\"a.svg\", width: 50%)]\n";
    let mut host = Host::new(manifest, None).unwrap();
    host.set_source("main.fol", main).unwrap();
    host.set_source("main.fsty", "").unwrap();
    host.set_source("overrides.fsty", "").unwrap();
    host.set_file("a.svg", svg.to_vec()).unwrap();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let image = elements.iter().position(|e| e.name == "image").unwrap();
    let figure = elements.iter().position(|e| e.name == "figure").unwrap();
    let body = pages.float_targets(0, figure)[0]["width"].as_f64().unwrap();
    let change = host.resize_object(&pages, image, 0, body / 4.0).unwrap();
    let files = change["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{change}");
    assert_eq!(
        apply(main, &change),
        "#figure(caption: [A shape])[#image(\"a.svg\", width: 25%)]\n"
    );
}

#[test]
fn a_hint_set_for_some_builds_only_is_not_written_beside() {
    let main = "#figure(caption: [A box], placement@pdf: \"here\")[Boxed text.]\n";
    let host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let figure = elements.iter().position(|e| e.name == "figure").unwrap();
    let set = vec![("placement".to_string(), Some("top".to_string()))];
    let refused = host.format_float(&pages, figure, &set).unwrap_err();
    assert!(
        refused.to_string().contains("for some builds only"),
        "{refused}"
    );
}
