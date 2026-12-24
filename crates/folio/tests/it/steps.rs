//! Steps (SPEC §10.1, §10.2): the step controls of each slide numbered by
//! the Sequence stage with Beamer's pause counter, and the `:step` rules
//! applied per step by the Step styling stage. Each case is a golden file
//! of its step sequence in `tests/steps/`; `FOLIO_BLESS=1` rewrites them.

use std::fmt::Write as _;
use std::path::PathBuf;

use folio::diag::Files;
use folio::{Diagnostic, Name, Span, Target, World};

/// A world of one slides variant, with `sheet` as its stylesheet.
fn world(sheet: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn slides() -> Option<Name> {
    Some(Name::new("slides").unwrap())
}

/// Where a span is, and the source text it starts with.
fn at(world: &World, span: Span) -> String {
    let resolved = folio::diag::resolve(world, &Diagnostic::warning(span, ""));
    let Some(location) = resolved.location else {
        return "?".into();
    };
    let text = Files::source(world, location.id)
        .map(|source| source.text()[location.bytes.clone()].to_string())
        .unwrap_or_default();
    let mut snippet: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if snippet.chars().count() > 32 {
        snippet = snippet.chars().take(31).collect::<String>() + "…";
    }
    format!(
        "{}:{} {snippet:?}",
        location.start.line + 1,
        location.start.column + 1
    )
}

/// The step sequence of a world's slides, as the golden files write it.
fn dump(world: &World) -> String {
    let mut out = String::new();
    let compiled = folio::compile(world, Target::Pdf, slides().as_ref()).unwrap();
    for diagnostic in &compiled.diagnostics {
        writeln!(
            out,
            "{}: {}",
            diagnostic.severity.name(),
            diagnostic.message
        )
        .unwrap();
    }
    let Some(found) = folio::slides(world, Target::Pdf, slides().as_ref()).unwrap() else {
        out.push_str("no slides\n");
        return out;
    };
    let styles = folio::steps(world, Target::Pdf, slides().as_ref())
        .unwrap()
        .expect("slides have steps");
    let name = |location: folio_component::Location| -> String {
        found
            .slides
            .iter()
            .flat_map(|s| &s.controls)
            .find(|c| c.location == location)
            .map_or_else(|| "?".into(), |c| at(world, c.span))
    };
    for (i, slide) in found.slides.iter().enumerate() {
        write!(out, "slide {}: {} step", i + 1, slide.steps).unwrap();
        if slide.steps != 1 {
            out.push('s');
        }
        if let Some(transition) = &slide.transition {
            write!(out, ", transition {}", effect(transition)).unwrap();
        }
        out.push('\n');
        for control in &slide.controls {
            write!(
                out,
                "  {} {} on {}",
                control.kind.name(),
                at(world, control.span),
                control.steps
            )
            .unwrap();
            for (what, effect_of) in [
                ("entrance", &control.effects.entrance),
                ("exit", &control.effects.exit),
                ("emphasis", &control.effects.emphasis),
                ("state", &control.effects.state),
            ] {
                if let Some(e) = effect_of {
                    write!(out, ", {what} {}", effect(e)).unwrap();
                }
            }
            if let Some(duration) = control.effects.duration {
                write!(out, ", duration {}s", duration.get()).unwrap();
            }
            out.push('\n');
        }
        for step in 1..=slide.steps {
            let state = slide.state(step);
            let style = &styles.slides[i].steps[step as usize - 1];
            write!(out, "  step {step}: layout {}", style.layout).unwrap();
            for (what, list) in [
                ("absent", &state.absent),
                ("hidden", &state.hidden),
                ("alerted", &state.alerted),
                ("text hidden after", &state.pauses),
            ] {
                if !list.is_empty() {
                    let names: Vec<String> = list.iter().map(|l| name(*l)).collect();
                    write!(out, "; {what} {}", names.join(", ")).unwrap();
                }
            }
            if !style.restyled.is_empty() {
                write!(out, "; restyled {}", style.restyled.len()).unwrap();
            }
            out.push('\n');
        }
    }
    out
}

fn effect(effect: &folio::Effect) -> String {
    let mut out = effect.name.as_str().to_string();
    if !effect.args.is_empty() {
        let args: Vec<String> = effect.args.iter().map(|a| format!("{a:?}")).collect();
        write!(out, "({})", args.join(", ")).unwrap();
    }
    if let Some(d) = effect.duration {
        write!(out, " {}s", d.get()).unwrap();
    }
    out
}

/// Checks a case against its golden file, or writes it with `FOLIO_BLESS`.
fn check(name: &str, sheet: &str, text: &str) {
    let world = world(sheet, text);
    let actual = dump(&world);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/steps")
        .join(format!("{name}.txt"));
    if std::env::var_os("FOLIO_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("no golden file {}: run with FOLIO_BLESS=1", path.display()));
    assert_eq!(
        actual, expected,
        "{name}: the step sequence differs from its golden file"
    );
}

/// The example of SPEC §10.1, with the effects of §10.2.
#[test]
fn the_example_of_the_spec() {
    check(
        "example",
        "slide                { transition: fade 300ms; }\n\
         list > list-item     { entrance: fade 250ms; }\n\
         figure               { entrance: wipe(from-left) 400ms; }\n\
         alert                { emphasis-effect: color(#d62728); }\n",
        "#slide[\n\
         \x20 = Projectile motion\n\
         \x20 + Horizontal velocity is constant #pause\n\
         \x20 + Vertical acceleration is $g$ #pause\n\
         \x20 #only(\"3\")[#figure[A parabola.]]\n\
         \x20 #uncover(\"3-\")[The path is a parabola.]\n\
         \x20 #alert(\"4\")[Air resistance is neglected.]\n\
         ]\n",
    );
}

/// `+` stands for the counter and advances it; `.` repeats the last `+`.
#[test]
fn plus_and_dot() {
    check(
        "plus-and-dot",
        "",
        "#slide[\n\
         #uncover(\"+-\")[First.]\n\n\
         #uncover(\"+-\")[Second.]\n\n\
         #alert(\".\")[With the second.]\n\n\
         #only(\"+\")[Third only.]\n\
         ]\n",
    );
}

/// A pause between `+` steps: the counter is shared, and each slide starts
/// its own.
#[test]
fn pauses_and_pluses_share_the_counter() {
    check(
        "pause-and-plus",
        "",
        "#slide[\n\
         Before. #pause After the pause.\n\n\
         #uncover(\"+-\")[At the counter.]\n\n\
         #pause\n\n\
         Last.\n\
         ]\n\n\
         #slide[\n\
         #uncover(\"+-\")[A new slide starts at one.]\n\
         ]\n",
    );
}

/// Ranges open at either end, lists, the `steps:` field, a revealed list,
/// and a pause inside an element.
#[test]
fn ranges_lists_fields_and_reveal() {
    check(
        "ranges",
        "list { reveal: true; }\n",
        "#slide[\n\
         #only(\"-2\")[Up to two.]\n\n\
         #uncover(\"1,3-4\")[One, three and four.]\n\n\
         - Item one\n\
         - Item two\n\n\
         #figure(steps: \"5\")[On five.]\n\n\
         #uncover(\"1-\")[Inside #pause after.]\n\
         ]\n",
    );
}

/// Paint-only `:step` rules keep the layout; layout-affecting ones and
/// `#only` make layouts of their own. A rule beyond the last step warns.
#[test]
fn step_rules_and_layouts() {
    check(
        "step-rules",
        "emph:step(2) { color: #d62728; }\n\
         strong:step(3) { font-size: 20pt; }\n\
         paragraph:step(9) { color: #1f77b4; }\n",
        "#slide[\n\
         Some _paint_ and *size*. #pause\n\n\
         More. #pause\n\n\
         #only(\"4\")[Only on four.]\n\
         ]\n",
    );
}

/// Errors: `.` before any `+`, a malformed specification, which leaves the
/// counter as it was, `reveal` and `step` in a `:step` rule and an effect outside the
/// vocabulary.
#[test]
fn errors() {
    check(
        "errors",
        "list:step(2) { reveal: true; }\n\
         paragraph:step(2) { step: next; }\n\
         figure { entrance: spin; }\n",
        "#slide[\n\
         #uncover(\".\")[No plus yet.]\n\n\
         #only(\"3-1\")[Backwards.]\n\n\
         #only(\"+,x\")[A failed plus does not count.]\n\n\
         #uncover(\"+-\")[So this is from one.]\n\n\
         #figure[A figure.]\n\
         ]\n",
    );
}

/// A `:step` rule that changes a size reaches what the element holds
/// through the cascade: a nested size in `em` follows it, and the step is a
/// layout of its own (#899).
#[test]
fn relative_values_follow_a_step() {
    check(
        "relative",
        "emph { font-size: 1.5em; }\n\
         strong:step(2) { font-size: 20pt; }\n\
         strong:step(3) { color: #d62728; }\n",
        "#slide[\n\
         Some *bold and _nested_ text*. #pause\n\n\
         More. #pause\n\n\
         Last.\n\
         ]\n",
    );
}

/// The nested `1.5em` size of a step whose rule sets its parent to 20pt
/// is 30pt on that step.
#[test]
fn a_nested_em_size_is_recomputed_on_its_step() {
    let world = world(
        "emph { font-size: 1.5em; }\nstrong:step(2) { font-size: 20pt; }\n",
        "#slide[\nSome *bold and _nested_ text*. #pause\n\nMore.\n]\n",
    );
    let styles = folio::steps(&world, Target::Pdf, slides().as_ref())
        .unwrap()
        .unwrap();
    let styled = folio::styles(&world, Target::Pdf, slides().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let size = |style: &folio::style::ComputedStyle| {
        style.value(props, props.builtin("font-size")).cloned()
    };
    let sizes: Vec<_> = styles.slides[0].steps[1]
        .restyled
        .iter()
        .map(|(_, style)| size(style))
        .collect();
    assert_eq!(
        sizes,
        vec![
            Some(folio_component::Value::Length(folio::Abs::pt(20.0))),
            Some(folio_component::Value::Length(folio::Abs::pt(30.0))),
        ]
    );
    assert!(styles.slides[0].steps[0].restyled.is_empty());
}

/// A float on a slide is set where it is written, but a `:step` rule that
/// places it keeps its effect on its steps (#899).
#[test]
fn a_step_rule_keeps_what_it_sets_over_the_sequence_stage() {
    let world = world(
        "figure:step(2) { placement: top; }\n",
        "#slide[\nText. #pause\n\n#figure[A figure.]\n]\n",
    );
    let styles = folio::steps(&world, Target::Pdf, slides().as_ref())
        .unwrap()
        .unwrap();
    let styled = folio::styles(&world, Target::Pdf, slides().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let placement: Vec<_> = styles.slides[0].steps[1]
        .restyled
        .iter()
        .map(|(_, style)| style.value(props, props.builtin("placement")).cloned())
        .collect();
    assert_eq!(
        placement,
        vec![Some(folio_component::Value::Keyword(
            Name::new("top").unwrap()
        ))]
    );
}

/// `step: next` from a stylesheet: each element it styles appears from the
/// step after the highest its slide has named, its space kept, and what
/// follows it is not held back (D-103-4); an element's own `steps:` wins.
#[test]
fn step_next() {
    check(
        "step-next",
        "figure.answer { step: next; }\n",
        "#slide[\n\
         Question one.\n\n\
         #figure(class: \"answer\")[First answer.]\n\n\
         Question two, shown from the start.\n\n\
         #figure(class: \"answer\")[Second answer.]\n\n\
         #figure(class: \"answer\", steps: \"2\")[Its own steps.]\n\
         ]\n",
    );
}

/// The outermost elements of `node` that `pick` picks: those whose parent
/// it does not pick.
fn outermost(
    node: &folio::style::StyledNode,
    pick: &dyn Fn(&folio::style::StyledNode) -> bool,
    parent: bool,
    out: &mut Vec<folio_component::Location>,
) {
    let picked = pick(node);
    if picked && !parent {
        out.push(node.location);
    }
    for child in node.children.iter() {
        outermost(child, pick, picked, out);
    }
}

/// Checks that `selector:step(2)` restyles on step 2 what `selector` makes
/// bold in the cascade, of what the slide shows.
fn same_selection(selector: &str, text: &str) {
    let world = world(
        &format!(
            "{selector} {{ font-weight: bold; }}\n\
             {selector}:step(2) {{ color: #d62728; }}\n"
        ),
        text,
    );
    let styled = folio::styles(&world, Target::Pdf, slides().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let weight = props.builtin("font-weight");
    let steps = folio::steps(&world, Target::Pdf, slides().as_ref())
        .unwrap()
        .unwrap();
    let restyled: std::collections::HashSet<_> = steps.slides[0].steps[1]
        .restyled
        .iter()
        .map(|(location, _)| *location)
        .collect();
    let mut bold = Vec::new();
    outermost(
        &styled.root,
        &|n| match n.style.value(props, weight) {
            Some(folio_component::Value::Int(w)) => *w >= 700,
            Some(folio_component::Value::Keyword(k)) => k.as_str() == "bold",
            _ => false,
        },
        false,
        &mut bold,
    );
    let mut stepped = Vec::new();
    outermost(
        &styled.root,
        &|n| restyled.contains(&n.location),
        false,
        &mut stepped,
    );
    assert!(!bold.is_empty(), "{selector}: the cascade selects nothing");
    assert_eq!(stepped, bold, "{selector}");
}

/// A `:step` rule selects the elements its selector selects without
/// `:step` (SPEC §10.2): structural selectors (`:first`, `:nth`, `+`)
/// count the siblings the cascade counts, those a variant hides included,
/// and `:nth-col` the columns it places cells in (#914).
#[test]
fn a_step_rule_counts_the_siblings_the_cascade_counts() {
    let text =
        "#slide[\n#in-variant(\"other\")[Hidden.]\n\nFirst.\n\nSecond. #pause\n\nThird.\n]\n";
    for selector in [
        "paragraph:nth(2)",
        "paragraph:nth(3)",
        "paragraph + paragraph",
    ] {
        same_selection(selector, text);
    }
    for selector in ["cell:nth-col(2)", "cell:nth-row(2)", "cell:header"] {
        same_selection(
            selector,
            "#slide[\nA table. #pause\n\n#grid[\n| a | b |\n|---|---|\n| c | d |\n]\n]\n",
        );
    }
}

/// A `:step` rule sees the previous sibling that `+` reaches as the cascade
/// does: with its position, its column and what it holds.
#[test]
fn a_step_rule_sees_what_the_previous_sibling_is() {
    let text = "#slide[\nPlain.\n\nWith _set_ text. #pause\n\nAfter it.\n\nLast.\n]\n";
    for selector in [
        "paragraph:has(emph) + paragraph",
        "paragraph:first + paragraph",
        "paragraph:nth(2) + paragraph",
    ] {
        same_selection(selector, text);
    }
    same_selection(
        "cell:nth-col(1) + cell",
        "#slide[\nA table. #pause\n\n#grid[\n| a | b |\n| c | d |\n]\n]\n",
    );
}

/// A step control's steps given by name, its body a content block after
/// them (`#uncover(on: "2-")[..]`, as SPEC §10.1 writes it and the insert
/// menu inserts it), are the same controls as given by position.
#[test]
fn steps_given_by_name_with_a_body() {
    let named = world(
        "",
        "#slide[\n\
         #uncover(on: \"+-\")[First.]\n\n\
         #only(on: \"2\")[Second.]\n\n\
         #alert(on: \".\")[Again.]\n\
         ]\n",
    );
    let positional = world(
        "",
        "#slide[\n\
         #uncover(\"+-\")[First.]\n\n\
         #only(\"2\")[Second.]\n\n\
         #alert(\".\")[Again.]\n\
         ]\n",
    );
    let dumped = dump(&named);
    assert!(!dumped.contains("error"), "{dumped}");
    // The same steps, at the same places of their lines.
    let lines = |d: &str| -> Vec<String> { d.lines().map(|l| l.replace("on: ", "")).collect() };
    assert_eq!(lines(&dumped), lines(&dump(&positional)));
}

#[test]
fn a_scoped_field_leaves_its_field_to_a_position() {
    // A scoped field gives no field of that name: content after it still
    // binds by position from the first field.
    let scoped = world(
        "",
        "#figure(keep-with-next@pptx: true)[Body][The long caption]\n",
    );
    let dumped = dump(&scoped);
    assert!(!dumped.contains("error"), "{dumped}");
}
