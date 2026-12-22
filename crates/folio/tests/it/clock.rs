//! The example package `@school/clock` of `tests/corpus/lesson`, whose
//! element `countdown` counts down in a line of text: tests that need an
//! element with a clock put it in their worlds at `clock/`, and declare it
//! as `"@school/clock" = { path = "clock" }`.

use folio::World;

/// Puts the package's files in a world, locked as the lesson locks it.
pub(crate) fn add(world: &mut World) {
    let manifest = include_bytes!("../../../../tests/corpus/lesson/clock/folio-package.toml");
    world
        .set_file("clock/folio-package.toml", manifest.to_vec())
        .unwrap();
    let sources = [
        (
            "clock/lib.fol",
            include_str!("../../../../tests/corpus/lesson/clock/lib.fol"),
        ),
        (
            "clock/clock.fsty",
            include_str!("../../../../tests/corpus/lesson/clock/clock.fsty"),
        ),
    ];
    for (path, text) in sources {
        world.set_source(path, text).unwrap();
    }
    let lock = include_str!("../../../../tests/corpus/lesson/folio.lock");
    world.set_lockfile(Some(lock)).unwrap();
}
