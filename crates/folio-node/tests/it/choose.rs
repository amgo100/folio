//! Choosing from the page view what the step editor edits (#150, #154): a
//! slider by a click on its box, a live region by an Alt-click inside it.

use folio::{Name, Target};

use crate::{lesson_dir, open_in_memory};

#[test]
fn a_click_chooses_a_slider_and_an_alt_click_a_live_region() {
    let host = open_in_memory(&lesson_dir());
    let pages = host.pages("pdf", Some("slides"), None).expect("laid out");
    // Where the sliders and the live region stand, from the same layout.
    let world = host.world();
    let slides = Name::new("slides").expect("a name");
    let laid = folio::pages(world, Target::Pdf, Some(&slides))
        .expect("laid out")
        .expect("pages");
    let fragments: Vec<_> = laid.pages.iter().map(|p| &p.fragment).enumerate().collect();
    let areas = folio::choose::dynamic_areas(world, Target::Pdf, Some(&slides), None, &fragments)
        .expect("the dynamic elements");
    let slider = areas.iter().find(|a| a.input).expect("a slider on a page");
    let centre = |r: folio_component::Rect| {
        (
            (r.origin.x + r.size.width / 2.0).to_pt(),
            (r.origin.y + r.size.height / 2.0).to_pt(),
        )
    };
    let (x, y) = centre(slider.rect);
    let chosen = host
        .selectable_at(&pages, slider.page, x, y, false)
        .expect("answers");
    assert!(
        chosen["name"].as_str().unwrap().ends_with("slider"),
        "{chosen}"
    );
    let source = host.world().source("main.fol").unwrap().text().to_string();
    let range = chosen["range"]["start"].as_u64().unwrap() as usize
        ..chosen["range"]["end"].as_u64().unwrap() as usize;
    assert!(source[range].starts_with("slider("), "{chosen}");
    // A click beside every dynamic element chooses nothing; an Alt-click
    // in the live region chooses it.
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let live = elements
        .iter()
        .position(|e| e.name == "live")
        .expect("a live region");
    let handles_page = (0..pages.lists.len())
        .find_map(|page| {
            let overlay = pages
                .overlay(
                    page,
                    &folio_node::pages::OverlayRequest {
                        block: Some(live),
                        ..Default::default()
                    },
                )
                .ok()?;
            overlay.marks.iter().find_map(|m| match m {
                folio_render::Mark::Handle(h) if h.kind == folio_render::HandleKind::Block => {
                    Some((page, h.rect))
                }
                _ => None,
            })
        })
        .expect("the live region's box");
    let (page, rect) = handles_page;
    // Its box's top left corner, inside it but beside what it draws.
    let (x, y) = (f64::from(rect.x) + 1.0, f64::from(rect.y) + 1.0);
    assert_eq!(
        host.selectable_at(&pages, page, x, y, false).unwrap(),
        serde_json::Value::Null
    );
    let chosen = host.selectable_at(&pages, page, x, y, true).unwrap();
    assert_eq!(chosen["name"], "live", "{chosen}");
    assert_eq!(chosen["element"], live);
}
