//! The patched upstream crates in `third_party/` (SPEC §2.4, D-300-1).
//!
//! SVG figures reach PDF through `usvg`, `svgtypes`, `kurbo`,
//! `tiny-skia-path`, `resvg` and `tiny-skia`, their text in colour fonts
//! through `ttf-parser` (#531), and PDF figures converted to
//! SVG through `hayro-interpret` and `hayro-syntax` (with `moxcms` for
//! colour and `hayro-jpeg2000` for JPEG 2000 images), and are written by
//! `krilla`, patched for page transitions too (#911), all of whose
//! floating-point code called std's transcendental functions (`sin`,
//! `atan2`, `powf`, …).
//! Those come from the platform's maths library, so the same drawing could
//! give other PDF bytes on another machine. Folio builds patched copies that
//! call the `libm` crate instead (`scripts/patch-third-party.sh`,
//! `third_party/README.md`). This test fails when:
//!
//! - a patched copy calls one of the functions `clippy.toml` disallows in
//!   Folio's own code, outside comments and test modules, except at the
//!   call sites listed in [`ALLOWED`];
//! - the `[patch.crates-io]` tables of the two workspaces, or their
//!   lockfiles, do not point at every copy in `third_party/crates.txt`, so
//!   that a build would take the unpatched release;
//! - an arrowhead that usvg turns along its line does not get the rotation
//!   that `libm` computes, the case that differed between x86-64 and
//!   aarch64 before the patches (#300);
//! - a calculator function's colour in the corpus's PDF figure is not the
//!   one `libm` computes (#304).
//!
//! moxcms and hayro-jpeg2000 also fused multiply-adds on some targets only
//! and picked SIMD paths by CPU at run time (#312). Their copies always
//! round a product and a sum apart and refuse to build those paths, and
//! `colour.rs` checks what they compute.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The functions whose results depend on the platform's maths library, or
/// for `powi` are left to the language: the methods `clippy.toml` disallows.
const FORBIDDEN: &[&str] = &[
    "powi", "powf", "exp", "exp2", "exp_m1", "ln", "ln_1p", "log", "log2", "log10", "cbrt",
    "hypot", "sin", "cos", "tan", "sin_cos", "asin", "acos", "atan", "atan2", "sinh", "cosh",
    "tanh", "asinh", "acosh", "atanh",
];

/// Methods that take no argument under these names belong to the crates'
/// own types (kurbo's `Vec2::atan2` and `Vec2::hypot`), not to `f32` or
/// `f64`, whose methods of these names take one.
const BINARY: &[&str] = &["powi", "powf", "log", "hypot", "atan2"];

/// Call sites that look like std calls but are not: `(crate, file, method,
/// count, why)`.
const ALLOWED: &[(&str, &str, &str, usize, &str)] = &[(
    "tiny-skia",
    "src/pipeline/highp.rs",
    "powf",
    11,
    "`f32x8::powf`, tiny-skia's own polynomial approximation in IEEE operations",
)];

/// The patched crates whose patch needs no `libm`: `hayro-syntax` only
/// multiplies out a `powi`, `hayro-jpeg2000` only unfuses a multiply-add
/// and turns its SIMD paths off, and `krilla-svg` only draws text as the
/// paths usvg flattens it to (#745), `salsa` only releases the claims
/// a cancellation unwinds as cancelled (#486), `simplecss` only reads long
/// style sheets in less time (#1846), and `roxmltree` only limits the work
/// of reading a document (#1851).
const WITHOUT_LIBM: &[&str] = &[
    "hayro-jpeg2000",
    "hayro-syntax",
    "krilla-svg",
    "roxmltree",
    "salsa",
    "simplecss",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The patched crates: name and version, from `third_party/crates.txt`.
fn crates() -> Vec<(String, String)> {
    let list = fs::read_to_string(root().join("third_party/crates.txt")).unwrap();
    list.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut parts = l.split_whitespace();
            let name = parts.next().unwrap().to_string();
            let version = parts.next().unwrap().to_string();
            (name, version)
        })
        .collect()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The code of a file without its comments, string and character literals
/// and `#[cfg(test)]` items, one string per line.
fn code(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut depth = 0usize;
    let mut skip_from: Option<usize> = None;
    let mut pending_test = false;
    let mut in_block_comment = false;
    // Inside a string literal: `Some(0)` for a plain one, `Some(n + 1)` for a
    // raw one closed by `"` and `n` hashes. Strings may span lines.
    let mut in_str: Option<usize> = None;
    for raw in text.lines() {
        let mut line = String::new();
        let chars: Vec<char> = raw.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            if in_block_comment {
                if c == '*' && next == Some('/') {
                    in_block_comment = false;
                    i += 1;
                }
                i += 1;
                continue;
            }
            if let Some(hashes) = in_str {
                if hashes == 0 && c == '\\' {
                    i += 2;
                    continue;
                }
                if c == '"' {
                    let closing = if hashes == 0 { 0 } else { hashes - 1 };
                    if chars[i + 1..].iter().take_while(|&&h| h == '#').count() >= closing {
                        in_str = None;
                        i += 1 + closing;
                        continue;
                    }
                }
                i += 1;
                continue;
            }
            match c {
                '"' => in_str = Some(0),
                'r' if !line.ends_with(|p: char| p.is_alphanumeric() || p == '_')
                    && matches!(next, Some('"' | '#')) =>
                {
                    let hashes = chars[i + 1..].iter().take_while(|&&h| h == '#').count();
                    if chars.get(i + 1 + hashes) == Some(&'"') {
                        in_str = Some(hashes + 1);
                        i += 2 + hashes;
                        continue;
                    }
                    line.push(c);
                }
                '\'' => {
                    // A character literal (`'x'`, `'\n'`, `'\u{7b}'`), or a
                    // lifetime, which has no closing quote.
                    if next == Some('\\') {
                        let close = chars[i + 2..].iter().position(|&q| q == '\'');
                        i += close.map_or(1, |p| p + 3);
                        continue;
                    }
                    if chars.get(i + 2) == Some(&'\'') {
                        i += 3;
                        continue;
                    }
                    line.push(c);
                }
                '/' if next == Some('/') => break,
                '/' if next == Some('*') => {
                    in_block_comment = true;
                    i += 1;
                }
                _ => line.push(c),
            }
            i += 1;
        }
        let mut item = line.as_str();
        if let Some(at) = line.find("#[cfg(test)]") {
            pending_test = true;
            item = &line[at + "#[cfg(test)]".len()..];
        }
        let opens = line.matches('{').count();
        let closes = line.matches('}').count();
        if pending_test && skip_from.is_none() {
            match (item.find('{'), item.find(';')) {
                // An item without a body, such as `use`: it ends here.
                (None, Some(_)) => pending_test = false,
                (Some(brace), Some(semi)) if semi < brace => pending_test = false,
                (Some(_), _) => {
                    skip_from = Some(depth);
                    pending_test = false;
                }
                (None, None) => {}
            }
        }
        let skipping = skip_from.is_some();
        depth = (depth + opens).saturating_sub(closes);
        if let Some(from) = skip_from
            && depth <= from
        {
            skip_from = None;
        }
        lines.push(if skipping { String::new() } else { line });
    }
    lines
}

/// The forbidden calls in a line of code: `.sin(…)` and `f64::sin(…)`.
fn calls(line: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for name in FORBIDDEN {
        let needle = format!(".{name}(");
        let mut from = 0;
        while let Some(at) = line[from..].find(&needle) {
            let after = line[from + at + needle.len()..].trim_start();
            if !(BINARY.contains(name) && after.starts_with(')')) {
                found.push(*name);
            }
            from += at + needle.len();
        }
        for ty in ["f32", "f64"] {
            found.extend(line.matches(&format!("{ty}::{name}(")).map(|_| *name));
        }
    }
    found
}

#[test]
fn patched_crates_call_no_platform_maths() {
    let mut failures = Vec::new();
    for (name, _) in crates() {
        let dir = root().join("third_party").join(&name);
        let mut files = Vec::new();
        rust_files(&dir.join("src"), &mut files);
        assert!(!files.is_empty(), "third_party/{name} has no sources");
        for file in files {
            let rel = file
                .strip_prefix(&dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = fs::read_to_string(&file).unwrap();
            let mut counts: Vec<(&str, usize, usize)> = Vec::new();
            for (i, line) in code(&text).iter().enumerate() {
                for method in calls(line) {
                    match counts.iter_mut().find(|(m, _, _)| *m == method) {
                        Some(entry) => entry.1 += 1,
                        None => counts.push((method, 1, i + 1)),
                    }
                }
            }
            for (method, count, first) in counts {
                let allowed = ALLOWED
                    .iter()
                    .find(|(c, f, m, _, _)| *c == name && *f == rel && *m == method);
                match allowed {
                    Some((_, _, _, n, _)) if *n == count => {}
                    _ => failures.push(format!(
                        "third_party/{name}/{rel}:{first}: {count} call(s) of `{method}`"
                    )),
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "patched crates call std's float functions, whose results depend on the \
         platform (SPEC §2.4); call `libm` instead, or list a call that is not \
         std's in ALLOWED:\n{}",
        failures.join("\n")
    );
}

#[test]
fn every_build_uses_the_patched_crates() {
    for (manifest, lock, prefix) in [
        ("Cargo.toml", "Cargo.lock", "third_party"),
        ("fuzz/Cargo.toml", "fuzz/Cargo.lock", "../third_party"),
    ] {
        let manifest_text = fs::read_to_string(root().join(manifest)).unwrap();
        let lock_text = fs::read_to_string(root().join(lock)).unwrap();
        let table = manifest_text
            .split("[patch.crates-io]")
            .nth(1)
            .unwrap_or_else(|| panic!("{manifest} has no [patch.crates-io] table"));
        for (name, version) in crates() {
            let entry = format!("{name} = {{ path = \"{prefix}/{name}\" }}");
            assert!(
                table.contains(&entry),
                "{manifest} does not patch {name}: `{entry}`"
            );
            // Every release of the crate in the lockfile, not only the
            // patched one: `[patch.crates-io]` does not reach another
            // semver-incompatible version that a dependency might pull in.
            let packages: Vec<&str> = lock_text
                .split("[[package]]\n")
                .filter(|p| p.starts_with(&format!("name = \"{name}\"\n")))
                .collect();
            assert!(!packages.is_empty(), "{lock} has no {name}");
            for package in &packages {
                assert!(
                    !package.contains("\nsource = "),
                    "{lock} takes a release of {name} from a registry, not from \
                     {prefix}/{name}:\n{package}"
                );
            }
            let patched = packages
                .iter()
                .find(|p| p.contains(&format!("\nversion = \"{version}\"\n")))
                .unwrap_or_else(|| panic!("{lock} has no {name} {version}"));
            assert!(
                WITHOUT_LIBM.contains(&name.as_str()) || patched.contains("\n \"libm\",\n"),
                "{lock} is stale: {name} {version} does not depend on libm, as \
                 its patched copy does; regenerate the lockfile"
            );
        }
    }
}

/// What moxcms and hayro-jpeg2000 must not do outside their SIMD code,
/// which their copies refuse to build (#312): fuse a multiply-add on some
/// targets only, or take a run-time function from pxfm, which picks a path
/// by CPU. `(crate, pattern, files allowed to have it)`.
const UNFUSED: &[(&str, &str, &[&str])] = &[
    ("moxcms", "target_feature = \"fma\"", &[]),
    ("moxcms", "MulAdd::mul_add(", &[]),
    ("moxcms", "f32::mul_add(", &[]),
    ("moxcms", "f64::mul_add(", &[]),
    // pxfm's `const fn`s, which the compiler evaluates, the same on every
    // host.
    ("moxcms", "pxfm::", &["src/defaults.rs"]),
    ("hayro-jpeg2000", "target_feature = \"fma\"", &[]),
    ("hayro-jpeg2000", "f32::mul_add(", &[]),
    ("hayro-jpeg2000", "f64::mul_add(", &[]),
];

/// moxcms's SIMD code, which its copy refuses to build.
const MOXCMS_SIMD: &[&str] = &[
    "src/conversions/avx/",
    "src/conversions/avx512/",
    "src/conversions/neon/",
    "src/conversions/sse/",
];

#[test]
fn colour_crates_round_the_same_on_every_cpu() {
    let mut failures = Vec::new();
    for (name, pattern, allowed) in UNFUSED {
        let dir = root().join("third_party").join(name);
        let mut files = Vec::new();
        rust_files(&dir.join("src"), &mut files);
        for file in files {
            let rel = file
                .strip_prefix(&dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if allowed.contains(&rel.as_str()) || MOXCMS_SIMD.iter().any(|d| rel.starts_with(d)) {
                continue;
            }
            let text = fs::read_to_string(&file).unwrap();
            for (i, line) in code(&text).iter().enumerate() {
                if line.contains(pattern) {
                    failures.push(format!("third_party/{name}/{rel}:{}: `{pattern}`", i + 1));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "moxcms or hayro-jpeg2000 fuses multiply-adds on some targets only, or \
         takes a function from pxfm that picks its path by CPU, so colours \
         would differ by machine (SPEC §2.4, #312); write `a * b + c` and use \
         `libm` (third_party/moxcms/src/folio_libm.rs):\n{}",
        failures.join("\n")
    );
}

/// krilla-svg's copy draws text that is not embedded as the paths usvg
/// flattens it to (#745); a copy moved to a new release must keep that, or
/// PDF colour glyphs would be painted by krilla's fonts again.
#[test]
fn krilla_svg_draws_flattened_text() {
    let group = fs::read_to_string(root().join("third_party/krilla-svg/src/group.rs")).unwrap();
    let code = code(&group).join("\n");
    assert!(
        code.contains("Node::Text(t) if !process_context.svg_settings.embed_text =>")
            && code.contains("render(t.flattened(), surface, process_context)"),
        "third_party/krilla-svg/src/group.rs no longer draws text that is not \
         embedded as usvg flattens it (#745)"
    );
}

/// A JPEG an SVG drawing embeds is shown turned by its Exif orientation,
/// as browsers and plain JPEG figures show it (D-708-1, #708): stored 160 ×
/// 120, it is shown 120 × 160 for orientation 6 (its stored top-left
/// corner at the top right) or 5 (at the top left, mirrored), at its
/// natural size or fitted to a box, in `<image>` and in `feImage`; and a
/// drawing written out and read again shows it the same, not turned twice.
#[test]
fn embedded_jpegs_turn_by_exif() {
    let stored = fs::read(root().join("tests/corpus/figures/assets/photo-turned.jpg")).unwrap();
    // Its Exif orientation, a little-endian SHORT after the tag 0x0112,
    // its type 3 and its count 1.
    let at = stored
        .windows(8)
        .position(|w| w == [0x12, 0x01, 3, 0, 1, 0, 0, 0])
        .unwrap()
        + 8;
    for (orientation, corner_x) in [(6u8, 120.0), (5, 0.0)] {
        let mut jpeg = stored.clone();
        jpeg[at] = orientation;
        let encoded: String = jpeg.iter().map(|b| format!("%{b:02X}")).collect();
        let href = format!("data:image/jpeg,{encoded}");
        for size in ["", r#" width="60""#] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="120" height="160"><image xlink:href="{href}"{size}/></svg>"#
            );
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            let written = tree.to_string(&usvg::WriteOptions::default());
            let again = usvg::Tree::from_str(&written, &usvg::Options::default()).unwrap();
            let scale = if size.is_empty() { 1.0 } else { 0.5 };
            for tree in [&tree, &again] {
                let image = first_image(tree.root()).expect("an image");
                assert_eq!(
                    (image.size().width(), image.size().height()),
                    (160.0, 120.0)
                );
                let bbox = image.abs_bounding_box();
                assert_eq!(
                    (bbox.width(), bbox.height()),
                    (120.0 * scale, 160.0 * scale),
                    "{orientation} {size}"
                );
                let mut corner = usvg::tiny_skia_path::Point::from_xy(0.0, 0.0);
                image.abs_transform().map_point(&mut corner);
                assert_eq!(
                    (corner.x, corner.y),
                    (corner_x * scale, 0.0),
                    "{orientation} {size}"
                );
            }
        }
        // In a filter, the image fills the filter region at its turned
        // size: the region of 120 × 160 is filled at a scale of 1.
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="120" height="160"><filter id="f" x="0" y="0" width="120" height="160" filterUnits="userSpaceOnUse"><feImage xlink:href="{href}"/></filter><rect width="120" height="160" filter="url(#f)"/></svg>"#
        );
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let image = filter_image(tree.root()).expect("an feImage");
        let mut corner = usvg::tiny_skia_path::Point::from_xy(0.0, 0.0);
        image.abs_transform().map_point(&mut corner);
        let mut far = usvg::tiny_skia_path::Point::from_xy(160.0, 120.0);
        image.abs_transform().map_point(&mut far);
        assert_eq!(
            (corner.x, corner.y),
            (corner_x, 0.0),
            "feImage {orientation}"
        );
        assert_eq!(
            (far.x, far.y),
            (120.0 - corner_x, 160.0),
            "feImage {orientation}"
        );
    }
}

/// Every Exif orientation turns an embedded JPEG by the matrix that
/// `folio_component::Orientation` gives a plain JPEG figure (#708).
#[test]
fn embedded_jpegs_turn_as_plain_ones() {
    let stored = fs::read(root().join("tests/corpus/figures/assets/photo-turned.jpg")).unwrap();
    let at = stored
        .windows(8)
        .position(|w| w == [0x12, 0x01, 3, 0, 1, 0, 0, 0])
        .unwrap()
        + 8;
    for value in 1..=8u16 {
        let mut jpeg = stored.clone();
        jpeg[at] = value as u8;
        let encoded: String = jpeg.iter().map(|b| format!("%{b:02X}")).collect();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200"><image xlink:href="data:image/jpeg,{encoded}"/></svg>"#
        );
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let image = first_image(tree.root()).expect("an image");
        let orientation = folio_component::Orientation::from_exif(value).unwrap();
        // The size shown, at the image's natural size.
        let (w, h) = if orientation.swaps_sides() {
            (120.0, 160.0)
        } else {
            (160.0, 120.0)
        };
        let [a, b, c, d, e, f] = orientation.transform(w, h);
        for (x, y) in [(0.0f32, 0.0f32), (160.0, 0.0), (0.0, 120.0), (37.0, 81.0)] {
            let mut point = usvg::tiny_skia_path::Point::from_xy(x, y);
            image.abs_transform().map_point(&mut point);
            let (x, y) = (f64::from(x), f64::from(y));
            let expected = (a * x + c * y + e, b * x + d * y + f);
            assert_eq!(
                (f64::from(point.x), f64::from(point.y)),
                expected,
                "orientation {value}, stored ({x}, {y})"
            );
        }
    }
}

/// The image of the first `feImage` of a group's filters, nested groups
/// included.
fn filter_image(group: &usvg::Group) -> Option<&usvg::Image> {
    group
        .filters()
        .iter()
        .flat_map(|f| f.primitives())
        .find_map(|p| match p.kind() {
            usvg::filter::Kind::Image(image) => first_image(image.root()),
            _ => None,
        })
        .or_else(|| {
            group.children().iter().find_map(|node| match node {
                usvg::Node::Group(inner) => filter_image(inner),
                _ => None,
            })
        })
}

/// The first raster image of a group, nested groups included.
fn first_image(group: &usvg::Group) -> Option<&usvg::Image> {
    group.children().iter().find_map(|node| match node {
        usvg::Node::Image(image) => Some(image.as_ref()),
        usvg::Node::Group(inner) => first_image(inner),
        _ => None,
    })
}

/// krilla-svg's copy draws a GIF an SVG drawing embeds as its first frame
/// on its screen (#775), as `folio_pdf` and page images draw GIFs.
#[test]
fn krilla_svg_places_gif_frames() {
    let image = fs::read_to_string(root().join("third_party/krilla-svg/src/image.rs")).unwrap();
    let code = code(&image).join("\n");
    assert!(
        code.contains("Image::from_custom(gif_canvas(d)?, false)")
            && !code.contains("Image::from_gif("),
        "third_party/krilla-svg/src/image.rs no longer places a GIF's frame on its screen (#775)"
    );
}

#[test]
fn arrowheads_turn_by_libm() {
    // An arrow along (12, 5): glibc's `atan2f` gives it another angle on
    // aarch64 than on x86-64. The marker's scale is 1, so the group usvg
    // makes for it is a rotation and a translation.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <marker id="m" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="10"
                markerHeight="10" markerUnits="userSpaceOnUse" orient="auto">
            <path d="M 0 0 L 10 5 L 0 10 z"/>
        </marker>
        <path d="M 10 10 l 48 20" stroke="black" marker-end="url(#m)"/>
    </svg>"##;
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
    let transform = rotated(tree.root()).expect("a marker group turned along its line");
    let degrees = libm::atan2f(5.0, 12.0).to_degrees();
    let radians = degrees.to_radians();
    assert_eq!(transform.sx.to_bits(), libm::cosf(radians).to_bits());
    assert_eq!(transform.ky.to_bits(), libm::sinf(radians).to_bits());
}

/// The transform of the first group in the tree that rotates.
fn rotated(group: &usvg::Group) -> Option<usvg::Transform> {
    if group.transform().ky != 0.0 {
        return Some(group.transform());
    }
    group.children().iter().find_map(|node| match node {
        usvg::Node::Group(g) => rotated(g),
        _ => None,
    })
}

#[test]
fn calculator_colours_come_from_libm() {
    // The PDF figure of the figures corpus, converted to SVG as Folio does
    // under PDF/UA (§11.1). Its spot colour's tint transform, a PostScript
    // calculator function, multiplies atan, sin, cos, log, ln and a power by
    // 10^4 or 10^5 and keeps the fraction, so that a one-unit difference in
    // the last place shows in the 8-bit colour. Its two swatches must have
    // the colours that libm gives, step by step as hayro evaluates the
    // program in f32 (#304); at both tints, the C libraries of x86-64 and
    // aarch64 Linux give red channels apart. This checks only the
    // calculator; the scan above guards every patched call.
    let path = root().join("tests/corpus/figures/assets/spectrum.pdf");
    let pdf = hayro_svg::hayro_syntax::Pdf::new(Arc::new(fs::read(path).unwrap())).unwrap();
    let page = &pdf.pages()[0];
    let svg = hayro_svg::convert(
        page,
        &hayro_svg::RenderCache::new(),
        &hayro_svg::hayro_interpret::InterpreterSettings::default(),
        &hayro_svg::SvgRenderSettings::default(),
    );

    // The two swatches of the spot colour.
    for t in [1.0f32, 0.4921875] {
        let fill = spot_fill(t);
        assert!(
            svg.contains(&fill),
            "no swatch with {fill} at tint {t} in:\n{svg}"
        );
    }
}

/// The fill of a swatch of `spectrum.pdf`'s spot colour at tint `t`: its
/// tint transform (`spectrum.py`) computed with libm in f32, operator by
/// operator, then the 8-bit colour hayro writes.
fn spot_fill(t: f32) -> String {
    let frac = |x: f32, scale: f32| {
        let v = x * scale;
        v - v.floor()
    };
    let mut atan = libm::atan2f(t * 5.0, 12.0).to_degrees() % 360.0;
    if atan < 0.0 {
        atan += 360.0;
    }
    let r = frac(atan, 10_000.0);
    let g = frac(
        libm::sinf((t * 360.0).to_radians()) + libm::cosf((t * 180.0).to_radians()),
        100_000.0,
    );
    let b = frac(
        libm::log10f(t * 9.0 + 1.0) + libm::logf(t + 1.0) + libm::powf(t, 0.6),
        100_000.0,
    );
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    format!("fill=\"#{:02x}{:02x}{:02x}\"", byte(r), byte(g), byte(b))
}

/// A COLR glyph that would paint 255 to the fifth power times, through
/// five levels of 255 layers (`B` of `data/colr-nested.py`), stops after
/// the paints ttf-parser's copy allows and is drawn as its outline; a long
/// text in a glyph within that limit (`D`) stops adding colour glyphs at
/// usvg's copy's limit for a drawing. So a bad font cannot hang a build or
/// use up its memory (SPEC §14.3, #531).
#[test]
fn nested_colr_layers_stop() {
    let font = include_bytes!("../data/colr-nested.ttf").to_vec();
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(font);
    let nodes = |text: &str| {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="40" font-family="Folio Nested" font-size="40">{text}</text></svg>"#
        );
        count(usvg::Tree::from_str(&svg, &options).unwrap().root())
    };
    // `B` is drawn as its outline, not in colour.
    let b = nodes("B");
    assert!(b < 10, "{b} nodes");
    // Some `D`s are drawn in colour, and the rest as outlines, within the
    // drawing's 200,000 nodes and the outlines' few.
    let d = nodes(&"D".repeat(400));
    assert!(d > 10_000, "{d} nodes");
    assert!(d < 210_000, "{d} nodes");
}

/// A glyph that uses the foreground colour is painted again in each colour
/// of text, only until the drawing's budget for painting is spent; one
/// that does not is painted once for every colour (#730). `E` uses it, `D`
/// does not (`data/colr-nested.py`).
#[test]
fn many_colours_stop_painting() {
    let font = include_bytes!("../data/colr-nested.ttf").to_vec();
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(font);
    let tree = |glyph: &str, colours: u32| {
        let spans: String = (0..colours)
            .map(|i| format!(r##"<tspan fill="#{:06x}">{glyph}</tspan>"##, i * 16 + 1))
            .collect();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="40" font-family="Folio Nested" font-size="4">{spans}</text></svg>"#
        );
        usvg::Tree::from_str(&svg, &options).unwrap()
    };
    // `E` in its first colours is drawn in them; past the budget, as
    // outlines, which take the fill as plain text does.
    let mut fills = Vec::new();
    path_fills(tree("E", 400).root(), &mut fills);
    assert_eq!(fills.first(), Some(&(0, 0, 1)));
    assert!(fills.len() < 400 * 1728, "{} paths", fills.len());
    // `D` in its palette colour whatever the text's.
    let mut fills = Vec::new();
    path_fills(tree("D", 3).root(), &mut fills);
    assert!(fills.iter().all(|&c| c == (204, 26, 26)), "{fills:?}");
}

/// An SVG image nested in a drawing draws its COLR glyphs with their
/// outlines, so that it cannot add nodes past the limit of the drawing that
/// holds it (SPEC §14.3, #531).
#[test]
fn nested_drawings_draw_no_colr() {
    let font = include_bytes!("../data/colr-nested.ttf").to_vec();
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(font);
    let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="40" font-family="Folio Nested" font-size="40">D</text></svg>"#;
    let escaped: String = inner
        .chars()
        .map(|c| match c {
            '<' | '>' | '"' | '#' | ' ' | '%' => format!("%{:02X}", c as u32),
            c => c.to_string(),
        })
        .collect();
    let nodes = |svg: &str| count(usvg::Tree::from_str(svg, &options).unwrap().root());
    let direct = nodes(inner);
    let nested = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><image width="100" height="50" href="data:image/svg+xml,{escaped}"/></svg>"#
    );
    let nested = nodes(&nested);
    // In colour on its own, as its outline when nested.
    assert!(direct > 1_000, "{direct} nodes");
    assert!(nested < 20, "{nested} nodes");
}

/// The nodes of a group and everything in it, its clip paths and masks and
/// text drawn as paths included.
fn count(group: &usvg::Group) -> usize {
    let clip = group.clip_path().map_or(0, |c| {
        count(c.root()) + c.clip_path().map_or(0, |c| count(c.root()))
    });
    let mask = group.mask().map_or(0, |m| count(m.root()));
    1 + clip
        + mask
        + group
            .children()
            .iter()
            .map(|node| match node {
                usvg::Node::Group(inner) => count(inner),
                usvg::Node::Text(text) => count(text.flattened()),
                usvg::Node::Image(image) => match image.kind() {
                    usvg::ImageKind::SVG(tree) => 1 + count(tree.root()),
                    _ => 1,
                },
                _ => 1,
            })
            .sum::<usize>()
}

/// COLR layers in the foreground colour take the colour of the text's fill,
/// in COLR v1 (`F`) and v0 (`V`) glyphs, two colours in one drawing each
/// their own (`data/colr-foreground.py`, #730).
#[test]
fn colr_foreground_is_the_fill() {
    let font = include_bytes!("../data/colr-foreground.ttf").to_vec();
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(font);
    let fills = |text: &str| {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="40" font-family="Folio Foreground" font-size="40">{text}</text></svg>"#
        );
        let tree = usvg::Tree::from_str(&svg, &options).unwrap();
        let mut out = Vec::new();
        path_fills(tree.root(), &mut out);
        out
    };
    for glyph in ["F", "V"] {
        let red = format!(r##"<tspan fill="#cc0000">{glyph}</tspan>"##);
        let blue = format!(r##"<tspan fill="#0000cc">{glyph}</tspan>"##);
        assert_eq!(fills(&red), [(204, 0, 0)], "{glyph}");
        assert_eq!(fills(&blue), [(0, 0, 204)], "{glyph}");
        // Two colours in one drawing, each its own.
        assert_eq!(fills(&(red + &blue)), [(204, 0, 0), (0, 0, 204)], "{glyph}");
    }
    // The fill's opacity is the foreground's alpha, and a gradient fill
    // or none gives black.
    let opacities = |text: &str| {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><defs><linearGradient id="g"><stop offset="0" stop-color="#00cc00"/><stop offset="1" stop-color="#0000cc"/></linearGradient></defs><text x="0" y="40" font-family="Folio Foreground" font-size="40">{text}</text></svg>"##
        );
        let tree = usvg::Tree::from_str(&svg, &options).unwrap();
        let mut out = Vec::new();
        path_fills_with_opacity(tree.root(), &mut out);
        out
    };
    assert_eq!(
        opacities(r##"<tspan fill="#cc0000" fill-opacity="0.5">F</tspan>"##),
        [((204, 0, 0), 128)]
    );
    assert_eq!(
        opacities(r#"<tspan fill="url(#g)">F</tspan>"#),
        [((0, 0, 0), 255)]
    );
    assert_eq!(
        opacities(r#"<tspan fill="none">F</tspan>"#),
        [((0, 0, 0), 255)]
    );
}

/// The colours and opacities, out of 255, of the solid fills of the paths
/// of a group, text drawn as paths included, in order.
fn path_fills_with_opacity(group: &usvg::Group, out: &mut Vec<((u8, u8, u8), u8)>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(inner) => path_fills_with_opacity(inner, out),
            usvg::Node::Text(text) => path_fills_with_opacity(text.flattened(), out),
            usvg::Node::Path(path) => {
                if let Some(fill) = path.fill()
                    && let usvg::Paint::Color(c) = fill.paint()
                {
                    let alpha = (fill.opacity().get() * 255.0).round() as u8;
                    out.push(((c.red, c.green, c.blue), alpha));
                }
            }
            _ => {}
        }
    }
}

/// The colours of the solid fills of the paths of a group, text drawn as
/// paths included, in order.
fn path_fills(group: &usvg::Group, out: &mut Vec<(u8, u8, u8)>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(inner) => path_fills(inner, out),
            usvg::Node::Text(text) => path_fills(text.flattened(), out),
            usvg::Node::Path(path) => {
                if let Some(usvg::Paint::Color(c)) = path.fill().map(usvg::Fill::paint) {
                    out.push((c.red, c.green, c.blue));
                }
            }
            _ => {}
        }
    }
}
