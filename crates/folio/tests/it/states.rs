//! Component states in stylesheets (SPEC §3.2, §3.5, #130): a rule on a
//! state an element's component declares (`lamp:on`) matches like any
//! rule, but applies only while the element is in the state, never in a
//! static output; it may set paint properties and `state-effect` only, and
//! a property that affects layout is an error at its declaration. A change
//! of state repaints the page laid out before, running no query (#1299).

use std::fmt::Write as _;

use ecow::EcoVec;
use folio::diag::Files;
use folio::style::{ComputedStyle, NodeName, StateStyle, Styled, StyledNode};
use folio::{Diagnostic, Target, World};
use folio_component::{
    Body, Color, Component, ComponentManifest, ComponentName, ContentKind, Declarations,
    ElementKind, ElementSchema, Location, Name, StateDecl, Value,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component with a lamp, which can be on and blinking, and a default
/// stylesheet.
struct Lamps(Option<&'static str>);

impl Component for Lamps {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("lamps").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut lamp = ElementSchema::new(name("lamp"), ElementKind::Inline);
        lamp.body = Body::Content(ContentKind::Inline);
        let mut out = Declarations::new();
        out.elements = EcoVec::from([lamp]);
        out.states = EcoVec::from([StateDecl::new(name("lamp"), [name("on"), name("blinking")])]);
        out.stylesheet = self.0.map(Into::into);
        out
    }
}

const RED: Color = Color::rgb(0xd6, 0x27, 0x28);
const BLUE: Color = Color::rgb(0x1f, 0x77, 0xb4);

fn world(sheet: &str, text: &str) -> World {
    world_with(None, sheet, text)
}

fn world_with(default: Option<&'static str>, sheet: &str, text: &str) -> World {
    world_logged(default, sheet, text, None)
}

/// The queries a world has executed, by name.
type Log = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

fn world_logged(default: Option<&'static str>, sheet: &str, text: &str, log: Option<Log>) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [components]\nlamps = { version = \"0.0.0\" }\n";
    let mut registry = folio::WorldBuilder::first_party();
    registry.register(Lamps(default)).unwrap();
    let mut builder = World::builder().components(registry);
    if let Some(log) = log {
        builder = builder.on_event(move |event| {
            if let folio::Event::Execute { query } = event {
                log.lock().unwrap().push(query.to_string());
            }
        });
    }
    let mut world = builder.build(manifest, None).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The diagnostics of a PDF build, each with where it is and the source
/// text there.
fn diagnostics(world: &World) -> String {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let mut out = String::new();
    for diagnostic in &compiled.diagnostics {
        let resolved = folio::diag::resolve(world, &Diagnostic::warning(diagnostic.span, ""));
        let at = resolved
            .location
            .map(|location| {
                let text = Files::source(world, location.id)
                    .map(|source| source.text()[location.bytes.clone()].to_string())
                    .unwrap_or_default();
                format!("{}:{} {text:?}", location.start.line, location.start.column)
            })
            .unwrap_or_default();
        writeln!(
            out,
            "{}: {} @ {at}",
            diagnostic.severity.name(),
            diagnostic.message
        )
        .unwrap();
    }
    out
}

/// The elements of a styled tree with a name, in document order.
fn find<'a>(node: &'a StyledNode, element: &str, out: &mut Vec<&'a StyledNode>) {
    if let NodeName::Element(name) = &node.name
        && name.name.as_str() == element
    {
        out.push(node);
    }
    for child in &node.children {
        find(child, element, out);
    }
}

struct Styles {
    styled: Styled,
    states: std::sync::Arc<folio::style::StateStyles>,
}

impl Styles {
    fn of(world: &World) -> Self {
        Self {
            styled: folio::styles(world, Target::Pdf, None).unwrap().unwrap(),
            states: folio::states(world, Target::Pdf, None).unwrap().unwrap(),
        }
    }

    /// The style of an element in some states.
    fn state(&self, world: &World, element: Location, states: &[&str]) -> Option<StateStyle> {
        folio::state_style(world, Target::Pdf, None, element, states).unwrap()
    }

    fn locations(&self, element: &str) -> Vec<Location> {
        let mut found = Vec::new();
        find(&self.styled.root, element, &mut found);
        found.iter().map(|n| n.location).collect()
    }

    fn color(&self, style: &ComputedStyle) -> Option<Value> {
        let props = &self.styled.properties;
        style.value(props, props.builtin("color")).cloned()
    }

    /// The colour of an element in the style stage, as static outputs
    /// show it.
    fn static_color(&self, location: Location) -> Option<Value> {
        let mut found = Vec::new();
        find(&self.styled.root, "lamp", &mut found);
        find(&self.styled.root, "strong", &mut found);
        let node = found.into_iter().find(|n| n.location == location)?;
        self.color(&node.style)
    }
}

#[test]
fn a_state_rule_matches_and_restyles_what_the_element_holds() {
    let world = world(
        "lamp:on { color: #d62728; }\n",
        "A #lamps.lamp[lit *bold*] and #lamps.lamp[plain] lamp. *Not* a lamp.\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamps = styles.locations("lamp");
    let strong = styles.locations("strong");
    assert_eq!(lamps.len(), 2);
    let matched: Vec<Location> = styles.states.elements.iter().map(|e| e.location).collect();
    assert_eq!(matched, lamps);
    // Static outputs show no lamp in a state.
    assert_ne!(styles.static_color(lamps[0]), Some(Value::Color(RED)));
    let on = styles.state(&world, lamps[0], &["on"]).unwrap();
    assert_eq!(
        styles.color(on.style(lamps[0]).unwrap()),
        Some(Value::Color(RED))
    );
    // What the lamp holds inherits its colour; the strong text outside
    // any lamp is not restyled.
    assert_eq!(
        styles.color(on.style(strong[0]).unwrap()),
        Some(Value::Color(RED))
    );
    assert_eq!(on.restyled.len(), 2);
    assert!(on.style(strong[1]).is_none());
    assert!(styles.state(&world, lamps[0], &["blinking"]).is_none());
}

#[test]
fn every_rule_on_states_among_a_set_applies() {
    let world = world(
        "lamp:on { color: #d62728; }\n\
         lamp:blinking:on { color: #1f77b4; }\n\
         lamp:blinking { opacity: 50%; }\n",
        "A #lamps.lamp[lamp].\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamp = styles.locations("lamp")[0];
    let element = styles.states.element(lamp).unwrap();
    let sets: Vec<String> = element
        .sets()
        .iter()
        .map(|s| s.iter().map(Name::as_str).collect::<Vec<_>>().join(","))
        .collect();
    assert_eq!(sets, ["blinking", "blinking,on", "on"]);
    let both = styles.state(&world, lamp, &["on", "blinking"]).unwrap();
    assert_eq!(
        styles
            .state(&world, lamp, &["on", "on"])
            .unwrap()
            .states
            .len(),
        1
    );
    // A state no rule names leaves the rest as they are.
    assert_eq!(
        styles.state(&world, lamp, &["on", "waiting"]),
        styles.state(&world, lamp, &["on"])
    );
    assert_eq!(
        styles.color(both.style(lamp).unwrap()),
        Some(Value::Color(BLUE))
    );
    let props = &styles.styled.properties;
    let opacity = |style: &ComputedStyle| style.value(props, props.builtin("opacity")).cloned();
    assert_eq!(
        opacity(both.style(lamp).unwrap()),
        opacity(
            styles
                .state(&world, lamp, &["blinking"])
                .unwrap()
                .style(lamp)
                .unwrap()
        )
    );
    let on = styles.state(&world, lamp, &["on"]).unwrap();
    assert_eq!(
        styles.color(on.style(lamp).unwrap()),
        Some(Value::Color(RED))
    );
}

#[test]
fn a_state_rule_sets_paint_only() {
    let world = world(
        "lamp:on {\n  color: #d62728;\n  font-size: 20pt;\n  entrance: fade;\n  state-effect: pulse 1s;\n}\n",
        "A #lamps.lamp[lamp].\n",
    );
    let found = diagnostics(&world);
    assert_eq!(
        found,
        "error: `font-size` affects layout, so it cannot be set in a state rule @ 3:3 \"font-size: 20pt;\"\n\
         error: `entrance` is the effect of a step, so it cannot be set in a state rule @ 4:3 \"entrance: fade;\"\n",
        "{found}"
    );
    // What is left of the rule still applies, and leaves the size alone.
    let styles = Styles::of(&world);
    let lamp = styles.locations("lamp")[0];
    let on = styles.state(&world, lamp, &["on"]).unwrap();
    let style = on.style(lamp).unwrap();
    assert_eq!(styles.color(style), Some(Value::Color(RED)));
    assert_eq!(style.layout_hash(), {
        let mut found = Vec::new();
        find(&styles.styled.root, "lamp", &mut found);
        found[0].style.layout_hash()
    });
}

#[test]
fn misplaced_and_unknown_states() {
    let world = world(
        "lamp:off { color: #d62728; }\n\
         paragraph:on { color: #d62728; }\n\
         lamp:on strong { color: #d62728; }\n\
         lamp:on:step(2) { color: #d62728; }\n",
        "A #lamps.lamp[lamp].\n",
    );
    let found = diagnostics(&world);
    let has = |text: &str| found.contains(text);
    assert!(
        has("warning: `lamp` has no state `off`; the rule is ignored @ 1:5 \":off\""),
        "{found}"
    );
    assert!(
        has("warning: unknown pseudo-class `:on`; the rule is ignored @ 2:10"),
        "{found}"
    );
    assert!(
        has(
            "error: `:on`, a component state, belongs on the subject of a selector: its last compound, outside `:has(..)` @ 3:5"
        ),
        "{found}"
    );
    assert!(
        has("error: a rule cannot name both steps and states"),
        "{found}"
    );
    assert_eq!(found.lines().count(), 4, "{found}");
    let styles = Styles::of(&world);
    assert!(styles.states.elements.is_empty());
}

#[test]
fn a_document_without_state_rules_has_no_state_styles() {
    let world = world("lamp { color: #1f77b4; }\n", "A #lamps.lamp[lamp].\n");
    assert!(Styles::of(&world).states.elements.is_empty());
}

/// A component's default stylesheet may give its elements' states their
/// look, below the project's rules on them.
#[test]
fn a_default_stylesheet_styles_states() {
    let world = world_with(
        Some("lamp:on { color: #1f77b4; opacity: 50%; }\n"),
        "lamp:on { color: #d62728; }\n",
        "A #lamps.lamp[lamp].\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamp = styles.locations("lamp")[0];
    let on = styles.state(&world, lamp, &["on"]).unwrap();
    let style = on.style(lamp).unwrap();
    assert_eq!(styles.color(style), Some(Value::Color(RED)));
    // The default sheet's opacity, which the project's rule leaves alone.
    let props = &styles.styled.properties;
    let opacity = |style: &ComputedStyle| style.value(props, props.builtin("opacity")).cloned();
    let mut found = Vec::new();
    find(&styles.styled.root, "lamp", &mut found);
    assert_ne!(opacity(style), opacity(&found[0].style));
}

/// The glyph runs of a fragment, with their fill, in painting order.
fn runs(fragment: &folio_component::Fragment, out: &mut Vec<(String, folio_component::Paint)>) {
    for (_, item) in &fragment.items {
        match item {
            folio_component::FragmentItem::Group(inner) => runs(inner, out),
            folio_component::FragmentItem::Text(run) => {
                out.push((run.text.to_string(), run.fill.clone()))
            }
            _ => {}
        }
    }
}

/// A change of state repaints the element's glyphs on the page laid out
/// before, and no query runs again: neither layout nor styling (#1299).
#[test]
fn a_change_of_state_repaints_without_layout() {
    let log = Log::default();
    let world = world_logged(
        None,
        "lamp:on { color: #d62728; }\nlamp:blinking { color: #1f77b4; }\n",
        "A #lamps.lamp[lit *bold*] lamp, and more.\n",
        Some(log.clone()),
    );
    assert_eq!(diagnostics(&world), "");
    let lamp = Styles::of(&world).locations("lamp")[0];
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut before = Vec::new();
    runs(&pages.pages[0].fragment, &mut before);
    let text = |runs: &[(String, folio_component::Paint)]| {
        runs.iter().map(|(t, _)| t.as_str()).collect::<String>()
    };
    // The first change to some states styles the element in them once.
    for states in [&["on"][..], &["blinking"], &["on", "blinking"]] {
        folio::repaint(&world, Target::Pdf, None, 0, lamp, states).unwrap();
    }
    // The log records what runs: laying the pages out ran the layout.
    assert!(
        log.lock().unwrap().iter().any(|q| q.contains("pages")),
        "{:?}",
        log.lock().unwrap()
    );
    log.lock().unwrap().clear();

    let red = folio_component::Paint::Solid(RED);
    let blue = folio_component::Paint::Solid(BLUE);
    let mut seen = Vec::new();
    for (states, fill) in [
        (&["on"][..], Some(&red)),
        (&["blinking"][..], Some(&blue)),
        // No rule names both: each applies, the later one last.
        (&["on", "blinking"][..], Some(&blue)),
        (&["on", "waiting"][..], Some(&red)),
        (&[][..], None),
        (&["on"][..], Some(&red)),
    ] {
        let painted = folio::repaint(&world, Target::Pdf, None, 0, lamp, states)
            .unwrap()
            .unwrap();
        let mut after = Vec::new();
        runs(&painted.fragment, &mut after);
        // Every glyph keeps its text, in order.
        assert_eq!(text(&after), text(&before));
        match fill {
            Some(fill) => {
                let lit: String = after
                    .iter()
                    .filter(|(_, paint)| paint == fill)
                    .map(|(t, _)| t.as_str())
                    .collect();
                assert_eq!(
                    lit.split_whitespace().collect::<Vec<_>>(),
                    ["lit", "bold"],
                    "{after:?}"
                );
            }
            None => assert_eq!(painted.fragment, pages.pages[0].fragment),
        }
        let area = painted.area.unwrap();
        assert!(area.size.width > folio::Abs::zero());
        seen.push(area);
    }
    // The element's box is the same in every state, so it covers what any
    // change repaints.
    assert!(seen.iter().all(|area| *area == seen[0]), "{seen:?}");
    let ran = log.lock().unwrap().clone();
    assert!(ran.is_empty(), "queries ran on a change of state: {ran:?}");

    // States styled for the first time run their own style query, and no
    // layout or text query.
    let fresh = world_logged(
        None,
        "lamp:on { color: #d62728; }\nlamp:blinking { color: #1f77b4; }\n",
        "A #lamps.lamp[lit *bold*] lamp, and more.\n",
        Some(log.clone()),
    );
    folio::pages(&fresh, Target::Pdf, None).unwrap();
    folio::deck_pages(&fresh, Target::Pdf, None).unwrap();
    folio::states(&fresh, Target::Pdf, None).unwrap();
    log.lock().unwrap().clear();
    folio::repaint(&fresh, Target::Pdf, None, 0, lamp, &["blinking", "on"]).unwrap();
    let ran = log.lock().unwrap().clone();
    assert!(
        !ran.is_empty() && ran.iter().all(|q| q.contains("state_style")),
        "a change of state ran: {ran:?}"
    );
}

/// A state that changes no text colour repaints no glyph, and still gives
/// the element's box; text in another colour than the element's keeps it.
#[test]
fn a_repaint_changes_only_the_colours_the_states_change() {
    let world = world(
        "lamp:blinking { opacity: 50%; }\nlamp:on { color: #d62728; }\nlamp strong { color: #1f77b4; }\n",
        "A #lamps.lamp[lit *bold*] lamp.\n",
    );
    assert_eq!(diagnostics(&world), "");
    let lamp = Styles::of(&world).locations("lamp")[0];
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let dim = folio::repaint(&world, Target::Pdf, None, 0, lamp, &["blinking"])
        .unwrap()
        .unwrap();
    assert_eq!(dim.fragment, pages.pages[0].fragment);
    assert!(dim.area.is_some());
    let on = folio::repaint(&world, Target::Pdf, None, 0, lamp, &["on"])
        .unwrap()
        .unwrap();
    let mut after = Vec::new();
    runs(&on.fragment, &mut after);
    let colour = |text: &str| {
        after
            .iter()
            .find(|(t, _)| t.contains(text))
            .map(|(_, paint)| paint.clone())
    };
    assert_eq!(colour("lit"), Some(folio_component::Paint::Solid(RED)));
    assert_eq!(colour("bold"), Some(folio_component::Paint::Solid(BLUE)));
    assert_eq!(dim.area, on.area);
}

#[test]
fn a_state_rule_takes_the_token_its_subtree_sets() {
    // State rules are applied by the walk that sets tokens for a subtree,
    // so a lamp in a `.solo` section lights in the solo colour (#1661).
    let world = world(
        "$ink: #1f77b4;\nsection.solo { $ink: #d62728; }\nlamp:on { color: $ink; }\n",
        "= Plain\n\nA #lamps.lamp[lamp].\n\n#section(class: \"solo\")[= Solo\n\nA #lamps.lamp[lamp].]\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamps = styles.locations("lamp");
    assert_eq!(lamps.len(), 2);
    let lit = |lamp: Location| {
        let on = styles.state(&world, lamp, &["on"]).unwrap();
        styles.color(on.style(lamp).unwrap())
    };
    assert_eq!(lit(lamps[0]), Some(Value::Color(BLUE)));
    assert_eq!(lit(lamps[1]), Some(Value::Color(RED)));
}

#[test]
fn a_default_state_rule_takes_the_token_its_subtree_sets() {
    // So does a state rule of the component's default stylesheet, whose
    // declarations a subtree's tokens reach by their rule (#1661).
    let world = world_with(
        Some("lamp:on { color: $ink; }\n"),
        "$ink: #1f77b4;\nsection.solo { $ink: #d62728; }\n",
        "= Plain\n\nA #lamps.lamp[lamp].\n\n#section(class: \"solo\")[= Solo\n\nA #lamps.lamp[lamp].]\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamps = styles.locations("lamp");
    let lit = |lamp: Location| {
        let on = styles.state(&world, lamp, &["on"]).unwrap();
        styles.color(on.style(lamp).unwrap())
    };
    assert_eq!(lit(lamps[0]), Some(Value::Color(BLUE)));
    assert_eq!(lit(lamps[1]), Some(Value::Color(RED)));
}

/// The SVG drawings that paint in `currentColor` in an element, as icons,
/// take its colour in a state, as its glyphs do (SPEC §7.2, #1642).
#[test]
fn a_change_of_state_recolours_icons() {
    let mut world = world(
        "lamp:on { color: #d62728; }\n",
        "A #lamps.lamp[#icon(\"dot.svg\") lit] lamp.\n",
    );
    world
        .set_file(
            "dot.svg",
            &br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><circle cx="5" cy="5" r="4" fill="currentColor"/></svg>"#[..],
        )
        .unwrap();
    assert_eq!(diagnostics(&world), "");
    let lamp = Styles::of(&world).locations("lamp")[0];
    fn images(fragment: &folio::Fragment, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                folio_component::FragmentItem::Group(group) => images(group, out),
                folio_component::FragmentItem::Image(image) => {
                    out.push(String::from_utf8(image.image.bytes().to_vec()).unwrap())
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut before = Vec::new();
    images(&pages.pages[0].fragment, &mut before);
    assert!(before[0].contains("color=\"#000000\""), "{before:?}");
    let painted = folio::repaint(&world, Target::Pdf, None, 0, lamp, &["on"])
        .unwrap()
        .unwrap();
    let mut after = Vec::new();
    images(&painted.fragment, &mut after);
    assert!(after[0].contains("color=\"#d62728\""), "{after:?}");
}
