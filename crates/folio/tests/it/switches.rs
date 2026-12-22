//! Switches (SPEC §6.1, D-1329-1): declared once in the manifest with their
//! values, set by variants, and tested by `@variant[audience=teacher]`,
//! `#in-variant(audience: "teacher")` and `switch.audience`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use folio::{Diagnostic, Event, Name, Severity, Target, World};

const PROJECT: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                       lang = \"en\"\nstyles = [\"main.fsty\"]\n\n";

const SWITCHES: &str = "[switches]\naudience = [\"student\", \"teacher\"]\n\
                        answers = [\"none\", \"overlay\", \"appendix\"]\n\n";

/// A handout, which takes both defaults, a key and a mark scheme.
const VARIANTS: &str = "[variants.handout]\ntargets = [\"pdf\", \"docx\"]\n\n\
                        [variants.key]\ntargets = [\"pdf\"]\naudience = \"teacher\"\n\
                        answers = \"overlay\"\n\n\
                        [variants.markscheme]\ntargets = [\"pdf\"]\naudience = \"teacher\"\n\
                        answers = \"appendix\"\n";

fn manifest() -> String {
    format!("{PROJECT}{SWITCHES}{VARIANTS}")
}

fn world(style: &str, text: &str) -> World {
    world_of(&manifest(), style, text)
}

fn world_of(manifest: &str, style: &str, text: &str) -> World {
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

fn paragraphs(world: &World, variant: Option<&str>) -> Vec<String> {
    let variant = variant.map(name);
    folio::text(world, Target::Pdf, variant.as_ref())
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect()
}

/// What each of the three variants shows, as one line.
fn shown(world: &World) -> [String; 3] {
    ["handout", "key", "markscheme"].map(|v| {
        let mut found = diagnostics(world, v);
        found.retain(|d| d.code.as_deref() != Some("package-pin"));
        assert!(found.is_empty(), "{v}: {found:?}");
        paragraphs(world, Some(v)).join(" / ")
    })
}

fn diagnostics(world: &World, variant: &str) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The message and first hint of each error of the key's build.
fn errors(world: &World) -> Vec<(String, String)> {
    diagnostics(world, "key")
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            let hint = d.hints.first().map(ToString::to_string);
            (d.message.to_string(), hint.unwrap_or_default())
        })
        .collect()
}

fn manifest_errors(text: &str) -> Vec<(String, String)> {
    World::new(text)
        .unwrap_err()
        .iter()
        .map(|e| {
            let hint = e.hints.first().map(ToString::to_string);
            (e.message.to_string(), hint.unwrap_or_default())
        })
        .collect()
}

fn pair(message: &str, hint: &str) -> (String, String) {
    (message.into(), hint.into())
}

#[test]
fn content_names_switches_or_several_variants() {
    let world = world(
        "",
        "#in-variant(audience: \"teacher\")[a]\n\n\
         #in-variant(audience: \"teacher\", answers: \"appendix\")[b]\n\n\
         #in-variant(answers: (\"none\", \"appendix\"))[c]\n\n\
         #except-variant(audience: \"teacher\", answers: \"appendix\")[d]\n\n\
         #in-variant(\"key\", \"handout\")[e]\n\n\
         #except-variant((\"key\", \"handout\"))[f]\n\n\
         #in-variant(answers: \"none\")[g]\n",
    );
    assert_eq!(
        shown(&world),
        ["c / d / e / g", "a / d / e", "a / b / c / f"]
    );
}

#[test]
fn stylesheets_test_switches() {
    let world = world(
        "strong, emph { display: none; }\n\
         @variant[audience=teacher] { strong.a { display: inline; } }\n\
         @variant[audience=teacher][answers=appendix] { strong.b { display: inline; } }\n\
         @variant handout, [answers=appendix] { strong.c { display: inline; } }\n\
         @variant[answers=none] { strong.d { display: inline; } }\n\
         @variant[answers=\"overlay\"] { strong.e { display: inline; } }\n",
        "#strong(class: \"a\")[a] #strong(class: \"b\")[b] #strong(class: \"c\")[c] \
         #strong(class: \"d\")[d] #strong(class: \"e\")[e]\n",
    );
    assert_eq!(shown(&world), ["c d", "a e", "a b c"]);
}

/// A block that tests a switch ranks as one that names a variant: above the
/// project's plain rules, whatever their specificity, and in source order
/// among overlays.
#[test]
fn a_switch_ranks_as_a_variant() {
    let world = world(
        "@variant[audience=teacher] { strong { font-weight: 300; } }\n\
         @variant key { strong { font-weight: 500; } }\n\
         strong.x { font-weight: 900; }\n",
        "#strong(class: \"x\")[a]\n",
    );
    let weight = |variant: &str| {
        let styled = folio::styles(&world, Target::Pdf, Some(&name(variant)))
            .unwrap()
            .unwrap();
        let node = styled
            .nodes()
            .into_iter()
            .find(|n| format!("{:?}", n.name).contains("strong"))
            .unwrap();
        format!("{:?}", styled.value(node, "font-weight").unwrap())
    };
    assert_eq!(
        ["handout", "key", "markscheme"].map(weight),
        ["Int(900)", "Int(500)", "Int(300)"]
    );
}

#[test]
fn scoped_rules_test_switches() {
    let world = world(
        "",
        "#rule @variant[audience=teacher] strong { display: none; }\n\
         #rule @variant [answers=none] [level=1] { display: none; }\n\n*a* b\n\n= Heading\n",
    );
    assert_eq!(shown(&world), ["a b", "b / Heading", "b / Heading"]);
}

#[test]
fn scripts_read_switches() {
    let world = world(
        "",
        "#for x in (1,) [#switch.audience #switch.answers #switch.len() \
         #if switch.answers in (\"overlay\", \"appendix\") [yes]]\n",
    );
    assert_eq!(
        shown(&world).map(|s| s.trim().to_string()),
        [
            "student none 2",
            "teacher overlay 2 yes",
            "teacher appendix 2 yes"
        ]
    );
    // A script's own `switch` is its own.
    let world = self::world("", "#let switch = (on: \"no\")\n#(switch.on == \"yes\")\n");
    assert_eq!(shown(&world), ["false", "false", "false"]);
}

/// Rows of a grid are chosen by evaluation, with the same conditions.
#[test]
fn rows_test_switches() {
    let world = world(
        "",
        "#grid(column-tracks: 1)[\n  | a |\n\
         \x20 #in-variant(audience: \"teacher\", answers: \"overlay\")[\n    | b |\n  ]\n\
         \x20 #except-variant(\"key\", \"handout\")[\n    | c |\n  ]\n]\n",
    );
    assert_eq!(shown(&world), ["a", "a / b", "a / c"]);
}

/// A project without variants has one build, whose switches have their first
/// values.
#[test]
fn a_project_without_variants_has_the_defaults() {
    let world = world_of(
        &format!("{PROJECT}{SWITCHES}"),
        "strong { display: none; }\n@variant[audience=student] { strong { display: inline; } }\n",
        "#in-variant(audience: \"student\")[a] #in-variant(audience: \"teacher\")[b] *c* \
         #switch.audience\n",
    );
    assert_eq!(paragraphs(&world, None), ["a c student"]);
}

#[test]
fn what_is_not_declared_is_an_error_where_it_is_written() {
    let text = "#in-variant(audiance: \"teacher\")[a]\n\n\
                #except-variant(audience: \"techer\")[b]\n\n\
                #switch.answer\n\n\
                #(switch.answers == \"overlai\")\n\n\
                #(\"pupil\" in (switch.audience,)) #(switch.audience in (\"pupil\",))\n\n\
                #rule @variant[audience=teachr] strong { color: #000; }\n\n\
                #grid[\n  #in-variant(answers: \"all\")[| a |]\n]\n";
    let world = world(
        "@variant[audiance=teacher] { strong { color: #000; } }\n\
         @variant key, [answers=overlays] { strong { color: #000; } }\n",
        text,
    );
    let mut found = errors(&world);
    found.sort();
    assert_eq!(
        found,
        [
            pair("no switch `answer` is declared", "did you mean `answers`?"),
            pair(
                "no switch `audiance` is declared",
                "did you mean `audience`?"
            ),
            pair(
                "no switch `audiance` is declared",
                "did you mean `audience`?"
            ),
            pair(
                "the switch `answers` has no value `all`",
                "its values are `none`, `overlay`, `appendix`"
            ),
            pair(
                "the switch `answers` has no value `overlai`",
                "did you mean `overlay`?"
            ),
            pair(
                "the switch `answers` has no value `overlays`",
                "did you mean `overlay`?"
            ),
            pair(
                "the switch `audience` has no value `pupil`",
                "its values are `student`, `teacher`"
            ),
            pair(
                "the switch `audience` has no value `teachr`",
                "did you mean `teacher`?"
            ),
            pair(
                "the switch `audience` has no value `techer`",
                "did you mean `teacher`?"
            ),
        ]
    );
    // At the argument, not the whole call.
    let at = |message: &str| {
        let found = diagnostics(&world, "key");
        let found = found.iter().find(|d| d.message.contains(message)).unwrap();
        let bytes = folio::diag::resolve(&world, found).location.unwrap().bytes;
        text[bytes].to_string()
    };
    assert_eq!(at("`techer`"), "audience: \"techer\"");
    assert_eq!(at("`answer` is"), "answer");
    assert_eq!(at("`overlai`"), "\"overlai\"");
}

#[test]
fn conditions_that_say_nothing_or_both_are_errors() {
    let message = |call: &str| {
        let found = errors(&world("", call));
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].0.clone()
    };
    assert_eq!(
        message("#in-variant[a]"),
        "`in-variant` needs a variant or a switch"
    );
    assert_eq!(
        message("#in-variant(\"key\", audience: \"teacher\")[a]"),
        "`in-variant` takes variants or switches, not both"
    );
    assert_eq!(
        message("#in-variant(audience: ())[a]"),
        "the switch `audience` is given no value"
    );
    assert_eq!(
        message("#in-variant(audience: 3)[a]"),
        "expected a string, or an array of strings, found an int"
    );
    // Text by position is one more variant, not the content.
    assert_eq!(
        message("#in-variant(\"key\", \"Accept 7.2 m.\")"),
        "`in-variant` has no content"
    );
    assert_eq!(
        message("#let more = [x]\n#grid[\n#in-variant(\"key\", more)[\n| b |\n]\n]"),
        "in a grid's body, `#in-variant` takes only variants or switches, and its rows or cells"
    );
    // One inside the other asks for both.
    let world = world(
        "",
        "#in-variant(\"key\", \"handout\")[#in-variant(audience: \"teacher\")[a]]\n",
    );
    assert_eq!(shown(&world), ["", "a", ""]);
}

/// The insert menu writes the condition of the content it wraps, which an
/// editor cannot take away again.
#[test]
fn an_inserted_condition_names_a_variant() {
    let world = world("", "a\n");
    let menu = folio::affordance::insert_menu(&world, "en");
    for element in ["in-variant", "except-variant"] {
        let entry = menu.iter().find(|e| e.element == element).unwrap();
        let required: Vec<&str> = entry.required.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(required, ["variant"]);
    }
}

#[test]
fn the_manifest_checks_switches() {
    let text = format!(
        "{PROJECT}[switches]\naudience = [\"student\", \"teacher\"]\nstyles = [\"a\"]\n\
         class = [\"a\"]\nempty = []\ntwice = [\"a\", \"a\"]\n\n\
         [variants.key]\ntargets = [\"pdf\"]\naudience = \"techer\"\naudiance = \"teacher\"\n"
    );
    assert_eq!(
        manifest_errors(&text),
        [
            pair(
                "a switch cannot be called `styles`",
                "`styles` in `[variants.<name>]` has a meaning already"
            ),
            pair(
                "a switch cannot be called `class`",
                "`#in-variant(class: ..)` has a meaning already"
            ),
            pair(
                "switch `empty` has no values",
                "list its values, the usual one first: `[\"student\", \"teacher\"]`"
            ),
            pair("duplicate item in `twice`", ""),
            pair(
                "the switch `audience` has no value `techer`",
                "did you mean `teacher`?"
            ),
            pair(
                "unknown key `audiance` in `[variants.key]`",
                "did you mean `audience`?"
            ),
        ]
    );
}

/// An `#if` that only tests a switch is told of `#in-variant`, as one that
/// tests `variant` is.
#[test]
fn the_lint_reads_switches() {
    let world = world(
        "",
        "#if switch.audience == \"teacher\" [a]\n\n\
         #if \"none\" != switch.answers [b]\n\n\
         #if switch.answers in (\"overlay\", \"appendix\") [c]\n\n\
         #if variant in (\"key\", \"markscheme\") [d]\n",
    );
    let found = diagnostics(&world, "handout");
    assert!(
        found
            .iter()
            .all(|d| d.code.as_deref() == Some("variant-condition")),
        "{found:?}"
    );
    assert_eq!(
        found[0].message,
        "this `if` only tests whether the switch `audience` is \"teacher\", which the content can \
         say without a script"
    );
    let advice = [
        (
            "#in-variant(audience: \"teacher\")[..]",
            "@variant[audience=teacher]",
        ),
        (
            "#except-variant(answers: \"none\")[..]",
            "@variant[answers=none]",
        ),
        (
            "#in-variant(answers: (\"overlay\", \"appendix\"))[..]",
            "@variant[answers=overlay], [answers=appendix]",
        ),
        (
            "#in-variant(\"key\", \"markscheme\")[..]",
            "@variant key, markscheme",
        ),
    ];
    assert_eq!(found.len(), advice.len());
    for (d, (call, block)) in found.iter().zip(advice) {
        assert!(
            d.hints[0].contains(&format!("`{call}`")) && d.hints[0].contains(&format!("`{block}`")),
            "{d:?}"
        );
    }
}

/// What a switch hides is hidden: the leak check searches for it, and finds
/// nothing where it is only behind the condition, and the text where it is
/// written elsewhere too (SPEC §6.4).
#[test]
fn the_leak_check_follows_switches() {
    const NOTE: &str = "The speed is nineteen point six metres per second";
    let leaks = |subject: &str, variant: &str| {
        let world = world(
            "emph { display: none; }\n@variant[audience=teacher] { emph { display: inline; } }\n",
            &format!(
                "#doc(title: [Forces], subject: \"{subject}\")\n\nA ball is dropped.\n\n\
                 #in-variant(audience: \"teacher\")[{NOTE}.]\n\n_{NOTE}._\n\n\
                 #if switch.answers == \"appendix\" {{ [Award one mark for the equation used.] }}\n"
            ),
        );
        folio::check_leaks(&world, Target::Pdf, Some(&name(variant)), None)
            .unwrap()
            .iter()
            .filter_map(|d| d.code.as_deref().map(str::to_string))
            .collect::<Vec<_>>()
    };
    assert!(leaks("Motion", "handout").is_empty());
    assert!(leaks("Motion", "markscheme").is_empty());
    assert!(!leaks(NOTE, "handout").is_empty());
    assert!(leaks(NOTE, "key").is_empty());
    assert!(!leaks("Award one mark for the equation used", "key").is_empty());
}

/// A numbering group's variants share numbers whatever switch hides what
/// they count.
#[test]
fn a_numbering_group_counts_what_a_switch_hides() {
    let world = world_of(
        &format!(
            "{}\n[numbering-groups.paper]\nvariants = [\"handout\", \"key\"]\n\
             shared-counters = [\"heading\"]\n",
            manifest()
        ),
        "heading { numbering: \"1\"; }\n",
        "= One\n\n#in-variant(audience: \"teacher\")[\n= Two\n\nx\n]\n\n= Three\n",
    );
    assert_eq!(
        paragraphs(&world, Some("handout")).join("/"),
        "1\u{a0}One/3\u{a0}Three"
    );
    assert_eq!(
        paragraphs(&world, Some("key")).join("/"),
        "1\u{a0}One/2\u{a0}Two/x/3\u{a0}Three"
    );
}

/// How many times each query ran, by name.
type Counts = Arc<Mutex<BTreeMap<String, usize>>>;

/// Setting a switch in the manifest reaches the next build, and evaluates
/// again only the content that reads a switch, as `variant` does.
#[test]
fn a_changed_switch_reaches_the_next_build() {
    let counts = Counts::default();
    let sink = counts.clone();
    let mut world = World::builder()
        .on_event(move |event| {
            if let Event::Execute { query } = event {
                *sink.lock().unwrap().entry(query.to_string()).or_default() += 1;
            }
        })
        .build(&manifest(), None)
        .unwrap();
    world
        .set_source(
            "main.fsty",
            "strong { display: none; }\n@variant[audience=teacher] { strong { display: inline; } }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "#in-variant(audience: \"teacher\")[a] *b* c\n")
        .unwrap();
    assert_eq!(shown(&world), ["c", "a b c", "a b c"]);
    counts.lock().unwrap().clear();
    let changed = manifest().replacen("audience = \"teacher\"\n", "audience = \"student\"\n", 1);
    world.set_manifest(&changed).unwrap();
    assert_eq!(shown(&world), ["c", "c", "a b c"]);
    // Content that only names a switch is evaluated once for every variant.
    assert_eq!(counts.lock().unwrap().get("eval_file"), None, "{counts:?}");

    // Content that reads one is evaluated for each variant, and again only
    // for the variant whose switch changed.
    world.set_manifest(&manifest()).unwrap();
    world.set_source("main.fol", "#switch.audience\n").unwrap();
    assert_eq!(shown(&world), ["student", "teacher", "teacher"]);
    counts.lock().unwrap().clear();
    world.set_manifest(&changed).unwrap();
    assert_eq!(shown(&world), ["student", "student", "teacher"]);
    assert_eq!(
        counts.lock().unwrap().get("eval_file"),
        Some(&1),
        "{counts:?}"
    );
}

/// A component's own stylesheet may test a switch the project does not
/// declare: it does not match, and nothing is reported.
#[test]
fn a_packages_sheet_may_test_switches_the_project_lacks() {
    let package = |world: &mut World| {
        world
            .set_file(
                "house/folio-package.toml",
                "[package]\nname = \"@test/house\"\nversion = \"0.1.0\"\n\
                 folio-component = \"1\"\nedition = \"2027\"\nstyle = \"house.fsty\"\n"
                    .as_bytes()
                    .to_vec(),
            )
            .unwrap();
        world
            .set_source(
                "house/lib.fol",
                "#element callout() {\n  kind: block\n  body: blocks\n}\n",
            )
            .unwrap();
        world
            .set_source(
                "house/house.fsty",
                "callout { display: none; }\n\
                 @variant[audience=teacher] { callout { display: block; } }\n",
            )
            .unwrap();
        world
            .set_source("main.fol", "a\n\n#house.callout[b]\n")
            .unwrap();
        world.set_source("main.fsty", "").unwrap();
    };
    let components = "[components]\n\"@test/house\" = { path = \"house\" }\n\n";
    let mut world = World::new(&format!("{}{components}", manifest())).unwrap();
    package(&mut world);
    assert_eq!(shown(&world), ["a", "a / b", "a / b"]);

    let plain = format!("{PROJECT}[variants.key]\ntargets = [\"pdf\"]\n\n{components}");
    let mut world = World::new(&plain).unwrap();
    package(&mut world);
    assert_eq!(errors(&world), []);
    assert_eq!(paragraphs(&world, Some("key")), ["a"]);
}

/// `folio promote` writes the blocks of a scoped rule's switches.
#[test]
fn promotion_keeps_the_scope() {
    let world = world(
        "strong { color: #000; }\n",
        "#rule @variant [audience=teacher], handout strong { color: #ff0000; }\n\n*a*\n",
    );
    let overrides = folio::overrides(&world, world.versioned_builds()).unwrap();
    assert_eq!(
        overrides[0].scope.as_deref(),
        Some("variant[audience=teacher], handout")
    );
}
