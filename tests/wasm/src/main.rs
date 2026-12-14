//! The measurements of `script.mjs`, natively, to compare with WebAssembly
//! (#1390). Usage: `folio-wasm-native <project dir> [--variant=..]
//! [--deck=..] [--source=..] [--edit=..]` (README.md).

use std::path::Path;
use std::time::Instant;

use folio_wasm_harness::Harness;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .ok_or("no project directory")?;
    let flag = |name: &str, value: &str| {
        let prefix = format!("--{name}=");
        args.iter()
            .find_map(|a| a.strip_prefix(&prefix))
            .unwrap_or(value)
            .to_string()
    };
    let (variant, deck) = (flag("variant", "slides"), flag("deck", "slides"));
    let (source, edit) = (
        flag("source", "main.fol"),
        flag("edit", "Projectile motion"),
    );

    let mut files = Vec::new();
    walk(Path::new(dir), Path::new(dir), &mut files).map_err(|e| e.to_string())?;
    let time = |label: &str, f: &mut dyn FnMut() -> Result<String, String>| {
        let start = Instant::now();
        let r = f()?;
        let ms = start.elapsed().as_millis();
        println!(
            "{label}: {ms} ms{}",
            if r.is_empty() {
                String::new()
            } else {
                format!(", {r}")
            }
        );
        Ok::<_, String>(())
    };

    let mut harness = None;
    time("world", &mut || {
        let manifest = files
            .iter()
            .find(|(p, _)| p == "folio.toml")
            .ok_or("no manifest")?;
        let mut h = Harness::new(std::str::from_utf8(&manifest.1).map_err(|e| e.to_string())?)?;
        for (path, bytes) in &files {
            if path == "folio.toml" {
                continue;
            }
            if path.ends_with(".fol") || path.ends_with(".fsty") {
                h.set_source(path, std::str::from_utf8(bytes).map_err(|e| e.to_string())?)?;
            } else {
                h.set_file(path, bytes.clone())?;
            }
        }
        harness = Some(h);
        Ok(String::new())
    })?;
    let mut h = harness.ok_or("no world")?;
    for target in ["pdf", "pptx"] {
        time(&format!("{target} {variant}, cold"), &mut || {
            h.compile(target, &variant)
        })?;
    }
    time(&format!("pdf {variant}, unchanged"), &mut || {
        h.compile("pdf", &variant)
    })?;
    for i in 1..=3 {
        if !h.replace(&source, &edit, &format!("{edit} {i}"))? {
            return Err(format!("no \"{edit}\" in {source} to edit"));
        }
        time(&format!("pdf {variant}, edit {i}"), &mut || {
            h.compile("pdf", &variant)
        })?;
    }
    let mut slides = 0;
    time(&format!("present {deck}"), &mut || {
        slides = h.present(&deck)?;
        Ok(slides.to_string())
    })?;
    let (mut steps, mut worst) = (0, 0);
    let start = Instant::now();
    for s in 0..slides {
        let before = Instant::now();
        steps += h.prepare(s)?[0];
        worst = worst.max(before.elapsed().as_millis());
    }
    let ms = start.elapsed().as_millis();
    println!("step through {slides} slides, {steps} steps: {ms} ms, slowest slide {worst} ms");
    Ok(())
}

/// The project's files, without its outputs in `out`, by path from `root`.
fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, Vec<u8>)>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if entry.file_name() != "out" {
                walk(root, &path, files)?;
            }
        } else {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            let relative = relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            files.push((relative, std::fs::read(&path)?));
        }
    }
    Ok(())
}
