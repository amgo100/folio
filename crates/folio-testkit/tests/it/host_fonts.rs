//! A host's font settings (SPEC §2.5, #1384): with its own font cache and
//! system fonts off, every corpus project loads and builds through the
//! loader with only its bundled and project fonts, as the corpus worlds
//! that set no system fonts build it.

use folio::loader::Loader;
use folio::{BuildMode, FontOrigin, FontSettings, World};
use folio_testkit::corpus;

#[test]
fn the_corpus_builds_with_a_hosts_isolated_fonts() {
    let cache = tempfile::tempdir().unwrap();
    let settings = FontSettings::isolated().cache_dir(Some(cache.path().join("fonts")));
    let mut checked = 0;
    let mut failures = Vec::new();
    for project in corpus::projects() {
        let dir = corpus::dir().join(&project.name);
        let mut loader = Loader::new(&dir).unwrap();
        let mut world = loader
            .world(
                World::builder()
                    .mode(BuildMode::Ci)
                    .font_settings(settings.clone()),
            )
            .unwrap();
        assert_eq!(world.font_settings(), &settings);
        loader.load(&mut world, &mut Vec::new()).unwrap();
        world.load_all_fonts(&dir).unwrap();
        assert!(world.system_fonts().is_empty(), "{}", project.name);

        let reference = project.world(BuildMode::Ci);
        for build in world.versioned_builds() {
            let (variant, target) = (build.variant, build.target);
            let name = format!(
                "{} ({})",
                project.versioned_build_name(variant.as_ref(), build.version.as_ref()),
                target.as_str()
            );
            let messages = |world: &World| {
                let checked =
                    folio::check_versioned(world, target, variant.as_ref(), build.version.as_ref())
                        .unwrap();
                let mut messages: Vec<String> = checked
                    .diagnostics
                    .iter()
                    .map(|d| format!("{:?}: {}", d.severity, d.message))
                    .collect();
                messages.sort();
                messages
            };
            let (got, want) = (messages(&world), messages(&reference));
            if got != want {
                failures.push(format!("{name}: {got:?}\n  the corpus world: {want:?}"));
            }
            checked += 1;
        }
        let fonts = folio::fonts(&world).unwrap();
        for face in fonts.faces() {
            if !matches!(face.origin, FontOrigin::Bundled(_) | FontOrigin::Project(_)) {
                failures.push(format!("{}: a face from {:?}", project.name, face.origin));
            }
        }
    }
    assert!(checked > 0, "the corpus has builds");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
