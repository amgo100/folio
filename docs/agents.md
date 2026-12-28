# Working on a host's project as an agent

A host application that embeds Folio, such as Teaching Assistant, keeps its
projects in its own storage. An AI coding agent works on a copy: the host
exports the project in portable form, the agent edits and builds it with
the `folio` command line, and the host imports the result, which it takes
only when every build passes (SPEC §12.1, #1388).

## The copy

The host exports a folder or a zip file (`folio::portable::export`, or
`Project.exportPortable()` in `folio-node`). It holds:

- `folio.toml` and `folio.lock`;
- every source, data file, image and font of the project;
- the packages the project uses, under their roots: `@school/house/…` for
  a package named `@school/house`. A package the host serves, or one the
  host's project declares by a path outside it, is declared in the copy by
  that path (`"@school/house" = { path = "@school/house" }`);
- `.folio-export.json`, which records what the export rewrote, the compiler
  version that made the copy and the commit it was built from. No build
  reads it. The host keeps its own copy of the record and imports by that
  one, so changing this file changes nothing but a note in the import's
  report.

A project may hold several documents, such as one per lesson. Where the
host chose one (`Project.setEntry` in `folio-node`), the copy holds that
document alone: `folio.toml` names it as `entry`, and only the files its
builds read are there. `left_out` in `.folio-export.json` lists the
project's other files: give no file of yours one of those paths, or the
import refuses the copy. Leave `entry` as it is; the import puts the host's
back.

System fonts that `folio.lock` locks are not in the copy, since a font's
licence may not allow sharing it: the export's notes name each one, and the
agent's machine needs it installed (`folio fonts lock` stores it in the
font cache).

Unpack a zip into an empty folder. `folio build`, `folio check`, `folio
query`, `folio fmt` and `folio watch` work in it as in any project.

## The compiler

The copy builds with the compiler version its `folio.toml` pins
(`project.compiler`), the one the host checks it with. While releases are
paused (D-75-6) there is no `folio toolchain install`: build the command
line from the commit the host's addon was built from.

1. Find the commit: `commit` in `.folio-export.json`, or
   `version().commit` in the host's `folio-node`. An addon built without
   `FOLIO_COMMIT` set names none; ask whoever built it, or use the commit
   of the `folio-node` the host depends on.
2. Build it, as the [getting-started guide](guide/getting-started.md)
   says, at that commit:

   ```sh
   git clone https://github.com/amgo100/folio.git
   cd folio
   git checkout <commit>
   FOLIO_COMMIT=$(git rev-parse HEAD) cargo build --release --locked --bin folio
   ```

3. Check that `target/release/folio --version` prints the version
   `compiler` records in `.folio-export.json`.

If the versions differ, the outputs may differ from those the host makes.
`folio build` warns where the copy pins a pre-release (`0.1.0-alpha.1`);
for any other pin it looks for that version in the toolchain cache, finds
none and stops with an error, and `--compiler current` builds with the one
you have. Two builds of one pre-release version differ only by commit,
which `folio --version` names after it.

A host that builds `folio-node` sets `FOLIO_COMMIT` the same way, so that
`version().commit` and every copy it exports name the commit.

## Before handing the copy back

The host's import compiles every build in every version and runs the leak
check (SPEC §6.4) on each, whatever `[leaks] check` says. Run the same
checks first:

```sh
folio check --leaks --diagnostics json
```

and fix every error. Warnings do not stop an import.

Hand back the whole folder, or a zip of it. Hidden files and directories,
such as `.git`, and the outputs in `out/` are left out by the import. Do not
change the declarations of the packages the export rewrote unless the work
asks for it: the import puts back those it finds as the export wrote them,
and reports the others. Changes to a served package's files are reported
to the host, which decides whether to serve and lock them
(`folio components update` locks them in the copy).

## The import's report

`folio::portable::import` (`importPortable(zip, record)` and
`importPortableFiles(files, record)` in `folio-node`, `record` the one
`exportPortable()` gave) answers with a JSON document:

| Field | What it holds |
| --- | --- |
| `version` | 1 |
| `ok` | Whether the host can take it: the project reads, and no build has an error, leaks included |
| `exported` | The export's record the host gave the import, if any |
| `compiler` | The compiler version that checked it |
| `notes` | What the import noticed: declarations the agent changed, packages whose files changed |
| `packages` | Each package the export moved: `name`, `source` (`served` or `path`) and `changed` |
| `project` | The errors of `folio.toml` or `folio.lock`, which stop every build |
| `builds` | Each build: `variant`, `version`, `target`, `has_errors`, `output` (whether it wrote one) and `diagnostics`, each as [diagnostics-json.md](diagnostics-json.md) writes one |

The host settles any conflict with its own copy: an import never writes to
the host's store by itself.
