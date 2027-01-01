//! The accessible mirror of a page and the paths of outputs
//! (`folio_node::mirror`, #158), as JSON.

use folio_node::host::Host;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"pdf\", \"docx\", \"live\"]\n";

#[test]
fn a_page_s_mirror_follows_edits() {
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fsty", "doc { font: \"Source Serif 4\"; }\n")
        .unwrap();
    host.set_source("main.fol", "= Forces\n\n1. Mass in kg.\n")
        .unwrap();
    let mirror = host.page_mirror("pdf", Some("notes"), None, 0).unwrap();
    let section = &mirror[0];
    assert_eq!(section["role"], "section");
    let heading = &section["children"][0];
    assert_eq!(heading["role"], "heading");
    assert_eq!(heading["level"], 1);
    assert_eq!(heading["text"], "Forces");
    let list = &section["children"][1];
    assert_eq!(list["role"], "list");
    assert_eq!(list["kind"], "numbered");
    assert_eq!(list["children"][0]["text"], "1.");
    assert_eq!(list["children"][0]["children"][0]["text"], "Mass in kg.");
    // Each node says where its element is written (API 0.2.22).
    assert_eq!(heading["place"]["path"], "main.fol");
    let start = heading["place"]["start"].as_u64().unwrap() as usize;
    let end = heading["place"]["end"].as_u64().unwrap() as usize;
    assert!("= Forces\n\n1. Mass in kg.\n"[start..end].contains("Forces"));

    host.set_source("main.fol", "= Waves\n").unwrap();
    let mirror = host.page_mirror("pdf", Some("notes"), None, 0).unwrap();
    assert_eq!(mirror[0]["children"][0]["text"], "Waves");
    assert!(
        host.page_mirror("pdf", Some("notes"), None, 5)
            .unwrap()
            .is_null()
    );
    assert!(
        host.page_mirror("docx", Some("notes"), None, 0)
            .unwrap()
            .is_null()
    );
}

#[test]
fn outputs_are_where_the_manifest_puts_them() {
    let host = Host::new(MANIFEST, None).unwrap();
    assert_eq!(
        host.output_path("pdf", Some("notes"), None)
            .unwrap()
            .as_deref(),
        Some("out/main-notes.pdf")
    );
    assert_eq!(
        host.output_path("docx", Some("notes"), None)
            .unwrap()
            .as_deref(),
        Some("out/main-notes.docx")
    );
    assert_eq!(host.output_path("live", Some("notes"), None).unwrap(), None);
    assert!(host.output_path("pptx", Some("notes"), None).is_err());
    assert!(host.output_path("pdf", Some("other"), None).is_err());
}

#[test]
fn whether_builds_check_for_leaks_follows_the_manifest() {
    // One variant: nothing to leak into, so builds are not checked.
    let host = Host::new(MANIFEST, None).unwrap();
    assert!(!host.checks_leaks());
    // Two variants in a numbering group are (D-602-1)...
    let two = format!(
        "{MANIFEST}\n[variants.answers]\ntargets = [\"pdf\"]\n\n[numbering-groups.all]\nvariants = [\"notes\", \"answers\"]\n"
    );
    let host = Host::new(&two, None).unwrap();
    assert!(host.checks_leaks());
    // ...unless `[leaks] check` turns it off.
    let off = format!("{two}\n[leaks]\ncheck = false\n");
    assert!(!Host::new(&off, None).unwrap().checks_leaks());
}

#[test]
fn a_formula_s_speech_follows_edits() {
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fsty", "doc { font: \"Source Serif 4\"; }\n")
        .unwrap();
    let text = "The speed is $v = u + a t$.\n";
    host.set_source("main.fol", text).unwrap();
    let at = text.find("u +").unwrap() as u32;
    let said = host
        .formula_speech("pdf", Some("notes"), None, "main.fol", at)
        .unwrap();
    assert_eq!(said.as_deref(), Some("v equals u plus a t"));
    // Any target's build answers: speech reads the text stage.
    assert_eq!(
        host.formula_speech("docx", Some("notes"), None, "main.fol", at)
            .unwrap(),
        said
    );
    let text = "The speed is $v^2 = u^2$.\n";
    host.set_source("main.fol", text).unwrap();
    let said = host
        .formula_speech("pdf", Some("notes"), None, "main.fol", 15)
        .unwrap()
        .unwrap();
    assert!(said.contains("squared"), "{said}");
    assert_eq!(
        host.formula_speech("pdf", Some("notes"), None, "main.fol", 2)
            .unwrap(),
        None
    );
}

/// What an export must not replace (#1826): each build's own reads, and
/// what evaluating any build reads, a missing file and one that is an
/// output of the project too.
#[test]
fn the_files_builds_read_are_listed() {
    let manifest = format!(
        "{MANIFEST}\n[variants.key]\ntargets = [\"pdf\"]\n\n[formatting]\noverrides-sheet = \"fixes.fsty\"\n"
    );
    let mut host = Host::new(&manifest, None).unwrap();
    host.set_source("main.fsty", "doc { font: \"Source Serif 4\"; }\n")
        .unwrap();
    host.set_source("fixes.fsty", "").unwrap();
    host.set_source(
        "main.fol",
        "#include \"part.fol\"\n\n#if variant == \"key\" [#read(\"marks.txt\")]\n\n\
         #in-variant(\"key\")[#image(\"out/main-notes.pdf\", alt: \"The paper\")]\n",
    )
    .unwrap();
    host.set_source("part.fol", "Text.\n").unwrap();
    host.set_file("marks.txt", b"12".to_vec()).unwrap();

    let built = host.compile(Some("notes"), "pdf", None).unwrap();
    let own: Vec<&str> = built.files.iter().map(|f| f.path.as_str()).collect();
    assert!(own.contains(&"main.fol") && own.contains(&"part.fol"));
    assert!(!own.contains(&"marks.txt"), "{own:?}");

    let all = host.files_read().unwrap();
    let kind = |path: &str| {
        let found: Vec<&str> = all
            .iter()
            .filter(|f| f.path == path)
            .map(|f| f.kind)
            .collect();
        assert!(found.len() <= 1, "{all:?}");
        found.first().copied()
    };
    assert_eq!(kind("main.fol"), Some("content"));
    assert_eq!(kind("part.fol"), Some("content"));
    assert_eq!(kind("main.fsty"), Some("stylesheet"));
    assert_eq!(kind("fixes.fsty"), Some("stylesheet"));
    assert_eq!(kind("marks.txt"), Some("data"));
    assert_eq!(kind("out/main-notes.pdf"), Some("image"));
    assert_eq!(kind("folio.toml"), None);
}
