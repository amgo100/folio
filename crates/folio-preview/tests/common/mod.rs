//! What the test executables share: presentations of the corpus and the
//! scripts that drive Chromium through Playwright.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a test waits for the preview.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(60);

/// Whether Node.js can load Playwright and Playwright has its Chromium,
/// which the browser test drives.
pub(crate) fn playwright() -> bool {
    let probe = "process.exit(require('fs').existsSync(\
                 require('playwright').chromium.executablePath()) ? 0 : 1)";
    // From the directory the script runs in, so that both find the same
    // Playwright.
    std::process::Command::new("node")
        .current_dir(tests_dir())
        .args(["-e", probe])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs a script of this crate's `tests` directory with Node.js and fails
/// with its output unless it succeeds.
pub(crate) fn node(script: &str, args: &[&str]) {
    let mut child = std::process::Command::new("node")
        .current_dir(tests_dir())
        .arg(script)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The script's own waits end after 30 s; a browser that hangs on
    // launch or close is killed here.
    let deadline = Instant::now() + 2 * TIMEOUT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{script}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// This crate's `tests` directory, which holds the scripts `node` runs.
pub(crate) fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// Presents the acceptance lesson's slides, without the system's fonts.
pub(crate) fn present_lesson() -> folio_preview::present::Presenter {
    let lesson = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson");
    let options = folio_preview::present::PresentOptions::new(lesson)
        .variant("slides")
        .system_fonts(false);
    folio_preview::present::Presenter::start(options).unwrap()
}

/// Presents a corpus project's `slides` variant, without the system's
/// fonts.
pub(crate) fn present_corpus(name: &str) -> folio_preview::present::Presenter {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let options = folio_preview::present::PresentOptions::new(root)
        .variant("slides")
        .system_fonts(false);
    folio_preview::present::Presenter::start(options).unwrap()
}

/// A deck that plays every effect of SPEC §10.2 once (#1302): a slide for
/// each entrance, exit and emphasis, each of two steps, the slides after
/// the first entered by each transition. Its directory, and the effects
/// its moves play, in order, as `effects.js` names them.
pub(crate) fn effects_deck() -> (tempfile::TempDir, Vec<&'static str>) {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "folio.toml",
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\nstyles = [\"deck.fsty\"]\n\n[variants.slides]\ntargets = [\"pdf\"]\n",
    );
    // Each slide: its class, what its controls hold, and the effect.
    let slides: [(&str, &str, &str); 14] = [
        (
            "appear",
            "#uncover(\"2-\")[Appears at once.]",
            "entrance: appear",
        ),
        (
            "fade",
            "#uncover(\"2-\")[Fades in.]",
            "entrance: fade 300ms",
        ),
        (
            "wipe",
            "#uncover(\"2-\")[Wipes in from the right.]",
            "entrance: wipe(from-right) 300ms",
        ),
        (
            "fly",
            "#uncover(\"2-\")[Flies in from below.]",
            "entrance: fly-in(from-bottom) 300ms",
        ),
        (
            "zoom",
            "#uncover(\"2-\")[Zooms in.]",
            "entrance: zoom 300ms",
        ),
        (
            "pause",
            "Before the pause, #pause and after it.",
            "entrance: fade 300ms",
        ),
        (
            "out-fade",
            "#uncover(\"-1\")[Fades out.] #uncover(\"2-\")[Stays.]",
            "exit: fade 300ms",
        ),
        (
            "out-wipe",
            "#uncover(\"-1\")[Wipes out.] #uncover(\"2-\")[Stays.]",
            "exit: wipe 300ms",
        ),
        (
            "out-fly",
            "#uncover(\"-1\")[Flies out.] #uncover(\"2-\")[Stays.]",
            "exit: fly-in(from-top) 300ms",
        ),
        (
            "out-zoom",
            "#uncover(\"-1\")[Zooms out.] #uncover(\"2-\")[Stays.]",
            "exit: zoom 300ms",
        ),
        (
            "color",
            "#alert(\"2\")[Turns red.]",
            "emphasis-effect: color(#d62728) 300ms",
        ),
        (
            "bold",
            "#alert(\"2\")[Turns bold.]",
            "emphasis-effect: bold 300ms",
        ),
        (
            "grow",
            "#alert(\"2\")[Grows.]",
            "emphasis-effect: grow 300ms",
        ),
        (
            "pulse",
            "#alert(\"2\")[Pulses.]",
            "emphasis-effect: pulse 300ms",
        ),
    ];
    let transitions = ["fade", "wipe(from-left)", "fly-in(from-right)", "zoom"];
    let mut main = String::from("#doc(title: [Effects])\n");
    let mut style = String::from(
        "slide-master \"Deck\" { slide-size: 16:9; }\nheading { slide-role: title; }\n",
    );
    let mut expected = Vec::new();
    for (i, (class, body, effect)) in slides.iter().enumerate() {
        main.push_str(&format!(
            "\n#slide(class: \"{class}\")[\n  == {class}\n\n  {body}\n]\n"
        ));
        let target = if effect.starts_with("emphasis") {
            "alert"
        } else if *class == "pause" {
            "pause"
        } else {
            "uncover"
        };
        style.push_str(&format!("slide.{class} {target} {{ {effect}; }}\n"));
        if i > 0 {
            let transition = transitions[(i - 1) % transitions.len()];
            style.push_str(&format!(
                "slide.{class} {{ transition: {transition} 300ms; }}\n"
            ));
            expected.push(match transition.split('(').next().unwrap() {
                "fade" => "transition:fade",
                "wipe" => "transition:wipe",
                "fly-in" => "transition:fly-in",
                _ => "transition:zoom",
            });
        }
        let name = effect
            .split(':')
            .nth(1)
            .unwrap()
            .trim()
            .split([' ', '('])
            .next()
            .unwrap();
        let role = match effect.split(':').next().unwrap() {
            "entrance" => "entrance",
            "exit" => "exit",
            _ if matches!(name, "grow" | "pulse") => "emphasis",
            _ => "emphasis-to",
        };
        // `appear` plays nothing.
        if name != "appear" {
            expected.push(leak(format!("{role}:{name}")));
        }
    }
    write("main.fol", &main);
    write("deck.fsty", &style);
    (dir, expected)
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Presents a deck's `slides` variant, without the system's fonts.
pub(crate) fn present_dir(root: &Path) -> folio_preview::present::Presenter {
    let options = folio_preview::present::PresentOptions::new(root.to_owned())
        .variant("slides")
        .system_fonts(false);
    folio_preview::present::Presenter::start(options).unwrap()
}
