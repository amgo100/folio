//! Component states in stylesheets (SPEC §3.2, §3.5, #130): a rule on a
//! state an element's component declares (`lamp:on`) matches like any
//! rule, but applies only while the element is in the state, never in a
//! static output; the state may stand on any compound of the selector and
//! inside `:has(..)`, and so restyle another element (#1712); it may set paint properties and `state-effect` only, and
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
        let mut styles = self.states_of(world, &[(element, states)]);
        assert!(styles.len() <= 1);
        styles.pop()
    }

    /// The style of each group of elements that some elements' states
    /// restyle.
    fn states_of(&self, world: &World, states: &[(Location, &[&str])]) -> Vec<StateStyle> {
        folio::state_styles(world, Target::Pdf, None, states).unwrap()
    }

    /// The elements the document's state rules match, in document order.
    fn matched(&self) -> Vec<Location> {
        let groups = self.states.groups.iter();
        groups
            .flat_map(|g| g.elements.iter().map(|e| e.location))
            .collect()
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
    assert_eq!(styles.matched(), lamps);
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
    // Each rule reads the states its selector names, all of them; the most
    // specific comes last.
    let element = styles.states.element(lamp).unwrap();
    let read: Vec<String> = element
        .rules
        .iter()
        .flat_map(|rule| rule.when.iter())
        .map(|when| {
            let [(at, names)] = &when[..] else {
                panic!("{when:?}")
            };
            assert_eq!(*at, lamp);
            names.iter().map(Name::as_str).collect::<Vec<_>>().join(",")
        })
        .collect();
    assert_eq!(read, ["on", "blinking", "blinking,on"]);
    let both = styles.state(&world, lamp, &["on", "blinking"]).unwrap();
    assert_eq!(
        styles.state(&world, lamp, &["on", "on"]),
        styles.state(&world, lamp, &["on"])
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
         lamp + :on strong { color: #d62728; }\n\
         lamp:on:step(2) { color: #d62728; }\n\
         lamp:on + figure caption { color: #d62728; }\n\
         lamp:on + figrue { color: #d62728; }\n",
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
    // A state is its element's, so its compound names the element.
    assert!(
        has("warning: unknown pseudo-class `:on`; the rule is ignored @ 3:8"),
        "{found}"
    );
    assert!(
        has("error: a rule cannot name both steps and states"),
        "{found}"
    );
    // The caption is a part of the figure, which holds it.
    assert!(
        has("error: a state rule restyles elements, and `caption` is a part of one"),
        "{found}"
    );
    // A name no element or part has is a warning, as in any rule.
    assert!(has("warning: ") && has("figrue"), "{found}");
    assert!(!has("`figrue` is a part"), "{found}");
    assert_eq!(found.lines().count(), 6, "{found}");
    let styles = Styles::of(&world);
    assert!(styles.states.groups.is_empty());
}

/// The elements of a name that some states colour red, by their place among
/// the elements of that name.
fn red(styles: &Styles, element: &str, states: &[StateStyle]) -> Vec<usize> {
    let style = |at: Location| states.iter().find_map(|s| s.style(at));
    let found = styles.locations(element).into_iter().enumerate();
    found
        .filter(|(_, at)| style(*at).is_some_and(|s| styles.color(s) == Some(Value::Color(RED))))
        .map(|(i, _)| i)
        .collect()
}

/// A state on an earlier compound of a selector, or inside `:has(..)`,
/// restyles the element the selector matches while the element it names is
/// in the state (D-1712-1).
#[test]
fn a_state_restyles_another_element() {
    // The rule, the element it matches and which of its instances follow
    // the first lamp and which the second.
    let text =
        "One #lamps.lamp[a *in*]_next_ *later*.\n\nTwo *here*.\n\nThree #lamps.lamp[b *in*].\n";
    for (selector, element, first, second) in [
        ("lamp:on + emph", "emph", &[0][..], &[][..]),
        ("lamp:on strong", "strong", &[0], &[3]),
        ("lamp:on > strong", "strong", &[0], &[3]),
        ("paragraph:has(lamp:on)", "paragraph", &[0], &[2]),
        ("paragraph:has(lamp:on) strong", "strong", &[0, 1], &[3]),
        (
            "paragraph:has(lamp:on) + paragraph strong",
            "strong",
            &[2],
            &[],
        ),
        ("doc:has(lamp:on) paragraph", "paragraph", &[], &[]),
    ] {
        let world = world(&format!("{selector} {{ color: #d62728; }}\n"), text);
        assert_eq!(diagnostics(&world), "", "{selector}");
        let styles = Styles::of(&world);
        let lamps = styles.locations("lamp");
        assert_eq!((lamps.len(), styles.locations("strong").len()), (2, 4));
        for (lamp, expected) in lamps.iter().zip([first, second]) {
            let lit = styles.states_of(&world, &[(*lamp, &["on"])]);
            assert_eq!(red(&styles, element, &lit), expected, "{selector}");
            // Another state, or none, restyles nothing.
            assert_eq!(styles.states_of(&world, &[(*lamp, &["blinking"])]), []);
        }
        assert_eq!(styles.states_of(&world, &[]), []);
    }
}

/// A rule that names the states of several elements applies while each is
/// in its own.
#[test]
fn a_rule_may_read_several_elements() {
    let world = world(
        "paragraph:has(lamp:on) + paragraph:has(lamp:blinking) + paragraph { color: #d62728; }\n",
        "One #lamps.lamp[a].\n\nTwo #lamps.lamp[b].\n\nThree.\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamps = styles.locations("lamp");
    let on = |a: &[&str], b: &[&str]| {
        let lit = styles.states_of(&world, &[(lamps[0], a), (lamps[1], b)]);
        red(&styles, "paragraph", &lit)
    };
    assert_eq!(on(&["on"], &["blinking"]), [2]);
    assert_eq!(on(&["on"], &["on", "blinking"]), [2]);
    assert_eq!(on(&["on"], &["on"]), [0usize; 0]);
    assert_eq!(on(&["blinking"], &["on"]), [0usize; 0]);
    assert_eq!(on(&["on"], &[]), [0usize; 0]);
}

/// A rule applies while any of the ways it matches holds: a paragraph with
/// two lamps follows either.
#[test]
fn a_rule_follows_every_element_it_can_match() {
    let world = world(
        "paragraph:has(lamp:on) { color: #d62728; }\n",
        "One #lamps.lamp[a] and #lamps.lamp[b].\n",
    );
    let styles = Styles::of(&world);
    let lamps = styles.locations("lamp");
    let on = |states: &[(Location, &[&str])]| {
        red(&styles, "paragraph", &styles.states_of(&world, states))
    };
    assert_eq!(on(&[(lamps[0], &["on"])]), [0]);
    assert_eq!(on(&[(lamps[1], &["on"])]), [0]);
    assert_eq!(on(&[(lamps[0], &["on"]), (lamps[1], &["on"])]), [0]);
    assert_eq!(
        on(&[(lamps[0], &[]), (lamps[1], &["blinking"])]),
        [0usize; 0]
    );
}

/// A rule on states may leave elements out with `:not(..)`, beside the
/// state, on another compound or in the `:has(..)` that names it
/// (D-1342-2); a state cannot stand inside one.
#[test]
fn a_negation_beside_a_state() {
    let text = "One #lamps.lamp(class: \"dim\")[a] #lamps.lamp[b]_next_ *c*.\n\nTwo.\n\nThree.\n";
    for (selector, element, dim, bright) in [
        ("lamp:not(.dim):on", "lamp", &[][..], &[1][..]),
        ("lamp:on:not(.dim)", "lamp", &[], &[1]),
        ("lamp:on:not(:first)", "lamp", &[], &[1]),
        ("lamp:on + emph:not(.x)", "emph", &[], &[0]),
        ("paragraph:has(lamp:not(.dim):on)", "paragraph", &[], &[0]),
        ("paragraph:has(lamp:on):not(:last)", "paragraph", &[0], &[0]),
        ("paragraph:has(lamp:on):not(:first)", "paragraph", &[], &[]),
    ] {
        let world = world(&format!("{selector} {{ color: #d62728; }}\n"), text);
        assert_eq!(diagnostics(&world), "", "{selector}");
        let styles = Styles::of(&world);
        let lamps = styles.locations("lamp");
        for (lamp, expected) in lamps.iter().zip([dim, bright]) {
            let lit = styles.states_of(&world, &[(*lamp, &["on"])]);
            assert_eq!(red(&styles, element, &lit), expected, "{selector}");
        }
    }

    let world = world(
        "lamp:not(:on) { color: #d62728; }\n\
         emph:not(lamp:on) { color: #d62728; }\n\
         paragraph:not(:has(lamp:on)) { color: #d62728; }\n\
         paragraph:has(lamp:not(:on)) { color: #d62728; }\n\
         paragraph:not(:on) { color: #d62728; }\n",
        text,
    );
    let found = diagnostics(&world);
    let refused = |at: &str| {
        let line =
            format!("error: `:on`, a component state, cannot stand in `:not(..)` @ {at} \":on\"");
        assert!(found.lines().any(|l| l == line), "{at}: {found}");
    };
    for at in ["1:10", "2:14", "3:24", "4:24"] {
        refused(at);
    }
    assert!(
        found.contains("warning: unknown pseudo-class `:on`; the rule is ignored @ 5:15"),
        "{found}"
    );
    assert_eq!(found.lines().count(), 5, "{found}");
    let styles = Styles::of(&world);
    assert!(styles.states.groups.is_empty());
    assert_eq!(styles.static_color(styles.locations("emph")[0]), None);
}

/// Restyled elements that hold one another are styled together: the inner
/// one inherits what the outer one's rule sets, and its own rules win over
/// it, whichever elements the rules read.
#[test]
fn restyled_elements_inherit_from_one_another() {
    let world = world(
        "paragraph:has(lamp:on) { color: #1f77b4; }\nlamp:blinking + emph { color: #d62728; }\n",
        "One #lamps.lamp[a]_b *c*_.\n",
    );
    assert_eq!(diagnostics(&world), "");
    let styles = Styles::of(&world);
    let lamp = styles.locations("lamp")[0];
    let strong = styles.locations("strong")[0];
    let paragraph = styles.locations("paragraph")[0];
    let colours = |states: &[&str]| {
        let lit = styles.state(&world, lamp, states).unwrap();
        [paragraph, strong].map(|at| lit.style(at).and_then(|s| styles.color(s)))
    };
    let (red, blue) = (Some(Value::Color(RED)), Some(Value::Color(BLUE)));
    assert_eq!(colours(&["on"]), [blue.clone(), blue.clone()]);
    assert_eq!(colours(&["blinking"]), [None, red.clone()]);
    assert_eq!(colours(&["on", "blinking"]), [blue, red]);
}

/// Another element that a state restyles is repainted on the page laid out
/// before, and the area is its box.
#[test]
fn another_element_is_repainted_without_layout() {
    let log = Log::default();
    let world = world_logged(
        None,
        "paragraph:has(lamp:on) + paragraph { color: #d62728; background: #1f77b4; }\n",
        "One #lamps.lamp[a].\n\nTwo.\n",
        Some(log.clone()),
    );
    assert_eq!(diagnostics(&world), "");
    let lamp = Styles::of(&world).locations("lamp")[0];
    folio::deck_pages(&world, Target::Pdf, None).unwrap();
    log.lock().unwrap().clear();
    let painted = folio::repaint(&world, Target::Pdf, None, 0, &[(lamp, &["on"])])
        .unwrap()
        .unwrap();
    let ran = log.lock().unwrap().clone();
    assert!(ran.iter().all(|q| q.contains("state_style")), "{ran:?}");
    let mut after = Vec::new();
    runs(&painted.fragment, &mut after);
    let red = folio_component::Paint::Solid(RED);
    let lit: String = after
        .iter()
        .filter(|(_, paint)| *paint == red)
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(lit, "Two.");
    assert!(painted.area.is_some());
    assert_eq!(painted.fragment.size, {
        let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        pages.pages[0].fragment.size
    });
}

#[test]
fn a_document_without_state_rules_has_no_state_styles() {
    let world = world("lamp { color: #1f77b4; }\n", "A #lamps.lamp[lamp].\n");
    assert!(Styles::of(&world).states.groups.is_empty());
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
        folio::repaint(&world, Target::Pdf, None, 0, &[(lamp, states)]).unwrap();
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
        let painted = folio::repaint(&world, Target::Pdf, None, 0, &[(lamp, states)])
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
    folio::repaint(&fresh, Target::Pdf, None, 0, &[(lamp, &["blinking", "on"])]).unwrap();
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
    let dim = folio::repaint(&world, Target::Pdf, None, 0, &[(lamp, &["blinking"])])
        .unwrap()
        .unwrap();
    assert_eq!(dim.fragment, pages.pages[0].fragment);
    assert!(dim.area.is_some());
    let on = folio::repaint(&world, Target::Pdf, None, 0, &[(lamp, &["on"])])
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
    assert!(before[0].contains("color:#000000"), "{before:?}");
    let painted = folio::repaint(&world, Target::Pdf, None, 0, &[(lamp, &["on"])])
        .unwrap()
        .unwrap();
    let mut after = Vec::new();
    images(&painted.fragment, &mut after);
    assert!(after[0].contains("color:#d62728"), "{after:?}");
}
