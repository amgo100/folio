//! The accessible mirror of a page (SPEC §12.4, #158): what a page shows,
//! as the nodes of the document's semantic tree that hold it, in reading
//! order.

use folio::mirror::ListKind;
use folio::mirror::{MirrorNode, MirrorRole, page_mirror};
use folio::{BuildKey, Name, Target, World};

fn world(text: &str) -> World {
    world_styled("doc { font: \"Source Serif 4\"; font-size: 10pt; }\n", text)
}

fn world_styled(styles: &str, text: &str) -> World {
    let manifest = "[components]\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", styles).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// A corpus project, read as `folio build` reads it.
fn project(name: &str) -> World {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = folio::loader::Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

fn pdf(variant: Option<&str>) -> BuildKey {
    BuildKey {
        variant: variant.map(|v| Name::new(v).unwrap()),
        version: None,
        target: Target::Pdf,
    }
}

/// Each node as `role: text`, indented by depth, in order.
fn lines(nodes: &[MirrorNode], depth: usize, out: &mut Vec<String>) {
    for node in nodes {
        let role = match node.role {
            MirrorRole::Heading(level) => format!("h{level}"),
            role => role.name().to_owned(),
        };
        out.push(format!("{}{role}: {}", "  ".repeat(depth), node.text));
        lines(&node.children, depth + 1, out);
    }
}

#[test]
fn a_page_reads_as_its_semantic_tree() {
    let world = world(
        "= Forces\n\nA body at rest stays at rest unless a resultant force acts on it.\n\n\
         - Mass in kg.\n- Force in N.\n\n== Data\n\n$F = m a$\n\n#grid(column-tracks: 2)[\n| a | b |\n]\n",
    );
    let nodes = page_mirror(&world, &pdf(None), 0)
        .unwrap()
        .expect("a mirror");
    let mut out = Vec::new();
    lines(&nodes, 0, &mut out);
    let text = out.join("\n");
    let at = |needle: &str| {
        out.iter()
            .position(|l| l.trim_start().starts_with(needle))
            .unwrap_or_else(|| panic!("no {needle}:\n{text}"))
    };
    let order = [
        at("h1: Forces"),
        at("paragraph: A body at rest stays at rest unless a resultant force acts on it."),
        at("list:"),
        at("h2: Data"),
        at("paragraph: F equals m a"),
        at("table:"),
    ];
    assert!(order.is_sorted(), "{text}");
    assert!(text.contains("Mass in kg."), "{text}");
    assert!(
        text.contains("item: •\n      paragraph: Mass in kg."),
        "{text}"
    );
    assert!(text.contains("cell: \n          paragraph: b"), "{text}");
    let list = find(&nodes, &|n| {
        matches!(n.role, MirrorRole::List(ListKind::Bulleted))
    });
    assert_eq!(list.expect("a bulleted list").children.len(), 2, "{text}");
}

fn find<'a>(nodes: &'a [MirrorNode], test: &dyn Fn(&MirrorNode) -> bool) -> Option<&'a MirrorNode> {
    nodes
        .iter()
        .find_map(|n| test(n).then_some(n).or_else(|| find(&n.children, test)))
}

#[test]
fn each_page_reads_only_what_it_shows() {
    let paragraphs: String = (1..=120)
        .map(|i| format!("Paragraph number {i} of the long document.\n\n"))
        .collect();
    let world = world(&paragraphs);
    let first = page_mirror(&world, &pdf(None), 0).unwrap().unwrap();
    let second = page_mirror(&world, &pdf(None), 1).unwrap().unwrap();
    let texts = |nodes: &[MirrorNode]| {
        let mut out = Vec::new();
        lines(nodes, 0, &mut out);
        out.join("\n")
    };
    let (first, second) = (texts(&first), texts(&second));
    assert!(first.contains("Paragraph number 1 of"), "{first}");
    assert!(!second.contains("Paragraph number 1 of"), "{second}");
    assert!(second.contains("Paragraph number"), "{second}");
    assert!(page_mirror(&world, &pdf(None), 99).unwrap().is_none());
}

#[test]
fn no_mirror_for_a_target_without_pages() {
    let world = world("Text.\n");
    let docx = BuildKey {
        variant: None,
        version: None,
        target: Target::Docx,
    };
    assert!(page_mirror(&world, &docx, 0).unwrap().is_none());
}

#[test]
fn the_acceptance_exam_reads_its_questions() {
    let world = project("acceptance");
    let nodes = page_mirror(&world, &pdf(Some("exam")), 1)
        .unwrap()
        .expect("page 2");
    let mut out = Vec::new();
    lines(&nodes, 0, &mut out);
    let text = out.join("\n");
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("no {needle}:\n{text}"))
    };
    // Inline formulas are spoken where they stand (#164), a question's
    // total after it.
    let order = [
        at("with a velocity of 18 metres per second at 35 degrees to the horizontal"),
        at("is in the air for about 2.1 seconds."),
        at("State and explain how the distance would change"),
        at("paragraph: (Total for Question 2: 8 marks)"),
    ];
    assert!(order.is_sorted(), "{text}");
    assert_eq!(text.matches("(Total for Question 2").count(), 1, "{text}");
}

/// Every node's text, a line each.
fn all_text(nodes: &[MirrorNode]) -> String {
    let mut out = Vec::new();
    lines(nodes, 0, &mut out);
    out.join("\n")
}

#[test]
fn a_step_page_reads_the_steps_it_repeats() {
    let world = world("#slide[\n= Motion\n\nFirst point.\n\n#pause\n\nSecond point.\n]\n");
    let first = all_text(&page_mirror(&world, &pdf(None), 0).unwrap().unwrap());
    let second = all_text(&page_mirror(&world, &pdf(None), 1).unwrap().unwrap());
    assert!(
        first.contains("First point.") && !first.contains("Second point."),
        "{first}"
    );
    // The earlier step, drawn again as an artifact, is on the page too.
    assert!(
        second.contains("Motion")
            && second.contains("First point.")
            && second.contains("Second point."),
        "{second}"
    );
}

#[test]
fn a_page_s_footer_comes_last() {
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\npage footer { content: \"Page \" page-number(); }\n",
        "= Forces\n\nText.\n",
    );
    let nodes = page_mirror(&world, &pdf(None), 0).unwrap().unwrap();
    let last = nodes.last().unwrap();
    assert_eq!(last.role, MirrorRole::Paragraph, "{}", all_text(&nodes));
    assert_eq!(last.text, "Page 1", "{}", all_text(&nodes));
}

#[test]
fn a_hyphenated_word_reads_whole() {
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; hyphenate: true; justify: true; }\n\
         page { page-size: 60mm 120mm; margin: 5mm; }\n",
        "Electromagnetism and thermodynamics are characteristically interdisciplinary considerations.\n",
    );
    let text = all_text(&page_mirror(&world, &pdf(None), 0).unwrap().unwrap());
    assert!(
        text.contains("Electromagnetism and thermodynamics are characteristically interdisciplinary considerations."),
        "{text}"
    );
}

#[test]
fn a_dash_the_furniture_prints_is_read() {
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\npage footer { content: \"-\"; }\n",
        "= Forces\n\nText.\n",
    );
    let nodes = page_mirror(&world, &pdf(None), 0).unwrap().unwrap();
    let last = nodes.last().unwrap();
    assert_eq!(last.text, "-", "{}", all_text(&nodes));
}

#[test]
fn furniture_belongs_to_no_box_around_it() {
    let world = project("acceptance");
    let nodes = page_mirror(&world, &pdf(Some("exam")), 0).unwrap().unwrap();
    assert_eq!(nodes[0].role, MirrorRole::Title, "{}", all_text(&nodes));
    assert_eq!(nodes[0].text, "Physics: Paper 1", "{}", all_text(&nodes));
    assert_eq!(
        nodes.last().unwrap().text,
        "Turn over",
        "{}",
        all_text(&nodes)
    );
}

#[test]
fn formulas_are_spoken_in_the_language_of_their_text() {
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n.pl { lang: \"pl\"; }\n",
        "The weight is $W = m g$.\n\n#section(class: \"pl\")[Przyspieszenie: $a = qty(9.81, \"m s^-2\")$.]\n",
    );
    let text = all_text(&page_mirror(&world, &pdf(None), 0).unwrap().unwrap());
    assert!(text.contains("The weight is W equals m g."), "{text}");
    assert!(
        text.contains("a równa się 9,81 metra na sekundę do kwadratu"),
        "{text}"
    );
}

#[test]
fn a_formula_answer_space_measures_is_not_spoken() {
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\nmath { display: space; }\n",
        "Answer:\n\n$ a = 42 $\n",
    );
    let text = all_text(&page_mirror(&world, &pdf(None), 0).unwrap().unwrap());
    assert!(!text.contains("42"), "{text}");
}

#[test]
fn a_formula_is_spoken_from_its_source() {
    use folio::mirror::formula_speech;
    let text = "The weight is $W = m g$, and $a = sqrt(x)$.\n";
    let world = world(text);
    let at = text.find("m g").unwrap();
    assert_eq!(
        formula_speech(&world, &pdf(None), "main.fol", at)
            .unwrap()
            .as_deref(),
        Some("W equals m g")
    );
    let root = text.find("sqrt").unwrap();
    let said = formula_speech(&world, &pdf(None), "main.fol", root)
        .unwrap()
        .unwrap();
    assert!(said.contains("square root of x"), "{said}");
    // Outside any formula, and in another file, nothing.
    assert_eq!(
        formula_speech(&world, &pdf(None), "main.fol", 2).unwrap(),
        None
    );
    assert_eq!(
        formula_speech(&world, &pdf(None), "other.fol", at).unwrap(),
        None
    );
}

#[test]
fn a_formula_answer_space_measures_has_no_speech() {
    use folio::mirror::formula_speech;
    let text = "Answer:\n\n$ a = 42 $\n";
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\nmath { display: space; }\n",
        text,
    );
    let at = text.find("42").unwrap();
    assert_eq!(
        formula_speech(&world, &pdf(None), "main.fol", at).unwrap(),
        None
    );
}

#[test]
fn a_formula_in_content_answer_space_measures_has_no_speech() {
    use folio::mirror::formula_speech;
    let text = "Answer:\n\n- The speed is $v = 42$.\n\nShown: $w = 1$.\n";
    let world = world_styled(
        "doc { font: \"Source Serif 4\"; font-size: 10pt; }\nlist { display: space; }\n",
        text,
    );
    let at = text.find("42").unwrap();
    assert_eq!(
        formula_speech(&world, &pdf(None), "main.fol", at).unwrap(),
        None
    );
    let at = text.find("w =").unwrap();
    assert_eq!(
        formula_speech(&world, &pdf(None), "main.fol", at)
            .unwrap()
            .as_deref(),
        Some("w equals 1")
    );
}

#[test]
fn a_slide_set_by_areas_reads_as_one_that_flows() {
    // D-1987-1: in the order of the source, though its aside is drawn
    // before its title and its text.
    let read = |layout: &str| {
        let world = world_styled(
            &format!(
                "slide-master \"M\" {{ slide-size: 16:9; }}\n\
                 slide-layout \"L\" {{ {layout} title: area(5%, 5%, 60%, 10%); \
                 body: area(5%, 20%, 60%, 75%); }}\n\
                 heading {{ slide-role: title; }}\n\
                 aside {{ slide-area: aside; }}\n"
            ),
            "#element aside() {\n  kind: block\n  body: blocks\n}\n\n\
             #slide[\n  = Forces\n\n  Text.\n\n  #aside[\n    - Seen\n    - Heard\n  ]\n\n  More.\n]\n",
        );
        let mut out = Vec::new();
        lines(
            &page_mirror(&world, &pdf(None), 0).unwrap().unwrap(),
            0,
            &mut out,
        );
        out
    };
    let areas = read("aside: area(70%, 20%, 25%, 75%);");
    assert_eq!(areas, read(""));
    assert!(areas.iter().any(|l| l.ends_with("h1: Forces")), "{areas:?}");
    assert!(areas.iter().any(|l| l.contains("list:")), "{areas:?}");
}
