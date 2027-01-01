//! The DOCX outline for an editor's target views
//! (`folio_node::docx_outline`, #153): a variant's Word paragraphs with
//! their styles and sources as JSON, following edits.

use folio_node::host::Host;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"pdf\", \"docx\"]\n";

#[test]
fn a_variant_s_word_paragraphs_with_their_styles() {
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fsty", "list { export-name: \"Teacher note\"; }\n")
        .unwrap();
    host.set_source("main.fol", "= Forces\n\n- Mind the units.\n")
        .unwrap();
    let outline = host.docx_outline(Some("notes"), None).unwrap();
    let paragraphs = outline["paragraphs"].as_array().unwrap();
    let styles = outline["styles"].as_array().unwrap();
    let name = |id: &serde_json::Value| {
        styles.iter().find(|s| &s["id"] == id).unwrap()["name"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(paragraphs[0]["text"], "Forces");
    assert_eq!(name(&paragraphs[0]["style"]), "Heading 1");
    assert_eq!(paragraphs[0]["source"]["path"], "main.fol");
    assert_eq!(paragraphs[0]["source"]["start"], 0);
    assert_eq!(paragraphs[1]["text"], "Mind the units.");
    assert_eq!(name(&paragraphs[1]["style"]), "Teacher note");

    // An edit of the stylesheet is in the next outline.
    host.set_source("main.fsty", "list { export-name: \"Hint\"; }\n")
        .unwrap();
    let outline = host.docx_outline(Some("notes"), None).unwrap();
    let styles = outline["styles"].as_array().unwrap();
    assert!(styles.iter().any(|s| s["name"] == "Hint"), "{styles:?}");

    // A variant the project does not declare is an error.
    assert!(host.docx_outline(Some("nope"), None).is_err());
}
