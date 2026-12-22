//! `folio fonts lock` (SPEC §2.5, §12.1): locks the system fonts a project
//! uses in `folio.lock` and stores their files in the font cache, so that a
//! build on a machine without them, with the cache filled, sets the same
//! text in the same faces.
//!
//! Without families, it locks every system face that a build of the
//! project, in any of its versions, sets text or formulas in; with
//! families, every system face of them (D-396-1 = A). It rewrites `folio.lock` whole, in the form Folio
//! writes (D-396-2 = A). It stores files in the font cache only, never in
//! the project, and skips a face whose licence forbids embedding (D-396-3 =
//! C). It never changes an existing lock unless `--update` asks: a face
//! whose installed file no longer has its locked hash is an error, and a
//! locked face found nowhere is kept and reported (D-396-4 = A).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};
use folio::diag::TextFiles;
use folio::{Diagnostic, FontCache, FontHash, FontOrigin, FontStyle, FontVariant, Pin, World};

use super::build::{error, print, replace};
use super::project::{self, LOCKFILE, MANIFEST};
use super::{Color, FAILURE};

/// The arguments of `folio fonts`.
#[derive(Debug, Args)]
pub(crate) struct FontsArgs {
    #[command(subcommand)]
    command: FontsCommand,
}

#[derive(Debug, Subcommand)]
enum FontsCommand {
    /// Lock system fonts in folio.lock and store them in the font cache
    Lock(LockArgs),
}

/// The arguments of `folio fonts lock`.
#[derive(Debug, Args)]
struct LockArgs {
    /// The families to lock, every face of each that the system has
    /// [default: every system font the project's builds, in every version,
    /// set text in]
    #[arg(value_name = "FAMILY")]
    families: Vec<String>,

    /// Lock again a face whose installed file no longer has the hash it is
    /// locked by
    #[arg(long)]
    update: bool,

    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    color: Color,
}

/// Runs `folio fonts`.
pub(crate) fn fonts(args: &FontsArgs) -> ExitCode {
    match &args.command {
        FontsCommand::Lock(args) => lock(args),
    }
}

/// A system face to lock.
struct Wanted {
    /// Its index in the project's faces.
    face: usize,
    family: String,
    postscript_name: String,
    path: String,
}

fn lock(args: &LockArgs) -> ExitCode {
    let color = args.color.enabled();
    let fail = |message: String| {
        print(&TextFiles::new(), &[error(message)], color);
        ExitCode::from(FAILURE)
    };
    let root = match project::find_root(args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(message),
    };
    let manifest = match fs::read_to_string(root.join(MANIFEST)) {
        Ok(text) => text,
        Err(e) => return fail(format!("cannot read {MANIFEST}: {e}")),
    };
    let lockfile = match project::read_lockfile(&root) {
        Ok(text) => text,
        Err(e) => return fail(format!("cannot read {LOCKFILE}: {e}")),
    };
    let mut world = match World::builder().build(&manifest, lockfile.as_deref()) {
        Ok(world) => world,
        Err(errors) => {
            let mut files = TextFiles::new();
            files.insert(World::MANIFEST, MANIFEST, manifest);
            if let Some(lockfile) = lockfile {
                files.insert(World::LOCKFILE, LOCKFILE, lockfile);
            }
            let errors: Vec<Diagnostic> = errors.into_iter().map(Diagnostic::from).collect();
            print(&files, &errors, color);
            return ExitCode::from(FAILURE);
        }
    };
    let Some(cache) = FontCache::default_dir().map(FontCache::new) else {
        return fail(
            "there is no font cache to store fonts in: set FOLIO_CACHE_DIR to a directory".into(),
        );
    };
    let mut warnings = Vec::new();
    if let Err(message) = project::load(&root, &mut world, &mut warnings) {
        return fail(message);
    }
    if let Err(e) = world.load_fonts(&root, Some(&cache)) {
        return fail(format!("cannot read the project's fonts: {e}"));
    }
    world.set_system_fonts(folio::system_fonts());
    print(&world, &warnings, color);

    let fonts = match folio::fonts(&world) {
        Ok(fonts) => fonts,
        Err(e) => return fail(e.to_string()),
    };
    let faces = fonts.faces();
    let mut problems: Vec<Diagnostic> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    // The faces to lock, by PostScript name, and whether a face asked for
    // is locked already: the build then takes it from wherever the lock
    // finds it, the font cache among them.
    let mut wanted: BTreeMap<String, Wanted> = BTreeMap::new();
    let mut locked_already = 0;
    let mut want = |index: usize| {
        let face = &faces[index];
        if face.pin == Pin::Locked {
            locked_already += 1;
        }
        if let FontOrigin::System(path) = &face.origin {
            wanted
                .entry(face.postscript_name.to_string())
                .or_insert_with(|| Wanted {
                    face: index,
                    family: face.family.to_string(),
                    postscript_name: face.postscript_name.to_string(),
                    path: path.to_string(),
                });
        }
    };
    if args.families.is_empty() {
        // Builds that cannot be styled, once each with the versions that
        // cannot, in the manifest's order.
        let mut unstyled: Vec<(String, Vec<String>)> = Vec::new();
        // Every shuffled version: a script that reads `version`
        // can set text in one version that the others do not (SPEC §6.4).
        for build in world.versioned_builds() {
            let (variant, target) = (&build.variant, build.target);
            let name = match variant {
                Some(variant) => format!("{variant} ({target})"),
                None => format!("the document ({target})"),
            };
            let text = match folio::text_versioned(
                &world,
                target,
                variant.as_ref(),
                build.version.as_ref(),
            ) {
                Ok(Some(text)) => text,
                // Its text is unknown, so are its fonts.
                Ok(None) => {
                    let index = match unstyled.iter().position(|(n, _)| *n == name) {
                        Some(index) => index,
                        None => {
                            unstyled.push((name, Vec::new()));
                            unstyled.len() - 1
                        }
                    };
                    let version = build.version.as_ref().map(ToString::to_string);
                    unstyled[index].1.extend(version);
                    continue;
                }
                Err(e) => return fail(e.to_string()),
            };
            let mut used = BTreeSet::new();
            for paragraph in &text.paragraphs {
                used.extend(paragraph.segments.iter().filter_map(|s| s.face));
            }
            // The labels of page backdrops (SPEC §7.1).
            match folio::page_backdrop_faces(
                &world,
                target,
                variant.as_ref(),
                build.version.as_ref(),
            ) {
                Ok(faces) => used.extend(faces),
                Err(e) => return fail(e.to_string()),
            }
            // Formulas are set in the first available family of their
            // `math-font` chain (SPEC §8.2).
            for math in &text.maths {
                if let Some(face) = math
                    .settings
                    .families
                    .iter()
                    .find_map(|family| fonts.select(family, FontVariant::default()))
                {
                    used.insert(face);
                }
            }
            for face in used {
                want(face);
            }
        }
        for (name, versions) in unstyled {
            let name = match versions.as_slice() {
                [] => name,
                [version] => format!("{name} in version {version}"),
                versions => format!("{name} in versions {}", versions.join(", ")),
            };
            problems.push(
                error(format!(
                    "the build of {name} cannot be styled, so the fonts it uses are not known"
                ))
                .with_hint("`folio check` shows why"),
            );
        }
    } else {
        for family in &args.families {
            let of_family = family_faces(&fonts, family);
            if of_family.is_empty() {
                problems.push(error(format!(
                    "there is no font family `{family}` on this machine or in the project"
                )));
                continue;
            }
            if !of_family
                .iter()
                .any(|&i| matches!(faces[i].origin, FontOrigin::System(_)))
            {
                notes.push(format!(
                    "`{family}` needs no lock: {} pins it",
                    faces[of_family[0]].origin
                ));
            }
            for face in of_family {
                want(face);
            }
        }
    }

    // What the lockfile becomes, and the files to store.
    let mut lock = world.lockfile().clone();
    let mut changed = false;
    let mut to_store: Vec<(String, Vec<u8>, FontHash)> = Vec::new();
    for face in wanted.values() {
        let forbids = faces[face.face]
            .font()
            .is_some_and(|font| !font.info().embedding.allows_embedding());
        if forbids {
            notes.push(format!(
                "skipped `{}` (family `{}`): its licence forbids embedding it, so a PDF \
                 cannot use it",
                face.postscript_name, face.family
            ));
            continue;
        }
        let data = match fs::read(&face.path) {
            Ok(data) => data,
            Err(e) => {
                problems.push(error(format!("cannot read `{}`: {e}", face.path)));
                continue;
            }
        };
        let hash = FontHash::of(&data);
        match lock.font(&face.postscript_name) {
            Some(locked) if locked.hash.v.0 == hash.0 => locked_already += 1,
            Some(locked) if !args.update => {
                problems.push(
                    error(format!(
                        "`{}` is locked by {}, but its installed file `{}` has sha256:{}",
                        face.postscript_name,
                        locked.hash.v,
                        face.path,
                        hash.hex()
                    ))
                    .with_hint(
                        "the font changed since it was locked, so outputs set in it would \
                         change: `folio fonts lock --update` locks the installed file",
                    ),
                );
                continue;
            }
            _ => {
                lock.set_font(&face.family, &face.postscript_name, hash.0);
                changed = true;
                notes.push(format!(
                    "locked `{}` (family `{}`) as sha256:{}",
                    face.postscript_name,
                    face.family,
                    hash.hex()
                ));
            }
        }
        to_store.push((face.path.clone(), data, hash));
    }

    // Locks this machine has no face for are kept, and said.
    for locked in &world.lockfile().fonts {
        let name = locked.postscript_name.v.as_str();
        let hash = FontHash(locked.hash.v.0);
        let found = faces.iter().any(|f| f.postscript_name == name) || in_cache(&cache, hash);
        if !found {
            notes.push(format!(
                "kept the lock of `{name}` (family `{}`), which is not on this machine or in \
                 the font cache",
                locked.family.v
            ));
        }
    }

    // Nothing is written when anything is wrong.
    if !problems.is_empty() {
        print(&world, &problems, color);
        errln!("nothing was locked or stored; folio.lock was not changed");
        return ExitCode::from(FAILURE);
    }
    let mut stored = 0;
    for (path, data, hash) in &to_store {
        let had = in_cache(&cache, *hash);
        match cache.insert(data) {
            Ok(_) if !had => stored += 1,
            Ok(_) => {}
            Err(e) => {
                return fail(format!(
                    "cannot store `{path}` in the font cache at `{}`: {e}",
                    cache.dir().display()
                ));
            }
        }
    }
    if changed {
        let root_dir = match root.canonicalize() {
            Ok(dir) => dir,
            Err(e) => return fail(format!("cannot write {LOCKFILE}: {e}")),
        };
        let file = root_dir.join(LOCKFILE);
        if let Err(e) = replace(&root_dir, &file, lock.to_text().as_bytes(), None) {
            return fail(format!("cannot write `{}`: {e}", file.display()));
        }
    }
    for note in &notes {
        errln!("{note}");
    }
    if stored > 0 {
        errln!(
            "stored {stored} font {} in the font cache at {}",
            if stored == 1 { "file" } else { "files" },
            cache.dir().display()
        );
    }
    if !changed && locked_already > 0 {
        errln!("folio.lock already locks these fonts");
    } else if !changed && wanted.is_empty() && args.families.is_empty() {
        errln!("the project's builds use no system font, so there is nothing to lock");
    }
    ExitCode::SUCCESS
}

/// The faces of a family, found as builds find them ([`folio::Fonts::select`],
/// which knows every name a face has, not only the first): the face it
/// gives for each weight and style, and every face whose first family
/// name it is.
fn family_faces(fonts: &folio::Fonts, family: &str) -> Vec<usize> {
    let mut out = BTreeSet::new();
    for weight in (100..=900).step_by(100) {
        for style in [FontStyle::Normal, FontStyle::Italic, FontStyle::Oblique] {
            let variant = FontVariant {
                weight,
                style,
                stretch: 1000,
            };
            out.extend(fonts.select(family, variant));
        }
    }
    out.extend(
        fonts
            .faces()
            .iter()
            .enumerate()
            .filter(|(_, f)| f.family.eq_ignore_ascii_case(family))
            .map(|(i, _)| i),
    );
    out.into_iter().collect()
}

/// Whether the font cache holds a file with this hash: one that a lock of
/// it finds.
fn in_cache(cache: &FontCache, hash: FontHash) -> bool {
    cache
        .get(hash)
        .is_ok_and(|file| file.is_some_and(|file| file.hash() == hash))
}
