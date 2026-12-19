//! What a screen reader reads of an editor's pages (`Pages.mirror`, #164).

use folio_node::host::Host;

const MAIN: &str = "= Forces\n\nThe weight is $W = m g$.\n\n- One\n- Two\n";

#[test]
fn each_page_reads_from_the_structure() {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", MAIN).expect("a source");
    let pages = host.pages("pdf", None, None).expect("pages");
    let page = pages.mirror(0);
    let nodes = page.as_array().expect("a page's nodes");
    assert_eq!(nodes[0]["role"], "heading");
    assert_eq!(nodes[0]["level"], 1);
    assert_eq!(nodes[0]["text"], "Forces");
    assert_eq!(nodes[0]["place"]["path"], "main.fol");
    let start = nodes[0]["place"]["start"].as_u64().unwrap() as usize;
    assert!(start < MAIN.find("Forces").unwrap() + 1);
    assert_eq!(nodes[1]["role"], "paragraph");
    assert_eq!(nodes[1]["text"], "The weight is W = m g.");
    assert_eq!(nodes[2]["role"], "listitem");
    assert!(nodes[2]["text"].as_str().unwrap().ends_with("One"));
    assert!(pages.mirror(1).is_null());
}
