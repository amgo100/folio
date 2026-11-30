//! Origins (SPEC §2.3, §6.1) in the cases #401 left open: content passed
//! from inside an open call into an inner call keeps the origin of the
//! call that made it, so it pairs across the variants of a numbering group.

use folio::eval::{Element, Value};
use folio::locate::Location;
use folio::{Target, World};

fn grouped(text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"heading\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The locations of the elements of a name in a variant's document, in
/// document order.
fn locations(world: &World, variant: &str, name: &str) -> Vec<Location> {
    fn walk(element: &Element, name: &str, out: &mut Vec<Location>) {
        if element.name.to_string() == name {
            out.push(element.location);
        }
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    if let folio::eval::Node::Element(child) = node {
                        walk(child, name, out);
                    }
                }
            }
        }
    }
    let variant = folio::Name::new(variant).unwrap();
    let doc = folio::document(world, Some(&variant)).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&doc.root, name, &mut out);
    out
}

/// The errors of a variant's check.
fn errors(world: &World, variant: &str) -> Vec<String> {
    let variant = folio::Name::new(variant).unwrap();
    folio::check(world, Target::Pdf, Some(&variant))
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .map(|d| d.message.to_string())
        .collect()
}

/// #401, point 1: inside a closure, content passed through an inner call in
/// one variant only keeps the origin of the closure that made it, so the
/// instance has one location in every variant.
#[test]
fn content_passed_through_an_inner_call_keeps_its_origin() {
    let world = grouped(
        "#let f(x) = x\n\
         #let g() = { let s = [= Forces\n\n]; if variant == \"markscheme\" { f(s) } else { s } }\n\
         #g()\n",
    );
    let exam = locations(&world, "exam", "heading");
    let markscheme = locations(&world, "markscheme", "heading");
    assert_eq!(exam.len(), 1);
    assert_eq!(exam, markscheme);
    for variant in ["exam", "markscheme"] {
        assert!(
            errors(&world, variant).is_empty(),
            "{:?}",
            errors(&world, variant)
        );
    }
    // What the inner call makes itself is still its own: a heading it
    // returns takes its call site.
    let world = grouped(
        "#let f(x) = [= Made\n\n] + x\n\
         #let g() = { let s = [= Given\n\n]; f(s) }\n\
         #g()\n#g()\n",
    );
    let exam = locations(&world, "exam", "heading");
    assert_eq!(exam.len(), 4);
    let unique: std::collections::HashSet<_> = exam.iter().collect();
    assert_eq!(unique.len(), 4, "{exam:?}");
}

/// Content an inner call returns inside an array keeps the origin of the
/// call that made it too: the loop iteration around that call tells it
/// apart, so it pairs across variants that run the loop for different
/// items.
#[test]
fn content_returned_in_an_array_keeps_its_origin() {
    let world = grouped(
        "#let f(x) = (x,)\n\
         #let g() = { let s = [= A\n\n]; f(s).at(0) }\n\
         #for i in range(2) { if variant == \"markscheme\" or i == 1 { g() } }\n",
    );
    let exam = locations(&world, "exam", "heading");
    let markscheme = locations(&world, "markscheme", "heading");
    assert_eq!(exam.len(), 1);
    assert_eq!(markscheme.len(), 2);
    assert_eq!(exam[0], markscheme[1]);
    assert_ne!(markscheme[0], markscheme[1]);
}

/// A call inside the inner call that returns the given content by capture
/// rather than as an argument does not give it back early: it is still
/// the outer call's when the inner call returns it.
#[test]
fn content_returned_by_capture_keeps_its_origin() {
    let world = grouped(
        "#let f(x) = { let h() = x; h() }\n\
         #let g() = { let s = [= Forces\n\n]; if variant == \"markscheme\" { f(s) } else { s } }\n\
         #g()\n",
    );
    let exam = locations(&world, "exam", "heading");
    let markscheme = locations(&world, "markscheme", "heading");
    assert_eq!(exam.len(), 1);
    assert_eq!(exam, markscheme);
}

/// A call given content of its own and reaching the outer call's content
/// by capture still leaves the captured content to the outer call.
#[test]
fn captured_content_stays_with_a_call_given_its_own() {
    let world = grouped(
        "#let f(x) = { let h(a) = x; h([= Own\n\n]) }\n\
         #let g() = { let s = [= Forces\n\n]; if variant == \"markscheme\" { f(s) } else { s } }\n\
         #g()\n",
    );
    let exam = locations(&world, "exam", "heading");
    let markscheme = locations(&world, "markscheme", "heading");
    assert_eq!(exam.len(), 1);
    assert_eq!(exam, markscheme);
    assert!(errors(&world, "markscheme").is_empty());
}

/// Content an inner call returns deeper than anchoring reaches is still
/// the outer call's when that call takes it out and returns it: the loop
/// iteration around the outer call tells it apart.
#[test]
fn content_returned_deeper_than_given_keeps_its_origin() {
    let world = grouped(
        "#let f(x) = ((x,),)\n\
         #let g() = { let s = [= A\n\n]; f(s).at(0).at(0) }\n\
         #for i in range(2) { if variant == \"markscheme\" or i == 1 { g() } }\n",
    );
    let exam = locations(&world, "exam", "heading");
    let markscheme = locations(&world, "markscheme", "heading");
    assert_eq!(exam.len(), 1);
    assert_eq!(markscheme.len(), 2);
    assert_eq!(exam[0], markscheme[1]);
    assert_ne!(markscheme[0], markscheme[1]);
}
