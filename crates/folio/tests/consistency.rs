//! The evaluator answers alike where its parts meet (SPEC §4.4, D-595-1):
//! a string's length counts what its index counts, and every data reader
//! rejects numbers a script cannot hold and keys given twice.

use folio::{Target, World};

const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
";

fn world(main: &str, files: &[(&str, &str)]) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    for (path, text) in files {
        world.set_file(path, text.as_bytes()).unwrap();
    }
    world
}

/// The messages of a build's errors.
fn errors(main: &str, files: &[(&str, &str)]) -> Vec<String> {
    let world = world(main, files);
    folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.to_string())
        .collect()
}

/// The plain text of a document without errors.
fn text(main: &str) -> String {
    assert_eq!(errors(main, &[]), Vec::<String>::new(), "{main}");
    folio::evaluate(&world(main, &[]), None)
        .unwrap()
        .expect("the document evaluates")
        .plain_text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_strings_length_counts_its_characters() {
    // `len` counts what `at`, `slice` and `position` count.
    assert_eq!(
        text("#let s = \"żółć\"\n#s.len() #s.at(3) #s.slice(1, 3) #s.position(\"ć\")\n"),
        "4 ć ół 3"
    );
    assert_eq!(
        text("#let s = \"żółć\"\n#for i in range(s.len()) [#s.at(i)]\n"),
        "żółć"
    );
    assert_eq!(text("#\"\".len() #\"a😀b\".len()\n"), "0 3");
}

#[test]
fn every_reader_rejects_numbers_a_script_cannot_hold() {
    let cases = [
        ("d.toml", "#toml(\"d.toml\")\n", "a = 1\nn = nan\n", "`nan`"),
        (
            "d.toml",
            "#toml(\"d.toml\")\n",
            "x = [1.0, -inf]\n",
            "`-inf`",
        ),
        ("d.toml", "#toml(\"d.toml\")\n", "big = 1e400\n", "`1e400`"),
        ("d.yaml", "#yaml(\"d.yaml\")\n", "n: .nan\n", "`.nan`"),
        ("d.yaml", "#yaml(\"d.yaml\")\n", "n: [1, .inf]\n", "`.inf`"),
        ("d.yaml", "#yaml(\"d.yaml\")\n", "n: 1e400\n", "`1e400`"),
    ];
    for (path, main, data, number) in cases {
        let errors = errors(main, &[(path, data)]);
        assert_eq!(errors.len(), 1, "{data}: {errors:?}");
        assert!(
            errors[0].starts_with(&format!("{number} is not a number Folio can hold (line ")),
            "{data}: {}",
            errors[0]
        );
    }
    // JSON has no such numbers, and one too large to be finite is not
    // valid JSON.
    let errors = errors("#json(\"d.json\")\n", &[("d.json", "{\"a\": 1e400}")]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("the file is not valid JSON"),
        "{errors:?}"
    );
    // Finite numbers read alike in every reader.
    let main = "#str(toml(\"d.toml\").x) #str(yaml(\"d.yaml\").x) #str(json(\"d.json\").x)\n";
    let world = world(
        main,
        &[
            ("d.toml", "x = 2.5e3\n"),
            ("d.yaml", "x: 2.5e3\n"),
            ("d.json", "{\"x\": 2.5e3}"),
        ],
    );
    let content = folio::evaluate(&world, None).unwrap().unwrap();
    assert_eq!(content.plain_text().trim(), "2500.0 2500.0 2500.0");
}

#[test]
fn every_reader_rejects_a_key_given_twice() {
    let cases = [
        (
            "d.json",
            "#json(\"d.json\")\n",
            "{\"a\": 1, \"a\": 2}",
            "line 1, column 10",
        ),
        (
            "d.json",
            "#json(\"d.json\")\n",
            "{\"m\": {\"b\": [{\"a\": 1}, {\"a\": 2}], \"\\u0062\": 3}}",
            "line 1, column 35",
        ),
        (
            "d.yaml",
            "#yaml(\"d.yaml\")\n",
            "a: 1\na: 2\n",
            "line 2, column 4",
        ),
    ];
    for (path, main, data, place) in cases {
        let errors = errors(main, &[(path, data)]);
        assert_eq!(errors.len(), 1, "{data}: {errors:?}");
        assert!(
            errors[0].starts_with("the key `") && errors[0].contains("` is given twice"),
            "{data}: {}",
            errors[0]
        );
        assert!(
            errors[0].ends_with(&format!("({place})")),
            "{data}: {}",
            errors[0]
        );
    }
    // TOML's parser reports it in its own words.
    let errors = errors("#toml(\"d.toml\")\n", &[("d.toml", "a = 1\na = 2\n")]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("duplicate key"), "{errors:?}");
    // The same key in two objects, or as a value, is no duplicate.
    let world = world(
        "#json(\"d.json\").len()\n",
        &[(
            "d.json",
            "{\"a\": {\"a\": \"a\"}, \"b\": [\"a\", {\"a\": 1}]}",
        )],
    );
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
}

#[test]
fn floats_stay_finite_wherever_they_come_from() {
    // Rounding a float too large to scale keeps it.
    assert_eq!(
        text("#(calc.round(1e300, digits: 10) == 1e300) #calc.round(2.5, digits: 300)\n"),
        "true 2.5"
    );
    // A literal with a unit, and a string, are checked as a plain literal
    // is.
    assert_eq!(
        errors("#let l = 1e400pt\n", &[]),
        ["the number is too large"]
    );
    assert_eq!(
        errors("#float(\"inf\")\n", &[]),
        ["`inf` is not a number Folio can hold"]
    );
    // A TOML integer too large for an integer is a float only in decimal.
    let errors = errors(
        "#toml(\"d.toml\")\n",
        &[("d.toml", "x = 0x99999999999999999\n")],
    );
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("`0x99999999999999999` is too large for an integer (line 1"),
        "{errors:?}"
    );
}

#[test]
fn the_call_limit_ends_evaluation_like_the_other_limits() {
    // Once the limit on distinct calls is reached, the file's later
    // constructs do not evaluate on: the error is reported once.
    let main = "#let f(x) = x\n\
                #for i in range(600000) { let _ = f(i) }\n\
                #f(-1) #f(-2) #f(-3)\n";
    let errors = errors(main, &[]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("evaluation made more than 524288 different calls"),
        "{errors:?}"
    );
}
