//! The compiler behind a small API that JavaScript can call (#1390, SPEC
//! §16.1): a world built from files handed over as text and bytes, builds
//! summarised by a hash of their output, an edit, and a live presentation
//! stepped slide by slide. `src/main.rs` runs the same calls natively.

use folio::live::{Position, Presentation};
use folio::{FontSettings, Name, Severity, Target, World};
use wasm_bindgen::prelude::*;

/// A world and, once opened, a presentation of it.
#[wasm_bindgen]
pub struct Harness {
    world: World,
    presentation: Option<Presentation>,
}

#[wasm_bindgen]
impl Harness {
    /// A world of the project whose manifest is `manifest`, with the
    /// bundled fonts only (no font cache, no system fonts) and no other
    /// files yet.
    #[wasm_bindgen(constructor)]
    pub fn new(manifest: &str) -> Result<Harness, String> {
        let world = World::builder()
            .font_settings(FontSettings::isolated())
            .build(manifest, None)
            .map_err(|e| format!("{e:?}"))?;
        Ok(Self {
            world,
            presentation: None,
        })
    }

    /// Sets a content file or stylesheet.
    pub fn set_source(&mut self, path: &str, text: &str) -> Result<(), String> {
        self.world
            .set_source(path, text)
            .map(|_| ())
            .map_err(|e| format!("{e:?}"))
    }

    /// Sets any other file, such as data or an image.
    pub fn set_file(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.world
            .set_file(path, bytes)
            .map_err(|e| format!("{e:?}"))
    }

    /// Replaces the first `from` in source `path` with `to`; whether it
    /// was there.
    pub fn replace(&mut self, path: &str, from: &str, to: &str) -> Result<bool, String> {
        let source = self.world.source(path).ok_or("no such source")?;
        if !source.text().contains(from) {
            return Ok(false);
        }
        let text = source.text().replacen(from, to, 1);
        self.set_source(path, &text)?;
        Ok(true)
    }

    /// Builds `variant` for `target` (`pdf`, `pptx` or `docx`): the FNV-1a
    /// hash of the output, its size and the diagnostics' count.
    pub fn compile(&self, target: &str, variant: &str) -> Result<String, String> {
        let target = match target {
            "pdf" => Target::Pdf,
            "pptx" => Target::Pptx,
            "docx" => Target::Docx,
            other => return Err(format!("unknown target {other}")),
        };
        let variant = Name::new(variant).ok_or("not a variant name")?;
        let compiled =
            folio::compile(&self.world, target, Some(&variant)).map_err(|e| format!("{e:?}"))?;
        let Some(output) = compiled.output.as_deref() else {
            return Ok(format!(
                "no output, {} diagnostics",
                compiled.diagnostics.len()
            ));
        };
        let errors = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        Ok(format!(
            "{:016x}, {} bytes, {} diagnostics, {errors} errors",
            fnv1a(output),
            output.len(),
            compiled.diagnostics.len(),
        ))
    }

    /// Opens the live presentation of `variant`; its number of slides.
    pub fn present(&mut self, variant: &str) -> Result<u32, String> {
        let variant = Name::new(variant).ok_or("not a variant name")?;
        let presentation = Presentation::new(&self.world, Some(&variant))
            .map_err(|e| format!("{e:?}"))?
            .ok_or("no slides")?;
        let slides = presentation.slides().slides.len();
        self.presentation = Some(presentation);
        Ok(u32::try_from(slides).unwrap_or(u32::MAX))
    }

    /// Moves the presentation to `slide`, laying out every step of it and
    /// of the slides beside it, as `folio present` does; the slide's
    /// number of steps and the items its steps' display lists hold.
    pub fn prepare(&mut self, slide: u32) -> Result<Vec<u32>, String> {
        let presentation = self.presentation.as_mut().ok_or("no presentation")?;
        let slide = slide as usize;
        presentation
            .prepare(&self.world, slide)
            .map_err(|e| format!("{e:?}"))?;
        let laid = presentation.slide(slide).ok_or("no such slide")?;
        let steps = laid.step_count();
        let mut items = 0;
        for step in 1..=steps {
            let layout = presentation
                .layout(Position { slide, step })
                .ok_or("no layout")?;
            items += layout.lists.iter().map(|l| l.items.len()).sum::<usize>();
        }
        Ok(vec![steps, u32::try_from(items).unwrap_or(u32::MAX)])
    }
}

/// FNV-1a over bytes.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}
