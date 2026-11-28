//! `folio promote` (SPEC §5.4): each case in `tests/promote/<case>` holds a
//! project in `before/`, the place to promote in `promote.txt`
//! (`file:line[:column] [--class name [--sheet path]]`), and the files the
//! promotion changes in `after/`. Promoting changes exactly those files,
//! with no other difference, and leaves every build's pages as they were.
//! `FOLIO_BLESS=1` writes `after/`.

use std::fs;
use std::path::{Path, PathBuf};

use folio::World;
use folio::promote::{PromoteError, PromoteTo, apply, promote};

fn cases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/promote")
}

/// The files of a directory, as project paths and texts, in path order.
fn files(dir: &Path) -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/");
                out.push((rel, fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    if dir.exists() {
        walk(dir, dir, &mut out);
    }
    out
}

fn world(files: &[(String, String)]) -> World {
    let manifest = &files.iter().find(|(p, _)| p == "folio.toml").unwrap().1;
    let mut world = World::builder().build(manifest, None).unwrap();
    for (path, text) in files {
        if path.ends_with(".fol") || path.ends_with(".fsty") {
            world.set_source(path, text).unwrap();
        }
    }
    world
}

/// The place and target a case's `promote.txt` names.
fn parse(text: &str) -> (String, usize, Option<usize>, PromoteTo) {
    let mut words = text.split_whitespace();
    let place = words.next().unwrap();
    let mut parts = place.split(':');
    let path = parts.next().unwrap().to_string();
    let line = parts.next().unwrap().parse().unwrap();
    let column = parts.next().map(|c| c.parse().unwrap());
    let mut to = PromoteTo::Id;
    while let Some(flag) = words.next() {
        match flag {
            "--class" => {
                to = PromoteTo::Class {
                    name: words.next().unwrap().into(),
                    sheet: None,
                };
            }
            "--sheet" => {
                if let PromoteTo::Class { sheet, .. } = &mut to {
                    *sheet = Some(words.next().unwrap().into());
                }
            }
            other => panic!("unknown flag {other}"),
        }
    }
    (path, line, column, to)
}

#[test]
fn golden_promotions() {
    let bless = std::env::var_os("FOLIO_BLESS").is_some();
    let mut failures = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(cases())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for case in entries {
        let name = case.file_name().unwrap().to_str().unwrap().to_string();
        let before = files(&case.join("before"));
        let mut world = world(&before);
        // A fixture builds without errors before the move.
        for key in world.versioned_builds() {
            let checked = folio::check_versioned(
                &world,
                key.target,
                key.variant.as_ref(),
                key.version.as_ref(),
            )
            .unwrap();
            if checked.has_errors() {
                failures.push(format!(
                    "{name}: before/ has errors: {:?}",
                    checked.diagnostics
                ));
            }
        }
        let (path, line, column, to) =
            parse(&fs::read_to_string(case.join("promote.txt")).unwrap());
        let promotion = match promote(&world, &path, line, column, &to) {
            Ok(promotion) => promotion,
            Err(error) => {
                failures.push(format!("{name}: {error}"));
                continue;
            }
        };
        let changed = match apply(&mut world, &promotion) {
            Ok(changed) => changed,
            Err(error) => {
                failures.push(format!("{name}: {error}"));
                continue;
            }
        };
        let after_dir = case.join("after");
        if bless {
            let _ = fs::remove_dir_all(&after_dir);
            for (path, text) in &changed {
                let file = after_dir.join(path.as_str());
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
            }
            continue;
        }
        // A formatted stylesheet stays formatted (D-54-1).
        for (path, text) in &changed {
            let was = before
                .iter()
                .find(|(p, _)| p == path.as_str())
                .map(|(_, t)| t);
            if path.ends_with(".fsty")
                && was.is_some_and(|t| {
                    folio_syntax::fmt::format_stylesheet(t).ok().as_ref() == Some(t)
                })
                && folio_syntax::fmt::format_stylesheet(text).ok().as_ref() != Some(text)
            {
                failures.push(format!("{name}: {path} is no longer formatted"));
            }
        }
        let mut got: Vec<(String, String)> = changed
            .iter()
            .map(|(p, t)| (p.to_string(), t.clone()))
            .collect();
        got.sort();
        let want = files(&after_dir);
        if got != want {
            failures.push(format!("{name}: got {got:#?}\nwant {want:#?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Whether an error is the one a case expects.
type Expect = dyn Fn(&PromoteError) -> bool;

/// What cannot be promoted is refused, and nothing changes.
#[test]
fn refusals() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/main.fsty\"]\n\n[formatting]\n\
                    overrides-sheet = \"styles/overrides.fsty\"\n";
    let cases: &[(&str, &str, &Expect)] = &[
        ("#styled(font-weight: 700)[Bold]\n", "styled", &|e| {
            *e == PromoteError::Styled
        }),
        (
            "#let gap = 3pt\n#figure(override: (space-before: gap))[A]\n",
            "variable",
            &|e| matches!(e, PromoteError::Script(t) if t == "gap"),
        ),
        ("Plain text.\n", "nothing", &|e| {
            *e == PromoteError::NoOverride
        }),
        (
            "#styled(font-weight: 700)[\n  #rule strong { color: red; }\n  *x*\n]\n",
            "rule in styled",
            &|e| *e == PromoteError::Styled,
        ),
        (
            "#figure(placement: top)[A] #figure(placement: top)[B]\n",
            "ambiguous",
            &|e| *e == PromoteError::Ambiguous(vec![2, 29]),
        ),
    ];
    for (main, what, expected) in cases {
        let mut world = World::builder().build(manifest, None).unwrap();
        world.set_source("main.fol", main).unwrap();
        world.set_source("styles/main.fsty", "").unwrap();
        world.set_source("styles/overrides.fsty", "").unwrap();
        let line = match *what {
            "variable" | "rule in styled" => 2,
            _ => 1,
        };
        let error = promote(&world, "main.fol", line, None, &PromoteTo::Id).unwrap_err();
        assert!(expected(&error), "{what}: {error:?}");
    }
}

/// A move that would change the output is refused, and the world is left
/// as it was: here a later, more specific rule of the project's sheet wins
/// over the class rule that the override becomes.
#[test]
fn a_move_that_changes_the_output_is_refused() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/main.fsty\"]\n";
    let main = "#figure(override: (space-before: 40pt))[A ball.][Caption] <fig:a>\n";
    let sheet = "#{fig:a} {\n  space-before: 1pt;\n}\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    let to = PromoteTo::Class {
        name: "roomy".into(),
        sheet: None,
    };
    let promotion = promote(&world, "main.fol", 1, None, &to).unwrap();
    let error = apply(&mut world, &promotion).unwrap_err();
    assert_eq!(
        error,
        PromoteError::Changed(
            vec!["pdf".into()],
            vec!["`space-before` (styles/main.fsty:1)".into()]
        )
    );
    assert!(
        error
            .to_string()
            .contains("`space-before` (styles/main.fsty:1)"),
        "{error}"
    );
    assert_eq!(world.source("main.fol").unwrap().text(), main);
    assert_eq!(world.source("styles/main.fsty").unwrap().text(), sheet);
}

/// In a strict project whose overrides sheet may hold no id rules, an id
/// rule is refused with a hint to promote to a class.
#[test]
fn id_rules_forbidden_by_strict_mode() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/main.fsty\"]\n\n[formatting]\nmode = \"strict\"\n\
                    overrides-sheet = \"styles/overrides.fsty\"\nallow-overrides-sheet = false\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world
        .set_source("main.fol", "#figure(placement: top)[A]\n")
        .unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("styles/overrides.fsty", "").unwrap();
    let error = promote(&world, "main.fol", 1, None, &PromoteTo::Id).unwrap_err();
    assert_eq!(error, PromoteError::IdRulesForbidden);
    assert!(error.to_string().contains("--class"));
    let to = PromoteTo::Class {
        name: "floating".into(),
        sheet: None,
    };
    assert!(promote(&world, "main.fol", 1, None, &to).is_ok());
}
