# Security review for 1.0

This is the review that SPEC §15 asks of milestone M8 (#166), made on
22 December 2026 at commit `626eb683`. It checks what SPEC §14.3 promises
against the code, with small hostile inputs run on the built compiler, not
by reading alone. It says what was checked, how, what was found and the
state of each finding.

**Result:** no finding of high severity. Four of medium severity, three
fixed with this review and one filed and fixed since; seven low ones, three fixed, two filed
and two accepted.

## Who might attack what

| Someone who | may control | must not be able to |
| --- | --- | --- |
| sends a project | sources, stylesheets, `folio.toml`, `folio.lock`, images, fonts, data files, packages in it, links in its folder | run a program, read or write files outside the project, use the network, or stop the machine |
| supplies one file | an image, a font, a `.dotx` or `.potx`, a data file, a portable zip | the same, or put content of their own choosing into outputs unnoticed |
| runs a web page in the user's browser | requests to `127.0.0.1`, and a name that resolves to it | read or steer the preview or a presentation |
| sits on the network | every download | have a compiler or an update of theirs installed |

Whoever can already run programs as the user is out of scope, as is a host
application that uses `folio-node` against its own user.

## Findings

| Severity | Finding | State |
| --- | --- | --- |
| Medium | Folio Studio's save and export followed a link inside a project that leads out of it, so a project made by someone else could have Studio replace a file elsewhere. The command line refused such a path already. So could a link planted at the name of the temporary file a save writes first, if it guessed Studio's process number. | Fixed with this review: `checkInside` in `studio/src/main/project.ts`, for writing, renaming and deleting, and temporary files that must be new |
| Medium | Studio's watcher followed such links too: one that appeared while a project was open, as after unpacking an update, had the file it leads to read into the project, where a build could print it. Opening a project left such links out already. | Fixed with this review: `ProjectWatcher.flush` in the same file |
| Medium | A colour font in a project could make a PDF build run without end, or end the process: a glyph whose layers name one another multiplies its paints, and one that named a missing colour or filled nothing crashed the writer, as did a font of no units per em and one whose long name was cut inside a character. Text in SVG drawings had a limit since #531; ordinary text had none. The new `font` fuzz target found the first and the fourth. | Fixed with this review, in `third_party/krilla`: such a glyph is drawn as its outline, and so is every colour glyph after a document's have painted 4 million times; a font of no units is refused with a warning |
| Medium | A Word or PowerPoint template's external content (linked pictures and objects, fields that read an address) is copied into every output without a warning, so that opening the output contacts an address the template chose. | Fixed with #1825: such a template is refused, and only links to `http`, `https` and `mailto` addresses are kept (SPEC §14.3, D-1825-1) |
| Low | The development VS Code extension took the program it starts, `folio.path`, from a workspace's settings as well as the user's, and on Windows started `folio` in the project's folder, where Windows looks before the `PATH`. VS Code asks before trusting a folder, and nothing more stood in between. | Fixed with this review: the setting is the machine's only, and the program starts in the extension's own folder. The Windows part was read, not run |
| Low | LaTeX math nested near the limit of 100 levels took up to 3.5 MB of stack in a development build and 335 KB in a release build, more than the 256 KB the evaluator made sure of, so a formula could end the process. | Fixed with this review: each command's reader holds only its own frame, and the evaluator makes sure of 1.5 MB before it reads a formula. The WebAssembly module, whose stack is fixed at 1 MB, reads and lays out eight kinds of formula nested 98 deep in a browser's worker |
| Low | A bitmap glyph of a project's font was decoded whatever its size, so a small file could take gigabytes of memory. | Fixed with this review: at most 2,048 × 2,048 pixels, by the picture's header, and 2²⁷ in a document, else the outline |
| Low | Studio's export did not refuse an output path that is a file the build reads, as the command line does. | Fixed in #1826: Studio refuses a file that any build of the project reads |
| Low | `cargo deny` cannot see advisories against the crates copied into `third_party/`. None applies today. | Fixed in #1827: `scripts/third-party-advisories.sh`, in the gate, checks the releases they were copied from |
| Low | Nothing limits the time or memory of the stages after evaluation. A document of 200,000 paragraphs, which evaluates within its limits, had not finished after a minute in a development build and held 1.8 GB. | Accepted: the work grows with the document, a build can be stopped, and `folio watch`, the language server and hosts cancel it |
| Low | The preview's server does not limit how many connections other programs on the same machine hold open. Each is closed after 10 seconds unless it sends a whole request. | Accepted: a local program can take the machine's resources more directly |

## What was checked

### Evaluator sandbox and limits (SPEC §4.4)

Run on the built compiler, each stopped with an error and none with a
crash: a string doubled in a loop, a range of 10¹² numbers, an endless
loop, a `replace` and a `split` that multiply their text, endless
recursion, a YAML file of nested aliases, deeply nested JSON and TOML
values and dotted keys, a manifest with a deeply nested value, and content
of 400,000 items. A drawing of 200,000 paths finished, in 11 seconds.
Reading a file outside the project fails, since a script reads only files
the world holds, by project path. The untrusted figures of #376, #377 and
#382 and the memory accounting of #373 and #677 have their own pull
requests in this milestone; this review looked only for gaps beside them
and found none.

### Packages (SPEC §3)

- A package is pinned in `folio.lock` by version and by the hash of its
  files, and nothing in it runs outside the sandbox. There are no build
  scripts and no native code is loaded.
- `path` may point outside the project. A folder without a
  `folio-package.toml` is an error and gives no output, and a folder that
  holds the project is refused, so a project cannot use `path` to print
  files of the user's.

### Toolchain installs (SPEC §14.3)

Read in full: signatures are checked with `verify_strict` over the file's
path and hash, a `channel.toml` with a lower serial is refused, `curl` runs
without a `.curlrc` and over HTTPS only, within limits on time and speed,
and a binary is put in place whole, under a lock. No release key exists
while releases are paused (D-75-6), so nothing can be installed.

### The preview and `folio present`

A script sent requests to running servers of both. Refused with 403: no
token, a wrong one and a doubled one, a foreign, missing or doubled `Host`,
an `Origin` of another site, `null` or `https`, and a websocket without a
token. Refused too: other methods, paths that climb, sizes that are not
numbers, too many glyphs at once and a request head that is too long.
Neither server answers on another network interface. #1779, which lets the
preview be reached through a forwarded port, was read: the names it adds
are parsed strictly, at most eight, the token is still required, and
`folio present` accepts none.

### Folio Studio (SPEC §12.4)

Read: context isolation, the sandbox, the Content-Security-Policy, denied
permissions (all but writing text to the clipboard, filling the screen and, in a presentation's page, a camera's picture) and network requests, guarded navigation, Electron's fuses and
the check of an update's signature are as §14.3 says, and the smoke test
checks them in a running window. The findings above came from trying its
reads and writes with links. An export that is refused now says so in the
export dialog, which listed it as written.

### `unsafe` code

Two places, as SPEC §14.2 allows. `folio-fonts` maps files of the font
cache that it wrote itself, read-only, after checking their stamp and hash.
`folio-node` has only what napi-rs generates. `folio-wasm` denies it.

### `folio-node` and `folio-wasm` in hosts

A project in memory reads nothing from disk. What a host asks for is
bounded: glyph sizes and counts, animation frames and thumbnail sizes. A
panic in a query becomes a diagnostic in a long-lived world.

### Outputs

`#link` writes `http`, `https` and `mailto` addresses only (D-604-1), and a
`HYPERLINK` field in Word leads only to a bookmark. The template finding was
the one way found for other external content to enter an output.

### Portable projects

A zip is read with at most 65,536 files and 1 GiB in all, counted as it is
unpacked rather than as it claims. Links, paths that climb and names that
Windows treats as devices are refused, and a folder that is not empty is
never written to.

### Dependencies and CI

- The RustSec database was compared with the crates in `third_party/` by
  hand (the gate does it since #1827), and `cargo deny` covers the rest. The only notice that applies is
  that `ttf-parser` is unmaintained.
- `npm audit` finds two notices of moderate severity in what Studio ships:
  `semver`, under `electron-updater`, can be slow on a hostile version
  string. Studio checks for no update while no release key exists. Notices
  against `tar`, `plist` and `minimatch` concern `electron-builder`, which
  only packages Studio.
- CI's actions are pinned by commit, its token can only read, and it keeps
  no credentials in the checkout.

### Fuzzing

Sixteen targets existed. Files that come from outside a project and had
none now have one: `data` (CSV, JSON, TOML, YAML, BibTeX and CSL-JSON),
`font`, `package` and `portable`. Each of the twenty targets ran for a
minute: `font` found a glyph that paints without end, and nothing else
failed. Longer runs of seven minutes on what the fixes had built found the
font of no units per em, and one package that took 14 seconds under the
address sanitiser, over the ten a run allows, and 2 seconds in a development
build without it: a large drawing compressed as a picture, which is slow and
not endless. `data` ran 8,798 inputs without a failure.

What stays without a target: the two servers' request parser, which is
small and has tests of its own and the script above, and Word and
PowerPoint's own reading of the outputs, which `tests/office` checks.

## Checking again

- `scripts/fuzz.sh` runs every target; run it at each milestone's close.
- `cd studio && node --test test/main.test.mjs` tests Studio's writes
  through links.
- Look again when releases resume: a release key, a published update feed
  and installers bring the toolchain and update checks into use for the
  first time.
