//! The compiler's host for the component conformance suite (SPEC §3.5,
//! §14.2): [`FolioHost`] builds a [`Suite`](folio_component::conformance::Suite)'s
//! samples with `folio`, in worlds whose only component is the one under
//! test.
//!
//! The tests of a component include this file by its path, as a module of
//! their own, so that a component crate needs only `folio` among its
//! dev-dependencies: it imports only `std`, `ecow`, `folio` and
//! `folio_component`, which a component depends on already, and nothing
//! through `crate::`.
//!
//! Samples with shuffled versions (`project.versions`) are not supported
//! yet: the host builds each variant once, without a version, so it
//! refuses them rather than leave their versions unchecked.

use ecow::EcoString;
use folio::{Name, Severity, Target, World, WorldBuilder};
use folio_component::Component;
use folio_component::conformance::{Built, Host, Observed, Reported, Sample};

/// Builds samples with `folio`: each in a fresh world with the bundled
/// fonts, whose only component is the one under test.
#[derive(Default)]
#[allow(missing_debug_implementations)]
pub struct FolioHost {
    world: Option<World>,
}

impl FolioHost {
    /// A host with no sample loaded.
    pub fn new() -> Self {
        Self::default()
    }

    fn world(&self) -> &World {
        self.world.as_ref().expect("the suite loads a sample first")
    }
}

impl Host for FolioHost {
    fn load(&mut self, component: Observed, sample: &Sample) -> Result<(), String> {
        self.world = None;
        // The other first-party components beside it, so that a sample may
        // declare one it builds on, as physics does `units` (D-1584-1).
        let name = component.manifest().name;
        let mut registry = WorldBuilder::first_party_but(Some(name.as_str()));
        registry.register(component).map_err(|errors| {
            let messages: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
            messages.join("; ")
        })?;
        let mut world = WorldBuilder::default()
            .components(registry)
            .build(&sample.manifest, None)
            .map_err(|errors| format!("the manifest has errors: {errors:?}"))?;
        if !world.manifest().project.versions.is_empty() {
            return Err("samples with shuffled versions are not supported yet".into());
        }
        for (path, text) in &sample.files {
            // Sources by their extension; any other file is data, such as
            // a bibliography a sample cites from.
            if path.ends_with(".fol") || path.ends_with(".fsty") {
                world
                    .set_source(path, text)
                    .map_err(|error| format!("`{path}`: {error:?}"))?;
            } else {
                world
                    .set_file(path, text.as_bytes().to_vec())
                    .map_err(|error| format!("`{path}`: {error:?}"))?;
            }
        }
        self.world = Some(world);
        Ok(())
    }

    fn builds(&self) -> Vec<(Option<Name>, Target)> {
        self.world().builds()
    }

    fn entry(&self) -> Option<EcoString> {
        Some(self.world().manifest().project.entry.v.as_str().into())
    }

    fn stylesheet(&self) -> Option<EcoString> {
        let styles = &self.world().manifest().project.styles;
        styles.first().map(|path| path.v.as_str().into())
    }

    fn source(&self, path: &str) -> Option<EcoString> {
        self.world().source(path).map(|s| s.text().into())
    }

    fn set_source(&mut self, path: &str, text: &str) -> Result<(), String> {
        let world = self.world.as_mut().expect("the suite loads a sample first");
        world
            .set_source(path, text)
            .map(drop)
            .map_err(|error| format!("`{path}`: {error:?}"))
    }

    fn compile(&mut self, variant: Option<&Name>, target: Target) -> Built {
        let compiled = folio::compile(self.world(), target, variant)
            .expect("nothing edits the world while it compiles");
        built(compiled)
    }

    fn compile_parallel(&mut self, builds: &[(Option<Name>, Target)]) -> Vec<Built> {
        folio::compile_builds(self.world(), builds.iter().cloned())
            .into_iter()
            .map(|output| built(output.result.expect("nothing edits the world")))
            .collect()
    }
}

/// A compiled build as the suite compares it.
fn built(compiled: folio::Compiled) -> Built {
    let diagnostics = compiled
        .diagnostics
        .iter()
        .map(|d| {
            Reported::new(
                d.severity == Severity::Error,
                d.code.clone(),
                d.message.clone(),
            )
        })
        .collect();
    Built::new(compiled.output.map(|bytes| bytes.to_vec()), diagnostics)
}
