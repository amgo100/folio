# Folio: Typesetting System Specification

Nov 23, 2026 · @Adam Markiewicz

Folio is a typesetting system written in Rust that compiles one semantic source into print-quality PDF, into Word and PowerPoint files whose look lives in real styles and slide masters, and into live presentations with animation. Content states what things are, stylesheets state how they look, and components add new kinds of content and layout without changing the core. Its primary use is teaching material: exams with mark schemes, notes and handouts, and lesson slides, from shared sources.

## 1. Introduction

### 1.1 Purpose and scope

Folio is for documents whose structure matters and whose outputs must stay consistent with each other: exam papers and their mark schemes, worksheets and notes, lesson slides with step-by-step animation, and handouts. Authors write plain-text source in a lightweight markup or work in Folio Studio, a visual editor that reads and writes the same source.

### 1.2 Requirements

| # | Requirement | Specified in |
| --- | --- | --- |
| R1 | Written in Rust; a single binary plus a library | §2 |
| R2 | Very short compile times; live output from a watched document | §2.3, §12.2, §14.1 |
| R3 | Clean separation of logical structure and styling; local overrides, and a strict mode where formatting comes only from stylesheets | §4, §5 |
| R4 | Floats, including floating margin notes | §7.5, §7.6 |
| R5 | Math typesetting | §8 |
| R6 | Baseline-grid typesetting and tables | §7.3, §7.4 |
| R7 | Text flowing around figures | §7.7 |
| R8 | User-defined objects, such as an example block | §4.3, §5.3 |
| R9 | PDF output | §11.1 |
| R10 | DOCX and PPTX output, with styling expressed as styles and slide masters | §11.2, §11.3 |
| R11 | Several documents from one source, such as an exam and its mark scheme | §6 |
| R12 | Multi-column layouts with column balancing | §13.2 |
| R13 | Graphics generated from source and styled by stylesheets | §9 |
| R14 | A visual editor built into Folio, as a desktop application | §12.4 |
| R15 | A modular architecture, in which features such as multi-column layout or circuit drawings are encapsulated components | §3 |
| R16 | Animations rendered as PDF pages or PowerPoint animations; dynamic components such as countdown timers in Folio's own renderer | §10.1–10.5, §13.4 |
| R17 | Interactive inputs, such as a slider whose value changes the parameters of generated graphics | §10.6, §13.5 |

### 1.3 Non-goals

- Compatibility with LaTeX or Typst source, macros or packages. A LaTeX math input mode is provided (§8.1), and a separate import tool is planned (§15).
- Pixel-identical DOCX and PPTX. Office files are semantically faithful and correctly styled, and Word and PowerPoint do their own line and page breaking (§11.5).
- A separate document format for the editor. Folio Studio reads and writes plain source files.
- HTML and EPUB output in 1.0. The document model avoids page assumptions so that these targets can be added later.

### 1.4 Design principles

1. **Semantic content, styled presentation.** Content says what things are; stylesheets say how they look. Local overrides exist but are tracked, and strict mode forbids them.
2. **One model, several renderers.** PDF and live views come from Folio's layout engine; Word and PowerPoint receive the styled document tree and lay it out themselves.
3. **A small core with components.** Anything that not every document needs (multi-column layout, plots, exam elements, timers) is a component with a declared interface.
4. **Incremental everything.** Every stage is memoised and invalidated precisely, so the cost of an edit is proportional to its effect.
5. **Deterministic output.** The same inputs and the same compiler version produce byte-identical outputs.
6. **Editable by design.** Source positions, node identity and edit transactions exist from the first version, so the visual editor is a front end rather than a retrofit.

### 1.5 Terminology

| Term | Meaning |
| --- | --- |
| Element | A typed node in the document tree (heading, paragraph, figure, question), built in or provided by a component |
| Component | A versioned unit that adds elements, properties, layout behaviour, graphics, target mappings or runtime behaviour through the core's extension points (§3) |
| Dynamic element | An instance of a component element with runtime behaviour, such as a countdown or a slider (§10.5) |
| Stylesheet | A separate file of rules that attach presentation to elements |
| Token | A named stylesheet value (`$accent`), reused across rules and exported to Office themes |
| Label | A name attached to an element in content (`<fig:ball>`), used by references and id selectors |
| Location | The identity of one element instance in a build: the span of the markup or call that made it, and its origin, the loop iterations and closure calls that made it, which tells apart the instances made from that span and pairs them across the variants of a numbering group (§2.3, §6.1) |
| Origin | The loop iterations and closure calls that made an element instance, from the outermost inward, with a fingerprint of the items those iterations iterated over; part of its location (§2.3, §6.1) |
| Extent | The horizontal span a block is laid out in: the body by default, or the body together with a margin column on one side (`extend`, §7.1). A block with a wider extent is an *extended block*; the part of the margin column it covers is a *keepout* (§7.6) |
| Hint, override | Per-instance layout or formatting written in content (§5.4) |
| Layout data | A schema field holding a length or colour that is per-instance data rather than formatting, such as a drawing's scale; marked `layout-data` |
| Variant | A named output of one source: exam, markscheme, slides |
| Numbering group | A set of variants that share counters (§6.1) |
| Version | One order of a shuffled paper, such as A or B, declared in `project.versions`; every variant is built once per version, and each version numbers its variants as its own numbering groups (§6.4) |
| Common tree | The union of the content visible in any variant of a numbering group (§6.1) |
| Target | An output format: `pdf`, `docx`, `pptx`, `live` |
| Edition | A version of the language's syntax and semantics, pinned in the manifest. Output is pinned by the compiler version instead (§2.4) |
| Step | One state in the animation sequence of a slide (§10) |
| Input | A dynamic element, such as a slider, whose value live regions can read (§10.6) |
| Live region | A box of reserved size whose content depends on inputs or runtime values and is redrawn without re-laying out the page |
| Region | A named area of a page master into which content flows |
| Flow | The sequence of blocks that the page builder distributes over regions |
| Fragment | A positioned box produced by layout; pages and slides are fragments |
| Layout pass | One layout of a build in the page-number fixpoint (§2.3): the build keyed by the page numbers its page-number references show, memoised like a build, whose layout diagnostics are not reported |
| Object | Content that is not text, such as inline maths, an image or a display, which its own stage lays out and layout places by its size: in a line, like a glyph with a width, ascent, descent and baseline shift, or as the content of a block (§7.2). It stands in its paragraph's text as an object character, and layout outputs it as an object fragment |
| Flow state | Everything the page builder carries from one page to the next (§2.3) |
| Display list | The drawing commands for one fragment, used by the preview, the editor and the live renderer |
| Span map | The mapping from glyphs and boxes in a fragment back to source positions |
| Math tree | The semantic tree that evaluation makes of an equation: lines of rows of nodes such as fractions, attachments, n-ary operators, roots, matrices, accents and vectors. Layout, the OMML writer and MathML read it (§8) |
| Part | The content of an element's slot, or of a content field other than its body, as a node that selectors name like an element (`example > solution`) |

## 2. Architecture

Folio compiles through a pipeline of pure, memoised stages. The pipeline forks after resolution: PDF, the live presentation and the preview go through Folio's layout engine, while DOCX and PPTX are generated from the resolved, styled tree. The Office writers still use Folio's layout for measurement where they need it: slide fitting in PPTX (§11.3), and the heights of `hidden` content and automatic answer space in DOCX (§6.3).

```mermaid
flowchart LR
  subgraph once["Once per build"]
    A["Sources<br/>.fol, .fsty, toml"] --> B["Parse<br/>lossless CST"] --> C["Evaluate<br/>shared, memoised"]
  end
  subgraph pv["Once per variant, in parallel"]
    D["Style<br/>visibility, numbering"] --> E["Select<br/>hide or replace"] --> F["Resolve<br/>counters and refs"]
    F --> G["Layout<br/>to PDF, live, preview"]
    F --> H["Office mapping<br/>to DOCX, PPTX"]
  end
  C --> D
```
*Visibility and numbering are styled per variant before resolution.*

Parsing and the variant-independent part of evaluation run once per build. Every stage from Style to Emit runs per variant and target, because visibility and numbering are style properties and `@target` overlays can change them.

### 2.1 Pipeline stages

1. **Parse**: source text to a lossless concrete syntax tree (CST). Parsing is error-tolerant: a broken construct becomes an error node and the rest of the file still compiles.
2. **Evaluate**: run the scripting layer (functions, loops, imports, data loading) and produce the *content tree*, a tree of element instances with typed fields. The active variant is a tracked input: only code that reads `variant` is evaluated per variant.
3. **Style**: match stylesheet rules, including overlays and local overrides, and compute a style for every node; expand render templates (§5.3). Visibility, numbering formats, `slide-break` and `reveal` are computed here. Rules with `:step(...)` are collected, not yet applied.
4. **Select**: remove nodes whose computed `display` is `none`, and substitute answer space or placeholders (§6.3).
5. **Sequence**: split the selected tree into slides (explicit `#slide` elements and `slide-break` rules, §11.3), then number the steps of each slide in document order (§10.1). Content hidden in a variant never becomes a step.
6. **Resolve**: counters, cross-references, citations and queries. Shared counters of a numbering group are resolved on the group's common tree (§6.1); everything else uses the variant's own tree.
7. **Step styling**: apply the collected `:step` rules as a style delta per step. Paint-only changes alter a step's appearance; a change to a layout-affecting property makes that step a distinct layout (§10.2).
8. **Layout** (PDF, live, preview; measurement for DOCX and PPTX): break the step-styled tree into fragments on pages or slides (§7). Page-number references iterate with layout to a bounded fixpoint (§2.3).
9. **Emit**: a target writer serialises fragments (PDF, live) or the resolved tree (DOCX, PPTX).

Live regions (§10.6) re-run Evaluate, Style and Layout for their own subtree only, on input events.

Components take part in every stage through the extension points of §3.

### 2.2 Crates

| Crate | Responsibility | Key dependencies |
| --- | --- | --- |
| `folio-syntax` | Lexer, parser, lossless CST and incremental reparsing for content and stylesheets, with one expression grammar shared by scripts, stylesheet values and render templates | Started as a fork of `typst-syntax` (Apache-2.0) |
| `folio-eval` | Interpreter for scripts, stylesheet values and render templates; standard library; content tree | — |
| `folio-model` | Element types, schemas, counters, references, queries, bibliography | `hayagriva` (CSL) |
| `folio-style` | Selector matching, cascade, computed styles as shared property groups (§5.1) | — |
| `folio-component` | Extension-point traits, component registry, manifests, conformance-test API (the suite itself runs as integration tests (tests/) with folio as a dev-dependency); the interface types shared with layout and rendering, such as Fragment (and Regions once the page builder defines them, D-587-1) | folio-text, folio-draw (glyph runs and primitives used by fragments) |
| `folio-text` | Shaping, bidi, hyphenation, line-break opportunities | `harfrust`, `unicode-bidi`, `icu_segmenter`, `hypher` |
| `folio-fonts` | Font discovery, loading, metrics; subsetting for DOCX and PPTX font embedding (§2.5), since krilla subsets fonts for PDF | `fontdb`, `skrifa`, `subsetter` |
| `folio-math` | The math tree (§8.1), which evaluation builds from native and LaTeX input, and OpenType MATH layout, adapted from Typst's math layout (Apache-2.0) | `unicode-math-class`, `skrifa` (the MATH table), `folio-text` (shaping), `folio-component` (fragments) |
| `folio-draw` | Graphic primitives, paths, label placement | `kurbo` |
| `folio-layout` | Paragraph and page builders, baseline grid, tables, floats, notes, wrap, footnotes | `folio-text`, `folio-math`, `folio-draw`, folio-component (it calls layout containers) |
| `folio-anim` | Step model, timelines, effects | — |
| `folio-runtime` | Live renderer: clock, events, dynamic elements, triggers. No tokio or threads, so it also compiles to WebAssembly (§16.1) | folio-component, folio-anim, folio-render; the live-region sub-pipeline is injected by the folio library as a callback |
| `folio-edit` | Editable model: buffers, transactions, undo, hit-testing, caret geometry, spell checking | `folio-syntax`, `folio-layout`, `spellbook` |
| `folio-render` | Display lists and their binary wire format (§12.2), glyph rasterisation, SVG and raster output. No tokio, threads or file system, so it also compiles to WebAssembly (§16.1); fonts reach it as bytes | `tiny-skia`, `skrifa`, `png` |
| `folio-pdf` | PDF output through krilla: tagging, PDF/UA, PDF/A, font subsetting, colour management, import of PDF figures | `krilla`, `hayro-svg` (PDF figures under PDF/A and PDF/UA, §11.1) |
| `folio-ooxml` | OOXML package writer; DOCX and PPTX backends; OMML; animation timing | `zip`, `quick-xml` |
| `folio-preview` | Watch server, live presentation server, websocket protocol (§12.2): a long-lived world kept in step with the disk, checks on threads of their own that the next edit cancels, display lists sent only for pages that changed, the browser viewer, and source sync | `notify`, `tokio`, `tokio-tungstenite` |
| `folio-lsp` | Language server, synchronous, with cancellation through the query database (§2.3); the binary runs it as `folio lsp`. It runs the browser preview for the editor (§12.3) | `lsp-server`, `lsp-types`; `folio-preview` |
| `folio-node` | Node.js native addon for Folio Studio | `napi-rs` |
| `folio` (lib) and `folio-cli` (bin `folio`) | Library: the memoised compile pipeline (folio::compile) and the live-region callback used by folio-runtime. Binary: command-line interface and toolchain dispatch (§2.4), in a package of its own so that it can host the front ends built on the library (`folio-lsp`, `folio-preview`) | `salsa`; `clap` |

First-party components live in their own crates (`folio-component-exam`, `-multicol`, `-plot`, `-timer` and `-inputs`) and depend only on `folio-component`, never on core internals; `folio-component-exam` exists, and `folio::WorldBuilder` registers it by default. They are compiled into the binary and versioned with it, so a project that pins the compiler version also pins them (§2.4). A fix that changes output is written once and reaches a document when its project moves to a newer compiler. The public library API is `folio::World` (sources, fonts, files, components) plus `folio::compile(world, target, variant)`. Folio Studio is a TypeScript/Electron project in the same repository that depends on `folio-node`.

The table is the target structure. Development starts with fewer crates and splits the others out as their interfaces settle: `folio-syntax`; `folio-component`, which holds from the start the interface types it shares with layout and rendering (glyph runs, graphic primitives, `Fragment`; `Regions` joins them from the page builder's own types, D-587-1); one core crate for the remaining stages; `folio-pdf`; and the `folio` library and binary. The core crate depends on `folio-component`, never the reverse, so components can reach nothing else.

### 2.3 Incremental compilation

- Every stage is a query in a demand-driven, memoised database built on `salsa`. Queries record which inputs they read; an edit invalidates only the queries whose inputs changed. Component calls are queries too (§3.5).
- **Inputs and keys**: the inputs are the manifest, the lockfile, sources, data files, fonts and the component registry, which the host sets through `folio::World`. The variant and the target are keys of the per-variant queries, not inputs. A query that reads neither runs once for all variants, and the variants of one revision compile in parallel, each on its own database handle.
- **Early cutoff**: when a query re-runs and returns a value equal to its previous one, the queries that depend on it are not re-run. The convergence short-circuit of page layout, below, relies on this.
- **Cancellation**: a new edit cancels the queries still running for the previous revision, so the editor, the preview and the language server never wait for stale work. A query stops at the next query it calls, and the long ones also check between units of their work: shaping and line breaking after each paragraph, page building and PDF writing before each page. The walks that prepare that work check too: collecting a build's paragraphs before each paragraph, and building its flow before each block; the PDF writer's final serialisation runs without a check. Threads that shape or break paragraphs for a query hand their results back a few paragraphs at a time, and the query checks as it takes them. An edit therefore waits for a few paragraphs or one page of stale work, a few milliseconds on the reference document (§14.1). The shaping and line-break caches forget unused entries every few calls counted from the last time they forgot, and the page cache forgets unused pages at the first call to end past each fourth call, from a guard that runs however a call of the page builder ends, so calls that a cancellation or a panic cut short do not skip forgetting. Work that a cancelled query handed to other threads is dropped; the paragraphs the query was handed back before it stopped stay in their caches for the next revision.
- **Diagnostics** are side outputs of queries, not part of their results. A query reports them as it runs, and a front end collects those of a query and of every query it depends on, each query's once. A query whose result is unchanged after an edit is therefore cut off even when its diagnostics changed. Evaluation is the exception: the errors that a file's markup recovered from (§12.2) are part of the result of the file's or call's evaluation, and the evaluation that uses it takes them on, because an evaluation can be replaced by another of the same file or call whose errors differ (at another depth, below), and only the one that is used may report them. The entry file's evaluation reports them, each once.
- **Durability**: bundled fonts, the standard library and first-party components are marked as rarely changing, so the validity check after an edit skips the queries that depend only on them.
- Parsing is incremental at the CST level: an edit reparses the smallest enclosing block and reuses untouched nodes. A reparse is kept only under the conditions of §14.2; otherwise the file is parsed in full, which keeps the span numbers of the top-level items the edit left alone.
- **Locations**: the document model gives every element instance of the document tree a location: its span and a key of its *origin*, the loop iterations and closure calls that made it, from the outermost inward, each iteration counted from 0 within its loop (a `for` or `while` loop, or the calls of `map`) and each call named by its call site. An element takes the frames of the iterations it is made in, wherever the loop then puts it. A closure call is memoised apart from its call site, so what it makes is open until it returns, and is then anchored at the site, in the frames there; what the call was given keeps its own origin. An element inside another element's content takes the origin of the element around it as well. Content made before a loop and placed in each iteration is told apart by number. Instances with the same span and origin, such as content inserted twice, are told apart by the number made before them, counted in document order once the tree is built. The paragraphs, lists and sections that the model makes are counted apart from evaluated elements, though they take the span of their first node or heading, and the origin of the first element they hold; the elements inside them keep the origin of the element around the paragraph, list or section. Text records no origin, so a paragraph of plain text made by a loop or a call is told apart by number alone. An edit elsewhere leaves a location alone, so an inserted paragraph or call changes no other element's location, while each iteration of a loop and each call of a closure gets its own, and the element that one iteration makes has the same location in every variant that runs it (§6.1). Origins give elements their locations but do not change what content is: `==` compares content made by two iterations or two calls of one node as equal. The styled tree, the text stage's blocks and paragraphs, and the fragments of layout carry the location of the element they come from. Stages that read the document tree beside a later tree pair the two by location, never by position, so Select dropping a node or Resolve adding generated text keeps every style with its element. Counters, references, page references and footnotes (§4.5, §7.8) key their results by location. Locations are built from span numbers, which a reparse may renumber, so they are compared, never ordered or written to output (§2.4).
- Evaluation is memoised per file and per function call with argument hashing. A call's key holds what can change its result: the closure, the argument values and the variant. It leaves out where the call is made: the spans of the arguments, which only errors and argument sinks can show, and the depth of calls and imports, which matters only to the depth limit (§4.4). Each evaluation reports the deepest call or import it made, and its caller checks the limit; an evaluation that would exceed it where it is reused is evaluated again at its own depth, so it fails as it would without memoisation, and only the evaluation that is used reports its errors. Calls made inside a call stay keyed by depth, so that recursion ends at the limit.
- Shaping is memoised per paragraph, keyed on its text and the fonts, languages and features its text is set in, in a cache that all handles of the database share. Paragraphs not in the cache are shaped in parallel, so an edit re-shapes only the paragraphs it changed. Paragraphs whose lines are not in the line-break cache are broken in parallel in the same way. Both run on threads of their own: the query's thread waits on a channel and runs no other work meanwhile, and each result is put in its paragraph's place, so the output does not depend on how the work was scheduled (§2.4).
- Layout caches each paragraph's line breaks keyed on *(content hash, computed style hash, sequence of line widths)*, and each page's body keyed on its incoming flow state and the size of its master's body. Where a master places the body, and what its header and footer print, are not part of the key: a page is dressed on its master after it is found.
- **Changed pages**: each page carries a content hash of what it shows (geometry, glyphs, paint, and the faces its glyphs name), computed once when the page is assembled. It leaves out the sources that fragments and glyphs name, whose span numbers a reparse may renumber, so a page that looks the same after an edit keeps its hash and a watcher sends only the pages whose hash changed (§12.2). A page whose hash is unchanged but whose sources changed is not drawn again; only its span map is sent. A font file that changes in place makes the watcher draw every page again, as a face counts in the hash by its file's place, names and length, not its bytes. A page taken from the page cache keeps its body's fragment, and unchanged paragraphs and blocks of the flow keep their identity across revisions, so comparing them is a pointer comparison.
- **The flow state has two parts.** The *layout part* holds what decides line and page breaks: the content position, float, margin-note and footnote queues, keep constraints, the region widths of the master, and the state of any open layout container (§3.3). Its first slice exists from M0: where a page starts in the flow, as a leaf or as a line of a paragraph, with the width of the region that paragraph was broken in, keys the page cache with the size of the master's body and the page's region width. The *furniture part* holds the page number, parity and running marks. Anything that can change line widths (page-number references, footnote markers that restart per page or section) belongs to the layout part instead. The footnote queue exists from M1: the notes a page carries over to the next, each with where it continues in its own flow, key the page cache beside where the page starts (§7.8). When only the furniture part differs (for example after a page is inserted earlier and mirrored masters have the same body width), later pages are re-dressed with new headers and footers but not re-broken. The furniture part is the page's number, which says whether it is the first and its side, the name of the master its first leaf asks for (§7.1), and, with §7.8, the running marks; it chooses the page's master and prints its furniture, but a master's body size is part of the page's key, so a master that changes the body's size breaks the page again.
- Page breaking is strictly forward, with no optimisation across pages. That makes the convergence short-circuit sound: re-layout starts at the first page whose key changed and stops when the outgoing layout part equals the previous run's. The page cache remembers the pages of the last few runs in order; once a run finds a page of an earlier run, it tries that run's next page first, and takes it when the flow it read is unchanged, without computing the page's key again. Container states must therefore implement `Eq` with a stable hash and hold positions and small data only, never fragments.
- Page-number references converge by a bounded fixpoint of at most three extra layout passes. Each pass is a build of its own, keyed by the page numbers its references show, which the pass before measured; the first knows no page. When a pass measures the numbers it was set with, they have converged, and an ordinary document does so after one extra pass. If they have not converged after three, they are frozen at the last pass's, so output stays deterministic, and a warning at each reference names its target. The build is then laid out with the numbers found. Passes are memoised like builds and share the shaping, line-break and page caches, so a pass re-lays out only what the references' text changed; the paragraph and page builders report nothing for a pass, and what earlier stages report of a pass is what they report of the build, so a build's diagnostics are those of its own layout. The passes are explicit queries rather than a cycle on salsa's fixpoint iteration, which does not allow the accumulated diagnostics every stage reports, and they always start from no page known, so the numbers depend neither on the stage a host asks for first nor on an earlier revision. Page-number references belong to the layout part of the flow state: the numbers a pass is keyed by are what decide its breaks. A DOCX or PPTX build measures its own tree with Folio's layout to find them, the cached results of its page fields (§11.2). A reference whose target is on no page shows *??*, with a warning.
- Fonts are loaded once per process and shared between compiles. They are memory-mapped only from the immutable font cache; files that can change (project and system fonts) are read into memory.
- Independent work runs in parallel with `rayon`: shaping, page rendering, font subsetting, and emitting several variants.

### 2.4 Determinism

The same inputs and the same compiler version produce byte-identical outputs, and fonts and components count as inputs. A project pins its fonts (bundled families, the project font directory, or fonts locked by hash in `folio.lock`; §2.5) and its third-party components and packages (versions and hashes in the same lockfile); a build fails if a locked version is not available. First-party components are versioned with the compiler (§2.2). System fonts are allowed in watch mode; in builds they produce a warning, and in strict and CI builds an error. No wall-clock time enters output: PDF IDs derive from content hashes, and DOCX/PPTX packages use a fixed timestamp or `SOURCE_DATE_EPOCH`. Nothing in output depends on iteration order of hash maps, on how parallel work is scheduled (results are reassembled in order), or on the platform: floating-point code uses only operations whose results IEEE 754 fixes, and the scripting layer's maths functions (`calc.sin`, `calc.pow`, …) come from a portable library rather than the system's. The same holds for the dependencies that draw SVG figures in PDF (`usvg`, `svgtypes`, `kurbo`, `tiny-skia-path`, `resvg`, `tiny-skia`; §11.1): their releases call the system's maths library, so Folio builds patched copies that call `libm` instead, kept in `third_party/` with the patch and a script that re-applies it to a new release. Decision recorded: D-300-1 = A. The PDF figures Folio converts to SVG (§11.1) are read by `hayro-interpret` and `hayro-syntax`, patched the same way (#304). Their colour conversion (`moxcms`) and JPEG 2000 decoding (`hayro-jpeg2000`) are patched too: each rounds a product and a sum apart on every target, builds no SIMD paths chosen by CPU at run time, and takes its powers and roots from `libm` (#312). The corpus, an SVG figure with a filter, rotations, arcs and oriented arrowheads and a PDF figure with calibrated colour, shadings and calculator functions among it, gives the same digests on x86-64 and aarch64 (§14.2). `folio.toml` pins two versions. The language edition (`edition = "2027"`) fixes syntax and semantics, and changes only when a project opts into a new edition. The compiler version (`compiler = "1.2.0"`) fixes output: `folio` runs the pinned version from its local toolchain cache (`folio toolchain install` adds one), so an old exam rebuilds identically years later. When the pinned version is not installed, the build fails, as for a missing locked font; `--compiler current` builds with the running version instead, with a warning. `folio build`, `folio check`, `folio fmt`, `folio fonts lock`, `folio query` and `folio watch` hand the command to the pinned version; `folio` reads only `project.compiler` before it does, so a manifest with an edition or keys that only the pinned version knows still reaches it. The pinned version runs the watcher and the preview, so `folio watch` writes exactly what `folio build` writes; a pinned version older than `folio watch` is an error that names it and suggests `--compiler current`, as is one older than `folio query`, `folio check --report overrides` or `folio fonts lock` for those commands, and a pin changed while `folio watch` runs stops its writing outputs until it is restarted. Folio Studio and the language server use their own compiler version and show a notice when it differs from the pin; export from Folio Studio runs the pinned version. Live runtime state and input values are the one exception by nature: they depend on time and user actions, but only inside the live renderer, never in files (§10.5, §10.6).

### 2.5 Fonts

- **Bundled defaults**: New Computer Modern (text and math, under the GUST Font Licence), and Source Serif 4, Source Sans 3, Source Code Pro and STIX Two (text and math), under the SIL Open Font Licence. They are compiled into the binary, so the compiler version pins them.
- **Project fonts** are the font files in `fonts/` next to `folio.toml` and its subdirectories; they pin a build as the project's other files do. A `[[font]]` of `folio.lock` is found in the project's fonts, in the immutable font cache, where each file is stored under the hash of its contents, or among the system fonts. A locked font that is not found is an error at its entry; one found with another hash is an error that names the file and both hashes.
- **The font cache** is `fonts/` in Folio's cache directory (`$FOLIO_CACHE_DIR`, by default `folio` in the user's cache directory), beside the toolchain cache (§14.3). A file is stored as `fonts/<64 hex digits of its SHA-256 hash>`. The compiler stores a file once, through a temporary file of its own that it stamps with a modification time taken from the hash, renames into place and makes read-only, and memory-maps only a file that shows both marks. Any other file in the cache, such as one copied there by hand without keeping its mode and modification time, is read into memory, so changing it cannot crash a long-lived compiler (`folio watch`, the language server). A file whose contents do not have the hash it is named by is found with its own hash, so its lock entry reports it as above, naming the cache file to replace. The compiler replaces such a file, and any file it did not write, when it stores that font.
- **Locking a font**: `folio fonts lock` (§12.1) locks system fonts in `folio.lock` and stores their files in the font cache, so a machine without them, with the cache filled, sets the same text in the same faces. The diagnostics for a missing locked font and for an unlocked system font say what a `[[font]]` entry holds (family, PostScript name, the `sha256:` hash of the file), where the file goes (the project's `fonts/`, or the font cache), and name the command.
- **Lookup**: a family is looked up among pinned faces (bundled, project and locked) first, and among system fonts only when no pinned face has it. Family names are compared without regard to case; within a family, the face closest to the requested style, then weight, then width is chosen. A family that no face has is a warning.
- **Fallback** chains are declared in the stylesheet (`font: "Source Serif 4", "Noto Serif"`). Fallback is per cluster: a cluster is set in the first font of the chain that has all its characters, so only the characters the first font lacks take a later one, and the rest of the sentence stays in the first font. A cluster is a character with the combining marks and invisible joiners after it; in a script whose letters join or combine (all but Latin, Greek, Cyrillic, Armenian, Georgian, the Han ideographs, kana, Bopomofo and Yi: Arabic letters join, Devanagari forms conjuncts, Hebrew takes points), it is a word of that script, so that a word is shaped in one font; an emoji sequence joined by zero-width joiners, with its modifiers, and a flag's pair of regional indicators are one cluster. A cluster that no font has whole is set in the first font that has all its characters any font has, and only the characters that font lacks in the first other font that has each. Whitespace and invisible formatting characters need no glyph; they take the font of the text around them, and between two fonts the one earlier in the chain. Kerning and ligatures across a change of font are lost. The initial `font` chain is `"New Computer Modern", "STIX Two Math"`, and the chains of the `folio new` templates also end with STIX Two Math, the bundled face that covers most common symbols (`≤`, `≈`, `′`, `→`, `×`, arrows, operators, geometric shapes, ticks and boxes), so prose with such symbols builds under the default font. A glyph still missing after fallback is an error, never a silent empty box. Decision recorded: D-576-1 = A.
- **PDF** embeds subsets after checking the font's OS/2 embedding flags; a font that forbids embedding is an error.
- **Checks** of a build's fonts (unknown families, missing glyphs, system fonts by build mode, embedding) read the text a build sets, after fallback: every segment of every paragraph, with its face or none. They do not walk the source again, so they cover text that no text node holds: the text of `raw`, a link's destination shown as text, and the quotation marks of the text's language. Every target makes them, including DOCX and PPTX, which collect the text without shaping it.
- **DOCX and PPTX** do not embed fonts by default, so recipients without them see substitution and reflow. `embed-fonts: true` embeds TrueType fonts where the licence allows, and the export report lists the fonts recipients will need.

## 3. Component model

Everything beyond the core document model, layout and targets is supplied by components: versioned units that plug into a fixed set of extension points and interact with the rest of the system only through elements, properties and queries. Multi-column layout, plots, exam elements and countdown timers are components, and circuit diagrams will be one.

```mermaid
flowchart LR
  subgraph comps["Components"]
    exam["exam<br/>questions, mark schemes"]
    multicol["multicol<br/>layout container"]
    plot["plot<br/>graphic generator"]
    timer["timer, inputs<br/>runtime, live regions"]
    circuits["circuits<br/>(planned)"]
  end
  ext["Extension points<br/>elements and schemas · stylesheet properties<br/>render templates · layout containers<br/>graphic generators · target mappings<br/>runtime behaviour · editor affordances, lints"]
  core["Core<br/>document model · style engine · layout engine<br/>math and graphics · animation steps<br/>PDF and live renderer · DOCX and PPTX writers<br/>component host"]
  exam --> ext
  multicol --> ext
  plot --> ext
  timer --> ext
  circuits -.-> ext
  ext <--> core
```
*Components reach the core only through extension points.*

The core never depends on a component; a component depends only on the published interface, so it can be added, upgraded or removed without changes elsewhere.

### 3.1 What belongs in the core

The core holds what every document needs, and what cannot be built from outside: the document model (elements, schemas, labels, counters, references, queries), the style engine, paragraph and page layout with the baseline grid, tables, floats, margin notes, wrap and footnotes, math, graphic primitives, the step model, the four targets, and the component host. The test for anything else: a feature is a component if it can be implemented through the published extension points within the performance targets of §14.1; otherwise it belongs in the core, and the missing capability is a candidate for a new extension point.

### 3.2 Extension points

| Extension point | What a component provides | Example |
| --- | --- | --- |
| Elements | Element schemas (fields, kind, slots, counters) and locale strings | `question`, `answer`, `mark` (exam) |
| Properties | Stylesheet properties: name, type, initial value, inheritance, and whether they affect layout or only paint | `column-gap` (multicol) |
| Default stylesheet | One stylesheet that gives its elements their default look, with `@variant` and `@target` blocks (§5.1) | Answers hidden in `exam`, shown in `markscheme` (exam) |
| Container triggers | Properties whose value opens a layout container on an element or on a page body | `columns: 2` opens a column set (multicol) |
| Templates | Default render templates built from the closed primitive set (§5.3) | Mark-scheme table (exam) |
| Layout containers | Layout of a child flow into regions, with breaking across pages (§3.3) | Column sets (multicol) |
| Graphic generators | Graphic primitives computed from fields and data, with text measurement on request | Plots; circuit diagrams |
| States | Named element states usable as pseudo-classes; such rules may set paint properties only | `countdown:warning` (timer) |
| Page furniture | Functions for header and footer `content` | *Turn over* (exam) |
| Aggregates | Query functions over a view of the component's element instances | Total marks (exam) |
| Target mappings | Per-target output for its elements, with a declared fallback | Column sets as `w:cols` in DOCX |
| Runtime behaviour | State, a signature, event handling (ticks, pointer input, keys, input changes, core-delivered triggers, presenter controls) and views for the live renderer, plus a static fallback (§10.5). Input controls are runtime behaviours whose view publishes a value | Countdown timer; slider |
| Asset importers | Readers for data or image formats | A data-logger CSV dialect |
| Editor affordances | Declarative inspector forms, drag handles, snapping grids, insert-menu entries | A marks spinner on questions |
| Lints | Checks over a view of its own element instances, returning lint diagnostics | "Question has no marks" |

- **Declarations can grow.** The declaration types of the interface (a component's declarations, element schemas, field, property, template, counter and locale-string declarations, the manifest) are non-exhaustive: a component makes them with constructors and sets their public fields, so a field added in a later compiler version breaks no component. A field added this way has a default that keeps the old behaviour; a change that cannot have one raises the interface version (§3.5).
- **Interface types grow too.** The layout types a component builds or reads, `Fragment`, `FragmentItem`, `ObjectBox` and `ImageBox`, are non-exhaustive in the same way: a component makes the structs with constructors, and a `match` on `FragmentItem` has an arm for kinds of item added later, so a field added to the structs or a kind of item added to `FragmentItem` breaks no component. The fields of the `Shape` item are not covered yet. The interface publishes no type that the core does not use: the regions of §3.3 come from what the page builder uses, and the baseline grid of §7.3 joins them when it exists (D-587-1 = A). The types of layout containers (`ContainerDecl`, `ChildFlow`, `Regions`, `ContainerState`, `FlowPosition`, `FlowPiece`, `IntrinsicSizes`) are non-exhaustive structs with constructors, and `ContainerResult` is non-exhaustive.
- **Default stylesheet.** A component may declare one stylesheet as source text, parsed and checked when the component is loaded, like its templates. Its rules and tokens have the origin `component-default` (§5.1). Inside it, an unqualified element or property name resolves to the component's own namespace first and then to the built-in elements and properties, never through the lockfile's bindings (§3.6), so a project cannot change what a component's sheet means; another component's names must be qualified. `@variant` and `@target` blocks in it apply only to their variants and targets and keep the `component-default` origin. It may not `@import`. The default stylesheets of the components in use apply in the order the components are registered.
- **Instance view.** Aggregates and lints read the component's own element instances through a view made by the core: plain data, a tree of the instances of the component's elements in document order, each with its qualified name, its location (§1.5), its label, its fields other than content as values, and, for each slot and content field, the instances of the component's elements inside it. Content of other elements is left out, except that an instance records whether each of its content fields is empty. The view is built once per build, and a component's call over it is a query keyed by the view, so a lint re-runs only when the component's instances change. A lint's view is made from what the build shows: the variant's tree after Select (§6.2, §6.3), so a lint sees no instance that the variant hides, and no content that it replaces or condenses away; a build that cannot be styled lints its document tree.
- **Aggregates.** A component declares each aggregate by name, with the fields of its elements that it reads, and computes its value, a plain value such as a number, from the instance view. The view an aggregate receives holds only the fields it reads, and the fields a component's lints read can be declared the same way (all fields when they are not); an aggregate or lint that reads a field no element of the component has, other than the universal fields every element has, is an error when the component is registered. The view is made from what the build shows: the numbering group's common tree when the variant is in a group (§6.1), so an aggregate gives every variant of the group the same value, and the variant's own tree otherwise. Each aggregate is also a bodiless inline element of its component, which content calls to show the value: `#exam.total-marks()`, or `#total-marks()` where the component's names are bound like any of its elements (§3.6). A number is shown as `#total` shows it (§4.5), a string as it is; any other value is *??* with a warning. An aggregate's element is not one of the instances aggregates and lints read. Decision recorded: D-72-1 = A.
- **Lint diagnostics.** A lint returns diagnostics as plain data: a code in the component's namespace (`exam.marks-sum`), a severity (warning or error), a message, the location of the instance it concerns and optionally a field of it, related locations with messages, and hints. The core turns locations into spans and shows lint diagnostics like its own (§12).
- **Content in fields.** A field may hold content directly (`content`) or as a slot. Arrays and dictionaries of content (`array(content)`, `dict(content)`) are rejected when a component is registered: elements that hold several pieces of content, such as table rows or answer options, hold them as child elements of their body. The restriction can be lifted later without breaking any component or document.

### 3.3 Layout containers

Layout containers are the most demanding extension point and are specified in detail, because multi-column layout must work as a component:

```rust
trait LayoutContainer: Send + Sync {
    /// Minimum and maximum content widths, for use inside `auto` table tracks.
    fn measure(&self, flow: &ChildFlow, cx: &mut dyn LayoutCx) -> IntrinsicSizes;

    fn layout(&self, flow: &ChildFlow, regions: &Regions,
              resume: Option<&ContainerState>, cx: &mut dyn LayoutCx) -> ContainerResult;
}

struct ContainerDecl { name: Name, trigger: Name }  // the property that opens it

struct ChildFlow {
    location: Location,       // the element instance the container lays out (§2.3)
    trigger: Value,           // the computed value that opened it
    id: u64,                  // which flow, for the core
}

struct Regions {
    size: Size,               // the first region: its width, and the height left in it
    full: Abs,                // the height of a fresh region after it
    exclusions: EcoVec<Rect>, // none until floats and wrap (§7.5, §7.7)
    baseline_grid: Option<Abs>,
    must_progress: bool,
}

enum ContainerResult {
    Done(Fragment),
    Break { fragment: Fragment, resume: ContainerState },  // continue in the next region
    NoFit,                                                 // move the whole container on
}

struct ContainerState { positions: EcoVec<FlowPosition>, data: EcoVec<i64> }

trait LayoutCx {
    /// Lays the child flow out from `from` into a region of `size`.
    fn flow_into(&mut self, flow: &ChildFlow, from: Option<&FlowPosition>,
                 size: Size, force: bool) -> FlowPiece;  // fragment, next, empty
    fn measure(&mut self, flow: &ChildFlow) -> IntrinsicSizes;
    fn value(&self, flow: &ChildFlow, property: &str) -> Option<Value>;
}

struct Fragment {
    /* positioned boxes */
    first_baseline: Abs,      // so that surrounding text can snap to the baseline grid
    last_baseline: Abs,
    keep_with_next: bool,     // keep and break constraints across the container boundary
    break_penalty_after: i32,
}
```

- **Opening.** A component declares each container with its name and the property of its own that opens it (`ContainerDecl`), and gives the container through `Component::layout_container`. The registry checks that the names are unique and that the trigger is one of the component's properties and not inherited, as every block inside the element would open the container again. A container opens on an element with content whose computed value of the trigger is neither the property's initial value nor `none`; where several would, the first the components declare opens. The element's own box (its spaces, padding, borders and background) stays in the flow around it; its content becomes the container's child flow, built as the flow of a table cell is, its outermost box the element's content box. The child flow is one leaf of the flow around it.
- The core page builder owns pages, floats, margin notes and footnotes. It lays a container out when it reaches the container's leaf, with the regions available to it: the element's content box at the page's width, the height left on the page below what comes before the leaf and above what closes after it, and the height of a fresh page's body. The container lays its child flow out by calling back into the core through `LayoutCx`: `flow_into` breaks the child flow into a region of a given size as the page builder breaks a page (its lines, keeps, widows and orphans), from a position the core gave before, and returns the part as a fragment as wide as the region and as tall as its content, with where the flow continues. With `force`, the region takes at least the flow's first line or block. A container arranges what the core breaks: a column set calls `flow_into` once per column. `value` reads the element's computed properties, the container's component's by unqualified name.
- **Footnotes.** A footnote anchored in a child flow is set at the foot of the region `flow_into` fills, below a separator, as at a page's foot, so the notes of a column stand at the column's foot. What of them does not fit in that region is left out with a `page-overflow` warning: notes continued from a container's region are not implemented. Per-column notes are a core service of `flow_into`; notes from a container at the page's foot, negotiated with the container, come before multicol ships. Decision recorded: D-84-1 = B.
- **Locations.** The `ChildFlow` a container receives carries the location (§2.3) of the element instance it lays out, and the container names it on every box it returns for that instance, with `Fragment::with_location`. A box names one instance or none (`Location::DETACHED`): there is no box of a source without an instance, so the box of the next instance of a loop-made container at the top of a page is never taken for the last one continuing, in the PDF structure tree (§11.1) or by the leak check (§6.4). The core lays out the child flow, so the boxes of its elements name their own instances.
- To split across pages, a container returns `Break` with the fragment for this page and a `ContainerState`. The state implements `Eq` with a stable hash and holds positions and small data only, never fragments; it becomes part of the layout part of the flow state (§2.3), where the page that continues the container starts, and keys the page cache with the rest of it. A `FlowPosition` is the core's encoding of a place in the child flow, opaque to the container, which keeps it in its state and passes it back. A page ends after a container that breaks. A container inside a table cell or a note, whose flows are read whole, is given one region as tall as its content set as one column; if it breaks there, the core sets it as one column.
- `NoFit` asks the page builder to move the container to the next region, as for an unbreakable block. On a fresh, empty region, `Regions` carries `must_progress: true`, and the container must return `Done` or `Break` having placed at least one line or block, with overflow if necessary. If it returns `NoFit` anyway, or breaks there without moving on, that is a conformance failure: the core lays the rest of the child flow out itself, as one column, from the earliest position the container's state holds (its start when none), with a `page-overflow` warning at the element, so layout always terminates. What does not fit in the regions of a container, and the warnings of containers nested in it, are reported as on a page.
- Floats anchored inside a container are passed back to the core with their anchor positions; a container may offer extra float areas, such as the tops of individual columns. Floats come with §7.5.
- A page master can open a container for its whole body (a container trigger on `page`), so a document set entirely in columns uses the same mechanism. Not implemented yet.
- `measure` defaults to the core's measure of the child flow; until containers are sized inside `auto` table tracks (§7.4), the core gives the width of the content box as both widths. Measurement requests are memoised by the core.
- The types are published by `folio-component` from what the page builder uses (D-587-1 = A), non-exhaustive with constructors as in §3.2: a region has a size, the height of a fresh region, exclusions and a baseline grid, which stay empty until floats (§7.5) and the baseline grid (§7.3) exist, and `must_progress`.
- The prototype of a column set, the component of the test `crates/folio/tests/containers.rs`, depends only on `folio-component`: it fills its columns in turn, breaks where the last is full, and balances a set that ends in its region. Incremental layout of a document with it gives what a fresh build gives.

### 3.4 Tiers

| Tier | Written in | Runs in | Extension points | Typical use |
| --- | --- | --- | --- | --- |
| Package | Folio language and stylesheets | The evaluator sandbox | Elements, properties with stylesheet defaults, templates, locale strings, lints | House styles, question types, school templates |
| WebAssembly (after 1.0) | Any language compiled against the published WIT interface | A `wasmtime` sandbox with fuel and memory limits | All except layout containers | Third-party computation, such as circuit layout |
| Native | Rust against `folio-component` | The Folio process, compiled into the binary | All | First-party components that need speed or layout containers |

A project's own content files can declare elements in the same language as a package (§4.3); they are hosted as the project's own package component, in the namespace `project`.

The native interface is defined in WebAssembly-compatible terms (plain data in and out, no references into core internals, except the layout-container callback, which is why that extension point stays native) so that the WebAssembly tier can be added without changing it.

### 3.5 Contracts

- **Pure and deterministic.** Outputs depend only on declared inputs: element fields, computed style, data files and measurements. No clock, randomness or I/O beyond declared assets; runtime behaviour is the exception described in §2.4.
- **Memoisable.** Every extension-point call is a query; components declare the properties and fields they read, so restyling and edits invalidate them precisely. An aggregate or lint runs again only when its view changes: when an instance of the component is added, removed or moved, or a field it reads changes. An edit to an instance's own markup gives it a new location, so its view changes too.
- **Encapsulated.** A component cannot see another component's state; components interact only through elements, properties, labels and queries. Cross-element triggers at runtime (a button starting a countdown) are resolved by the core, which delivers a `Triggered` event (§10.5).
- **Paint-only states.** Rules on component states (pseudo-classes) and on runtime states may set paint properties and effects only, so a state change repaints without re-layout. A dynamic element's states and published values are declared in its signature (§10.5); the compiler checks that each state fits its reserved size, and checks live regions by sampling (§10.6).
- **Two version axes.** A component declares the interface version it targets (`folio-component = "1"`), which is stable across the compiler versions that support it; separately, first-party components are versioned with the compiler, which the project pins (§2.2, §2.4).
- **Total.** A component declares the targets it supports. For any other target the fallback chain is a generic mapping (render as a picture, or flatten to text), then a placeholder with a warning. A missing mapping never fails a build.
- **Tested.** A conformance suite in `folio-component` checks determinism, fallbacks, incremental behaviour and replay of runtime event logs; every component ships golden tests.

### 3.6 Declaring components

```toml
[components]
"@school/house" = { path = "../house-style" }    # a package component
circuits = { version = "0.3" }                   # a third-party component
disable = ["plot"]                               # first-party components are on by default
```

- First-party components (§13) are available without declaration and pinned with the compiler version (§2.4); they can be disabled. Other components are declared and pinned in `folio.lock`.
- **Namespaces.** Elements and properties belong to their component's namespace and can always be written qualified (`exam.question`, in content and in selectors). A component's namespace is its name, or the part after the scope for a scoped name (`house` for `@school/house`); two components with the same namespace cannot be registered together. Unqualified names resolve as recorded in the lockfile, so a component that adds an element in a later version cannot change how an existing document resolves; a new clash after an upgrade is a warning, and the lockfile's binding stays until the author chooses. The one exception is a component's own default stylesheet (§3.2), whose unqualified names resolve to the component first and then to the built-in elements and properties, whatever the lockfile binds.

## 4. Document model and source language

A Folio project is plain text: content files (`.fol`) hold structure and text, stylesheets (`.fsty`) hold presentation, and a manifest (`folio.toml`) ties them together with components, variants and targets.

### 4.1 Project layout and manifest

```
mechanics-test-3/
  folio.toml          # manifest
  folio.lock          # pinned fonts, components and packages
  main.fol            # content entry point
  questions/*.fol     # included content
  styles/*.fsty       # stylesheets
  fonts/              # project fonts (§2.5)
  assets/             # images and data files
```

```toml
[project]
entry = "main.fol"
edition = "2027"
compiler = "1.2.0"
lang = "en"
styles = ["styles/exam.fsty"]

[components]
"@school/house" = { path = "../house-style" }

[variants.exam]
targets = ["pdf", "docx"]

[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]

[formatting]
mode = "local"          # or "strict" (§5.5)

[leaks]
allow = ["Show that the speed of the ball is 19.6 m/s"]   # text the leak check may find (§6.4)
```

| Key | Meaning | When omitted |
| --- | --- | --- |
| `project.entry` | The content file that compilation starts from | Required |
| `project.edition` | The language edition (§2.4); `"2027"` is the first | Required |
| `project.compiler` | The exact compiler version that fixes output (§2.4) | Required |
| `project.lang` | The document language as a BCP 47 tag; it chooses locale strings (§4.5) | `"en"` |
| `project.styles` | Project stylesheets, applied in order to every variant | None |
| `project.today` | The date that scripts see as `today`, a TOML date such as `2026-11-24` (§4.4) | From the command line |
| `project.versions` | The versions of a shuffled paper, such as `["A", "B"]`: every variant is built once for each (§6.4) | No versions: each variant is built once |
| `[components]` | Components by path or version, and `disable` (§3.6) | First-party components only |
| `[variants.<name>]` | `targets` (one or more of `pdf`, `docx`, `pptx`, `live`) and overlay `styles` (§6.1) | No variants: the document is built once, for PDF |
| `[numbering-groups.<name>]` | `variants` and `shared-counters` (§6.1) | No groups |
| `[formatting]` | `mode`, `strict-paths`, `overrides-sheet`, `allow-overrides-sheet` (default `true`) and `allow-local-packages` (default `false`) (§5.5) | `mode = "local"` |
| `[leaks]` | `allow`: phrases that the leak check's text search may find in any output without reporting a leak (§6.4) | No phrases |
| `[output]` | `path` of each output file, with the placeholders `{stem}` (the entry file's name), `{variant}`, `{version}` and `{ext}` (§6.4) | `"out/{stem}-{variant}-{version}.{ext}"`, which gives `out/main.pdf` without variants or versions |

- Paths are relative to the directory that holds `folio.toml` and use `/` as separator. The entry file, stylesheets, the overrides sheet, `strict-paths` and the output path stay inside the project; only a component path may leave it.
- Unknown keys are errors. Every error points at the key or value at fault, and all errors in the file are reported together.
- `project.versions` lists names (§1.5's identifiers, such as `A` or `B`), at least one, none twice, and no two that differ only in case.
- `strict-paths` is an error unless `mode = "strict"`. An output path that would give two outputs the same file is an error. So is one that would give an output the path of a file the project is made of: `folio.toml`, `folio.lock`, the entry file, any `.fol` or `.fsty` file, a hidden file or a file in a hidden directory (a segment that starts with `.`, such as `.git/HEAD`), a file in the font directory `fonts/`, or a file in the directory of a component declared by a path inside the project. Every output the builds would write is checked, with each variant, version and target put in and the path normalised, and names are compared without regard to ASCII case, since a file system that ignores case would replace the file all the same.

Folio writes `folio.lock`; it is not edited by hand. It writes the whole file from what it read, in one form: the format, then the fonts sorted by family and PostScript name, the components and packages sorted by name, and the bindings sorted by name, through a temporary file renamed into place. Comments and the order of a file written otherwise are not kept (decision recorded: D-396-2 = A):

```toml
version = 1             # the lockfile format

[[font]]
family = "Source Serif 4"
postscript-name = "SourceSerif4-Regular"
hash = "sha256:7ed03dbffad50d535f26744437f8675ae06a442c9314e87bbbe56f0f3cb74be4"

[[component]]
name = "circuits"
version = "0.3.2"
hash = "sha256:e5895263db42699c3f2fcc16368c140c48e05d2b7617880e0c78e5c994081e68"

[bindings.elements]
question = "exam"
circuit = "circuits"
```

`[[font]]` locks a font face by the SHA-256 hash of its file. `[[component]]` and `[[package]]` record the exact version and content hash of each declared component and of each imported package. `[bindings.elements]` and `[bindings.properties]` record the component that each unqualified name resolves to (§3.6); a binding names a first-party component or a locked one.

### 4.2 Content markup

The markup is lightweight, so plain prose reads as prose:

```
#doc(title: "Mechanics: Test 3", subject: "WPH11")

= Kinematics <sec:kin>

A ball is thrown vertically upwards with speed $u = qty(12, "m s^-1")$.
Air resistance is negligible.#sidenote[Take $g = qty(9.81, "m s^-2")$.]

#figure(placement: wrap, side: outer, width: 1/3)[
  #image("assets/ball.svg")
][Path of the ball.] <fig:ball>

#question(marks: 3)[
  Calculate the maximum height reached. See @fig:ball.
  #answer(lines: 4)[
    $h = u^2 / (2g) = qty(7.3, "m")$ #mark("M1") #mark("A1")
  ]
]
```

| Construct | Syntax | Produces |
| --- | --- | --- |
| Paragraph | Text separated by blank lines | `paragraph` |
| Heading | `=`, `==`, `===` | `heading(level: n)`; headings open nested `section` elements |
| Emphasis, strong | `_text_`, `*text*` | `emph`, `strong` (semantic, not italic and bold) |
| Lists | `-` bullet, `+` numbered, `/ term:` description | `list`, `enum`, `terms` |
| Math | `$...$` inline; `$ ... $` with inner spaces for display | `math` (§8) |
| Element call | `#name(field: value)[body]` | Any built-in or component element |
| Table row | `\| a \| b \|` at the start of a line, in a grid's body | `cell` elements (§7.4) |
| Label, reference | `<id>` after a node or body; `@id` | A resolved reference (§4.5) |
| Raw text, code | Backticks and fenced blocks | `raw(lang: ...)` |
| Comment | `//`, `/* */` | Nothing |

- **Fields.** Element calls accept the semantic fields declared in the element's schema plus the universal fields: `class` (style hooks such as `class: "hard"`), `id` (the same as a label), `steps` and `handout` (§10.1, §10.4), `override`, and the layout hints listed in §5.4. No element has fields such as `font`, `size` or `color`, except `styled`, the styled span or block of §5.4, whose fields are style properties.
- **Keywords and scopes.** The layout hints and `handout` take a bare keyword as a stylesheet writes it (`placement: wrap`, `handout: keep`); an identifier that names a variable is that variable's value instead. Only `override` and the layout hints can be limited to a variant or target (`override@markscheme`), and the scope must name a declared variant or a target; content that differs by variant is written with `#if variant == ...`.
- **Structure.** Evaluation gives a flat sequence of content; the document model gives it structure. The document is a `doc` element, whose fields come from one `#doc(...)` at the top level and whose body is the rest of the document. In a body that holds blocks, inline content between blocks becomes a `paragraph` (a float written in a paragraph's text stays in it as its anchor, §7.5), consecutive list items become one `list`, `enum` or `terms`, and each heading opens a `section` that holds it and the blocks after it, up to the next heading of the same or a higher level. Sections never cross the boundary of the element that holds them.
- **Labels** consist of letters, digits, `-`, `_` and `:`, start with a letter, digit or `_`, and do not end with `:` or `-`; they cannot contain `.`, which separates a label from a published value (`<timer:task>.remaining`, §10.6). A reference in running text therefore never ends with `:` or `-`, so in "see @fig:ball: it shows" the final colon is punctuation. A label after an element labels it. A label at the end of a heading's line labels the heading, whatever inline content stands before it on the line (`= See *this* <a>` labels the heading), since a heading's line ends at its label. Content after the label on the same line is not the heading's, and is an error that says to move the label to the end of the line (`= Forces <f> and motion`). Decisions recorded: D-348-2 = A, D-521-1 = A. A label at the end of the first line of a list, enum or term item labels the item, whatever inline content stands before it on the line (`+ See *this* <a>` labels the item) and whatever follows (sub-items, more paragraphs): `+ A ball is thrown upwards. <q1>` then `  + Find its height. <q1a>`. A block before it, a display or a figure, keeps it, as in a grid's cell (§7.4). Further down the item, a label after an element labels that element; one on a line of its own after a sub-item or text, or ending a line of text, labels nothing and is an error that says to write it at the end of the item's first line. Decision recorded: D-348-1 = A.
- **List items.** A list, enum or term item holds the lines below its marker that are indented further than the marker's column, the number of characters before the marker on its line; a blank line does not end it, a line indented no further does. After the `[` of a content block, on the same line, the `[` stands for a line start at the indentation of its line: a marker's column is that indentation (its leading spaces and tabs) plus the characters from the `[` to the marker. So `#let q() = [+ Question` puts `+` at column 0, and `  + Part <p>` on the next line is a sub-item that its label labels, as at the start of a line; nothing else before the `[` changes what an item holds. Text before a marker on its own line, such as a comment, counts in its column.
- **Sigils.** `$` starts math, `#` starts an element call and `@` a reference. Stylesheet tokens are therefore written `tok.accent` in content (`$accent` in stylesheets), and colours `rgb("1f5fa8")`. The declarations of a scoped rule are the exception: they are written as in a stylesheet, `$accent` and `#1f5fa8` (§5.4).
- **Per-instance data** that is not formatting is content in every mode: the number of grid columns, the number of answer lines, a drawing's scale.
- **Relation to Typst.** The markup follows Typst's wherever Folio has no reason to differ, so authors who know Typst meet few surprises, and `folio-syntax` started as a fork of Typst's parser (§2.2). Folio's own constructs are element declarations (§4.3), scoped rules (§5.4), quantities and LaTeX math mode (§8.1), and the label grammar above. Typst's `set`, `show` and `context` are not part of the language, because styling lives in stylesheets. Source compatibility remains a non-goal (§1.3).

### 4.3 Elements

Every element, built in or added by a component, has a declared schema. A package component (§3.4), or a project in its own content files, can declare one in Folio's own language:

```
#element example(
  title: content = none,
  numbered: bool = true,
  difficulty: choice("core", "extension") = "core",
) {
  kind: block                         // block | inline | float | note | slide
  body: slots(statement: blocks, solution: blocks)
  counter: within heading(level: 1)   // or auto, or scoped(question, part), §4.5
  ref-key: "example"                  // word looked up in locale strings
  words: (en: "Example", pl: "przykł.")
}
```

- **Declarations** are fixed per project. A declaration sits at the top level of a content file, not inside code, a block or a function, and its types and defaults are literals, so the compiler collects the declarations of every content file the entry file imports or includes, directly or through others, before any script runs. The declared elements are hosted like a package component's, in the namespace `project` (`project.example`), so stylesheets, counters, references, lints and templates treat them as they treat a component's. In content, a declared element is a variable bound by its declaration: usable after it in its own file, and elsewhere where it is imported (`#import "lib/blocks.fol": example`). Stylesheets see every declared element, imported or not. Declaring a name twice in a project, or the name of a built-in element, is an error. Decision recorded: D-58-1 = A.
- **Entries.** `kind` defaults to `block`. `body` is `none`, `inline`, `blocks` or `slots(..)`; without it an inline or note element takes inline content and any other element blocks. `counter` is `auto` for a counter that only steps, `within` an element with optional field values, `scoped(..)`, or `within` and `scoped` together; an unqualified name in it is a built-in element or one the project declares. `words` gives the words of the reference key by language, English at least; a reference key the core already has words for (`figure`, `section`, `equation`) may leave it out, and a language without a word falls back to the core's word, then to the English one (§4.5). Elements that share a reference key share its words.

- **Fields** are typed (`content`, `str`, `int`, `number`, `bool`, `choice(...)`, `ref`, arrays and dictionaries) with defaults. Wrong types and unknown fields are compile errors with a source span. Length and colour fields are allowed only when marked `layout-data` (§5.5), which a declaration writes around the type: `scale: layout-data(length) = 1cm`. A `content` field holds inline content, and a `ref` field a label (`see: <fig:ball>`).
- **Positional fields.** A schema can list fields that a call gives by position, in order; `body` in the list places the body, which otherwise comes after them. A call's trailing content blocks are positional arguments, so `#image("assets/ball.svg")` gives `path`, and `#figure[...][Path of the ball.]` gives `body` and then `caption`.
- **Field order.** An instance stores its fields in an order its schema fixes, not the order a call gives them in: the positional fields, with the body where they place it; the other fields, in declaration order; the body, if the positional fields do not place it, with its slots in declaration order; then the universal fields (§4.2), each followed by its versions limited to a variant or target, by scope. `#figure(caption: [C])[B]` and `#figure([B], caption: [C])` are the same instance, and its body and parts reach styling (`:first`, `+`), layout and the outputs in that order.
- **Built-in inline elements** are semantic: `strong` and `emph` say what text is, not that it is bold or italic. The base stylesheet (§5.1) gives them that look, and a project can restyle them.
- **Kind** tells layout and the target writers how the element behaves: in the flow, in a line, placeable (§7.5), anchored to a line and placeable in a margin (§7.6), or a slide (§10).
- **Content model** constrains the body: none, inline content, blocks, or named slots. Named slots are filled with sub-blocks (`#statement[...]`, `#solution[...]`) and can be styled separately (`example > solution`). The slot names are defined only inside the element's arguments, where they hide variables of the same name; each slot is filled at most once, and an instance stores each slot's content as a field of that name.
- **Counter** and **ref-key** make the element numberable and referenceable: `@ex:slope` renders as *Example 2.3*, with *Example* taken from the locale strings for the language of the text the reference stands in. The counter is named after the element (`example`, `exam.question`) and steps once per instance; `within heading(level: 1)` restarts it at each such heading and puts that heading's number before its own (*2.3*), and `scoped(question, part)` opens a new level of it inside each instance of the elements named, which is how parts nest (§4.5). The built-in counters are `heading` (by level), `figure`, `sidenote`, `equation` (display equations, §4.5) and the items of each `enum`.

```
#import "lib/blocks.fol": example

#example(title: [Projectile on a slope], difficulty: "extension")[
  #statement[A particle is projected ...]
  #solution[Resolve along the slope ...]
] <ex:slope>
```

### 4.4 Scripting and data

- Expressions, `#let` bindings, functions, `#if`, `#for`, and modules through `#import`.
- Import and include paths are string literals, relative to the importing file or, with a leading `/`, to the project root. The files a document reads are therefore known before any script runs, and an import that would form a cycle is an error.
- Data loading from CSV, JSON, TOML, YAML and BibTeX/CSL-JSON, so a question bank or a results table can drive content. `bib("refs.bib")` reads a bibliography file (§4.5) into an array of dictionaries, one per entry, with its `key`, `type` (`book`, `article`, …), `title`, `authors` (an array of names, given name first) and `year`, each `none` where the entry does not give it. Dictionaries keep their keys in insertion order, and a table or object read from a data file keeps the order of its keys in the file. `yaml` reads a file's one document by the YAML 1.2 core schema: plain scalars are `none`, booleans, integers or floats by their text, quoted ones are strings, a key that is not a string becomes the text it is written as, and an alias is the value of its anchor. Every reader holds numbers as a script does: a float that is not a number or not finite (TOML's `nan` and `inf`, YAML's `.nan` and `.inf`, a number such as `1e400` in the file, and a string `float()` reads) is an error at its place in the file, "`nan` is not a number Folio can hold", and so is a key that an object, table or mapping gives twice, "the key `a` is given twice" in JSON and YAML, and the TOML parser's own message (D-595-1). A UTF-8 byte order mark at the start of a data file, as Excel's "CSV UTF-8" writes, is not part of its text or data. An error in a data file names the line and column it is at, and points at that place in the file (lines and columns in the text, bytes in the file).
- A deterministic sandbox: file reads are limited to the project root and declared assets; there is no network access and no clock (a `today` value comes from the manifest or the command line).
- Resource limits on steps, memory, distinct calls, recursion and the nesting of values; exceeding one is an error that points at the call. The nesting limit is fixed, not set by the host: the stages after evaluation walk content recursively, and the limit keeps them within a thread's stack. For the same reason the parser bounds how deeply source nests and how tall a chain of operators makes the syntax tree, in code and in math alike: a chain such as `1 + 1 + …` or `x/x/…` of more than about 2,000 operators is an error, "operator chain is too long", and a longer sum is written with a loop or `.sum()` (D-380-2).
- The memory limit counts what evaluation allocates before it allocates it, at fixed sizes per item that are at least what each takes, so that the limit bounds the process's memory on every platform alike. It counts what library functions copy or build, and the representation of a value shown or written as a string, which can be far longer than the value when it holds one part many times. A call of a closure counts its steps and memory once: a call made again with the same arguments reuses the first's result and costs nothing more, however deep in other calls either is, and the counts do not depend on what the memo tables hold. The distinct calls an evaluation makes, which the memo tables keep, count 1 KiB each against the memory limit, once, and have their own limit, one per 2 KiB of the memory limit (262,144 by default), so that a script that makes many calls stops at it with its own error, "evaluation made more than … different calls" (D-595-1). A sum `a + b` of strings, arrays, dictionaries or content makes a new value and counts both operands, since `a` may be shared and is then copied. `x += y` and `x = x + y`, where `x` is a variable written as a bare name, extend the variable's value in place and count only `y`, so a loop that builds a value grows linearly; `x` is read before `y`, and if evaluating `y` changes `x` the sum is of the value read. A representation is at most 16 MiB long; a longer one is an error, "the representation of this value is longer than 16 MiB", so that a value that holds one part many times fails soon rather than after writing a third of the memory limit (#625). A formula holds at most 100,000 nodes, counting a formula placed in it as often as it is placed; like the nesting limit, this is fixed, because text collection and layout walk every node.
- A script's computed floats are always finite. Arithmetic or a function whose float result is not a number is an error, "the result is not a number", and one too large to be finite is "the result is too large", as an integer that overflows is; a float literal keeps its value, so that `num`, `qty` and formulas can write it as it is spelled, and a literal with a unit too large to be finite (`1e400pt`) is "the number is too large". A string's `len()` counts its characters (Unicode scalar values), as `at`, `slice`, `position`, `first` and `last` do, so `"żółć".len()` is 4 (D-595-1).
- A value a script shows in markup (`#x`, `#(..)`, a cell of a grid's `rows`, §7.4) is content as it is, a string as its text and `none` as nothing. An integer or a float is written as `num` without options would write it (§8.1), with the language's decimal marker (or `decimal-marker`'s), a true minus sign and its digits grouped; an integer in full, a float in the shorter of its plain and power-of-ten forms (D-324-2), a power of ten as `× 10` with the exponent in superscript digits. A float is first rounded to 15 significant figures, as many as every float holds, so that the error of binary arithmetic does not show. In Polish `#((0.25 + 0.5) / 2)` is `0,375`, `#(-3)` is `−3`, `#(0.1 + 0.2)` is `0,3` and `#(1e21)` is `1 × 10²¹`; in English the same with a point. A float that is not finite (a literal such as `1e400`), and any other value, is shown as its code representation, and `repr()` gives that representation of a number too (`repr(0.1 + 0.2)` is `0.30000000000000004`) (D-575-1). The number is text, not a formula: evaluation makes it a `script-number` element, which scripts cannot call, whose `value` is the number and whose body is the number with a decimal point; the text stage writes it in the language of its text, in the font, weight and style of the text around it, so a line breaks around it as around the digits (no break before a `%` after it) and a quotation mark after it closes. Stages that read content as plain text keep it: a reference's supplement and an outline entry in their language's format, the document's metadata with a point. `math` selectors, queries and PDF `Formula` tags do not reach it; selectors and queries see it as the element it is, so it counts among an element's siblings and children (D-575-2).
- A date (`today`, or a TOML date that `toml()` reads) has the fields `year`, `month` and `day`. Shown in markup, it is written in its long form in the document's language (`project.lang`): *24 November 2026* in English and *24 listopada 2026* in Polish, with the month in the genitive and a no-break space after the day, which keeps it with its month; other languages are written as English. `date.display()` gives the same text as a string, and `date.display(form)` takes a named form or a pattern: `"long"`, `"numeric"` (*24/11/2026* in English, *24.11.2026* in Polish), `"iso"` (*2026-11-24*), or a pattern of text with fields in brackets, `[day]` (5), `[dd]` (05), `[month]` (the month's name as it stands in a date: *marca*), `[month-alone]` (as it stands on its own: *marzec*), `[m]` (3), `[mm]` (03) and `[year]`, with `[[` for a bracket: `#today.display("[month-alone] [year]")` is *listopad 2026* in Polish. Another name, a field Folio does not know and a bracket left open are errors that list the forms or fields. A date follows the document's language, not the language of the text around it: evaluation writes it, before styling sets the `lang` of text, so a passage that a stylesheet or `#styled` sets in another language still shows a date in the document's (D-594-1).
- One expression language serves scripts, stylesheet values and render templates (§5.1, §5.3), with one grammar in `folio-syntax` and one evaluator in `folio-eval`.

### 4.5 Counters, references, queries and citations

- Counters are declared on elements (§4.3) or in stylesheets and resolved per variant, on the content the variant shows. Counters shared by a numbering group are resolved as described in §6.1.
- **Counting.** Every instance of an element with a counter steps it, whether or not it shows a number. A heading of level *n* steps the *n*th value of `heading` and clears those below, so its values are *2.1* under the second level-1 heading; a level that was skipped counts as 0. The items of an `enum` count from 1 within it, or from the `number` an item gives. A display equation steps `equation` once, or once for each of its lines that has a label (§8.1), so a derivation numbers only the lines it refers to. `counter-reset: figure, equation` restarts the named counters at each element it applies to; a name that is no counter is a warning.
- **Scopes.** A counter can be scoped to elements: `counter: scoped(question, part)`. Entering an instance of a scope element opens a new level of the counter, counted from 1 among the instances inside it; leaving the instance closes the level, and the value the counter had before it is restored. In a component's declaration, an unqualified element name in `within` or `scoped` is one of the component's own elements, or else a built-in one. A scope element may be the element itself, so parts nest: in `#question[#part[…#part[…]#part[…]] #part[…]]` the parts count *(a)*, *(i)*, *(ii)*, *(b)*, and the parts of the next question start again at *(a)*. An instance's values are its own level's value alone, as an `enum` item's are (the items of an `enum` are counted as if scoped to `enum`), and levels are styled by selector (`part part { numbering: "(i)"; }`). `within` and `scoped` combine: `within` restarts in document order and puts the element's values first, and a restart inside a scope outlasts it; `scoped` opens and closes levels. `counter-reset` restarts the level the counter is at where it applies. Decision recorded: D-338-1 = A.
- **Counter names.** `counter-reset` and `shared-counters` (§6.1) name a component's counter qualified (`"exam.question"`) or unqualified (`question`); an unqualified name resolves as element names do, through the bindings of `folio.lock` (§3.6). A name that resolves to no counter, or to several, is a warning that names the candidates.
- **Numbers.** `numbering` formats a counter's values with a pattern (§5.1): the counting symbols `1`, `a`, `A`, `i`, `I` and `*`, and the text around them; a letter next to another letter is text, so `"Task 1."` gives *Task 3.*. Each value takes the next symbol and the last symbol repeats, separated by the text before it where the pattern has two symbols or more, and by `.` otherwise: `"1."` gives *2.1.*, `"(1)"` gives *(2.1)*, `"1.a)"` gives *2.c)*, `"(a)"` gives *(b)*. A pattern without a counting symbol is shown as written. `numbering: none`, the initial value, shows no number; an element with no counter ignores `numbering`, with a warning. An item without a pattern of its own takes its `enum`'s.
- **Markers.** An element's `marker` is set at the start of its first paragraph, followed by a no-break space: by default its number (*2.1 Forces*), or for a figure its reference word and number before its caption (*Figure 3: Path of the ball.*). `marker: none` hides it and a string replaces it (`list-item { marker: "•"; }`). An element whose content starts with a display rather than a paragraph, such as a list item that holds only an equation, sets its marker beside the display: where a text item's marker starts, level with the display's first line, with the formula kept clear of it. A marker with neither a paragraph nor a display to start, such as that of an item holding only an empty box, is not set, with a warning at the element. Decision recorded: D-326-1 = A. `marker-position: inside` sets it in the first line; `hanging 8mm` hangs it before the text and is not laid out yet. The base stylesheet numbers no headings, figures or equations; it marks list items with bullets and numbers `enum` items, both by depth (§5.1).
- **Footnotes** count with `footnote` and are numbered by default (`footnote { numbering: "1"; }`), through the document, the one exception to the rule above: a footnote without a number has nothing to tie it to its anchor. `page { counter-reset: footnote; }` restarts them on every page (§7.8). Per-page numbering wins over a numbering group that shares `footnote` (§6.1): each variant numbers its footnotes by its own pages, which differ between variants, with a warning at the `counter-reset` that names the shared counter. Decision recorded: D-46-1 = D, D-46-2 = A.
- `@id` renders according to the referenced element's `ref-format`: by default its reference word and its number, formatted by the pattern the element was numbered with (an item's own, or its `enum`'s), without the pattern's text before the first symbol and after the last (*Question 3*, *Figure 2.1*, *Section 2.1* for `"1."`); `ref-format: number` shows the number alone. `#ref(<fig:ball>, form: "page")` shows the page its target starts on instead (*page 4*, *s. 4* in Polish), so *Figure 3 on page 4* is `@fig:ball on #ref(<fig:ball>, form: "page")`; until a target has been laid out on a page it shows *??* (decision D-45-1 = A). A supplement replaces the word: `@fig:ball[Fig.]` renders *Fig. 1*, and `@fig:ball[]` the number alone. A supplement shows its text as an outline entry's title does: a reference or citation in it shows its own text (`#ref(<h>, [see @fig:ball, §])` renders *see Figure 1, § 2*; a page-number reference its page, once laid out), a formula its reading, an image its `alt` text or nothing with a warning, and the spaces around what it leaves out make one. A footnote (§7.8), another note such as a sidenote, or a float in a supplement is left out with a warning: it shows nothing, sets no marker or note and takes no number. Decision recorded: D-350-1 = A, D-495-1 = A. The word and the number are joined by a no-break space. A reference to an element without `numbering`, or whose pattern has no counting symbol, shows the values as `"1.1"` would. A reference to a label that no element the variant shows has, or to an element without a counter, is a warning and renders as *??*. A reference to an element hidden in the current variant is an error in strict mode and a warning otherwise. A reference to an element whose content, or a part of it, the variant replaces, shown as `hidden`, `answer-space` or a placeholder (§6.3), shows its text as usual (*see Answer 2*) but links nowhere, as the element's label has no named destination in that variant (§6.4). Decision recorded: D-606-1 = B.
- Queries: `#total(question, "marks")` uses the numbering group's common tree, so cover page and mark scheme show the same total; `#outline(heading)` and `#list-of(figure)` use the variant's own tree and never list hidden items. A query names its element bare, as content calls it (`heading`, `exam.question`). `#total` adds up one field of every instance of the element: a missing or `none` field counts as 0, and a value that is no number counts as 0 with a warning at the total. A field that the element does not have, by its schema, makes the total 0 with a warning at the total, which names a close field where there is one. The sum of integers is shown as an integer, and a sum with a fraction in the language's decimal form (*3.5*, *3,5* in Polish). Outside a numbering group, `#total` uses the variant's own tree. Each entry of an outline or figure list is a paragraph of its own. It shows the instance's marker as the document shows it (*2.1*, *Figure 3:*), its title (its caption, or else its text) and, after a comma, the page it starts on, resolved like a page-number reference: *2.1 Forces, 4*. Flush-right page numbers with dot leaders replace the comma once layout has tab stops (M3). An entry links to the instance it lists. Decision recorded: D-65-1 = B. An entry leaves out the single full stop that ends its title, as captions often do (*Figure 2: Path of the ball, 4*); `title-stop: keep` on the list keeps it, and an ellipsis always keeps its stops. Decision recorded: D-65-2. A title shows what the document shows: a reference shows its text, a formula is laid out in the entry as an inline formula, in the list's style, with its reading (*E = m c^2*, as the heading's PDF bookmark gives it) as its alternate description and in the text of the entry's link, code its text, and an image its `alt` text, or nothing with a warning at the image; footnotes and floats are left out, and blocks are set apart by a space. A caption, and a body of inline content such as a heading's, give all of it. A body of several paragraphs or blocks gives its first that shows text or a formula, cut where it is longer than 80 characters: at the last space at or before the 80th character, or at the 80th where none comes before it, without the spaces, commas, semicolons and colons before the cut, and with *…* after it. A formula counts as the characters of its reading, and the cut never falls inside one: where it would and no space comes before, the title stops before the formula, or shows it whole when it starts the title. Decision recorded: D-572-1 = C. An element shown as `hidden` or `answer-space` (§6.3), or whose caption is, keeps its place but has no entry, as it has no bookmark.
- Page-number references are resolved by the bounded fixpoint of §2.3. A page number is the page's position in the build, counted from 1, until page numbering styles come with page furniture (§7.8).
- Generated words (*Question*, *Figure*, *page*, *Turn over*) come from locale files chosen by `lang` of the text they stand in; English and Polish are built in, and other languages fall back to English. The core's words are those of the built-in reference keys: `section` (*Section*, *rozdz.*), `figure` (*Figure*, *rys.*) and `equation` (*Equation*, *wzór*), the word of a page-number reference, `page` (*page*, *s.*), and the mark of a continued footnote, `continued` (*(cont.)*, *(cd.)*; §7.8). The Polish words are abbreviations that do not inflect, so a reference reads right in any case of the sentence around it; the Polish equation's number is set in brackets (*wzór (3)*). A caption's word starts its sentence with a capital letter (*Rys. 1:*). Components supply the words of their own keys, English at least; a word a component lacks in a language falls back to the core's, then to the component's English.
- **Citations.** `#cite(<key>)` cites an entry of a bibliography file; `@key` is always a label reference (§4.2), and a citation key written so is a reference that names nothing. Decision recorded: D-61-2 = B. `#bibliography("refs.bib")` names the files, one path or an array of them, relative to the file it is written in, and prints the list where it stands: a paragraph for each entry the variant cites, in the style's order. Every bibliography of a document prints the same list. A file is BibTeX (`.bib`) or CSL-JSON (`.json`), and a document's files are all of one format; a file of the other format, or one that cannot be read, is an error at the bibliography, and a missing file is an error at the call. Decision recorded: D-61-4 = A.
- Citations are set in document order on the variant's own tree, so a citation the variant hides is not in its bibliography and does not take a number. The style is the inherited property `citation-style` of `doc` (§5.2), the name of a style of the archive bundled with hayagriva: `ieee` (the initial value), `apa`, `chicago-author-date`, `harvard-cite-them-right` and the others it lists. An unknown name is a warning that suggests a close one, and `ieee` is used. Decision recorded: D-61-3. Folio never reads a user's CSL file, so a style is one of the archive's, and no untrusted XML reaches hayagriva's CSL parser; the advisories hayagriva brings with it (an unmaintained macro crate, a YAML reader Folio never calls, two in the CSL XML parser) are ignored in `deny.toml`, each with its reason, until hayagriva drops them (#516). Decision recorded: D-61-1 = A. The terms of a style (*and*, *et al.*, *edited by*) and its quotation marks follow the document's `lang`, through the CSL locales bundled with hayagriva. A citation whose key no entry has is a warning that suggests a close key, and renders as *??*; citations in a document with no bibliography are one warning, and each renders as *??*. A citation in content that a space only measures (§6.3) shows the text of a citation of its key elsewhere, and is not in the bibliography. Citations and entries are plain text: a style's italics and small capitals are not kept yet.

## 5. Styling

Stylesheets attach presentation to elements with CSS-like rules. Values can be computed and render templates can rearrange an element, but rule structure stays declarative, so the editor can rewrite rules and the Office writers can map them to styles (Appendix A explains the choice).

### 5.1 Stylesheets

```
@import "school-base.fsty";

page {
  page-size: A4;
  margin-top: 20mm; margin-bottom: 20mm;
  margin-inner: 18mm; margin-outer: 45mm;          // wide outer margin for notes
  margin-column: outer, width 32mm, gap 6mm;
  baseline-grid: 13pt;
}

heading[level=1] {
  font: "Source Sans 3"; font-size: 16pt; font-weight: 700;
  space-before: 18pt; space-after: 6pt; keep-with-next: true;
  numbering: "1.";
  export-name: "Heading 1";                         // Word style / PPTX title style
}

question {
  numbering: "1.";
  marker-position: hanging 8mm;
  trailer: align-end "[" field(marks) " marks]";
  export-name: "Question";
}

sidenote { placement: margin; font-size: 8.5pt; font-style: italic; }
heading + paragraph { indent: 0; }
```

- **Selectors**: element name, `.class`, `#{fig:ball}` (a labelled element; braces because labels may contain `:`), `[field=value]` and `[field>3]`, descendant (`question answer`), child (`>`), adjacent sibling (`+`), `:first`, `:last`, `:nth(n)`, :nth-col(n) (table cells), `:has(child)` limited to direct children, and the state pseudo-classes `:step(...)` (§10.2) and component states (which may set paint properties only), such as `:expired` (§13.4). General sibling (`~`) and deep `:has` are excluded; rules using `+`, `:first`, `:last`, `:nth`, `:nth-col` or `:has` register sibling dependencies, so an insertion restyles only the siblings of the changed node.
- **Names in selectors**: an element name resolves as in content (§3.6). `page` names the page master. The content of a slot or of a content field other than the body is a *part*, named like an element (`example > solution`, `figure > caption`). Parts are addressed by name only: they are not siblings of the body's elements or of each other. `:first`, `:last`, `:nth(n)` and `+` count the elements of the body, so in `#figure(caption: [..])[p1 p2]` `paragraph:first` is p1, and a part never matches a positional pseudo-class or either side of `+`. `exam.question` (a qualified name) and `example.short` (an element with a class, §5.3) have the same form: `a.b` is the element `b` of component `a` when `a` is the namespace of a component in use, and the element `a` with the class `b` otherwise. Where a namespace is also an element's name, the lint `namespace-element` warns. An unknown element name is a warning, and its rule matches nothing. The vectors of a formula are styled through `math.vector` (§8.1): a `math` element whose formula holds a vector is also matched as itself with the class `vector`, and the style that gives, which inherits from the formula's, is the style of its vectors.
- **Cascade**: origin first (built-in and component defaults < imported theme < project stylesheet < variant overlay < target overlay < overrides stylesheet < local overrides in content), then specificity, then source order. `!important` does not exist. The defaults are, lowest first, the initial values of properties, the core base stylesheet, and the default stylesheets of components (origin `component-default`, §3.2, §13); every stylesheet a project writes or imports wins over all three. An `@variant` or `@target` block raises its rules to the variant or target overlay, except in a component's default stylesheet, where they keep the `component-default` origin, so a project's plain rule still wins over a component's variant rule. `@import` stands at the top level of a stylesheet; inside an `@variant` or `@target` block it is a syntax error and imports nothing, so no stylesheet reaches a build through a block. A stylesheet for one variant is listed in `[variants.<name>] styles` (§4.1). A stylesheet reached more than once (listed and imported, or imported by two sheets) is read once, at the highest origin it is reached at and in the place it is reached at there: a sheet in `project.styles` that another sheet imports is a project stylesheet, read where the list puts it.
- **Base stylesheet**: the core ships one stylesheet, always on, that gives every built-in element a readable look in the spirit of a printed school handout: a bold, larger document title; bold headings sized by level, with more space above than below, kept with what follows; space between paragraphs and no indent; indented lists whose items sit closer together than paragraphs, with terms in bold; list items marked •, – and ◦ and `enum` items numbered *1.*, *(a)* and *(i)* by depth, with a project's sheet free to restyle any level (decision recorded: D-327-2 = B); space around figures, and a figure with a caption kept together, so that a page break does not part its body from its caption (a figure without one, such as an answer space, may break as its rules allow, §6.3); bold `strong`, italic `emph`; code in Source Code Pro, with New Computer Modern for the characters it lacks. Its lengths are in `em`, so they follow the font size a project sets. It does not vary by variant or target, numbers no headings, figures or equations, and sets only properties that the stages implement, so a project without stylesheets builds without diagnostics. Every stylesheet above it in the cascade wins over it whatever the specificity, so a project or a `folio new` template restyles only what it changes, and resets what it does not want (`strong { font-weight: normal; }`).
- **Inheritance**: text properties (font, size, language, colour), paragraph properties (leading, indent, alignment, hyphenation) and graphic properties inherit down the tree; box properties (space, borders, padding, placement) do not. A component declares inheritance per property.
- **Values** are evaluated with the expression language of scripts (§4.4): `$body-size * 1.2`, `rgb("1f5fa8")`. Stylesheets have no variables, so a bare word is a keyword (`outer`, `solid`) and a call of a name that is no function of the standard library is a keyword with arguments (`wipe(from-left)`). A zero needs no unit, and a property that takes a list takes a single item as a list of one. A length in `em` is relative to the element's font size, and for `font-size` to its parent's; it inherits as the absolute length it computes to. A value that does not fit its property's type is an error at the declaration, and the declaration is ignored. So is a value that holds a number that is not finite (`1e308pt * 10`), or a length longer than 1,000,000pt (about 350 m) in either direction (`1e300pt`); `em` lengths are checked at a nominal font size of 10pt. A value that is within these limits where it is declared but not at an element's font size (`2em` under a font size of 1,000,000pt) is left out for that element, which takes its inherited or initial value. The limit is far beyond any page, so no realistic document reaches it, and wider than PDF's page limit (§11.1), so it does not tie the lengths of the other targets to PDF's; within it, nothing layout computes from lengths can overflow.
- **Computed styles** are stored as shared, reference-counted property groups (§5.2), so nodes with equal styles share memory, and the style hashes in layout cache keys (§2.3) are cheap to compute.
- **Lossless parsing**: stylesheets are parsed into the same kind of lossless syntax tree as content (§2.1), so the editor (§12.4) and `folio promote` (§5.4) rewrite rules without disturbing comments or formatting.
- **Tokens**: `$accent: #1f5fa8;` and `$body-size: 11pt;` are defined once and reused; they map to Office theme values explicitly (§11.2). A token defined more than once takes the definition from the highest origin, and among those the last in source order, as rules do without specificity: a theme's token loses to the project's, and a token in a variant overlay (a variant's stylesheets or an `@variant` block) wins over it. A token's value is the same wherever it is used. A rule that does not apply to a build, in an `@variant` or `@target` block or a scoped rule (§5.4), may use a token that only the stylesheets of its variant or target define: in other builds an unknown token in it is not reported, and the declaration that uses it is left out there. The rule's other declarations are checked in every build, and so is the definition of every token a rule uses, whether or not the rule applies (#389).
- **Overlays**: `@variant markscheme { ... }` and `@target pptx { ... }` blocks contain rules that apply only there; both accept comma-separated lists (@variant slides, handout).
- **One meaning per name**: `font-size`, `font-style` and `page-size` are distinct; `columns` means text columns (§13.2) and `column-tracks` table columns (§7.4); `numbering` always takes a pattern string (`"1."`, `"(a)"`, `"i"`).

### 5.2 Property groups

| Group | Examples | Applies to |
| --- | --- | --- |
| Text | `font`, `font-size`, `font-weight`, `font-style`, `tracking`, `baseline-shift`, `features`, `lang`, `color`, `citation-style` | Inline and block |
| Paragraph | `leading`, `indent`, `align`, `justify`, `hyphenate`, `protrusion`, `widows`, `orphans`, `grid-snap` | Blocks containing text |
| Block | `space-before/after`, `padding`, `border`, `background`, `keep-with-next`, `keep-together`, `break-before`, `breakable`, `trailer`, `min-height`, `rule-lines`, `rule-spacing`, `rule-stroke`, `rule-breakable` (§6.3) | Blocks |
| Numbering | `numbering`, `counter-reset`, `marker`, `marker-position`, `ref-format`, `title-stop` | Numbered elements, outlines and figure lists |
| Visibility | `display`, `show-only` (which slots or child elements are shown) | Any element |
| Templates | `template` (selects a named render template) | Elements with templates |
| Placement | `placement`, `side` (`inner`, `outer`, `left`, `right`), `float-order`, `wrap`, `wrap-gap` | Floats and notes |
| Extent | `extend` (`none`, `outer`, `inner`, `both`) | Blocks, and containers such as column sets (§7.1) |
| Page | `page-size`, `margin-*`, `margin-column`, `baseline-grid`, `sides`, `page-count-multiple`, `content` | `page`, pages chosen by rules (`page:first`, `page:left`, `page:right`) and named masters (`page.handout`); `content` also the `header` and `footer` parts of a page (§7.1) |
| Graphics | `stroke`, `fill`, `symbol`, `head`, `palette` | Graphic elements (§9) |
| Animation | `entrance`, `exit`, `emphasis-effect`, `state-effect`, `transition`, `duration` | Elements on slides (§10.2) |
| Slides and live | `reveal`, `animation`, `live-static`, `overflow`, `reserve`, `fallback`, `slide-break`, `slide-role`, `slide-layout`, `slide-overflow`, `slide-fit-margin` | Slides, lists, dynamic elements and live regions (§10, §11.3) |
| Export | `export-name`, `export-as`, `docx-*`, `pptx-*` | Mapping to Office (§11) |
| Math | `math-font`, `math-style`, `decimal-marker` | Math: its numbers and the quantities of §8.1 |

A declaration on what its property cannot apply to has no effect, and is a warning at the declaration, once per rule (§7.9; #580). The rule's selectors are judged by their subject: a page property in a rule whose subject is not `page` (`doc { page-size: A5; }`, `.wide { margin-top: 30mm; }`); any other property in a `page` rule, but for `counter-reset` and `font-size`, the size at which a page's margins in `em` are computed (`page { color: #ff0000; }`); a block property, other than `width`, on an element that is always inline (`strong { background: #ffff00; }`); and `width` on an element other than an image (§7.2). An element is always inline when its schema says so and evaluation never makes an instance of it a block: `raw` and `math` are blocks as displays, and `styled`, `in-variant` and `except-variant` where they hold blocks, so rules naming them are not judged. A page property is judged by matching the selector against the default master's page, which has no class, label, fields, position, parent or children: `.wide` and `doc > paragraph` cannot match it, and `[level!=1]` does. `content` applies to pages and to their `header` and `footer` parts (`page footer`), and is judged by the selector's form. Otherwise a subject without an element name is not judged. A scoped rule in content never styles pages: one whose subject is `page` is a warning at its selector. A rule with a selector list gives one warning for each kind of reason, naming every subject it holds for; where other selectors of the list take the property, the warning names what it has no effect on. An element's own `override` fields and layout hints are judged by the instance: a page property on any element, and a block property on an inline instance. A declaration of the initial value is not reported, and neither are the properties of components, of export, and of drawings, animation and slides, which no target reads yet. Inline boxes are not drawn yet: an inline element takes no background, border, padding or spacing, which is why the block properties do not apply to it. A selector that relates a page to another node (`doc page`, `page paragraph`) cannot match, since a page is neither inside the document nor around its elements: it is a warning, and the rule is ignored. A page's header and footer are the exception: `page header` and `page > footer` style them (§7.1).

`baseline-shift` takes a length within the limit of a length (±1,000,000pt): it raises text above its baseline, or lowers it where it is negative, and the line reaches as much higher, or lower, so a superscript never runs into the line above. It works with every font, unlike OpenType superior figures, which few fonts have; with a smaller `font-size` it makes superscripts such as footnote markers (§7.8). Decision recorded: D-46-2 = A.

`citation-style` is a text property and inherits; it is read on `doc` and names a citation style of the bundled archive (§4.5).

The numbering properties (§4.5) do not inherit. `numbering` takes a pattern string or `none`; `counter-reset` a counter name or a list of them, written bare (`figure`) or, for a component's counter, as a string (`"exam.question"`); `marker` `auto`, `none` or a string; `marker-position` `auto`, `inside` or `hanging` with a length; `ref-format` `auto` or `number`; `title-stop`, on `outline` and `list-of`, `drop` (the initial value) or `keep` (§4.5).

Components add their own groups through the Properties extension point, for example `columns`, `column-gap` and `column-fill` from multicol.

### 5.3 Render templates

A render template rearranges an element's parts. Templates are built from a closed set of primitives: `row`, `stack`, `grid`, `box`, `rule`, `slot`, `field`, `counter`, `term`, `text`, `strong`, `emph`, `badge`, `image`, `space`, `align-*`, and the graphic primitives of §9. Because the set is closed, every template has a defined export to Office, falling back to a picture for nested layouts.

```
example {
  padding: 3mm 4mm; border-left: 1.5pt solid $accent; background: $accent-tint;
  space-before: 8pt; space-after: 8pt; breakable: true;
  export-name: "Example";
}

render example {                                   // default template
  header: row(
    strong(term() " " counter() if field(title) { ": " field(title) }),
    align-end(badge(field(difficulty))) if field(difficulty) == "extension",
  );
  body: slot(statement) rule(0.4pt) slot(solution);
}

render example as compact { body: slot(statement); }   // named template
example.short { template: compact; }
```

- **Parts.** A template has a `header`, a `body`, or both. The header is a block of the element's part `header`, set before the body. The body takes the place of the element's content, in the element's own block; a template without one shows the content as the element would without a template. Where a template has a body, content that neither part places is not shown, which is how `compact` leaves out the solution; the Select stage leaves it out as it does content with `display: none`, so it is not counted, numbered or labelled either (§6.2). Content placed twice is shown where it is first placed.
- **Choosing.** `template: auto`, the initial value, chooses the element's default template, `template: <name>` a named one, and `template: none` none. Of several templates for one element with one name, the one of the higher origin wins (§5.1), then the later one. A component's default templates come through the Templates extension point (§3.2) at the origin `component-default`, so a project's `render` block replaces them. A name that no template of the element has is a warning at the element, which is shown without a template.
- **Primitives.** A string or `text("…")` is text, and items written one after another run together. `field(f)` shows a field's value, or a content field's content in the line; `counter()` the element's number, formatted by its `numbering` or as `"1.1"` would show it; `term()` its reference word in the language of its text, as the element's `words` give it (§4.3, §4.5). `strong`, `emph` and `badge` set what they hold in a style. `slot(s)` places a slot or content field as blocks, `slot()` the body. `row(..)` sets its arguments side by side as the cells of a one-row grid: a cell wrapped in `align-start`, `align-center` or `align-end` is as wide as what it holds and aligned so, a `space(..)` cell is as wide as its length, and the others share what is left. `stack(..)` sets its arguments one below another, `box(..)` makes a block, and `grid(.., columns: ..)` a grid whose cells are its arguments and whose tracks `columns` gives as `column-tracks` does (§7.4). `rule(..)` is a rule across the block, drawn with the border it is given (`rule(0.4pt)`, `rule(1pt dashed $accent)`), `space(l)` an empty block of height `l`, and `image(path, width: .., alt: "…")` an image of the project in the line (§7.2), whose `alt` describes it as an image element's does (§11.1). Graphic primitives are drawn with graphics (§9); until then they are left out, with a warning, and so is a slot or field that only a graphic primitive places.
- **Conditions.** `if cond { .. } else { .. }` and `item if cond` read the element's fields with the operators of the expression language (§4.4). A field holds as a condition when it is set and is not `none`, `false`, empty text, empty content or an empty collection; a bare word compares as a string, as in attribute tests (§5.1). A part that the variant hides is unset for conditions, so a template shows nothing of what a variant hides (§6.4): one it removes (`display: none`, or left out by the element's `show-only` without holding what it keeps) and one it shows as `hidden` or `answer-space`. A part of a block shown as a space keeps its block (§6.3) whether or not the template places it: its space stands where a `slot` places it, and a space that no `slot` places stands after the body.
- **Styling.** The nodes a template makes are matched as parts of the element: `header`, `badge`, `row`, `stack`, `box` and `rule` by those names, `strong` and `emph` as those elements, and a `grid` and its cells as `grid` and `cell`, so a template's grid looks like a table. `example > header { .. }` and `example badge { .. }` style them; the base stylesheet sets a header apart from the body, frames a badge and spaces a rule. A cell of a row that holds a badge alone is the badge's box. A slot or content field with one of these names is styled by the same rules.
- **Numbers.** An element shown with a template has no marker (§4.5): the template places its number with `counter()`. Decision recorded: D-59-1 = A.
- **Checks and expansion.** A template is compiled once per build, with the build's rules: an unknown part or primitive, and a `slot` or `field` that the element's schema does not have, is an error at the primitive, and the template is left out. The Style stage expands an element's template into what the text stage sets, memoised per template, element context, style and the values of the fields the template reads, and records the template's Office class (the table below) on the element's styled node, where the Office writers read it.

| Template uses | DOCX | PPTX |
| --- | --- | --- |
| Block properties only (border, background, padding, spacing) | A paragraph style named by `export-name`, with borders and shading | In a placeholder: the master's text styles. Elsewhere: a shape formatted directly with theme colours and fonts |
| A header row plus body | A one-cell table with a named table style | Grouped shapes formatted with theme values |
| `grid` with several cells | A table with a named table style | A table with a table style |
| Graphic primitives | A picture (SVG with PNG fallback), or editable shapes with `export-as: native` | The same |

Where a property has no Office equivalent, the writer uses the nearest one and reports it; content is never dropped.

### 5.4 Local overrides

Local overrides change the look of one object or passage without editing a stylesheet. They use the stylesheet's properties and validation, and they rank above every stylesheet origin, weakest first:

| Form | Syntax | Scope | Lives in |
| --- | --- | --- | --- |
| Id rule in the overrides stylesheet | `#{fig:ball} { width: 40%; }` in `styles/overrides.fsty` | One labelled element | Stylesheet |
| Scoped rule | `#rule question { numbering: "(a)"; }` | The whole enclosing element, wherever the rule sits in it | Content |
| Instance hint | `#figure(placement: wrap, width: 1/3)[...]` | One element, layout only | Content |
| Override attribute | `#question(marks: 3, override: (space-before: 24pt))[...]` | One element | Content |
| Styled span or block | `#styled(color: tok.warn, font-weight: 700)[read carefully]` | The wrapped content | Content |

- **Values in scoped rules** are written as in a stylesheet (§5.1): between the braces of `#rule`, `#` starts a colour and `$` a token, and a bare word is a keyword, never a script variable (`#rule strong { color: #d62728; font-size: $body-size * 1.2; }`). A rule's text therefore moves between content and a stylesheet unchanged, which is what `folio promote` does.
- **Tokens elsewhere in content**: outside `#rule`, `$` starts math, so content names a token `tok.warn` (§4.2). `tok.warn` is a *token reference*: evaluation keeps the name, and the style stage resolves it against the tokens of each build's cascade, so Evaluate reads no stylesheet and one evaluation serves every variant and target. A token reference is a whole value, of an `override` entry, a hint or a field of `styled`, or an item of a list value. A script cannot compute with it: `tok.size * 1.2` is an error that suggests a scoped rule. A token that the build's stylesheets do not define is an error at the element that names it, in that build, and the declaration is ignored. Where the style stage can tell that the build drops the element, because it or an ancestor is an `#in-variant` of another variant or an `#except-variant` of this one, or computes `display: none` from the stylesheet rules (the element's own `display` taken before its own declarations), the unknown token is not reported and the declaration is left out, as in a rule that does not apply (§5.1). Content that a build keeps for its space (`hidden`, `answer-space`), condenses with `show-only` or leaves out of a render template is still checked: a token only one variant defines belongs there in a scoped rule of that variant, `#rule @variant markscheme ..`. Decisions recorded: D-341-1 = A, D-341-2 = A, D-341-3 = A, D-513-1 = A.
- **Hints** are the per-instance layout decisions: `placement`, `side`, `width`, `wrap-shape`, grid `column-tracks`, `break-before`, `keep-with-next`. The hints that size an instance, `width` and `column-tracks`, are data of that instance, as an image's size is, so strict mode allows them (§5.5); the others place or break it, and are overrides in every mode. All are listed by the overrides report. Decision recorded: D-70-2 = B.
- **Scoping**: overrides can be limited to a variant or target (`override@markscheme: (...)`, `#rule @target pptx figure { ... }`).
- **Rank on one element**: an element's own declarations rank by form, not by the order its fields are written in, weakest first: hints, scoped hints (`width@markscheme: ...`), the override attribute, scoped override attributes (`override@markscheme: (...)`). A scoped form is more specific than its unscoped form, so it wins in the variant or target it names. `#figure(override: (width: 40%), width: 30%)` gets 40%.
- **Styled spans and blocks**: the fields of `styled` are style properties, checked as the keys of `override` are. Inline content makes a span in the line; content with a paragraph break or a block makes a block that holds paragraphs. Its declarations are the strongest local form. A field of `styled` cannot be limited to a variant or target; a scoped rule can.
- **Tracking**: every local override is listed by `folio check --report overrides`: the id rules of the overrides sheet, and the scoped rules, hints, `override` fields and `styled` spans of the content each checked build evaluates, whatever variant or target a scope limits them to. Each is listed once, where it is written, however many instances a loop or a function makes from it, with its form, what it styles (an element, or a rule's selectors), the element's label, the properties it declares and its scope. The list goes to standard output, one override per line (`main.fol:4:2: override @markscheme figure <fig:ball>: space-before`), by file and position; with `--diagnostics json` it is the field `overrides` of the JSON document (`docs/diagnostics-json.md`; decision recorded: D-69-1 = A). The language server answers the same list (§12.3), and the editor marks them. A colour written as a literal, such as `rgb("d62728")` in an `override` entry, a hint or a field of `styled`, or `#d62728` in a scoped rule, triggers the lint `override-literal`, a warning that suggests a token.
- **Promotion**: `folio promote` or the editor moves an override out of content, either into a class rule (the content gets `class:`) or into an id rule in the overrides stylesheet, adding a stable generated label if the element has none.
  - What moves: an element call's layout hints and `override` fields become the declarations of a rule for the element; a scoped `#rule` becomes its rule for what it styles inside the element around it (`#{fig:ball} strong { .. }`), or as it is at the top of the document. Fields and rules limited to a variant or target go into `@variant` and `@target` blocks. Values are written as a stylesheet writes them: `tok.warn` as `$warn`, a keyword given as a string as the word, a list as its items separated by commas. A value that the script computes, such as a variable, cannot be moved, and nor can a `styled` span, which has no element to carry a class or a label.
  - By default the override becomes an id rule in the overrides sheet; with a class name it becomes a rule for that class, which the element is given (decision recorded: D-71-1 = A). An id rule is refused, with a hint to promote to a class, when the project has no overrides sheet or is strict and its sheet may hold no id rules.
  - The generated label is the element's name and the first number no label of the project has (`figure:3`), written after the call in markup and as `id:` in code (D-71-2 = A). The rule goes at the end of the stylesheet, in the canonical layout of `folio fmt` (§12.1), so a formatted sheet stays formatted. A `styled` span is refused with a hint to wrap its content in an element and promote that (D-71-3 = A).
  - A move that would change the output is refused, and no file changes: a rule in a stylesheet ranks below a local override, so another rule can win over it. Promotion checks that every PDF build lays out the same pages, and gains no error; the refusal names the rules that would win, by property and place, and a value the script computes by its text (D-71-4 = A). It changes only what moves, and keeps comments and formatting around it.

### 5.5 Strict mode

Strict mode makes stylesheets the only source of formatting, for a project, for chosen folders, or for one build.

```toml
[formatting]
mode = "strict"                     # "local" (default) or "strict"
strict-paths = ["questions/**"]     # optional: strict only here
overrides-sheet = "styles/overrides.fsty"
allow-overrides-sheet = true        # id rules allowed in strict mode
```

| Behaviour | `local` | `strict` | `strict`, no overrides sheet |
| --- | --- | --- | --- |
| Overrides in content | Allowed, tracked | Error, with a quick fix that moves them to a stylesheet | Error |
| Id rules in the overrides sheet | Allowed | Allowed | Error |
| Element and class rules | Allowed | Allowed | Allowed |
| Direct formatting from content in DOCX/PPTX | For content overrides | None | None |
| Formatting in Folio Studio | A local formatting panel applies tracked overrides | Formatting one element writes an id rule to the overrides sheet | Formatting is possible only by creating or editing classes |

- **What is checked**: in a strict file, a scoped rule, a `styled` span or block, and the `override` field, the layout hints other than the sizing hints `width` and `column-tracks` (§5.4), and any field limited to a variant or target, a sizing hint's included, of an element call are local overrides, each an error with the code `strict-mode` at what is written. So `#image(.., width: 60%)` and a grid's `column-tracks` are allowed, and `placement: wrap` goes to a class rule or an id rule. Decision recorded: D-70-2 = B. With `allow-overrides-sheet = false` (the third column), an id rule of the overrides sheet is an error as well; id rules in the project's other stylesheets are element rules of the table. `strict-paths` makes only the content files it matches strict (`*` within a directory, `**` across directories, `?`, `[...]`; a pattern that names a directory names what is in it); the overrides sheet is checked whenever the project is strict. The check reads calls as they are written, naming elements as the global scope does (component elements by their plain names too): an element reached through `.with` or a variable that holds it is not seen, and a function a file binds to an element's name is taken for the element. Where the project has an overrides sheet that may hold id rules, the error at an override in content has the quick fix that moves it into an id rule there, and, when the element has a class, one that moves it into a rule for that class, as `folio promote` does (§5.4); each is offered only when its check of the output passes, and a label it generates where a label after the call would be an item's, a heading's or a cell's is the element's `id` field.
- `folio build --strict` forces strict mode for one build, typically in CI; `--strict=report` lists violations without failing: they are warnings, and the build keeps the project's own mode, so the strictness that strict mode adds elsewhere (unpinned system fonts, §2.4; references to content a variant hides, §4.5) is neither forced on a local project nor lifted from a strict one. The strict mode a build runs in, from `folio.toml` or the command line, is the one every strict check reads, the leak check's default included (§6.4).
- A component or package declares its own mode; a strict project may use one that relies on local overrides only with `allow-local-packages = true`. Component and package modes come with packages: no component in use relies on local overrides (their defaults are a `component-default` stylesheet), so until then `allow-local-packages` is read, warned about as having no effect, and the component interface has no mode. Decision recorded: D-70-1 = A.
- Strict mode is checked syntactically. It guarantees that content carries no visual properties, not that it carries no presentational intent: in strict mode, the lint `presentational-class` warns about class names such as `.red` (a colour, weight, style or size word, alone or as a part between hyphens: `big-text`), in the `class` arguments of calls in content and in stylesheet selectors (`strict-paths` limits the content it reads, not the stylesheets), and schemas may declare length or colour fields only when marked `layout-data`.
- Office output in strict mode has no direct character or paragraph formatting that originates in content. Properties that Office cannot express as styles (anchors, table widths, section settings) can still occur and are listed in the export report.

## 6. Variants

A variant is a named view of one document: it selects which content is present and which stylesheet overlays apply. One `folio build` produces every declared variant in parallel, sharing parsing and the variant-independent part of evaluation.

### 6.1 Declaring variants and numbering groups

```toml
[variants.exam]
targets = ["pdf", "docx"]

[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]     # overlay appended to the project styles

[variants.slides]
targets = ["pptx", "live"]
styles = ["styles/slides.fsty"]

[variants.handout]
targets = ["pdf"]
styles = ["styles/slides.fsty", "styles/handout.fsty"]   # one page per slide (§10.4)

[numbering-groups.paper]
variants = ["exam", "markscheme"]
shared-counters = ["question", "part", "figure", "equation"]
```

A **numbering group** names variants that must agree on numbering; a variant belongs to at most one. Its shared counters are resolved on the group's *common tree*: the union of the nodes visible in each of its variants, styled with variant overlays but without target overlays, so that format-specific rules cannot change shared numbering. Other counters, and variants outside any group, number their own visible content. When a variant has no target overlays, the common-tree pass reuses its normal Style and Select results, so the extra cost arises only where target overlays exist. Sections 2.1, 4.5 and 6.4 rely on this rule. Until a build can be styled without its target's overlays, the common tree of a build is made from its variants' Select results for the build's own target. A target overlay that sets `display`, `show-only` or `counter-reset` in a grouped variant is a warning at its declaration, as the shared numbers may then differ between that variant's targets. A project whose target overlays set none of these gets the numbering this section specifies. Decision recorded: D-64-1 = A.

**Pairing instances.** The common tree pairs the element instances of a group's variants by location (§2.3). An instance's location is its span and its *origin*: the loop iterations and closure calls that made it, from the outermost inward, each iteration counted from 0 within its loop and each call named by its call site. Instances with the same span and origin, such as content inserted twice, are told apart by document order. Each variant evaluates its own document, so script that reads `variant` may make different content in each; an instance made by the same iteration of the same loop through the same calls is the same instance in every variant. In

```
#for q in bank { if variant == "markscheme" or not q.hidden { question(..) } }
```

the question of iteration 3 pairs with iteration 3 in every variant, whether or not iteration 2 made one in the exam. Iteration `i` is the same in two variants only if it iterates over the same item in both, so an instance's origin also records the items its iterations iterated over: their data, not the content they hold, which a variant may make otherwise (an answer that is content in the mark scheme and `none` in the exam), so content and `none` count alike. Where two variants of a group have an instance at one location that a shared counter counts, made from different items, as `#for q in bank.filter(q => variant == "markscheme" or not q.hidden)` makes them, the build reports an error at the instance, `variant-loop-differs`, with a hint to filter inside the loop or to hide by `display` or `in-variant` (§6.2) instead. An iteration that runs in one variant only pairs with nothing and is no error. In the common tree, an instance that only some variants show stands after the instance they show before it; instances that different variants show alone at one place stand in document order, their order in a variant's document before Select. That document holds what the variant's stylesheets hide, so hiding by `display` or `in-variant` always numbers in document order; instances that each variant makes by script alone are ordered by the group's order of variants. The check reads the other variants of the group, and its diagnostics stand beside the build's own. Hiding by `display` or `in-variant` shares one evaluation and always pairs.

### 6.2 Selecting content

Three mechanisms, from most to least preferred:

1. **By element, in the stylesheet.** Content says what things are; the variant overlay decides visibility, so content files carry no variant logic.

```
// exam.fsty
answer { display: answer-space; }
mark   { display: none; }

@variant markscheme {
  answer   { display: block; template: markscheme-box; }
  mark     { display: inline; template: badge; }
  question { show-only: answer mark; }          // stem condensed, answers prominent
}
```

The exam component's default stylesheet (§13.1) holds the first four of these rules, so a paper needs no stylesheet to hide its answers; the last is a project's choice.

2. **By condition, in content**, for one-off text: `#in-variant("markscheme")[Accept 7.2 to 7.4 m.]` and `#except-variant("exam")[...]`. These are elements, so they stay stylable and visible to the tools. Each is inline where its content is inline, and a block where it holds a paragraph break or a block element, such as a mark-scheme note of several paragraphs or a figure. A block in the middle of a sentence splits the paragraph around it, as any block does (§4.2), in every variant; one between list items ends the list there; and a heading in one opens a section inside it, as sections do not cross the element that holds them. The lint suggests mechanism 2 for an `#if` only where it gives the same structure. Select shows or leaves out the whole element, with everything it holds.
3. **By script**, for generated content: `#if variant == "slides" { ... }`. The linter suggests mechanism 1 or 2 where possible.

### 6.3 Display modes

| `display` | Effect | Typical use | In DOCX |
| --- | --- | --- | --- |
| `none` | Removed, no space | Mark codes in the exam paper | Removed |
| `hidden` | Space kept, nothing drawn | Keeping exam and mark scheme pagination aligned | Empty space of the height measured by Folio |
| `answer-space` | Ruled lines or a box; height from `#answer(lines: n)`, `answer-height`, or `auto` (the answer's own height × `answer-scale`, measured in a discarded layout) | Answer space in a student paper | Ruled lines or an empty bordered frame |
| `placeholder("...")` | Replaced by a text | "Solution in the mark scheme" | The text |
| `block`, `inline` | Shown normally | Mark scheme | Normal content |

Answer space is laid out as a *sized block*, through block properties that any block takes, so ruled lines also serve worksheets and handouts. `rule-lines: n` (which `#answer(lines: n)` sets) adds `n` ruled lines after the block's content, `rule-spacing` apart (8mm by default, a comfortable height for handwriting), each with a rule of `rule-stroke` at its foot (`auto`: 0.5pt solid black; `none` leaves the lines blank) across the block's content box. The lines stay on one page: a page break between two of them costs as much as one inside a block with `breakable: false`, so they move whole to the next page and split only when they do not fit on any, with a `broken-unbreakable` warning (§7.9). `rule-breakable: true` lets a page break fall between them, at the cost of a paragraph's lines with `widows` and `orphans` of two. `min-height` is the height a block's content box has at least, and no more than the body's height less the padding and borders of the block and of the blocks open around it, so that the block's border box fits on a page with theirs: a block whose content is shorter grows at its foot, by as much as its content falls short when set on one page, and a block with nothing to set and a `min-height` is an empty box of that height, which a page break does not divide. A block has at most 15,000 ruled lines, more than the tallest page holds. Padding, borders and background are those of the block (§7.1), so a bordered frame is a sized block with a `border`. Decision recorded: D-340-1 = A, D-340-2 = C with an opt-in.

`hidden` and `answer-space` keep the block of an element, or of a part, and leave all of its content out, as `placeholder` does: the element is still counted and styled, and its content reaches no output (§6.4). Where the space is as tall as the content, layout measures the content in a discarded layout: selected as the variant would show it with `display: block`, resolved as where it is shown (its counters go on from the space's, so its markers and references read as they would there, while the rest of the variant does not count it), at the block's width, then dropped. A `hidden` block draws nothing: it keeps the content's height from the top of its border box to the bottom, the spaces that would collapse through its edges, and its constraints, but no padding, border, background or ruled lines. A page break at its top or foot drops and keeps what it would in the content (the spaces inside the padding go, the padding and borders stay), and the notes of the footnotes anchored in the content take the space at the foot of the page that they would take, split and continued as they would be, but draw nothing: no text, number or *(cont.)* mark, and no separator on a page whose only notes they are; the notes shown on the page are set directly below the separator, and the space kept lies below them (§7.8). The notes of a hidden cell of a grid, or of hidden content in a cell, are anchored with the cell's lines (§7.4). So the pages of a variant that hides content break where those of a variant that shows it do. An `answer-space` block keeps its box. With `rule-lines` it is those lines; otherwise its content box is `answer-height` tall, or, for `auto` (the initial value), as tall as the content's would be times `answer-scale` (initially 1, at most 100), and never less than its `min-height`. Like any sized block it stays whole and its border box is no taller than the body, unless `answer-breakable: true` (initially `false`, the opt-in of D-340-2) lets a page break divide it: its lines as `rule-breakable: true` does, and its box between slices `rule-spacing` tall, at the cost of a paragraph's lines with `widows` and `orphans` of two. An inline element has no block to keep, so `hidden` and `answer-space` leave its content out, with one warning per build. The heights layout gives these blocks are part of a build's pages, for the Office writers (§2.1, §11.2).

### 6.4 Guarantees

- **Numbering and totals**: shared counters and `#total` are identical in all variants of a numbering group (§6.1). Steps never affect numbering.
- **Per-variant lists**: outlines, figure lists and references never mention content hidden in the variant.
- **No answer leakage**: content removed or replaced in a variant never reaches that variant's outputs in any form: text, PDF tags, alt text, bookmarks, metadata, hidden Word runs, comments, speaker notes, animation steps, data embedded in graphics, or data sent to live clients (animation time functions and display lists).
- **Leak check by provenance**: every emitted glyph, box, tag and OOXML run carries its provenance: the span of its source node and the location (§2.3, §6.1) of the innermost element instance it comes from, so that of two instances made from one span, one hidden and one shown, each output names its own. A display-list item names its source node and the instance of the box it is drawn in. `folio check --leaks` fails if any of them comes from an instance removed in the variant. An instance whose content `hidden` or `answer-space` leaves out, or that a placeholder replaces (§6.3), while the variant keeps it, with the fields it shows other than as content left out (a formula, a code block's text, an image) counts as removed for what is drawn from those fields: glyphs in its box that come from a node the variant does not show, as a formula's do, its images and its alternate description. A code block's glyphs name the block's own node, as a placeholder's text does, so the text search alone covers them. The label of such an instance, whose name may tell what it held, reaches no output either: it has no named destination, a reference to it links nowhere (§4.5), and a named destination at it, or one or a link that names its label, is a leak. So is the label of an instance a part of which they replace. Decision recorded: D-606-1 = B. A text search is the second line of defence: text is extracted as a reader would see it (ToUnicode maps in PDF, the OOXML text model with runs joined), normalised, and searched for word sequences of at least six words or 30 characters from hidden nodes, with a project allowlist. The check runs by default in strict and CI builds and covers every target.
  - What a variant does not show is what Select removes from or replaces in its document tree (§6.2, §6.3), and what the other variants of the same version show that its own selected tree lacks, such as an answer written in `#if variant == "markscheme" [..]`: element instances by location, and text nodes of which the variant shows no instance. Text that records no node, such as a placeholder's or a string joined to content with `+` and passed as a field, is hidden where the variant shows no text with no node that reads the same.
  - In PDF, the items checked by provenance are the boxes, glyphs, shapes, images and objects of the pages, the nodes of the structure tree (and so bookmarks and alternate descriptions), named destinations, links, and the metadata, which names the nodes its title and subject were read from. The text searched is the Unicode text of the glyphs of every page through the fonts' ToUnicode maps, every text string of the file (the document information, bookmark titles, alternate descriptions) and the text of its XMP metadata.
  - Text is normalised to its letters and digits in lower case, without spaces, punctuation or marks, so line breaks, hyphenation and spacing do not hide a match. A hidden passage (an element instance the variant does not show, or a run of hidden text in content it shows, including text of a node the variant shows only with other text, as a loop iteration it leaves out) is searched for any six whole words in a row of it, and for any 30 of its letters and digits in a row wherever they fall. Words of an output are split at spaces and at line ends. A sequence that the variant also shows, as when an answer repeats the words of its question, is not a leak. Neither is one that lies within a phrase of the project allowlist, `[leaks] allow` in `folio.toml` (§4.1), compared as the search compares text: the list is project-wide, and each phrase needs a letter or a digit. A match of 30 letters and digits is taken as whole words of the hidden passage before it is compared with the allowlist and quoted. It covers every word it touches. The word at either edge stays only where the output holds that whole word there too, starting or ending at a word of its own. Otherwise that word is left out, as when the letter before an allowed phrase happens to match the last letter of another word in the output. A word is left out only while what remains holds 30 letters and digits: where leaving out both edge words would not leave enough, only one goes, and a match inside one or two words keeps them. An error covers its first match of a passage together with the matches that follow it without a break. A match of six words and a match of letters that share words are one error. So a phrase that covers the words of an error silences it. The error quotes those words, up to twelve, ending in an ellipsis where there are more. Decision recorded: D-549-1 = A. What a variant shows is the text of its nodes and the text of its pages that provenance traces to what it shows. That is each glyph from a text node it shows, where the glyph draws the bytes of that node's text it names (an instance's glyphs following one of the node's texts, as a loop gives several), and each glyph from any other node it shows, which is text it generates: a resolved reference, a marker, a template's words, an outline or bibliography entry. Such text stands in place among the rest, so an answer that repeats a question's words with its reference, or a template's words, is not a leak either. A glyph that draws no letter or digit counts as a space or as nothing. Any other glyph is not shown: one from no node, from a node the variant does not show, from a total or a component's aggregate (whose value comes from the common tree), or drawn in a hidden box or in the box of an instance whose fields a space or a placeholder left out. No run of shown text crosses such a glyph or a page break. Decision recorded: D-68-1 = A.
  - A leak found by provenance is an error with the code `leak`, and one found by the text search an error with the code `leak-text`, each at the hidden content. A `leak` is at the element or text node it does not show. A `leak-text` is at the text node of the first letter or digit it quotes, which may lie inside the hidden element rather than at its start, narrowed to the quoted words in that node where the node's source is its text as written (not an escape, a string literal with escapes or a smart quote); for text with no node, and for the text of fields an element shows other than as content, it is at the innermost element with a source span that holds it. Where the hidden instance that holds the text lies elsewhere, as when the text is written once in a `#let` and used in an answer the variant does not show, the error names that instance as a related span, unless the instance is made in a closure, whose span is the same for every instance it makes. A build with a leak writes no output. A strict or CI build checks every build it compiles or checks; in watch mode only the outputs `folio watch` writes are checked, not the check after each edit. Until the DOCX, PPTX and live writers exist, only PDF is checked.
- **Shuffled versions**: `#shuffle(seed: "B")` reorders questions during evaluation, so each version is numbered in printed order; each version and its mark scheme form their own numbering group. A project declares its versions once, `versions = ["A", "B"]` in `[project]` (§4.1), and every variant is built once for each version. `variant` stays the variant's name, so `@variant` rules apply to every version alike, and scripts read the version as `version`: `"A"`, `"B"`, or `none` in a project without versions. Only the versions are written: a build without a version writes no file in a project with versions. Each numbering group (§6.1) applies to each version separately, so version A's exam agrees with version A's mark scheme, and B's with B's. Code that reads neither `variant` nor `version` is evaluated once for every build; code that reads either is evaluated per variant and version. A build without a version, as the language server and the preview make for now, sees `version` as `none` and keeps the source order. Decision recorded: D-67-1 = B.
  - `shuffle(items, seed: s)` returns an array's items in the order the seed fixes, for `#for q in shuffle(bank, seed: version) [..]`. `#shuffle(seed: s)[..]` reorders the blocks, floats and slides at the top level of its body, for questions written inline, and leaves the text, inline elements, notes, spaces and breaks between them where they are, with one exception. Content for some variants (`#in-variant`, `#except-variant`, §6.2) that is a block or a paragraph of its own is not an item: it moves with the item before it, together with whatever stands between them, or with the first item when it comes before every item, so a mark scheme note stays with its question. The blocks a `#if variant == ..` yields are evaluated per variant and are items in the variants that have them, so content for some variants inside a shuffle is written with `#in-variant`. The order a seed gives depends on the number of items alone, so a shuffle that reorders a different number of items in two variants of a numbering group puts them in different orders: the build warns at the shuffle, `variant-shuffle-differs`, naming the variants and the items only some of them shuffle, for a body or an array alike. Decision recorded: D-424-1 = C. A seed is a string or an integer; an integer seeds as its decimal digits, so `seed: 2` and `seed: "2"` agree. `seed: none` keeps the order, so `seed: version` shuffles nothing in a project without versions. Any other seed is an error.
  - The order is part of the language edition, so that a version printed once can be printed again by a later compiler: the seed's UTF-8 bytes are hashed with 64-bit FNV-1a, which seeds a SplitMix64 generator, and a Fisher–Yates shuffle runs from the last item down, each draw below `i + 1` made without bias by Lemire's method (a draw `x` with `(x · n) mod 2⁶⁴` below `2⁶⁴ mod n` is rejected, and the item is `⌊x · n / 2⁶⁴⌋`). Two lists of the same length shuffled with one seed take the same order. Decision recorded: D-67-2 = A.
- **Output naming**: `out/{stem}-{variant}-{version}.{ext}` by default, configurable with `[output] path` in the manifest (§4.1). A project without versions leaves out `{version}` and one separator (`-`, `_`, `.` or `/`) next to it: the one after it when it starts a path segment, the one before it otherwise. A project without variants then leaves out `{variant}` in the same way. Where that would leave a file name without a stem, as in `out/{variant}.{ext}`, the placeholder becomes `{stem}`. So a project with neither writes `out/main.pdf`, and version B of the exam is `out/main-exam-B.pdf`.

## 7. Layout engine

Layout turns the resolved tree into pages of positioned fragments in two levels: a paragraph builder that breaks text into lines against a possibly irregular shape, and a page builder that fills regions on page masters while managing queues of floats, margin notes and footnotes. Layout containers from components (§3.3) plug into the page builder.

### 7.1 Pages, masters and regions

- A **page master** defines the page size and named regions: `body`, `header`, `footer`, `margin-inner`, `margin-outer`. The header is the top margin and the footer the bottom margin, each as wide as the body; the inner and outer margins are beside the body, as tall as it. Slides are pages with a slide master (§11.3).
- Masters are chosen by rules (`page:first`, `page:left`, `page:right`) or by name: `page.landscape { ... }` defines a master and `break-before: page(landscape)` starts one. Pages count from 1, so the first page is a right-hand page and the even pages are left-hand pages. `page:first` is the build's first page. `page:last` and `page:nth(n)` cannot match, since a page's place is known only once the pages are, and a page has one master's name: such a selector is a warning and its rule is ignored. A master no rule names is the default master.
- **Named masters** last as long as the element that asks for one (as CSS named pages do): the pages of an element with `break-before: page(landscape)` are pages of the `landscape` master, and a page break comes wherever the master changes, so consecutive elements that ask for the same master share pages and the content after them starts a new page of the master before. A page has the master of the leaf it starts at. Decision recorded: D-77-2 = A.
- **Two-sided documents** mirror inner and outer regions on left-hand pages; a note with `side: outer` always lands in the outer margin. A document is two-sided with `page { sides: two; }`; with `sides: one`, the initial value, the inner margin is on the left of every page. Decision recorded: D-77-1 = A.
- **Page sizes**: `page-size` takes a paper size (`A4`), a paper size turned (`A4 landscape`, `A4 portrait`), or a width and a height (`210mm 297mm`). One length, three or more, or another list is an error at the declaration. Decision recorded: D-77-3 = A.
- **Headers and footers** are parts of the page, styled by rules as elements are: `page header { .. }` and `page footer { .. }`, `page:first header { content: none; }`, `page.landscape footer { .. }`. They inherit from the `doc` element and take the text properties. `content` says what they print: `none`, text, `page-number()`, or several of them, `content: "Page " page-number();`. A header is set in the header region and a footer in the footer region, centred in the region's height and broken into lines at its width; writers that tag output by meaning mark them as artifacts (§11.1). `page-number()` is the page's position in the build, counted from 1 (§4.5); running marks and the functions components add come with §7.8. Decision recorded: D-77-4 = B.
- `page-count-multiple: 2` (or 4 for booklets) pads the document with pages from a `blank` master, which can print *This page is intentionally left blank*: `page.blank { content: "This page is intentionally left blank"; }` prints it in the body of each such page. The blank pages that `break-before: odd-page` and `even-page` add are pages of the `blank` master too.
- **Blocks**: `space-before` and `space-after` collapse to the largest of the spaces that meet, unless padding or a border separates them, and a block's space lies outside its box. Half a paragraph's leading lies above its first line and below its last, so paragraphs without space between them are one leading apart. At a page break the spaces and leading there are dropped. A block broken across pages is sliced: its top border is drawn where it starts and its bottom border where it ends.
- **Regions and lines**: the page builder breaks each paragraph into lines at the width of the region it starts in, through the line-break cache (§2.3), and a paragraph that continues in the next region keeps those breaks. The paragraph builder breaks every paragraph in parallel at the default master's widths first, and the page builder reads those lines wherever a region has them. Each page is laid out in the body of its master: tables, the space that `hidden` and `answer-space` keep (§6.3) and `min-height` are sized in that body, and a table row that continues onto a page whose body has another width keeps its columns, as a paragraph keeps its breaks. The height a region leaves for the flow can shrink while a page is filled: footnotes (§7.8) take space at its foot as their anchors' lines are placed.
- **Extent**: a block is laid out in the body by default. `extend: outer` (or `inner`, `both`) gives it the body together with the margin column on that side: the width runs from the body's edge on the other side to the far edge of the margin column, `margin-column`'s width and gap included, and never past it into the rest of the page margin. On a two-sided document `outer` and `inner` mirror like the regions of a master; on a one-sided one `outer` is the right and `inner` the left. `both` widens a side only where the master has a margin column. This is how a page with a wide outer margin for notes (§7.6) returns to full-width text, and then to columns (§13.2), part-way down the page, so a Tufte-style layout needs no second master. The rules are:
  - A block's extent is fixed for the whole block, and a block that continues on the next page keeps it. A paragraph is broken at the width of the region it starts in, as before, so extended and ordinary blocks share a page without any line being re-broken when a neighbour changes. The parallel pass that breaks paragraphs first uses each block's extent, and the line-break cache is keyed on the width as it is on any other.
  - Extent applies to every kind of block, and to a container that opens a column set. `section.wide { extend: outer; columns: 2; }` sets the columns across the widened width, and the set's spanning floats and `column-span: all` blocks use that width.
  - Footnotes keep the body's width (§7.8), and the header and footer keep their regions.
  - Where a page has no margin column on the chosen side, `extend` has no effect on that page, and a warning at the block says so, once per build.
  - The margin column the extended block covers is a keepout for margin notes and margin figures (§7.6). It spans the block's margin box, space before and after included, on each page the block is sliced onto.
- **Page breaking** is strictly forward (§2.3). Each page ends at its cheapest break: a break costs how empty it leaves the page plus the penalties of the constraints it goes against (§7.2), and ties go to the later break. `break-before` forces a break. A block that does not fit on an empty page is placed anyway, overflowing it, with a warning.

### 7.2 Paragraphs and lines

- Shaping with `harfrust`, script and language itemisation, bidi reordering (UAX #9), break opportunities (UAX #14, with `icu_segmenter`, which also handles scripts written without spaces), and hyphenation patterns per language.
- A paragraph runs in the direction of its first strongly directional character, or of its language when it has none. A closing bracket takes the script of its opening bracket (UAX #24).
- `hyphenate: auto` hyphenates justified paragraphs. A word with a soft hyphen is hyphenated only there.
- **Line breaking** uses the Knuth–Plass total-fit algorithm with line widths given per line index. Where the shape depends on vertical position (text wrap, §7.7), lines are a fixed distance apart so that the line index determines the position; a line taller than that distance, such as one with tall inline math, triggers a re-break with the shape recomputed from that line.
- **Leading** is the space between one line's descent and the next line's ascent. A line's ascent and descent are the largest of the fonts on it, at their sizes, and of the objects on it.
- **Objects**: content that is not text (inline maths, an image, a reference, the anchor of a note or float) stands in a paragraph as an object character, linked to its element instance (§2.3). The stage that lays the content out gives it a width, an ascent, a descent and a baseline shift. A line holds it like a glyph, as wide as its width and reaching as far above and below the line's baseline as it does, and the line-break cache keys a paragraph on its objects' sizes. Sized content that a block holds instead of paragraphs, such as a display, is a box at the start of the block's content. Layout outputs both as object fragments, which the writers and display lists draw. An object without a size takes no space and is drawn as nothing. Math layout sizes formulas (§8.2) and layout sizes images; the page builder's test hooks can still size objects as fixed boxes for the layout golden files.
- **Images**: an `image` element names a file in the project, read as JPEG, PNG, WebP, GIF (its first frame), SVG or PDF (its first page) by its first bytes, not its name; a file of another format, or one that cannot be read, is an error at the image, which is left out. Its natural size is that of its pixels or SVG user units as CSS pixels (96 to the inch, ¾ pt), or of a PDF page's crop box. An image is an object of its line whose bottom edge sits on the baseline: `width: auto` keeps its natural size, narrowed to the width of its lines where it is wider; a length sets its width, and a ratio or number a part of its lines' width (`width: 50%`, `width: 1/3`); its height keeps its shape. An image that `width` makes wider than its lines makes an overfull line (§7.9). An image alone in a figure's body is a line of its own, centred by the base stylesheet's `figure { align: center; }`. Only images read `width` so far; on another element it is a warning at that element (§7.9). Text in an SVG image is drawn as outlines in the faces the project pins, never the machine's other fonts, so that output does not depend on the machine; a drawing's generic families and text that names no family take the first family of the document's `font`, the default font included (§11.1).
- Knuth–Plass takes well under a millisecond for ordinary paragraphs. Only a paragraph that exceeds 5 ms is broken greedily while typing, and gets the optimal result once the editor is idle.
- **Language rules**: hyphenation, quotation marks and line-end rules per language. In Polish, single-letter words (a, i, o, u, w, z and their capitals) are never left at the end of a line; a non-breaking space is inserted automatically. A Polish line that ends at an explicit hyphen repeats the hyphen at the start of the next line.
- **Quotation marks**: markup's `"` and `'` become the language's double and single marks (“…” and ‘…’ in English, „…” and ‚…’ in Polish). A mark opens at the start of text, after a space, or after an opening bracket, dash or mark, and closes otherwise; `'` between two letters is an apostrophe.
- Character protrusion (hanging punctuation) is optional: with `protrusion: true`, punctuation and hyphens at the ends of lines hang into the margin by part of their width.
- Widow and orphan control, `keep-with-next`, `keep-together` and break penalties are costs, not hard rules, so an impossible constraint produces the least-bad page and a warning rather than an overfull page.

### 7.3 Baseline grid

Body text sits on a baseline grid, so lines are at the same heights on every page, across columns, and through the sheet when printed double-sided.

- `page { baseline-grid: 13pt; grid-offset: 0; }` defines the grid for the body; margin columns share it, so margin notes align with body lines.
- Body paragraphs snap every baseline to the grid (`grid-snap: lines`, the default when a grid is set); their baselines are one grid line apart, whatever the leading.
- Blocks that are not a whole number of grid lines tall (headings, display math, figures, tables, spaced lists) snap as a block (`grid-snap: block`): the space after them grows so that the next body line lands on the grid; `grid-snap-align: below | above | centre` decides where the excess goes.
- Multi-line headings can use a finer grid (`grid-snap: 1/2`); footnotes and margin notes can use a secondary grid (`footnote-grid: 10pt`).
- Layout containers receive the grid with their regions, so column sets keep baselines aligned (§13.2).
- The preview and editor offer an overlay that shows the grid and highlights off-grid lines.
- DOCX approximates the grid with exact line spacing equal to the grid for grid-snapped lines, and pads every block to a whole number of grid lines: the excess of `grid-snap: block` becomes space before and after the block, split as `grid-snap-align` places it. Word does not snap back to the grid after an off-grid block, and its document grid (`w:docGrid`) does not move lines with exact spacing, so the padding carries the grid. Word drops space before at the top of a page, so a block that starts a page loses any excess above it, and the lines after it are off the grid until the next page; with `grid-snap-align: below` this cannot happen. Elsewhere baselines match Folio's where Word breaks lines as Folio does; where it does not, a block's height changes and the following lines are off the grid until the next page (§16.2). PPTX ignores the grid.

### 7.4 Tables

One `grid` primitive serves tables and layout grids:

```
#grid(column-tracks: (auto, 1fr, 1fr), header-rows: 1)[
  | Quantity | Symbol | Unit             |
  | Velocity | $v$    | $"m s"^(-1)$     |
  | #cell(colspan: 2)[Spans two columns] | x |
]
```

- **Syntax.** Cells are written in three ways, which make the same cells.
  - Everyday tables are rows of pipes inside a grid's body: `| a | b | c |`, with `||` for an empty cell.
  - A cell that holds blocks or spans tracks is written `#cell(..)[..]`, in a row or on its own; every other block of a grid's body is a cell too.
  - A table from a data file takes its rows from a value: `#grid(rows: csv("results.csv"), header: auto)`.

  Decision recorded: D-62-3 = B (design record: `docs/design/table-syntax.md`).
- **Pipe rows.** A line of markup that starts with `|`, after spaces only, is a row; a `|` after a list marker or the `[` of a content block is text. A row ends at the end of its line, or at the `]` that closes its block. `|` separates its cells, and each cell is the inline content between two pipes, without the spaces around it; text after the last pipe is a cell too. A cell of only spaces is empty. A cell that holds only a `#cell(..)[..]` call is that cell, whose content block may run over several lines, so rich content and spans fit in a row; such a cell holds nothing else. A row under a cell that spans rows leaves out the places it covers. A cell of a row gives no `row` or `column` of its own, and spans no row past the last of the run it is in; a cell placed elsewhere is written `#cell(..)[..]` outside the rows. A label at the end of a cell is that cell's, unless it follows a block such as a figure or a display, which keeps it; one alone after a row's last pipe is the last cell's (`| a | b | <t>`); a label on a line after a row has no cell and is an error. A `|` inside maths, raw text, a `#` expression or a content block, or inside brackets of the cell's text, does not split a cell; in plain text it is written `\|`. Strong and emphasised text end at the cell's pipe, and one left open there is a syntax error. The pipe rows of consecutive lines, a run that a blank line or any other item of markup (a block, a binding) ends, are placed as data rows are (below): each line starts a row of the grid, so without `column-tracks` the grid has as many columns as its widest row, and a shorter row ends in empty cells. Pipe rows and other blocks mix in a grid's body, each adding its cells in order; the other blocks' cells flow on by auto-flow from the last cell of the run before them, so a cell after a run narrower than the grid fills its last row. Rows make cells only in the markup of a grid's body, given as its trailing block or as `body: [..]`: elsewhere, a cell's content included, a row is an error. Decision recorded: D-440-2 = A, D-440-3 = A (spans only through `#cell(colspan:, rowspan:)`).
- **Header line.** A row each of whose cells holds only `-`, `:` and spaces, with at least three `-` (`|---|:---:|`), marks the rows above it as header rows, as in Markdown, and makes no cells; a row of single dashes, written for "no value", stays a row. Only pipe rows, and bindings and imports, which make no content, may stand above it, at least one row. Only the first such line marks header rows: a later one is a row, of em dashes as `---` writes them in markup. It sets `header-rows`; a `header-rows` that gives another number is an error, as is the line in a grid with `rows` or `header`, whose rows come before the body's. Arguments applied with `grid.with(..)` count as given. Decision recorded: D-440-1 = A.
- **Data rows.** `rows` takes an array of rows, each an array of cells, such as the value `csv()` or `json()` returns. A cell is content, a string, a number or `none` (an empty cell), shown as markup shows a value (§4.4), so a number is written in the language of its text; a `cell(..)[..]` keeps its spans, within the rows of `rows`, and gives no place of its own, as in pipe rows. `header` takes a row, or `auto` for the first row of `rows`, and makes it the one header row: a `header-rows` other than 1 is an error. The rows' cells come before the body's, each row starting a row of the grid: each cell is given the first column that no cell above in the rows covers, and places a row leaves free hold empty cells, up to the widest row, so the grid has at least as many columns as that row. Cells are given columns, not rows, so auto-flow starts each row on a new one and the number of rows is not bounded.
- **Tracks**: `column-tracks` and `row-tracks` take fixed lengths (a ratio is of the grid's width), fractions (`fr`), `auto`, `minmax(a, b)` and `repeat(n, track)`, as a list or one value; an integer `n` is `n` columns of `auto`. In content, `minmax(a, b)` and `repeat(n, ..tracks)` are functions whose values a `column-tracks` hint passes to the style stage as a stylesheet writes them, so `#grid(column-tracks: (auto, minmax(2cm, 1fr)))` sizes the tracks as `column-tracks: auto minmax(2cm, 1fr)` does. Their arguments are sizes of tracks (a length, a bare `0` among them, a ratio, `auto`, and a fraction where a stylesheet takes one), not stylesheet tokens; anything else is an error. They are not globals: a binding or an element of the same name takes the name first, and a stylesheet keeps writing them as keyword calls. The number of tracks is content; their widths are a hint or come from the stylesheet. `column-tracks` is a layout hint and a property; `row-tracks` is a property, whose lengths are the least heights of rows (rows grow with their content, and `fr` rows are `auto`). Without `column-tracks`, a grid has as many columns as its cells' explicit places and spans ask for, at least one; cells placed past the tracks given add `auto` tracks.
- **Cells** span rows and columns (`colspan`, `rowspan`) and are placed explicitly (`column`, `row`, counted from 1) or by auto-flow: in the order they are written, each at the first place, row by row, from after the cell before it, where it covers no cell already placed. Each block of a grid's body is a cell: a `cell` element, or any other block standing for a cell of its own. Alignment, padding and strokes come from the stylesheet (`grid.results > cell:nth-col(1) { align: start }`): `:nth-col(n)` matches a block of a grid by the column it starts in, as it is placed here, the number of columns being the grid's `column-tracks` or what its cells ask for, and the cells of a template's grid (§5.3) by theirs; it matches nothing else. The blocks a variant leaves out (§6.2) take no column, so those after them move up; a `display` that itself depends on the column is not taken into account; a cell's box is as tall as the rows it spans.
- **Measures.** A cell's *min-content* width is the widest piece of its content that no line break divides: a run of text between two break opportunities (UAX #14, §7.2), hyphenation points left out except soft hyphens; an inline object at its width, an image at its natural width (none for a `width` that is a ratio of its lines); a display at its natural width; and the first line's `indent`. Its *max-content* width is that of its widest paragraph set on one line, broken only where it must be. Both add the padding and borders of the cell and of the blocks inside it. A paragraph's measures do not depend on a width, so the line-break cache memoises them with its content and style values, as it does its lines (§2.3).
- **Track sizing** follows a CSS-grid-like algorithm: fixed tracks take their length; `auto` tracks start at the largest min-content of the cells that span only them, and share the width left, up to their largest max-content, in proportion to how far each is below it; one more pass gives a spanning cell's missing min-content to the `auto` tracks it spans, the cells that span fewest tracks first; what is left goes to the `fr` tracks in proportion. When fixed tracks and min-contents need more than the table's width, `fr` tracks are empty and the table is overfull (`overfull-line`, §7.9).
- **Rows as leaves.** With the tracks sized, each cell is a flow of its own, as wide as the tracks it spans and the gaps between them, whose paragraphs are broken through the line-break cache at that width. A row is one leaf of the flow, a *band*: its cells side by side, each in its block's box, the band as tall as its tallest cell. A cell that spans rows ends in its last row, which grows until the cell fits; the rows a cell spans are one band, so a page break never falls through a cell. Bands are the page builder's only way to set content side by side, and between bands lie boundaries like those between any leaves (§7.1).
- **Breaking rows.** Rows break between pages at the boundaries between bands. A band of a grid with `row-breakable: true` also breaks inside: at a height that the page leaves for it, each cell breaks at the last boundary of its flow that fits, so each cell keeps as much as it can, and what is left of every cell continues in a band on the next page. A break inside a band costs what each cell's break costs (widows, orphans, keeps) plus, without `row-breakable: true`, `UNBREAKABLE`: a row that does not fit on an empty page still splits, with a `broken-unbreakable` warning, rather than running off the page. Decision recorded: D-340-4 = A. Where a page starts inside a band is the row and, for each cell, where its flow continues: small, `Eq` and hashed stably, it is part of the layout part of the flow state and keys the page cache as a paragraph's line does (§2.3).
- **Look.** The base stylesheet sets tables in the light style of books: small padding in the cells, a rule above and below a grid (`border-top`, `border-bottom`) and one under its header rows (`header-rule`), drawn wherever they are set again, and no vertical lines. Decision recorded: D-62-2 = A.
- **Header rows** (`header-rows: n`) are set again at the top of every page that continues the table, before the band that continues; a break inside the header rows or directly after them costs `KEEP`. The structure tree holds the header rows once: PDF tags their repeated copies as artifacts (§11.1).
- **Footnotes in cells** are placed as the body's are (§7.8): a band reports the notes anchored in the lines of each cell part it places, in the order of the cells, row by row, which is the order of their numbers, and they take space at the foot of the page that places their anchors. A break inside a band whose notes cannot start is not taken, as for a line. Decision recorded: D-340-3 = A.
- **Baseline grid**: with `grid-snap: rows`, row heights round up to whole grid lines.
- **Layout containers.** A band is laid out as a layout container (§3.3) lays out its child flows: its tracks are what `measure` answers, it lays its cells out in the regions it is given and returns a fragment that is done, one that breaks with a state to resume from, or no fit, and its footnotes are placed at the page's foot (§7.8). With M3 (§15) the grid becomes a container of the core through the same interface, and column sets (§13.2) reuse its cell flows and the way it breaks them.
- DOCX: a Word table with a named table style; PPTX: a table with a table style.

### 7.5 Floats

An element of kind `float` (figures, tables, component floats) leaves the flow at its anchor and is placed by the page builder according to `placement`:

| `placement` | Meaning |
| --- | --- |
| `here` | In the flow where it stands |
| `top`, `bottom` | Top or bottom of the current or a later body region |
| `page` | On a float-only page |
| `auto` | Here, then top, bottom, page |
| `wrap` | In the flow, with text wrapping around it (§7.7) |
| `margin` | In a margin region, aligned with its anchor line (§7.6) |

- Floats keep source order within a float class (`float-order`), are never placed before their anchor's page, and drift at most `max-defer` pages before a float page is forced.
- Per-page limits (`float-area-max: 70%`, `text-area-min: 20%`, `max-floats-top: 2`) are page properties.
- Placement is chosen by cost (distance from the anchor, page fill, deferral) among a few candidate positions, not by a fixed cascade.
- Layout containers may offer their own float areas, such as the tops of individual columns.
- Until M3 (§15), every float is placed `here`, in the flow at its anchor: a figure is a block between the paragraphs around it, and its caption a paragraph of its block, after its body.

### 7.6 Margin notes

Margin notes are elements of kind `note`: the built-in `sidenote` and `marginfigure`, and component elements of that kind.

- **Anchoring**: a note's first baseline aligns with the line containing its anchor.
- **Collisions**: notes in one margin are stacked. A note that would overlap the previous one is pushed down; if it would pass the region foot, earlier notes on the page move up (never more than `note-max-raise` above their anchors) before the note moves to the next page with a `→ p. 5` marker set in the margin beside its anchor line, so the main text is not re-broken.
- **Numbering**: superscript markers (`sidenote { marker: counter }`) or unmarked notes.
- **Margin figures** use the same mechanism, sized to the margin column; `bleed: body 20mm` lets a wider one extend into the body. This is allowed only for a figure anchored at the start of a paragraph, which is then broken around it like a wrap float, so no text that is already broken has to change.
- **Keepouts**: a block with a wider extent (`extend`, §7.1) covers part of the margin column from its top to its foot, and that stretch is a *keepout*. The margin column is then a list of free intervals between keepouts, and every note, and every margin figure with its whole height, must lie inside one. A margin figure's `bleed` into the body is cut off in the same way: it never reaches into a keepout. The rules of the collisions bullet apply with a keepout as a region foot:
  - When a note would pass the top of the keepout below it, the earlier notes of that interval move up (never more than `note-max-raise` above their anchors). If that is not enough, the note goes to the next free interval, on the same page below the keepout or on the next page, with the `→ p. 5` marker beside its anchor line when it leaves the page. A note that stays on the page but moves past a keepout has a detail diagnostic (`note-displaced`) at the note, as one anchored inside an extended block has.
  - A note anchored inside an extended block has no margin beside its anchor line. It goes to the first free interval after the block, aligned with the first line there, with a detail diagnostic (`note-displaced`) at the note.
  - A note, or a margin figure without `bleed`, never changes the body's line breaks or the position of an extended block, so the keepout is known before notes are placed. A figure with `bleed` breaks the paragraph it starts around it, as above, and its bleed ends where the next keepout starts.
  - A margin figure taller than every free interval of the page is placed on the next page that has one, and where none exists it is a block in the flow, with a warning.
- **Narrow margins**: below `note-min-width` notes fall back to footnotes in PDF. In DOCX they are anchored text boxes in the margin by default (§11.2).

### 7.7 Text wrap

- A `wrap` float inserts a rectangular **exclusion** into the body region at its position.
- Inside the exclusion's vertical span, lines use fixed leading, so each line index has a known position. The paragraph builder computes the free interval per line and passes the widths and offsets to Knuth–Plass. When there is free space on both sides, only the wider side is used unless `wrap-sides: both`.
- `wrap-gap` sets the distance to the exclusion; `wrap-min-line: 25%` stops wrapping into slivers.
- Other blocks that meet an exclusion (headings, display math, tables, code, layout containers) are cleared below it by default (`wrap-clear: block`); with `wrap-clear: none` they are set at the free width if they fit.
- The figure's top aligns with the top of the paragraph containing its anchor; `wrap-align: anchor-line` aligns it with the anchor line, taken from the first attempt and then fixed.
- **Convergence**: place the figure, break the affected paragraphs, and check that the figure still fits. If not, move it to the next allowed position and repeat once; if it still does not fit, it becomes a `top` float on the next page with a warning. The result is always defined.
- Contour exclusions traced from an image's outline are planned; the exclusion interface takes a polygon from the start so they need no change to the paragraph builder.

### 7.8 Footnotes and running elements

- `#footnote[...]` places a marker at the anchor and the note at the foot of the same page. Its space comes off the height the body leaves for the flow as the anchor's line is placed (§7.1). Numbering restarts per page, per section or never; symbols are available. A footnote that does not fit continues on the next page, and a note always starts on the page of its anchor.
- **Markers and numbers.** A footnote counts with the counter `footnote` (§4.5), and its number is its marker: set at the anchor without a space, and before the note's text with a no-break space. Both are in the style of the `footnote` element, and the note's text in that of its own paragraphs (`footnote paragraph`). The base stylesheet raises the markers, `footnote { font-size: 0.7em; baseline-shift: 0.35em; }` (§5.2), and sets the note's text at 0.8 of the body's size. The marker at the anchor inherits from the text around it, as any element does, so it scales with a heading or title it is in. The note does not: the `footnote` element is styled a second time for its note, with the same rules but inheriting from the `doc` element, except for `lang`, which it inherits from the text around its anchor, and `font`, which it inherits from there too when that text is in another language than the document (by language, and by script where both tags write one, not by region: `en-GB` in an English document is not another, nor `sr-Cyrl` in one whose language is `sr`, but `sr-Latn` in an `sr-Cyrl` one is). The anchor's language decides, even where a rule on the footnote sets `lang` for the note, and the marker before the note and the note's blocks take that style. Every note on a page inherits one size and alignment wherever its anchor is (in a title, a heading, a centred figure), and a stylesheet still styles notes as a whole through `footnote` and `footnote paragraph`. A note keeps the language of its anchor's text: one anchored in a Polish passage of an English document has Polish quotation marks, hyphenation, line-end rules and *(cd.)*, in the passage's font, while one anchored in a heading set in another family, in the document's language, is set in the document's font. Selectors still see a note where its anchor is, so a rule that reaches into it through its anchor's ancestors (`figure paragraph`) applies to it as to any descendant. The base stylesheet sets markers and notes upright and of normal weight, so a marker in emphasis or a heading is not italic or bold, and the raise and smaller size of the markers stop at the note's blocks. Decision recorded: D-46-1 = D, D-46-2 = A, D-327-1 = A, D-327-3 = B, D-327-4 = B, D-327-5 = B. Numbers run through the document. `counter-reset: footnote` restarts them at the elements it applies to, so `heading[level=1] { counter-reset: footnote; }` numbers each section's footnotes from 1; on `page` it restarts them on every page. Which page a footnote is on is known only after layout, so per-page numbers converge by the layout passes of page-number references (§2.3): each pass numbers the footnotes among those its predecessor found on the same page, and the first, knowing no page, numbers them in document order. `numbering: "*"` gives the symbols *, †, ‡, §, ¶, ‖, then doubled ones (§4.5). On `page`, `counter-reset` of another counter is a warning.
- **Placement.** A note is a flow of its own, the `footnote` element's block and the blocks of its body, as wide as the body. The page builder considers each break of a page with the notes anchored in the lines above it, after the notes the page before carried over: the notes take what the body's content leaves below a separator, each whole while it fits. The note that does not fit whole is split after as many of its lines as fit, and it is the last note on the page, as in TeX, so the page ends at the first break whose notes are split; a split costs a penalty, so a break before the anchor's line wins when it leaves the page nearly as full. A break after a line whose note cannot start, because none of its lines fits, is not taken, and the line moves to the next page. A note carried over that does not fit at all waits for the next page; the next page sets what is left of the notes carried over first, and pages of notes alone follow the end of the flow while notes are left. A page that starts with a line of a paragraph holds the notes carried over to it alone when, set first and whole, they do not fit on it or leave room for fewer of the paragraph's lines than it must start with (its `orphans` at its first line, else one); the body then continues on the next page, so that a note longer than a page does not let the body advance one line per page (#357). A page that starts with a block or continues a table is broken as any other. A page must take its first line: if a note anchored in it cannot start even when the notes carried over wait, its first line is placed anyway, overflowing the page, with a `page-overflow` warning at the footnote (§7.9).
- **The queue.** The notes a page carries over, each with where it continues in its flow, are the footnote queue of the layout part of the flow state (§2.3): they decide the next page's breaks, so they key the page cache with where the page starts. A note does not depend on where in the document it is, so a page with notes is found in the cache after an edit before it. The queue holds positions and small data only. The notes anchored in a layout container's child flow are set at the foot of the region `flow_into` fills, a column's at the column's foot (§3.3, D-84-1 = B); notes from a container at the page's foot, negotiated against this queue, come before multicol ships.
- **Continued notes.** The part of a note that runs onto the next page starts with a mark on a line of its own, in the language and style of the note's first paragraph: *(cont.)* in English and *(cd.)*, for *ciąg dalszy*, in Polish, an abbreviation that does not inflect (D-44-1). The mark is the locale word `continued` (§4.5); it is never placed without the line after it. Decision recorded: D-46-1 = D.
- **Drawing.** The notes are set at the foot of the body below a 0.5pt rule a third of the body wide, each as its blocks' boxes. A note that starts on a page is drawn inside the box of the paragraph its anchor is in, and PDF tags it as a `Note` there (§11.1); what is left of a note on the next page is drawn in the body. A footnote inside a footnote is not placed, with a warning. A footnote that shows nothing (no body, or only spaces, breaks, empty text and scoped rules), and one in a reference's supplement (`#ref(<h>, [Sec.#footnote[..]])`), are left out with a warning: neither sets a marker or a note, nor takes a number, so the numbers around them have no gap, and the supplement's text does not include the note's. Whether a footnote shows nothing is judged as written, before a variant's selection (§6.2): one whose text is all for another variant through `#in-variant`, `#except-variant` or a stylesheet is not left out. Code that reads `variant` has already run for the variant, so a footnote it leaves empty there (`#footnote[#if variant == "markscheme" [..]]`) is left out of that variant like one written empty; text for one variant is written with `#in-variant`. The spaces around a footnote left out make one, and a reference to its label is a warning. Decision recorded: D-350-1 = A.
- Headings, and any element with `running-mark: true`, set marks that headers and footers print (`content: first-mark(section)`, `last-mark(question)`).
- Components add page furniture through footer `content` functions; the exam component uses this for *Turn over* and continuation notes (§13.1).

### 7.9 Diagnostics

Overfull and underfull lines, unplaceable floats, unresolved references and relaxed widow or orphan constraints are diagnostics with source spans, shown in the command line, the language server and as overlays in the preview and editor. The diagnostics of lines and pages have codes (`docs/diagnostics-json.md`). Content that runs off its line or page (`overfull-line`, `page-overflow`) is always shown, because it is lost or hidden in the output. The softer ones are shown only on request: underfull lines (`underfull-line`) and a page break that relaxes `widows`, `orphans`, `keep-with-next`, `keep-together` or `breakable: false` (`widow`, `orphan`, `broken-keep-with-next`, `broken-keep-together`, `broken-unbreakable`). `folio build` and `folio check` leave them out; `folio check --layout` shows them. The language server and the preview follow the same rule.

While a feature is not implemented, what it would draw or change is a warning, never a silent loss. An element that layout does not draw yet is reported once per build and kind, in the targets Folio lays out; an element with no content to set is still drawn as its box. A page selector that cannot match yet is reported, and its rule ignored, as is one that relates a page to another node. A declaration on what its property cannot apply to, such as a page property outside a `page` rule or a block property on an inline element, is reported at the declaration, once per rule (§5.2). A `render` block is reported in the targets Folio lays out. A declaration of a property that no stage reads yet is reported when it applies and sets a value other than the initial one: in a stylesheet, in a scoped rule in content, or as an element's layout hint or `override` field. The properties of drawings, animation and slides (§9, §10, §11.3), which no target reads yet, are reported once per build and property, at the first declaration that sets one, since a theme may set them in many rules. `break-before: column` in a body of one column falls where `auto` would, with a warning. Each warning goes with the work that implements its feature.

## 8. Math

Math is parsed into a semantic math tree and laid out with the font's OpenType MATH table, following TeX's layout rules as parameterised by the font. The same tree is exported as OMML to Office and as MathML for accessibility.

### 8.1 Input

- **Native syntax**, readable without backslashes: `$v^2 = u^2 + 2 a s$`, `$F = (m v - m u) / t$`, `$sum_(i=1)^n x_i$`, `$vec(F)$`, `$integral_0^T P(t) dif t$`. A script after `^` or `_` is one operand, and parentheses around it are removed (`x^(a + b)`). A sign directly before that operand belongs to it: `10^-3`, `e^-x` and `x^-1` raise `-3`, `-x` and `-1`, as `10^(-3)` does, and `e^-(x^2/2)` raises the bracketed group with its sign. A sign followed by a space, a closing bracket, an operator, punctuation, a fence such as `|` or nothing is the script alone (write `e^-abs(x)`): `e^-`, `"Cl"^- + "Na"^+`; an ion with a state symbol is written with a space before the bracket, `"Na"^+ ("aq")`. The signs are `-`, `+`, `−`, `±` and `∓` (`x^±1` raises `±1`); other symbols are scripts alone (D-323-1, D-323-2, D-323-3).
- **LaTeX mode** for pasted material: `$:tex \frac{1}{2} m v^2$`, per formula. The formula runs to the first `$` not escaped as `\$`, and is displayed when a space precedes that `$`. It covers the amsmath core (fractions, roots, scripts, matrices, `align`, `cases`, delimiters, accents, operators, `\text`); unknown commands are errors. The colon cannot start an identifier, so the mode never collides with native math.
- **Reading LaTeX**: LaTeX input is read into the same math tree as native syntax, so a pasted formula and its native equivalent are one tree. It follows TeX where the two differ in meaning: spaces separate nothing, a script takes one token (`x^10` raises only the `1`), a group `{a + b}` is one base for a script, and `/` is a slash. Where they agree, it builds what native math builds. An opening bracket pairs with the first closing bracket after it at the same level into delimiters that grow with their body, as in native math, and one without a partner is a symbol; `\left( … \right)` pairs explicitly, with `\left.` for an open side. `-` is the minus sign, `*` the asterisk operator and the tie `~` a space. A comma is punctuation, as in TeX, so `9,81` is a list there in every language; a number with a point, `9.81`, takes the decimal marker of its text as in native math. `\vec` is a vector; `\hat`, `\bar`, `\dot` and the other accents are accents. An upright d (`\mathrm{d}`, `\operatorname{d}`) is the differential `dif`, and the thin space `\,` before it is part of it. `\operatorname{name}` is an upright operator. The top level of the formula is split into lines at `\\`, or the lines of an alignment environment (`align`, `aligned`, `gather`, `equation`, `split`, …) when it holds the whole formula; `&` marks alignment points there and in the cases of `cases`, and `\label{name}` in a line, outside groups and arguments, names it as `<name>` does. The matrix environments, `cases` and `array` build matrices and cases, and the `l`, `c` and `r` columns of `array` align the cells of each column at its start, centre or end (a column past the specification is centred); a short matrix row is filled with empty cells, as TeX sets it. Scripts that hold a letter or a number, on an empty base before a letter, a number, text, a group of these, an accent, a vector or a body in an alphabet, are its pre-scripts, and they share their baselines with scripts after it: `{}^{14}_{6}\mathrm{C}` is carbon-14, one node with its mass and atomic numbers, which layout sets right-aligned against the symbol, as isotope notation needs; before anything else an empty base stays a base. What only layout decides is read without a node: the style switches (`\displaystyle`), `\limits`, the negative spaces (`\!`) and the sizes of `\big(` and its kin. `\overset{a}{x}`, `\stackrel{a}{x}` and `\underset{a}{x}` set an annotation over or under a body as its limits, as `limits(x)^a` does in native math, and `\xrightarrow[b]{a}` and its kin are an arrow with limits, which grows to their width. `\binom`, `\dbinom`, `\tbinom` and `{n \choose k}` are binomials, `\boxed` a box, `\cancel`, `\bcancel` and `\xcancel` cancel strokes, and `\phantom`, `\hphantom`, `\vphantom` and `\mathstrut` phantoms, which take the space of what they hold, its width or its height, and are not drawn; `\smash` reads as its argument. `rcases` is cases behind a closing brace, and `aligned`, `alignedat` and `gathered` inside a line, beside other math, are a matrix of one column without delimiters whose lines align at their alignment points, which alternately end and start the parts around them, as the lines of a display do (`gathered` centres its lines). Any other command or environment is an error at its place in the formula, with a code: `tex-unknown-command`, `tex-unknown-environment`, `tex-unsupported` for a command Folio knows and does not read, and `tex-syntax` for input that is not well formed (D-456-1). Its hint is the closest known command, one edit away where it or the unknown name has fewer than five letters and two edits otherwise, or for a command of plain TeX or another package that Folio writes differently, that form: `\rm` names `\mathrm{..}`, `\over` names `\frac`, and `\si`, `\SI` and `\qty` name native `qty`. `\nonumber`, `\tag`, `\middle`, `\substack`, `\color`, `\hspace`, `\mathrel` and its kin, and macro definitions are among the errors: the math tree keeps each symbol's class and leaves colour to stylesheets, and a display is numbered as a whole, or on its labelled lines when any line has a label, by the `equation` counter (§4.5), so a line is left unnumbered by leaving it without a label.
- **Display and alignment**: display math with inner spaces; multi-line equations with `\` line breaks and `&` alignment points; per-line numbers and labels (`<eq:suvat>`). A line break splits an equation into lines only at its top level, and an alignment point stands only at the top level of a line or of a case of `cases(..)`; anywhere else either is an error. A label ends its line: `<name>` is a label where only spaces stand between it and a line break, the closing `$` or the end of the text, and elsewhere `<` is less-than or starts a shorthand such as `<=`. Line labels are labels of the document, checked and referred to like any other.
- **Names**: a single letter is a variable. A longer name is first looked up in the script's own bindings, so `#let` bindings and a closure's parameters can be used in equations, and then among the names of math: symbols with dotted modifiers in any order (`alpha`, `arrow.r.long`, and `hbar` as LaTeX names `planck.reduce`), operators set upright (`sin`, `lim`), the differential `dif`, and functions (`frac`, `sqrt`, `root`, `vec`, `hat`, `mat`, `cases`, `abs`, `norm`, accents such as `tilde`, decorations such as `overbrace`, alphabets such as `bold` and `bb`). `binom(n, k)` is a binomial coefficient, set without a rule in parentheses at TeX's stack gaps. `cancel(x)` strikes its body through from the bottom left to the top right, `cancel(x, inverted: #true)` from the top left and `cancel(x, cross: #true)` both ways. `lr(..)` sets its body between the delimiters it starts and ends with, which grow with it, whichever they are: `lr([0, 1))`. `limits(x)` makes the attachments of `x` limits, below and above it in every style, and a single arrow grows to their width: `limits(arrow.r)^"heat"`. `op("argmax")` is an upright operator of the document's own, of letters, and `op("argmax", limits: #true)` takes its attachments as limits in display style, as `lim` does. `ohm` is `Ω` and `triangle` is `△`, an ordinary symbol. `dots` is chosen by its neighbours, as amsmath's `\dots` is: centred, `⋯`, when a binary operator or a relation stands on either side (`a_1 + dots + a_n`, `x = dots`), past spaces and alignment points and with or without scripts, and low, `…`, otherwise (`x_1, x_2, dots, x_n`, and `-dots`, where the sign is unary). The neighbours are those in the row where `dots` is written, so a formula placed with `#` chooses the form of its dots by its own row, and dots that carry scripts or primes are low; LaTeX `\dots` follows the same rule, and `dots.h` and `dots.c` (`\ldots` and `\cdots`) choose a form themselves (D-456-2). The centred and vertical dots are ordinary symbols, as TeX sets them. Scripts that hold a letter or a number, on an empty text before a letter, a number, text, an accent, a vector or a body in an alphabet, are its pre-scripts, as `{}^a_b X` is in LaTeX: `$""_92^235 "U"$` is uranium-235, one node with its mass and atomic numbers right-aligned against the symbol, and scripts after the symbol stay its own (`$""_92^238 "U"^(2+)$`); before anything else, and with scripts of symbols only (`$25 ""^degree "C"$`), an empty text stays a base (D-352-1). `nuclide("U", 235, 92)`, or `nuclide("U", a: 235, z: 92)`, builds the same node and says what it is: the symbol, upright, with its mass number and atomic number as pre-scripts. The atomic number may be left out (`nuclide("C", 14)` is ¹⁴C), and the particles `alpha`, `beta`, `n`, `p` and `e` have their usual numbers, which arguments override: `nuclide("alpha")` is ⁴₂α, `nuclide("beta")` ⁰₋₁β, `nuclide("n")` ¹₀n, `nuclide("p")` ¹₁p and `nuclide("e")` ⁰₋₁e (D-475-1). A name that none defines is an error whose hint writes a product of variables with spaces (`a s`) and text in quotes (`"as"`). Errors in equations have codes (D-456-1): `math-unknown-name`, `math-not-called` for a function of math named without its arguments, `math-arguments` for a call with arguments its function does not take, `math-misplaced` for an alignment point, line break or label off the top level of a line or a value an equation cannot hold, and `math-too-large`. A name of math that is called but is not a function, such as `sin(x)`, is set before its arguments in parentheses.
- **Embedded values**: `#` embeds a value. A formula is placed as its row; a number as a number; a string, or content that is only text, as upright text; other values are errors. A script's function called in an equation receives each argument as an inline formula, or as its value for a string or `#` code, and its result is placed as an embedded value is.
- **Quantities**: `qty(9.81, "m s^-2")` with upright units, thin-space digit grouping and a configurable decimal marker; `unit("kg m^2 s^-1")`; `num(6.02e23)`; uncertainties `qty(2.31, "m", pm: 0.02)`; `digits: 3` rounds the value to three significant figures, half away from zero (`14.679` to `14.7`, `9.8` to `9.80`). With an uncertainty, `digits` is the uncertainty's significant figures, and the value is rounded, half away from zero, to the decimal place of the uncertainty's last figure: `qty(1.5, "m", pm: 0.25, digits: 1)` is `(1.5 ± 0.3) m` and `qty(12.345, "m", pm: 0.021, digits: 2)` is `(12.345 ± 0.021) m`, never a value coarser than its uncertainty (D-349-2). The three are functions of math and of scripts alike, so `#qty(9.81, "m s^-2")` in text is an inline formula of the quantity. A value written in an equation keeps its digits as written (`9.80` has three figures); a script's value is an integer, a float, or a string that keeps its digits (`#qty("9.80", "m")`); a float literal written as the argument keeps its digits and its power of ten as written, as in an equation (`#qty(3.00e8, "m s^-1")` is `3.00 × 10⁸ m s⁻¹`, `#qty(2.0, "m")` is `2.0 m`; D-324-1); any other float, computed (`2.0 * 1.5e8`) or bound to a name with `let`, is written in the shortest digits that read back as the same float, plain or with a power of ten, whichever literal is shorter and plain on a tie, and a whole float without the `.0` nobody wrote: `3 × 10⁸`, `1500`, `1.2 × 10⁵`, `1 × 10³`, `0.05`, `1 × 10⁻³` (D-324-2); in an equation, numbers and names bound by the script are values in the arguments of `qty`, `unit` and `num` and of the script's functions called there (`qty(range-of(speed, angle), "m", digits: 3)`). A unit is factors separated by spaces, each a symbol with an optional integer power (`s^-2`); a symbol is letters of any script and `°`, `′`, `″`, `%`, and `ohm`, `deg`, `degC`, `arcmin`, `arcsec`, `angstrom` and the prefix `micro` name the symbols that are hard to type; an SI prefix may stand before `ohm` (`kohm`, `Mohm`, `mohm`, `microohm` are `kΩ`, `MΩ`, `mΩ`, `µΩ`), and a symbol of several letters that ends in a name it cannot be read with (`xohm`, `kdegC`) is an error, not letters. A quantity is a node of the math tree that keeps its digits and its unit, and is written out in the format of the text it stands in: the decimal marker is the `decimal-marker` property's, `auto` taking the language's (a point in English, a comma in Polish and most languages of Europe); digits are grouped in threes from the marker on each side with at least five digits (`1500`, `15 000`, `0.123 456`), with a narrow no-break space, so a number does not break across lines; a power of ten is written `× 10ⁿ`; an uncertainty follows the value after `±`, in parentheses before a unit or a power of ten both share (`(2.31 ± 0.02) m`); a thin space separates the number from its unit and the factors of a unit from each other, except for `°`, `′` and `″` of plane angle, which follow the number directly (`30°`); negative powers stay powers (`m s⁻²`). A number written in a formula, or placed there by a script, is written in the same format: `$g = 9.81$` is `g = 9,81` in Polish, and `$12345.5$` is `12 345.5` in English. A float a script places in a formula is spelled as it would be as the argument of `num` in that formula: a float literal embedded with `#`, in parentheses or not, keeps its digits and its power of ten (`$#3.00e8$` is `3.00 × 10⁸`, `$#(-2.50)$` is `−2.50`), and any other float is written in the shorter form of D-324-2 (`$#(2.0 * 1.5e8)$` is `3 × 10⁸`). Where the decimal marker is a comma, a comma between two integers with no space on either side is that marker, so `$9,81$` is one number, as `$9.81$` is, and in `$9,81^2$` the script is set after the whole number; `$9, 81$`, with a space, stays a list, and where the marker is a point `9,81` is a list too. Three or more integers joined so, with scripts or without, are a list: no comma of `1,2,3` is a marker, while `1,5, 2,5` is two numbers. A fraction binds first, so `9,81/2` is `9,` and `81/2`; `(9,81)/2` and `9.81/2` divide the number. A comma between the arguments of a function separates them in every language: `frac(9.81, 2)` (D-349-1). Vectors `vec(a)` and unit vectors `hat(i)` are semantic; whether a vector is bold or arrowed is a stylesheet choice (`math.vector { math-style: bold-upright; }`), and a unit vector takes its vector's style with a hat in place of the arrow. `math-style` is `bold-upright`, `bold-italic` or `arrow` (an italic letter under an arrow); `auto`, its initial value, is bold upright. Since `math.vector` selects the vectors of the formulas it matches (§5.1), they can be styled per section, class, variant or target (`.notes math.vector`), and setting `math-style` on a formula or an element around it styles its vectors by inheritance. These defaults (significant figures for `digits:`, bold upright vectors, grouping from five digits) and the `math.vector` selector were decided for M1 (D-42-1, D-42-2).

### 8.2 Layout

- MATH table constants, glyph variants and assembly parts for stretchy delimiters, radicals, accents and arrows; italic correction and cut-ins for script kerning. A glyph that must grow takes the first variant long enough, else an assembly of parts; one whose `ssty` or flattened form cannot grow is shaped again without that feature first.
- Display, text, script and scriptscript styles, cramped styles, and the `ssty` feature for optical-size script glyphs. Superscripts, subscripts and limits go one size down (to script, then scriptscript), numerators and denominators one style down, and the index of a root to scriptscript; subscripts, denominators, radicands and the bases of accents above are cramped. Script sizes are the font's `scriptPercentScaleDown` and `scriptScriptPercentScaleDown` of the formula's `font-size`.
- Spacing follows TeX's classes (TeXbook, chapter 18): a thick space around relations and a medium one around binary operators, both left out in script sizes; a thin space after punctuation and around large operators and named operators, except before an opening delimiter. A variable operator such as `-` is binary after an operand and unary elsewhere. Quoted text is spaced from its neighbours like a word, also when it carries scripts after it, so that `9.81 "m/s"^2` keeps the space of `12 "m/s"` (#573), and the differential `dif` brings its own thin space.
- Letters are set in the Mathematical Alphanumeric Symbols of their alphabet: italic for Latin letters and lowercase Greek, upright for uppercase Greek, digits and text, unless an alphabet (`upright`, `bold`, `bb`, …) is chosen. Under an accent above, `i` and `j` take the font's dotless forms. A vector is set bold upright, and a unit vector bold upright with a hat, until a stylesheet chooses otherwise (§8.1).
- Inline math takes part in line breaking, with penalties after relations and binary operators. A formula is an object of its paragraph (§7.2): its width, ascent, descent and baseline shift size it in its line, and display maths is the sized content of its block. An inline formula of one line without alignment points is split after each top-level relation that no relation or closing delimiter follows, and after each top-level binary operator that no closing delimiter follows; each part is an object, and a line may break between two parts at TeX's costs (`\relpenalty` 500 after a relation, `\binoppenalty` 700 after a binary operator), dropping the space after the operator. A formula binds to the text it touches, as a word does: a line breaks before or after it only at a space, or after a dash before it.
- A display is centred in its block, its lines stacked `leading` apart and aligned at their alignment points, which alternately end and start the cells around them. It is one box: a page break does not split it. An equation's number (§4.5) is set at the end of the line it numbers, or of the only line, or centred beside the lines of an equation numbered as a whole; the formula moves towards the start where it would come closer to the number than half an em. Each number is drawn in a box of its own after the formula, so that it is read after the formula and is not part of its `Formula` in PDF, whose alternate description is a reading of the math tree without the number (§11.1).
- A character the math font has no glyph for is a warning at its node and is left out.
- Supported fonts include New Computer Modern Math, STIX Two Math, Libertinus Math and Fira Math; any font with a MATH table works. The math font is a stylesheet property, `math-font`: a list of families, of which the first the build has sets the formula. Its initial value is New Computer Modern Math, which is bundled, and which sets the formula when no family of the list is available or its font cannot be read, with a warning. A font without a MATH table sets it too, with a warning. The layout golden tests set one corpus of formulas in all four fonts.
- The layout code starts from Typst's math layout (Apache-2.0), adapted to Folio's math tree (§16.2): `folio-math`'s `layout` module reads the classes, sizes and stretch requests that Typst's intermediate form carries off the tree itself.

### 8.3 Export

| Target | Representation |
| --- | --- |
| PDF | Glyphs positioned by Folio, in a `Formula` structure element with alt text, a reading of the math tree (§11.1); under PDF/UA-1 (PDF 1.7) that is all. PDF/UA-2 (PDF 2.0, from M8, §11.1) requires MathML for mathematics, so `Formula` also holds the formula as MathML structure elements, which every PDF/A-4 level allows and which NVDA reads in Acrobat, Foxit and Firefox. Where embedded files are allowed (PDF/A-4f, or no PDF/A level), a MathML associated file (`AFRelationship` `Supplement`, type `application/mathml+xml`) is attached to `Formula` as well, as the PDF Association's best-practice guide for math recommends; base PDF/A-4 does not allow it (§11.1, §16.2) |
| DOCX | Native OMML (`m:oMath`), editable in Word's equation editor |
| PPTX | OMML inside `a14:m` (PowerPoint 2010 and later) with an image fallback |
| Live | Rendered glyphs |

The OMML mapping is defined element by element (fractions to `m:f`, binomials to `m:f` with `m:type` `noBar` in an `m:d` with parentheses, scripts to `m:sSup`, `m:sSub` and `m:sSubSup`, limits of an operator, a relation or a body marked by `limits` to `m:limLow` and `m:limUpp`, pre-scripts to `m:sPre`, n-ary operators to `m:nary`, matrices to `m:m`, with each column's alignment in `m:mcJc`, or to `m:eqArr` for the matrix of an `aligned` inside a line, delimiters to `m:d`, boxes to `m:borderBox`, cancel strokes to `m:borderBox` with every side hidden and `m:strikeBLTR`, `m:strikeTLBR` or both, phantoms to `m:phant` with `m:show` off and `m:zeroWid`, or `m:zeroAsc` and `m:zeroDesc`, for a phantom of one dimension) and tested with golden files opened in Word.

## 9. Graphics

Graphs and drawings are generated from source as trees of graphic elements, and every visual property of those elements comes from the stylesheet, as for text: the source states geometry and data, the stylesheet states the look. The core provides the primitives and the `#draw` element; plots and other specialised graphics are components that generate the same primitives (§13.3).

### 9.1 Primitives and drawings

The graphic primitives are `path`, `shape`, `arrow`, `label`, `axis` and `group`. `#draw` places them on a coordinate system; every primitive takes `class:` and a label, so stylesheet rules can address it.

```
#draw(unit: 1cm)[
  #shape(rect((0, 0), (3, 1.5)), class: "block")
  #arrow((1.5, 1.5), (1.5, 3), class: "force", label: $R$)
  #arrow((1.5, 0), (1.5, -1.5), class: "force weight", label: $W$)
] <fig:fbd>
```

```
arrow.force  { stroke: 1.2pt $ink; head: stealth 5pt; label-side: right; }
arrow.weight { stroke-color: $accent; }
shape.block  { fill: $paper-tint; stroke: 0.6pt $ink; }
```

### 9.2 Graphic properties

| Group | Properties |
| --- | --- |
| Stroke | `stroke` (shorthand), `stroke-width`, `stroke-color`, `dash`, `line-cap`, `line-join` |
| Fill | `fill`, `opacity`, `hatch` |
| Symbols and arrows | `symbol`, `symbol-size`, `head`, `tail`, `head-size` |
| Labels | `font`, `font-size`, `label-position`, `label-side`, `label-gap` |
| Size | `width`, `height`, `aspect` |
| Palette | `palette`: a list of tokens assigned in order (`:nth`) |

A colour-blind-safe or greyscale palette is one token change, and a greyscale variant for photocopying is one `@variant` block.

### 9.3 Text and math in graphics

- Labels are typeset by Folio in the document's fonts and with the math engine, so they match the surrounding text.
- Labels avoid each other and the drawing: each tries a small set of positions around its anchor and takes the first free one; a label that cannot be placed is reported.

### 9.4 Rendering and export

- Graphics become vector scenes in fragments: native paths in PDF, display lists in live views. Nothing is rasterised.
- Each graphic is memoised as a unit, and data files are tracked inputs.
- DOCX and PPTX receive graphics as SVG with a PNG fallback (`export-as: image`, the default). Native, editable Office shapes and charts (`export-as: native`) are planned; the target-mapping extension point already allows a component to supply them.
- Alt text is required under `--strict-a11y`; generators can supply a text description.

### 9.5 Formatting modes

Geometry and data are content in every mode. In local mode, graphic elements accept overrides like any element (`#arrow(..., override: (stroke-color: tok.warn))`); in strict mode they take only classes and labels.

### 9.6 Editing graphics

In Folio Studio every part of a graphic can be selected, and the inspector shows the rule that styles it. Dragging a point or an arrow end writes new coordinates to content. Dragging a label writes a `label-position` override, which strict mode stores in the overrides stylesheet.

## 10. Animation, dynamic content and inputs

Animation is a sequence of discrete **steps** on a slide, declared in content; how each change looks is a stylesheet property. Each target renders the same steps its own way: PDF as one page per step, PowerPoint as native click-triggered animations, and Folio's live renderer with real transitions and continuous motion. The live renderer also runs dynamic components such as countdown timers, and interactive inputs such as sliders that change the parameters of generated graphics.

### 10.1 Slides and steps

Slides come from `#slide` elements or from a slide-break rule (§11.3). Each slide has steps 1 to *n*.

```
#slide[
  = Projectile motion
  + Horizontal velocity is constant #pause
  + Vertical acceleration is $g$ #pause
  #only("3")[#figure[#image("assets/parabola.svg")]]
  #uncover("3-")[The path is a parabola.]
  #alert("4")[Air resistance is neglected.]
]
```

| Control | Meaning |
| --- | --- |
| `#pause` | Content after it on the slide appears from the next step; its space is reserved from the start, as in Beamer |
| `#only("2-4")[...]` | Present only on those steps; takes no space otherwise |
| `#uncover("3-")[...]` | Space reserved on every step; visible from step 3 |
| `#alert("4")[...]` | Emphasised on those steps; the stylesheet decides how |
| `steps:` field | Any element accepts it, with `uncover` semantics |
| `reveal` | On a list, as a field or a style property (`list.build { reveal: true; }`): items appear one per step, with space reserved |
| `on-step(n)` | Starts an `#animate` or a dynamic element such as `#countdown` on step *n* |

- **Step grammar**, as in Beamer: a single step `3`, ranges `2-4`, open ranges `2-` and `-3`, and lists `1,3-4`. The grammar is the same everywhere: quoted in content (`"2-"`), bare in selectors (`:step(2-)`).
- **Pause counter**, as in Beamer: it starts at 1. `+` stands for the counter's current value and then advances it by one; `.` stands for the value used by the most recent `+`. `#pause` advances the counter. Two consecutive `#uncover("+-")` therefore appear on steps 1 and 2, and a list with `reveal: true` behaves as if each item had `steps: "+-"`.
- **Numbering steps**: the Sequence stage (§2.1) resolves all step specifications of a slide in document order, after styling. `reveal` may not be set in `:step` rules.
- **Step count**: the highest step named by `#pause`, `#only`, `#uncover`, `#alert`, `steps:` fields, `on-step(n)` starts and revealed items. `:step` rules cannot add steps; a `:step` rule naming a step beyond the last is a warning.
- **Page labels** in PDF: a slide with several steps gives pages 4a, 4b, … (after 4z come 4aa, 4ab, with a lint above 26 steps), and a one-step slide is labelled 4. Sample pages of live regions (§10.6) follow the last step as 4-s1, 4-s2, …; they are not steps.
- Steps never affect numbering.

### 10.2 How changes look

The look of a change is styling, through the animation properties and the `:step(...)` pseudo-class:

```
slide                { transition: fade 300ms; }
list > item          { entrance: fade 250ms; }
figure.reveal        { entrance: wipe(from-left) 400ms; }
alert                { emphasis-effect: color($accent); }
arrow.force:step(3-) { stroke-color: $accent; }
```

- **Paint or layout.** Every property is declared paint-only (colours, opacity, stroke colour, stroke width inside graphics) or layout-affecting (sizes, spacing, `display`). A `:step` rule that sets only paint properties keeps the slide's layout; one that sets a layout-affecting property makes that step a distinct layout.
- **Two layout tests.** This property test decides which steps share a layout in Folio's own layout (and so in PDF and the live renderer); the geometric test of §10.4 decides which steps PowerPoint can show on one slide.
- **Effects** are render transforms and count as paint: appear, fade, wipe, fly-in and zoom for entrance and exit; colour change, bolding, growing and pulsing for emphasis; motion along a path. Because they are paint, state rules may use them too (`state-effect`, §13.4). The vocabulary was chosen because PowerPoint has native equivalents; the live renderer implements the same vocabulary, and PDF shows only the resulting states.

### 10.3 Continuous animation

A drawing can depend on a time parameter, passed as a function argument in code mode:

```
#animate(from: 0s, to: 2.4s, duration: 4s, start: on-step(2), t => [
  #draw(unit: 1cm)[
    #path(trajectory(u: 12, angle: 50deg, until: t), class: "trajectory")
    #shape(circle(position(u: 12, angle: 50deg, at: t), 0.15), class: "ball")
  ]
])
```

- **Starts**: `on-step(n)`; `on-click`, a click on the element itself (not the click or key that advances steps); `on(<label>)`, when the labelled button is pressed; or `manual`, from the presenter view or the start key (§10.5); pausing is separate, by the pause key. The core evaluates every start condition and delivers a single `Triggered(cause)` event (§10.5). `#animate` and dynamic elements accept `retrigger: restart | ignore` (default `restart`) for what a repeated trigger does.
- **Live**: drawn at the display frame rate. Parts that do not depend on `t` are memoised. A browser client of `folio present` receives the animated group once, with either a table of sampled positions or the compiled time function, so the server sends only events, never frames.
- **PPTX**: a pure translation becomes motion paths. PowerPoint moves a shape along a path at a uniform speed measured in fractions of the slide's width and height, not in points, so a single path reproduces the trajectory but not its timing. The writer splits the motion into segments of equal duration, chained with "after previous", each written relative to the shape's original position. Because PowerPoint's motion is predictable, it uses the fewest segments that keep the shape within 1pt of its true position throughout. The deviation falls with the square of the number of segments: a projectile across two thirds of a 16:9 slide needs 16 (§16.2). Anything else shows its final state.
- **PDF**: the final state.
- Animation whose parameters come from inputs must sit inside a live region (§10.6).

### 10.4 Rendering per target

| Aspect | PDF | PPTX | Live |
| --- | --- | --- | --- |
| Discrete steps | One page per step (labels in §10.1). `slide { animation: flatten; }` in a variant's stylesheet gives one page per slide in its final state, for handouts; `#only` content absent from the final step is then dropped with a lint unless it has `handout: keep` | Click-triggered build sequence | Steps on click, key or clicker |
| Layout | Each distinct layout once | One slide per distinct layout | All step layouts of the current and next slide precomputed |
| Effects | Not shown | Nearest native preset, with durations | As specified |
| Slide transitions | A PDF page transition on the first page of each slide only. Most classroom viewers ignore it, and the rest play it only in full-screen or presentation mode (§16.2), so step pages must read correctly without it | Native transitions | As specified |
| Continuous animation | Final state | Motion path or final state | Real time |
| Dynamic elements and inputs | Static fallback and sample pages (§10.5, §10.6) | Static fallback and sample slides | Live |

**PowerPoint mapping.** PowerPoint animates whole shapes or whole paragraphs, and shows and hides objects without reflow. Two steps have the same layout when every box present in both has the same position and size; boxes that only appear or disappear become native entrance and exit effects. For each step change the writer uses, in order: a native effect on a whole shape or paragraph, including PowerPoint's colour-change emphasis effects; for a paint change with no native effect (such as stroke width or dash), a swap between two copies of the shape, the old one exiting as the new one enters; and otherwise a split into consecutive slides that look like one animated slide. Steps on part of a paragraph, and steps that move or resize boxes present in both, therefore split. Graphics reach PPTX as pictures (§9.4), so a paint change inside a drawing, such as `stroke-color` on one arrow, is a swap between two pictures of the whole drawing, not a colour-change effect.

### 10.5 Live renderer and dynamic components

`folio present` and the presentation mode of Folio Studio run the `live` target: a full-screen view with a presenter view (notes, next step, elapsed time), keyboard and clicker navigation, a pointer, and a blank-screen key. Presenter and audience windows share one state.

A **dynamic element** is an instance of a component element with runtime behaviour, such as a countdown or a slider. Its component implements the Runtime behaviour extension point (§3.2) through an object-safe interface with serialised state, which can also be expressed for WebAssembly:

```rust
trait RuntimeBehaviour {
    /// Static declaration: named states and published values with type, unit, range and default.
    fn signature(&self, fields: &Fields) -> RuntimeSignature;
    fn init(&self, fields: &Fields) -> StateBlob;                 // serialisable bytes, Eq
    fn on_event(&self, state: &mut StateBlob, event: &Event);
    fn tick_rate(&self, state: &StateBlob) -> Option<Duration>;   // None: no ticking
    fn view(&self, state: &StateBlob) -> View;                    // current values and state
    fn fallback(&self, fields: &Fields, target: Target) -> Fallback;
}

enum Event {
    StepEnter, StepLeave, SlideLeave,
    Pointer { kind: Down | Move | Up | Click, pos: Point },       // in the element's box coordinates
    Key(Key),                                                     // to the focused element only
    Tick(SessionTime),
    Input { name, value },                                        // an input bound with bind: changed
    Triggered(Step | Click | Label | Presenter),
    Control(Pause | Resume),                                      // presenter view or pause key
}
```

- **Signature**: declares the element's states, its published values with their types, units, ranges and defaults, and whether it accepts `Control`; a value's default is the one `view` reports for the state returned by `init`. The compiler uses the signature to type-check `bind:`, to check that every state fits the reserved size, and to sample bound values in overflow checks (§10.6). Static targets show the defaults.
- **Inputs**: a dynamic element may bind inputs and other elements' published values with a `bind:` field, as a live region does (§10.6); each change of a bound value arrives as `Input`.
- **Pointer input** is delivered only to the element under the pointer (or to the element that captured it on `Down`, until `Up`), in its own box coordinates; this is how sliders are dragged and buttons pressed.
- **Keys** are delivered only to the focused element (a focused input, or a dynamic element given focus by Tab or a click).
- **Presenter commands** are not keys and act on the current slide. The *start key* (or the presenter view's start button) sends `Triggered(Presenter)` to every waiting `manual` element; when none is waiting, it acts as the pause key. The *pause key* (or the pause button) flips the slide's paused flag and sends `Control(Pause)` or `Control(Resume)`, matching the flag, to every dynamic element whose signature accepts `Control`; the core also holds or resumes the clock of the slide's `#animate` timelines. Starting one element never pauses another. An element is waiting if its start is manual and the core has not yet delivered Triggered to it; the core tracks this itself, which also covers #animate timelines with a manual start.
- **Styled, not drawn**: `view` publishes the current values (such as the remaining time) and state (`running`, `warning`, `expired`); the element's template and the stylesheet turn them into content. State rules may set paint properties and effects only (§3.5).
- **No reflow**: a dynamic element occupies a reserved box, like a live region. The `reserve` property (§5.2) takes `auto | <size> | <string>`. A string is measured in the element's computed font. `auto` (the initial value) renders the element's template in each declared state at the extremes of its published values and takes the largest box; for a `#live` region, which has no signature, `auto` takes the largest box found by the overflow check. In each dimension the box is the larger of `reserve` and the element's own sizing properties, such as a slider's `width`. The compiler checks every declared state against the box, so updates repaint one box.
- **Triggers**: the core evaluates start conditions (§10.3) and delivers `Triggered` with its cause to the triggered element. `on-step(n)` fires when step *n* is entered moving forward, but not while the element is running or paused, whatever `retrigger` says; so stepping back, or leaving the slide and returning, does not restart a running timer. For `on(<label>)` the core watches the labelled element's published press count, so components never read each other's state; a labelled element whose signature publishes no press count is a compile error. What a repeated trigger does otherwise is set by `retrigger`.
- **Hidden targets**: `on(<label>)` and `bind:` that refer to an element hidden in the current variant follow §4.5 (an error in strict mode, a warning otherwise); outside strict mode the trigger never fires and the bound value stays at its default.
- **Leaving a slide** sends `SlideLeave`; dynamic elements keep their state and keep running unless their component stops them (a countdown keeps counting).
- **Clock**: `Tick` events carry the session clock time, so behaviours never read a clock themselves; this is what makes replay exact.
- **Reading runtime values**: a live region binds published values with `bind:` (§10.6) and is re-evaluated on each change of a bound value, at most ten times per second; smooth motion uses `#animate` time functions instead.
- **Budget**: if an update misses its time budget (one frame in process), the last good rendering stays on screen and the presenter view shows a warning.
- **Persistence**: state is kept across recompiles, keyed by node identity, so editing a slide during a lesson does not reset a running timer.
- **Reproducible**: state is driven by an event log (ticks, pointer input, keys, input changes, triggers, controls); replaying the log reproduces a session. Files never depend on runtime state.
- **Fallbacks**: in PDF, DOCX and PPTX a dynamic element renders its static fallback. The `fallback` property in the stylesheet takes precedence over the component's default.

### 10.6 Interactive inputs

Inputs let a live slide change the parameters of generated content: dragging a launch-angle slider redraws a trajectory and recomputes the range.

```
#slide[
  = Range of a projectile
  #slider("angle", label: [Launch angle], min: 10, max: 80, step: 1, value: 45, unit: "deg")
  #slider("speed", label: [Launch speed], min: 5, max: 25, step: 0.5, value: 12, unit: "m s^-1")

  #live(reserve: (100%, 7cm), samples: ((angle: 30), (angle: 60)), (angle, speed) => [
    #plot(x: (0, 70, "x", "m"), y: (0, 35, "y", "m"))[
      #series(fn: x => height(x, u: speed, angle: angle), domain: (0, range-of(speed, angle)))
    ]
    Range: $R = qty(range-of(speed, angle), "m", digits: 3)$
  ])
]
```

**Inputs and binding**

- Inputs are dynamic elements of the inputs component (§13.5): `slider`, `stepper`, `toggle`, `choice` and `button`. Values are numbers with an optional unit, booleans or choices; a `button` publishes its press count.
- A live region's content is a function whose parameters name inputs in scope. Published values of other dynamic elements are bound explicitly: `#live(reserve: (6cm, 2cm), bind: (left: <timer:task>.remaining), left => [...])`, and the binding is type-checked against the element's signature (§10.5). A parameter that names neither an input nor a `bind:` entry is a compile error, and there is no other way to read an input.
- The `reserve` field of `#live` sets the `reserve` property (§5.2) for that one region; it is layout data, so it is allowed in strict mode.
- **Scope** is lexical: the enclosing `#slide`, or an `#inputs` element of the inputs component inside a `#slide`. In 1.0 inputs are valid on explicit `#slide` elements only (§16.1); an input on a slide produced by a slide-break rule is a compile error. Two inputs with the same name in one scope are a compile error.
- **Hidden inputs**: while an input is hidden, in the variant or on the current step, regions see its default, except on the sample pages of static targets, where a sample's values apply (Static targets and accessibility, below). The input keeps its own value, which applies again once it is shown. Values persist across recompiles, keyed by scope and name.

**Live regions**

- **Sealed**: a live region may contain inline and block content, math, graphics, plots and nested animation. It may not contain floats, notes, footnotes, labels, counters, headings that appear in the outline, citations, running marks or step controls. References from inside resolve once against the static document, and outer selectors using `:has`, `+` or `:nth` treat the region as opaque. `:step` rules do apply inside it, so its rendering depends on both input values and step.
- **Update path**: on an input event, the region's own sub-pipeline (Evaluate, Style, Layout of its subtree) runs with the inherited style, variant, step and references frozen, and repaints only the reserved box. Renderings are kept in a bounded cache per region (256 by default), keyed by input values, bound values and step. Dragging is coalesced to the display frame rate.
- **Overflow check**: the compiler renders the region at every step where it is visible, for every combination of these values per input:
  - continuous inputs, and bound values such as `remaining` (ranges from the signature): minimum, default, maximum, the sample values, and nine evenly spaced values;
  - discrete inputs (steppers, choices, toggles): every value if there are at most nine, otherwise as continuous;
  - bound press counts: 0 to 8.

  An input hidden on a step is held at its default for that step; in addition, each sample page is checked exactly as it is printed. When the combinations exceed 4,096 renderings, the compiler instead checks every sampled value of each input with the others at their extremes and defaults. The check is reported as partial in that case, and whenever the region uses randomness. `overflow: error` (the default) makes detected overflow a compile error; `clip` and `shrink` accept it. At runtime, overflow that the check missed is clipped and shown as a warning in the presenter view.
- **Randomness**: random functions inside a region are seeded by the region seed and the press count of any bound button, so a new press gives a new draw and cached renderings stay correct. The region seed derives from the region's label or source position and can be set with `seed:`; static targets use press count 0.

**Live clients**

- The server (Folio Studio's core, or `folio present`) owns input state. Browser clients send input events with sequence numbers; the server drops responses to superseded events and broadcasts new display lists to every window.
- The one-frame update target applies in process; browser clients add a websocket round trip.

**Static targets and accessibility**

- A live region renders with default values. A variant's stylesheet chooses the static presentation with `live-static`: `samples` (the default) adds a page per entry in `samples` after the last step in PDF (labelled 4-s1, 4-s2, …) and an extra slide per entry in PPTX; `default` shows the defaults only; `grid` shows defaults and samples as small multiples, which suits handouts. Each sample page shows the whole slide as it is at the last step on which that sample's region is visible; the sample's values apply even to inputs hidden on that step, and inputs not named in a `samples` entry take their defaults. When a slide has several live regions with samples, sample pages are numbered across all of them in document order, one page per entry, with the other regions that are visible at that step at their defaults. Input controls render as captions such as *Launch angle: 45°*.
- Inputs are keyboard-operable and appear with their roles and values in the accessible mirror; region updates are announced politely; each PDF sample has its own alt text, generated from the plot's description.

### 10.7 Editing animation and inputs

Folio Studio shows a step strip under each slide. Choosing a step previews that state; elements carry step badges that can be dragged to another step, and the inspector edits effects (written to the stylesheet, or as overrides in local mode). Inputs are live in the page view: dragging a control's thumb or using its keys operates it, while clicking its label or frame, or Alt-clicking anywhere on it, selects it for editing ranges, defaults and samples.

## 11. Output targets

PDF and live are fixed-layout targets rendered from Folio's fragments. DOCX and PPTX are reflowable targets rendered from the styled tree: every rule with an `export-name` becomes a real Word style or a PowerPoint layout, so documents can be restyled in Office without direct formatting.

### 11.1 PDF

- Written with `krilla`, which provides tagging, PDF/UA-1, PDF/A, font subsetting and ICC colour handling, and which Typst's PDF export also uses; PDF 1.7 by default, PDF 2.0 optional.
- Font subsets with ToUnicode maps, so text is searchable and copyable (§2.5).
- **Page size**: a side of a PDF page is 3pt to 14,400pt (200in), PDF 1.7's limit. A `page-size` outside it is clamped to it, with a warning at the declaration. Layout uses the clamped size, so every target laid out by Folio has the pages of the PDF.
- Images: JPEG passed through; PNG, WebP and GIF decoded and Flate-compressed; an image whose file is a JPEG is shown turned or mirrored as its Exif `Orientation` says, so a phone's photograph appears as the phone showed it: its natural size is that of the image turned, the PDF writer draws its stored pixels through the matching matrix, and the preview and page images turn them alike (the preview's viewer by the orientation the display list sends, never by the browser's reading of Exif data) (D-603-1); SVG converted to native vector paths (via `usvg` and `krilla-svg`); filters are drawn as images, which `resvg` rasterises. The crates of this path are built from patched copies that compute with `libm`, so a figure's paths, transforms, arrowheads and filter images give the same bytes on every platform (§2.4). Pixels are not interpolated, as PDF/A forbids it. An image that the writer cannot decode, though its size could be read, is left out with a warning.
- **Text in SVG images** is set by `usvg` in the faces the project pins (bundled, in its font directory, or locked in `folio.lock`), never a system font it does not lock, so that output does not depend on the machine (§2.4). It takes the families the drawing names where the project has them, else the first family of the document's `font`. Every generic family (`serif`, `sans-serif`, …) and text naming no family resolve to that first family too. A family is found by any name its faces answer to: as stylesheets write it (`New Computer Modern`) or as the faces' name tables give it (`NewComputerModern10`). Names are compared as font lookup compares them, without regard to case or the spaces around them, and the faces whose names compare alike are one family, from which the closest weight, style and stretch is chosen. The PDF writer and the preview match names alike. A character none of those faces has falls back to the first pinned face that has it. Fallback tries the faces of the document's `font` first, in its order, and a face ranks by any of its names. A character that is not drawn gives a warning at the image: no pinned face has it, or its text names no pinned family and the document's first `font` family is not pinned either. Faces that can draw in colour (`COLR`, `CBDT`, `sbix` or `SVG ` tables) are left out, as the crate that draws their glyphs turns them with the platform's trigonometry. A family the drawing names or the document's `font` holds that only colour faces answer to, by any of their names, gives a warning at the image. The warning names the family as it is first written; a later name whose faces have all been warned of gives none. The text is drawn as outlines, not text of the PDF: the figure's alt text carries its meaning. The preview and page images draw it the same way, in the same faces (§12.2).
- **Alt text**: each image is a `Figure` structure element with its `alt` text as its alternate description. PDF/UA-1 requires one, so a document with a title and an image without `alt` is written without claiming PDF/UA-1, with a warning at the image, as for a heading without text (below). Under `--strict-a11y` it will be an error. A `figure` is a `Div` that holds its body and its `Caption`.
- **Formula alt text**: each formula is a `Formula` structure element whose alternate description is a linear reading of its evaluated math tree, never its source, so that comments, script code and what another variant shows do not reach it (§6.4). It reads as native math is written: atoms as they are set, with spaces between them but none inside delimiters or before punctuation (`v = u + a t`, `f(x)`); fractions as `num/den` and attachments as `base_sub^sup` with primes as `'`, a part of more than one atom in parentheses (`(m v − m u)/t`, `x_(i + 1)^2`); n-ary operators as their symbol with their limits (`∑_(i = 1)^n`), with a space between a fraction or attachment and an opening that follows it (`1/2 (a + b)`); every other construct as the native function that makes it (`sqrt(x)`, `vec(F)`, `tilde(x)`, `mat(1, 2; 3, 4)`, and `mat(delim: "|"; 1, 2; 3, 4)` for other delimiters), an accent without a native name as `accent(x, ^)`; numbers and quantities as they are set, in the number format of their text, without digit-group separators (`9.81 m s^(−2)`, and `9,81` in Polish); and lines separated by `; `, without labels or alignment points. A reading longer than 16 KiB is cut short with `…`. LaTeX input reads the same way, since it gives the same tree.
- **PDF figures** are placed as form XObjects through krilla's PDF embedding, which keeps their vectors, fonts and text but drops their annotations and tags. A figure whose cross-reference table is broken where its page reaches is read as the reader repairs it, before it is embedded, so that every object reads the same throughout the embedding; objects the repaired table cannot find are left out. When a PDF/A or PDF/UA level is requested, krilla refuses embedded pages, because it cannot check them: the page's own marked content nests inside Folio's tags, which PDF/UA forbids, and its fonts and colours need not meet PDF/A. Under those levels Folio converts the figure to vector paths (through `hayro-svg` and the SVG path above), so its text becomes outlines and its alt text carries its content; its calibrated colour, shadings and calculator functions are computed with `libm`, and its Lab, ICC-based and CMYK colour and JPEG 2000 images through patched copies of `moxcms` and `hayro-jpeg2000` that compute the same on every CPU (§2.4). A figure whose PDF version is newer than the output's is converted the same way, with a warning (§16.2).
- **Navigation**: bookmarks from headings, nested as their sections are. Each label the variant shows is a named destination of the same name (`fig:ball`), at the top left corner of its element's first box, so other documents can link to it too; an equation line's label goes to its equation. Each reference is a link to its label's destination, over the text it shows, with an annotation on each line it spans; it is a `Link` structure element that holds its annotations and its text, with the text as the annotation's alternative description, as PDF/UA-1 asks: its words with plain spaces, or the label where it has none. A reference that does not resolve links nowhere.
- **Page labels**: a prefix and a number written as arabic, roman or letters (i, ii, 1, 2; 3a, 3b for animation steps and 3-s1 for sample pages, §10.1). Letters count on past *z* as *aa*, *ab*, which PDF's own letter style cannot write (it gives *aa*, *bb*), so those labels are written as prefixes. Labels are written, for every page, only when some page's label differs from its plain number, as viewers show plain numbers without labels. Until named page masters (§7.1) are laid out, every page has its plain number; choosing roman front matter waits for them.
- **Slides**: step pages and page transitions as §10.4. krilla 0.8 cannot write page transitions (§16.2).
- **Tagging from the first version**: the structure tree is built from the semantic tree. Targets: PDF/UA-1 on PDF 1.7 from M0, and PDF/UA-2 on PDF 2.0 from M8, which needs krilla features that version 0.8 lacks (§16.2); alt text is required under `--strict-a11y`.
  - Each block of the document is a structure element of its element's standard type: `Sect` for a section, `P`, `L` with `LI`, `Lbl` and `LBody`, `Caption`, `Note`, `Code`, and `Div` for an element without one, such as most components' elements. A list item's markers, set at the start of its first paragraph or beside a display that starts it (§4.5), are its `Lbl`, before its `LBody`; an item of a term list has its term as its `Lbl` instead. The markers that layout sets beside a display starting an element are never part of the display's `Formula`: a list item's are its `Lbl`, and any other element's a `P` before the display. Nor are an equation's numbers (§8.2): they are read after the `Formula`, as content of the element around it where that holds text (a paragraph, a table's cell, a heading), else in a `P` of their own right after it; in a `Figure`, whose alternate description stands for all it holds, they are its content, as the formula is. A footnote's note is a `Note` in the paragraph its anchor is in, right after the anchor's marker, which is a `Reference` there (a marker in a link's text stays in its `Link`, and the note follows the text around it); what is left of a note on a later page, drawn in the body, continues the same `Note` and its paragraph. Text that an element holds directly where PDF expects none, as in a `Div`, goes in a `P`. A heading is `H1` to `H6` by the sections around it, so levels never skip, whatever levels the source writes. A heading's text, its title and its bookmark's, is the text of its paragraphs with each inline formula as its alt text (above) and each image as its `alt` text, as is the document's title in the metadata, read from the title as it is shown or, where it is not shown as the title part, from the `title` field in the same way, in the language and number format of the document's root, without notes and without what render templates add; a heading that shows content, in itself or in a `Formula` or `Figure` inside it, but has no text is a heading without text, at the heading, whether the build is checked or written. Glyph runs are marked content of the element whose box holds them; the backgrounds and borders of boxes are artifacts. A row broken across pages (§7.4) draws each cell's part on the page it is on, so the content stream reads such a row page by page: a later cell's content on the first page comes before what is left of an earlier cell on the next. The structure tree holds each cell's content whole, in the order of the cells, and is the reading order that assistive technology follows.
  - A hyphen that a line break inserts has the actual text U+00AD, and one that a line repeats (§7.2) has none, so a hyphenated word is extracted whole.
  - PDF/UA requires a document title. A document without one is written tagged, without claiming PDF/UA-1 and without a warning, as a title is optional. A document with a title that still cannot claim PDF/UA-1, such as one with a heading without text, is written the same way, with a warning that says why.
- **PDF/A** (after 1.0, §15): PDF/A-2u (or PDF/A-2a together with PDF/UA-1) on PDF 1.7, and PDF/A-4 or PDF/A-4f with PDF/UA-2, each with the required OutputIntent and ICC profile. PDF/A-2 and base PDF/A-4 (ISO 19005-4:2020) accept only PDF/A files as embedded files, so the MathML associated files of §8.3 need PDF/A-4f, which Folio offers as a separate conformance level. Under base PDF/A-4 they are omitted and the MathML structure elements remain (§16.2).
- **Colour**: stylesheet colours are sRGB; after 1.0 (§15), `color-space: cmyk` with an ICC profile (such as FOGRA39) prepares files for commercial print.

### 11.2 DOCX

Styling goes into `styles.xml`, `numbering.xml` and the theme; body content carries style references. Direct formatting appears only for content overrides in local mode (§5.4) and for properties with no Word style equivalent, which the export report lists.

**Style mapping.** Stylesheet rules form a cascade with selectors, and Word styles form single-inheritance chains, so rules are not mapped one by one. The writer groups paragraphs by *(export-name, computed-style signature)* and makes one Word style per group. The most common signature for an export-name gets the plain name ("Question"). Each other signature becomes a style ("Question 2") that is `basedOn` the main one and records only its differences, so restyling the main style in Word changes every instance except the properties a variant overrides. The main style is `basedOn` the style of its nearest exported ancestor.

| Folio concept | DOCX representation |
| --- | --- |
| Text defaults and tokens | `docDefaults`; tokens mapped explicitly to the theme's 12 colour slots and 2 fonts (`@export theme { accent1: $accent; major-font: $heading-font; }`) |
| Headings, questions, lists | Multi-level lists in `numbering.xml`, linked to their styles. Where a numbering group leaves gaps (Question 4 after Question 2 in the exam), the writer starts a new list instance (`w:num`) at each gap, with a start override (`w:startOverride`) for the gapped level and every level above it, so numbers match Folio's at export. A start override holds for its whole instance, so the instance that follows a gap in a lower level (part 4(c) after 4(a)) ends at the next item of a higher level, which starts another instance. An item inserted later in Word at the end of an instance continues it without renumbering across the gap; one inserted at the start of the instance after a gap takes that instance's start number and shifts the rest. The paragraph-level numbering reference this needs is direct formatting and is listed in the export report |
| Figure, table and equation numbers | `SEQ` fields. Numbers such as Figure 2.1 are a `STYLEREF` field to the numbered heading level followed by `SEQ` with a chapter switch (`\s 1`), which restarts at each such heading. Each gap adds a reset switch (`\r n`) |
| Page masters | Sections with page size, margins, and first, odd and even headers and footers |
| Tables | Tables with named table styles; header rows repeat |
| Floats | Anchored drawings positioned relative to the margin |
| Wrap floats | Anchored drawings with square wrapping |
| Margin notes | Anchored text boxes in the margin, in a named paragraph style (default); comments or footnotes on request |
| Component elements | The component's DOCX mapping, or the generic template export of §5.3 |
| Cross-references, contents | Bookmarks with `REF`, `PAGEREF` and `TOC` fields; Folio's page numbers are the cached results, and `updateFields` makes Word offer to refresh them |
| Math | OMML (§8.3) |
| Animation, dynamic content, inputs | Final state, static fallbacks and input captions |

With `docx-template: "school.dotx"`, styles that already exist in the template (matched by `export-name`) are reused, and a mapping report lists where each Folio style landed.

### 11.3 PPTX

**Slide segmentation.** Slides come from explicit `#slide` elements or from a slide-break rule in the slide variants' overlay, so that PPTX, the live renderer and PDF handouts segment a document the same way:

```
@variant slides, handout {
  document         { slide-break: heading[level=2], slide; }
  heading[level=1] { slide-layout: "Section Header"; }
  heading[level=2] { slide-role: title; }
  figure           { slide-role: picture; }
  sidenote         { slide-role: notes; }          // speaker notes
}
```

**Masters and layouts** are defined in the stylesheet and become a `slideMaster` with typed placeholders in its `slideLayout`s:

```
slide-master "Akademeia" {
  slide-size: 16:9; background: $paper;
  title  { font: "Source Sans 3"; font-size: 32pt; color: $accent; }
  body   { font: "Source Sans 3"; font-size: 20pt; bullet-levels: 3; }
  footer { content: field(doc.title) " · " slide-number(); }
}
slide-layout "Title and Content" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 90%, 70%); }
```

- **What restyles from the master**: PowerPoint has no named paragraph, character or shape styles. Only text in placeholders follows the master's text styles; colours and fonts everywhere follow the theme. Folio puts as much as possible into placeholders, and gives other content the theme's object defaults for shapes and text boxes where possible, formatting it directly with theme colours and fonts otherwise.
- **Slide fitting**: to handle overflow, Folio lays out each placeholder's text at its size with the master's styles. This estimates PowerPoint's line breaking, so a margin applies (`slide-fit-margin: 5%`). `slide-overflow` then splits the slide, shrinks the text (`normAutofit` with the computed scale) or reports an error.
- **Animation**: steps become the slide's timing and build sequence, following the mapping order of §10.4 (native effect, shape swap, slide split).
- **Templates**: `pptx-template: "school.potx"` reuses an existing master and its layouts, matched by name.

### 11.4 Live

The live target renders slides and pages from fragments as display lists, in Folio Studio and in browser windows served by `folio present`. It is the only target with transitions, continuous animation, dynamic elements and interactive inputs (§10.5, §10.6).

### 11.5 Fidelity

| Aspect | PDF | DOCX | PPTX | Live |
| --- | --- | --- | --- | --- |
| Text and structure | Exact | Exact | Exact within slide segmentation | Exact |
| Named, editable styles | Not applicable | Yes | For placeholder content | Not applicable |
| Line and page breaks | Exact | Word decides | PowerPoint decides within placeholders | Exact |
| Float positions | Exact | Approximate (anchored) | Approximate | Exact |
| Margin notes | Exact | Anchored text boxes | Speaker notes or callouts | Exact |
| Math | Exact | Editable OMML | Editable OMML | Exact |
| Animation | Pages per step | Final state | Native animations, shape swaps or split slides | Full |
| Dynamic components and inputs | Fallback and samples | Fallback | Fallback and samples | Full |

## 12. Tooling and Folio Studio

All tools are front ends to the same library: the command line, the browser preview, the language server and the Folio Studio desktop editor build documents identically when their compiler version matches the project's pin (§2.4).

They show the same diagnostics. A diagnostic has a severity, an optional code naming its lint (`override-literal`), a message, a primary span, secondary spans with their own messages, hints, and quick fixes as source edits. Spans stay span numbers (§2.3) until a front end shows them: the command line renders them with source excerpts, or writes them as JSON with `--diagnostics json`, and other front ends receive them as JSON with paths, byte ranges, lines and columns. The JSON document of the command line is versioned and described in `docs/diagnostics-json.md`; programs, such as AI coding agents (§15), read it instead of the excerpts. It is one document, written when the command ends, with a `version`, the diagnostics, and each build with what became of its output (written, skipped, none or failed). New fields may appear in it without a new version; removing or renaming a field, or changing its meaning, raises the version.

### 12.1 Command line

| Command | Purpose |
| --- | --- |
| `folio new <template>` | Create a project from a template or package |
| `folio build [--variant v] [--versions v] [--target t] [--today date] [--strict] [--diagnostics human\|json]` | Build outputs; all declared variants by default |
| `folio watch` | Rebuild incrementally and serve the live preview |
| `folio present` | Run the live presentation with presenter view |
| `folio check [--variant v] [--versions v] [--target t] [--today date] [--layout] [--leaks] [--report overrides] [--diagnostics human\|json]` | Diagnostics without output |
| `folio fmt [--check] [--diagnostics human\|json]` | Canonical formatting of `.fol` and `.fsty` files |
| `folio promote <file:line[:column]> [--class name [--sheet file]]` | Move a local override into a stylesheet |
| `folio query <selector>` | Print elements as JSON, such as all questions with their marks |
| `folio components` | List available components, versions and the targets they support |
| `folio fonts lock [family…] [--update]` | Lock the system fonts a project uses in `folio.lock` and store them in the font cache (§2.5) |
| `folio lsp [--root dir]` | Run the language server over standard input and output (§12.3) |
| `folio toolchain install [version]` | Install a compiler version into the local toolchain cache; builds run the version pinned in `folio.toml` (§2.4) |

- A command works on the project whose `folio.toml` is in the current directory or the nearest directory above it, or in the directory given with `--root`.
- `folio build` takes every file of the project except hidden ones, the font directory and the files its builds write. It reads the `.fol` and `.fsty` files at start; any other file is read the first time a build names it (an image, a data file, a bibliography), and from then on its changes are tracked. A folder or a large file that no build names costs only its directory entry. There is no setting for this (decision recorded: D-342-1 = A, read on demand). It follows symbolic links only to files and directories inside the project. Sources are read as UTF-8. A `.fol` or `.fsty` file that is not UTF-8, cannot be read, or is a link that leads out of the project is not taken, and a build that names it reports an error there that says why, not that the file is missing. `--variant`, `--versions` and `--target` may be repeated, and narrow the builds the manifest declares; a variant or version the manifest does not declare is an error (`--versions` is plural because `--version` prints the compiler's version). `--today` sets the date that scripts see as `today` (§4.4), in place of `project.today`. `--compiler current` is described in §2.4.
- Diagnostics go to standard error with source excerpts (§12). With `--diagnostics json`, `folio build` writes instead one JSON document to standard error when it ends: its diagnostics and what became of each build's output (`docs/diagnostics-json.md`). `folio check` takes the same flag; its document lists each build it checked with the status `checked` and no path. A build with errors writes no output, so a file in `out/` is always from a build without errors; outputs are replaced whole, through a temporary file whose name no other write uses. Writes follow symbolic links only to directories inside the project, and an output whose directory a link would place outside it is an error; a link at an output itself is replaced by the file. An output is never written over a file that a build of the same run read or tried to read (`Compiled::files`: a source, a data file or an image), by its path compared without regard to ASCII case or through a link to a directory; that is an error, and `folio check` reports it too. No file at the output path of any declared build is an input of the project, whichever builds a run builds: a build that names one, as an import, an image (in content or in a render template) or data, under its own path, through a link or, where the file system ignores letter case, in another case, is an error at the reference that says the file is an output of the project and which build writes it, in `folio build`, `folio check` and `folio watch` alike, so that a narrowed run, a build that stopped early and an output written in an earlier revision of `folio watch` cannot hide it (decision recorded: D-369-1 = B). The exit status is 1 when any build has errors, and 2 when the command line cannot be run. A reader that closes standard error or standard output early, as `head` does, changes nothing but what is written: the command writes nothing more to that stream, finishes, and exits with the same status. 101 means only a crash.
- `folio check` reads the project and chooses builds as `folio build` does, with the same `--variant`, `--versions`, `--target`, `--today`, `--root` and `--compiler`, and runs each build through every stage before Emit: the document is laid out, and for PDF the writer checks the pages without writing them. It reports the diagnostics that `folio build` reports, including an output path that leaves the project or runs through a link out of it, and writes and creates nothing; the exit status is the same. Only what writing itself finds is missing: an error of the PDF writer, such as a font it cannot subset, a reason not to claim PDF/UA-1 that the writer's check does not foresee, and a file system that refuses the write. `--layout` adds the softer layout diagnostics that both commands otherwise leave out (§7.9). `--leaks` adds the leak check of §6.4 to every build it checks, which strict mode and CI builds run without it. `--report overrides` also lists the local overrides of the builds it checks (§5.4).
- `folio query <selector>` prints the elements of the project's builds that a selector matches, as one JSON document on standard output (`docs/query-json.md`): each element's name, label, classes, fields, plain text and source location, and the number, counter and counter values that Resolve gave it. It reads the project and chooses builds as `folio check` does, with the same flags, and queries each chosen variant once, at its first target, on the tree the variant shows (§6.2), so a mark scheme's answers are found in the mark scheme only. Each build in the document lists its own diagnostics up to Resolve, and has the status `failed`, with no elements, when its tree could not be made. Diagnostics go to standard error as for `folio check`, or with `--diagnostics json` only into the document; the exit status is 1 when a build has errors and 2 when the selector is not one. Decision recorded: D-74-1 = A. The selector is a stylesheet selector (§5.1) and matches as one, but names elements only, not parts or pages, and its attribute tests compare with literals, since a query has no stylesheet whose tokens an expression could read (decision recorded: D-74-4 = A). It runs the compiler version that `folio.toml` pins (§2.4).
- `folio new <template> [dir]` creates a project from a template in `dir`, by default a directory named after the template: its `folio.toml`, pinned to the running compiler, its content and its stylesheet. The templates are `exam`, a question paper and its mark scheme written with the exam component, numbered alike by a numbering group, and `notes`; `slides` comes with slides (M4). Decision recorded: D-74-2 = A. A template uses only bundled fonts and first-party components, so it writes no `folio.lock` and builds without a network. `dir` may hold other files, but `folio new` writes nothing when it holds a `folio.toml` or any file the template would write, and never replaces a file (decision recorded: D-74-3 = B).
- `folio fonts lock [family…]` locks system fonts in `folio.lock` (§2.5, §4.1): without families, every system face that a build of the project sets text or formulas in; with families, every system face of them, so that a face the project starts to use later, such as the bold, is locked too (decision recorded: D-396-1 = A). It stores each face's file in the font cache, never in the project, whose files may be shared where a font's licence does not allow it, and skips, with a note, a face whose licence forbids embedding, since a PDF cannot use it (decision recorded: D-396-3 = C). A bundled or project family needs no lock, and a family that no font has is an error. It never changes an existing `[[font]]` entry by itself: a face whose installed file no longer has the hash it is locked by is an error that names both hashes, and `--update` locks the installed file instead; an entry for a font that is neither on the machine nor in the cache is kept, and said (decision recorded: D-396-4 = A). When it finds an error it writes nothing. It says what it locked and stored.
- `folio fmt` formats the `.fol` and `.fsty` files that `folio build` reads, in place. It runs the compiler version that `folio.toml` pins (§2.4). It changes only whitespace between tokens, so a formatted file means what it meant. Comments, strings, raw text, equations and the line breaks of prose stay as written, and paragraphs are not reflowed. Stylesheets get a uniform layout; content keeps its lines (decision recorded: D-54-1 = B, stricter layout). The canonical style:
  - Lines end in `\n` and carry no trailing whitespace. Block comments, strings, raw text and equations keep their bytes, line ends included. Whitespace that holds another character than a space, a tab or a line break (a form feed, a no-break space) stays as written.
  - There is at most one blank line in a row. A stylesheet ends with one newline, unless it ends inside a block comment left open. Content keeps the kind of whitespace it starts and ends with (none, a space or a paragraph break), because an included file puts it into the text around the include: a line break stands for a space, a blank line for a paragraph break.
  - A line of code or of a stylesheet is indented two spaces more than the line that opened the innermost bracket still open. Several brackets opened on one line count once. A line that starts by closing a bracket takes the indentation of the line that opened it. The later lines of a declaration, expression or selector are indented two spaces more, except a line that starts with `else`.
  - Other lines of markup keep their indentation, by which list items nest. A line that opens a content block whose markup goes on below it stays exactly as written, since its list markers line up with the lines below.
  - In a stylesheet, each declaration, token definition, import and rule is on a line of its own. A declaration block's `{` ends its line and its `}` starts one; an empty block is `{}`. A blank line separates each top-level rule from what is around it, above the comments on the lines just over the rule. A comment on the line of a declaration or brace stays on that line.
  - Within a line, a run of spaces becomes one, before comments too: columns are not aligned. In markup, spaces that set a column the lines below nest by stay as written: those before the last list, enum or term marker of a line, and those after the comments that start a line.
  - Table rows (§7.4) are the one place where columns are aligned. In a row that is a line of its own, one space separates each pipe from the cell next to it, and a cell of only spaces is written `||`. The rows of consecutive lines with the same indentation and number of cells are aligned: each cell is padded after it to the width of the widest cell of its column, a wide character counting as two columns, and `||` stays where the whole column is empty. A `|---|` line keeps its own spacing and does not divide the rows around it. A row that runs over several lines through a cell's content block keeps its first line as written, and the `]` that closes the block is indented two spaces more than the row.
  - In code and stylesheets, a space follows `,`, `;` and the `:` of a field, declaration or import. In a step list such as `:step(1,3-4)` no space goes before a comma, and the space after it stays as written. A space surrounds `=` in a binding, `=>` and the combinators `>` and `+`, and separates rules. No space goes before `,`, `;` or that `:`, after `(` or before `)`.
- `folio promote` moves the local overrides of the element whose call starts at `file:line`, or the one that starts at `file:line:column`, out of content (§5.4); several that start on the line with no column given is an error that lists their columns (D-71-4 = A). They go into an id rule in the overrides sheet, or with `--class` into a rule for that class in the stylesheet `--sheet` names, by default the first of `project.styles`. It reads the project as `folio build` does, runs the pinned compiler version, and writes the content file and the stylesheet only when every build lays out the same pages; otherwise it reports why and changes nothing. A label it generates is reported.
- `folio fmt` leaves a file with syntax errors as it is, and reports its errors. It replaces a file whole, through a temporary file that takes its permissions and keeps its byte order mark. Hard links to it are therefore detached, and it takes the owner of whoever runs the command. A file that cannot be written to, or that another program changed since `folio fmt` read it, is an error. With `--check`, no file changes: each file that is not formatted is an error with the code `unformatted`, and a fix whose edits format it. In the JSON document, byte ranges count from a file's first byte, a byte order mark included, so a fix applies to the file as it is. With `--diagnostics json`, `folio fmt` writes the document of `folio build` with no builds, and lists the files it rewrote in its `formatted` field. The exit status is 1 when there are errors. The formatter is a library function of `folio-syntax` that answers with text edits. `folio promote`, the language server and Folio Studio's write-back use the same edits for their own rewrites.

### 12.2 Watch and preview

- `folio watch` watches the project, debounces edits (10 ms), recompiles incrementally and serves a preview on localhost, protected by a random session token. An editor may show the preview in a frame beside the source: the token guards it, not a ban on framing. Decision recorded: D-332-1 = A. It previews one build, for PDF: the variant given with `--variant`, which must be built for PDF, or else the first variant the manifest builds for PDF; in a project with versions of a shuffled paper (§6.4), in the version given with `--versions` (one, as the preview shows one; spelled as for `folio build` and `folio check`, §12.1), or else the first the manifest declares. Its diagnostics are those of every version of that variant, merged as `folio check` merges them, so an error only one version gives is shown whichever version is previewed. It writes every build in every version, as `folio build` does, and says which outputs it did not write because their builds have errors. Decisions recorded: D-447-1 = A, D-447-2 = A. It prints the preview's address, which holds the token, and the diagnostics of each revision when they change; `--port` chooses the port, which is otherwise any free one, and `--root`, `--today` and `--compiler` work as for `folio build`: the pinned compiler version runs the command (§2.4). Its world is long-lived and in watch mode, so it may use fonts installed on the system (§2.4).
- Each batch of changes is checked on a thread of its own with a handle of the world; the next batch cancels it through the query database (§2.3), so the preview does not wait for a stale check. Saves that come faster than a check would cancel every one, so once the pages have lagged behind the world for 250 ms, the next batch waits for the running check to send its first pages, or to finish when it sends none: one second at most, and twice as long after each check that the limit cancelled, up to eight seconds, until pages are sent. A file saved in place may be read between its truncate and the end of its write: where the file watcher reports that a file open for writing was closed, as on Linux, a file read while it is still open for writing, or a source that reads empty while the world's text is not, is held until its writer closes it, half a second at most for each save of it and two seconds at most however many saves start meanwhile, so the preview does not show a file half saved. A source emptied on purpose is therefore shown half a second late. A manifest or lockfile that does not parse is not taken: the world keeps the last valid one, and the preview shows its errors with a banner that says the pages follow that version.
- Loading and file tracking live in the library (`folio::loader`), shared by `folio build`, `folio watch` and the language server. The loader reads the files of the project as `folio build` does (§12.1) and maps the paths that file-system events name to updates of the `World`: a path that is gone is removed with everything under it, a directory is read again, `folio.toml` and `folio.lock` are parsed again and replace the world's only when valid, and a change in the font directory or the lockfile reads the fonts again. A file reached through a link inside the project is updated under the link's path too. Outputs are left out by the path they are written to, so a link that leads to one does not make it an input.
- Every build lists the files it read or tried to read, with how it read them: content files, stylesheets, data files (`read`, `json`, `csv`, `toml`) and images. A file named but missing is listed, so creating it rebuilds. `folio watch` rebuilds when a listed file, the manifest, the lockfile or a font changes.
- File ids are freed when a source is removed and given out again, so a long session never runs out of them. Diagnostics are resolved against a snapshot of the files taken with the compilation (`World::snapshot`), which holds no handle on the query database, so the next edit does not wait for it.
- The viewer receives display lists over a websocket and draws them on a canvas with the same renderer as Folio Studio: Canvas 2D, from glyph bitmaps that the server rasterises at the current zoom, each at one of four quarter-pixel offsets (§12.4). After an edit that leaves a page's size and the zoom as they were, the page's new frame never shows text with holes: a glyph at an offset the viewer has not fetched yet is drawn from another offset of it that it has, a quarter pixel or so off, until the right one arrives; while glyphs it has at no offset, or images, are still being fetched, the page keeps its last frame, for one second at most. A new zoom, a new page size or a new page draws what it has at once. A list it cannot decode, such as one of a newer format version, is shown as the page's PNG from the server. Only pages whose content changed are sent, and a client that keeps images, as the viewer does, is sent an image's bytes once: while the pages it has show the image, later lists on the connection name it by its content hash. Visible pages are laid out first: once a client has said which pages it shows, each revision whose previous pages went past the last of them lays out the pages through it (strictly forward page breaking needs the pages before it anyway) and sends those that changed, then checks the revision, which finds those pages in the page cache and lays out the rest, and sends the rest with the revision's diagnostics. Until then the pages after the visible ones, the diagnostics and the marks on the pages not sent again are those of the revision before, and a click on the pages after the visible ones finds no source. An edit cancels the rest as it cancels any check (§2.3). A build whose page-number references need layout passes runs them first, since the visible pages show their numbers. Which pages changed is told by their content hashes (§2.3).
- The websocket's protocol is versioned and documented in `folio-preview`. For each revision a client has not seen, the server sends a JSON message that gives the number of pages, the pages whose display lists or span maps follow, a banner when the pages shown are not of this revision, the build's diagnostics as `folio check --diagnostics json` resolves them, and where on the pages they point; then one binary message per page, the page's index as four little-endian bytes followed by a message of the wire format below; then a message that ends the revision. A client tells the server which pages it shows, and those are laid out and sent first, so a revision may come as an update with the first pages, marked as partial, and then one with the rest. A new client receives every page. A client sends the point of a click, and the server answers with the source it shows; the server sends every client the areas to reveal when an editor's cursor moves. The server also serves each page as PNG, and the fonts that glyph runs name and their glyphs rasterised at a size, for clients that draw lists themselves. A client ignores messages and fields it does not know, and the server ignores messages it does not know, so later versions add both without a new protocol version.
- The preview, like the language server, checks a build without emitting it, so diagnostics and pages never wait for PDF output; files are written by the Emit stage (§2.1), on the schedule below.
- Display lists travel in one compact, versioned binary format, defined in `folio-render` and used unchanged by the preview websocket, Folio Studio's `MessagePort` and live clients (§10.6).
- A display list holds the drawing commands of one fragment, flattened in painting order: glyph runs, paths, the frames of objects whose content is not laid out yet, and the boxes of nested fragments, which draw nothing but let a click find its element. Lengths are `f32` points from the fragment's top-left corner, `y` down. Every item names the source node it is drawn for, with its location when it has one, and every glyph the bytes of its node's text, so a list is also its fragment's span map.
- A message of the format is a whole display list or only its span map, which replaces the spans of a list the client has, for a page whose content hash is unchanged (§2.3). It starts with a magic number and the format's version; integers are varints and lengths little-endian `f32`. Items are tagged, carry their byte length and start with their span, so a decoder keeps an item of a kind it does not know as a placeholder that draws nothing, which keeps item indices in step with span maps, and skips fields appended to an item: later versions add commands, such as images, and trailing fields without a new version. Any other change raises the version, and a decoder refuses a version it does not know. Decoding checks every count against the bytes left and rejects lengths that are not finite, so a damaged message fails without a panic, and memory grows with what is read, never with a count the message claims.
- `folio-render` rasterises display lists with `tiny-skia` and writes them as SVG and PNG. Glyph outlines come unhinted from the font bytes, which the core hands it; a client that draws lists itself asks it for glyph bitmaps at the current zoom (§12.4). Images are decoded to pixels, and SVG and PDF figures drawn through `resvg` (a PDF figure converted to SVG first, as §11.1 does). `krilla-svg` and `resvg` build `tiny-skia` with its SIMD paths, so a list may give pixels that differ by a rounding between platforms, within the tolerance of the page-image goldens (§14.2). PDFs do not depend on it and stay byte-identical on every platform (§2.4). That includes an SVG figure's filters, which `krilla-svg` rasterises with `tiny-skia`: the SSE2 and NEON paths it takes give the same results, the one approximation that differs (in the colour-dodge and colour-burn blend modes) is patched out, and the filters' maths goes through `libm`.
- Clicking in the preview jumps to the source, and moving the cursor in the editor scrolls the preview, through span maps kept in every fragment. A click finds the topmost glyph at the point, and its characters, or else the topmost other item, and its whole node, such as an element's box; with no editor, the viewer shows the place as `path:line:column`. The other way, a place in a file finds the glyphs that show it, a run of neighbouring glyphs as one area, or, where its markup draws nothing, the boxes of the innermost fragments or objects whose nodes hold it (`folio::span_map::find`); the viewer scrolls to the first area and marks them all briefly. An editor reaches the preview through the language server, which runs it (§12.3). Places are those of the files the preview has read, which are the saved ones: in a buffer with unsaved changes the same place may be elsewhere.
- The viewer marks on the pages where the diagnostics it lists point, found as a cursor's place is, for the first hundred diagnostics of a revision; they are the diagnostics of plain `folio check` (§7.9). The pages are indexed for source sync and marks after they are sent, so that they never wait for it; pages kept from an earlier revision under a banner are neither synced nor marked, since their source has changed.
- Compilation is partial: failing constructs become error markers in place and the rest renders. An error marker is a built-in inline `error` element that shows `[error]` and points at the construct; stylesheets style it like any element. A construct of a file's markup fails when it does not parse or when evaluating it is an error; markup inside code does not recover, so an error in a function marks the call that reached it. A variable whose `let` or import failed marks its uses, and the functions that use it, without reporting them again. Exceeding the step or memory limit of evaluation (§4.4) is not recovered from. Only when nothing can be produced, for example when a stylesheet does not parse, do the last good pages stay on screen with an error banner.
- Output files are written on save or after one second idle, not on every keystroke. `folio watch` sees an edit only once it is saved, so it writes the outputs of every build without errors, as `folio build` does, once the project has been unchanged for a second; an edit in that second postpones them, and one while they compile cancels them. While `folio.toml` or `folio.lock` has errors or cannot be read, which `folio build` refuses, nothing is written: the preview follows the last valid version, the outputs do not.
- **Panics**: a panic in a query is a bug in the compiler, not in the document. `folio build` lets it end the process. A long-lived process (`folio watch`, the language server, Folio Studio) builds its `World` as long-lived, and there a panic in a compilation or a check, on the query's thread or on another that the query waited for, becomes an error with the code `internal-error`, at no source location. It stands in place of the build's diagnostics, which the compilation that panicked did not finish finding. The build answers with the last output it was compiled to, so the last good output stays, and lists every source and file of the world to watch, so the edit that works around the bug compiles again on the same database. Every build that waited for the query that panicked names what the panic said, whichever build ran it; salsa does not say which query a waiting build waited for, so it names the first panic of the revision. The functions that run a single stage (§2.1: evaluation, the document tree, styles, Select, aggregates, Resolve, fonts, text, lines, pages, the pages of a version, and the first pages the preview lays out, of a version too) return either their result or why they failed: cancelled by an edit, or, in a long-lived world, an internal error that carries the same `internal-error` diagnostic. Decision recorded: D-262-1 = A, extended to Select, Resolve, aggregates and the pages of a version: D-262-2 = A. The list of local overrides (§5.4) fails alike: `folio check --report overrides` reports the internal error, and the language server shows it with the check's diagnostics (D-492-1 = A). A query that a pending edit stops releases the queries waiting for it as a panicking one does, so a panic on another thread while an edit is pending is taken for a cancellation; the next compilation meets the panic again. The tests of the compiler build ordinary worlds, so a panic still fails them.

### 12.3 Language server

`folio lsp` offers diagnostics, completion for elements, fields and style properties (including those added by components), hover documentation, renaming of labels, go-to-definition for elements and style rules, and a computed-style inspector that answers "which rules style this?".

The language server loads the project with the library's loader (§12.2), applies unsaved editor buffers as source edits on top of it, and resolves each compilation's diagnostics against the snapshot taken with it. Its world is long-lived, so a panic in a query while it compiles or checks a build is reported as an `internal-error` diagnostic and the server keeps running (§12.2).

- **Project**: the server checks one project: the one in `--root`, or the nearest directory that holds `folio.toml` from the editor's workspace folder up, or else from the first file the editor opens up. It reads files and fonts as `folio build` does, the system's fonts included, and reports the diagnostics of the builds that plain `folio check` reports, without the layout details of `--layout` (§7.9). The checks the command line makes around the builds, of output paths and of the compiler pin, are left to it; files that cannot be read are logged.
- **Buffers**: open `.fol` and `.fsty` files are synchronised incrementally, and each change is applied as an edit of the source's text, so only the smallest enclosing block is reparsed (§2.3). An open buffer stands over the file on disk; closing it goes back to the disk. Changes on disk reach the server as file events, which it asks the editor to send for every file of the project, and as saves; the loader reads the paths they name again (§12.2).
- **Checks**: after each batch of changes the server checks every build the manifest declares, every stage before Emit, on a thread of its own, as the preview does (§12.2). A change cancels the check still running for the revision before it (§2.3); a check that a change overtook is never published. Changes that arrive together are applied together before the next check starts.
- **Diagnostics** are published per file from the shared diagnostic type (§12), not from the JSON document of the command line: the severity, the code, the message with its hints, and the related spans. A diagnostic that several builds report alike is shown once. A diagnostic with no source location, such as an `internal-error`, is shown at the start of `folio.toml`. While `folio.toml` or `folio.lock` has errors, the last valid project is checked, and the errors are shown in the file; when no valid one was ever read, only the errors are shown, until the file is fixed on disk. Positions count UTF-8 bytes, UTF-16 code units or characters, whichever the editor prefers among those it offers; UTF-16 when it offers none.
- **Preview**: the command `folio.preview` (`workspace/executeCommand`) starts the browser preview of §12.2 in the server's process, unless it runs already, and answers its address with the session token, for the editor to open. It previews the files on disk, as `folio watch` does, and writes no outputs. The notification `folio/reveal`, with a document and a position, scrolls the preview to that place; editors send it when the cursor moves. A click on a page asks the editor to show and select its source with `window/showDocument`, when the editor supports that request; otherwise the place is logged.
- **Code actions**: at a local override in content, the server offers to move it into an id rule of the overrides sheet, as `folio promote` does (§5.4), with its edit only when its check of the output passes, checked when the action is chosen where the client resolves code actions; at strict mode's error there it is the error's quick fix (§5.5). Like the quick fix, it needs the overrides sheet to exist; `folio promote` creates it.
- **Overrides**: the request `folio/overrides` answers the local overrides that the last published check found (§5.4), of the whole project, or of the one file its `textDocument` names: each with its `uri`, `range`, `form`, `subject` (what it styles), `label`, `properties` and `scope`, as `folio check --report overrides` lists them for every build the manifest declares.
- **Compiler pin**: the server checks with its own version. When the project pins another, the editor shows a notice, once per pinned version, that its diagnostics may differ from those of `folio build` (§2.4).

### 12.4 Folio Studio

Folio Studio is a desktop editor, built with Electron, in which users edit directly on the rendered pages. Every visual edit is a transaction on the document model, written back as clean source, so the page view and the source view are always equivalent.

**Principles**

- **One model, two projections.** The source buffer is the truth; the page view and the source pane are both views of it.
- **Semantic editing first.** The toolbar offers elements and classes (Question, Answer, Example, Figure, Margin note), not fonts and colours. Changing a look means editing a stylesheet rule through the style panel. In local mode a separate local formatting panel applies tracked overrides; in strict mode it is hidden.
- **Clean source.** Visual edits produce minimal text changes, keep comments and formatting, and add no editor metadata to source files.

**Editable model**

- **One authoritative buffer.** The core holds the text of every open file; the page view and the source pane send edits to it as transactions, so they cannot diverge.
- **Editability classes.** Every rendered node is *literal* (written directly in a source file; fully editable in place), an *instance* (produced by a call to a function or element; its fields are editable on the page and its definition opens in the source pane), or *generated* (from loops, imports or data files; read-only on the page, with *Edit source* jumping to the loop or the data row).
- **Transactions** are typed operations (`insert_text`, `split_block`, `wrap_in`, `move_node`, `set_field`, `set_class`, `set_hint`, and others), checked against element schemas and turned into text patches on the buffer.
- **Undo** stores inverse text patches, so it is exact; one stack serves both views.
- **Node identity** at runtime carries over reparses through a tree diff; it is used for selections, the inspector and runtime state only, never for undo or saved data. The world keeps it beside the query database, so no compilation reads it and output does not depend on the order of edits (§2.4). Compilation tells element instances apart by location instead (§2.3), which it derives from spans.
- **Saving**: edits change the buffer; files are written on save and by autosave after one second idle. The file watcher ignores Folio's own writes; an external change reloads an unmodified buffer and asks before touching a modified one.

**Page view**

- Span maps in every fragment give hit-testing, caret placement and selection rectangles, including bidirectional text and caret stops inside ligatures. The caret moves in reading order across columns, floats and pages.
- Text input uses Chromium's EditContext API (Chromium 121, so Electron 29 or later), which delivers text, IME composition and selection to a canvas-based editor; composition is applied as a provisional transaction. Spell checking runs in the core with Hunspell-compatible dictionaries through `spellbook`, a Rust implementation of Hunspell (English and Polish built in).
- **Typing fast path**: a text edit inside one paragraph whose element and style are unchanged, and which no query, running mark or outline reads, skips evaluation, styling and resolution; the core re-breaks that paragraph and returns its display list within 5 ms, and the full incremental compile follows.
- **Layout stability**: while typing, floats stay on their pages unless a new position is clearly better, and pages below the edit re-flow after a 300 ms pause. Once idle, the layout equals what export produces, when Folio Studio's compiler version matches the project's pin (§2.4).
- Hovering a block shows a handle with its element name for selecting and dragging, and a breadcrumb shows its place in the tree.

**Editing objects**

| Object | Visual editing | Written to |
| --- | --- | --- |
| Text, emphasis, lists | Typing and shortcuts | Content |
| Elements | Insert menu and inspector forms generated from schemas and component editor affordances | Content |
| Floats | Drag to snap targets (top, bottom, margin, wrap); resize handles | Hints, or id rules in strict mode |
| Margin notes | Click in the margin beside a line; drag to re-anchor | Content |
| Tables | Rows, columns, merged cells, column widths | Content and hints |
| Math | Structural editor with slots, or inline source | Content |
| Graphics | Drag points and labels (§9.6) | Content and overrides |
| Animation | Step strip, step badges and live inputs (§10.7) | Content and stylesheet |
| Styles | Style panel showing computed values and the rule behind each | Stylesheet |
| Page and slide masters | Master editor | Stylesheet |

**Variants and targets**: a switcher shows the document as each variant, side by side if wanted, with hidden content optionally ghosted so that it stays editable. Target views show PDF pages, slides, and a DOCX outline with the Word style each paragraph will receive.

**Application architecture**

```mermaid
flowchart LR
  main["Main process<br/>windows, menus<br/>file access, watching"] <-->|file changes| core["Core process<br/>Rust core (napi-rs)<br/>model, compiler, layout"]
  renderer["Renderer<br/>UI panels, source pane<br/>page canvas (Canvas 2D)"] -->|transactions| core
  core -->|display lists| renderer
  main <-->|read, write| files["Project files<br/>.fol, .fsty, folio.toml"]
  files -->|same files| cli["CLI, VS Code, CI<br/>same Rust library"]
```
*The Rust core owns the document; the UI sends edits and draws pages.*

- **Why Electron**: text input in the page view depends on EditContext, which only Chromium implements. Frameworks that use the system webview, such as Tauri, run on WebKit on macOS and Linux, which lacks it.
- **Main process** (Electron): windows, menus, file access and watching, updates.
- **Core process**: a Node utility process that loads the Rust core as a native addon (`folio-node`, built with `napi-rs`). It owns the buffers, the compiler, layout, components and the live runtime, and uses all CPU cores.
- **Renderer**: TypeScript UI and the page canvas. Display lists arrive over a `MessagePort` in the binary format of §12.2 (copied across the process boundary, so it is compact) and are drawn with Canvas 2D from glyphs rasterised by the core at the current zoom. Whether `folio-render`, compiled to WebAssembly, draws them instead is open (§16.1).
- **Source pane**: CodeMirror connected to the core's buffer through the same transaction channel, with language features from the core.

**Accessibility and platforms**: every action has a shortcut or is in the command palette; screen readers get an accessible mirror of the visible page built from the semantic tree; builds exist for Windows, macOS and Linux.

## 13. Standard components

Folio ships five first-party native components, each built only on the extension points of §3: exam papers, multi-column layout, plots, the countdown timer, and interactive inputs. They are available by default, versioned with the compiler (§2.4), and serve as reference implementations of the interface. A component with elements may give them a default look through its default stylesheet (§3.2), which every stylesheet of a project overrides (§5.1).

### 13.1 Exam

- **Elements**: `question(marks)`, `part(marks)`, `answer(lines)`, `mark(code)`, and `markscheme-note`. `marks` is a number, optional, so half marks can be given; `lines` an integer, optional; `code` a string, given by position (`#mark("M1")`). Questions and parts hold blocks, answers and notes blocks; a mark code is inline and has no body. The component is `folio-component-exam`, and its names are written unqualified where no other component in use has them, or qualified (`exam.question`, §3.6); a project that declares an element of one of these names (§4.3) disables the component, `disable = ["exam"]`.
- **Marks**: an instance's marks are its own `marks`, or, when it gives none, the sum of its parts' marks, so a question may give its total, its parts' marks, or both. The aggregate `total-marks` (§3.2) is the marks of the paper, each mark counted once: `#exam.total-marks()`, the same in every variant of a numbering group. The lint `exam.marks-sum` warns at a question or part whose own marks differ from the sum of its parts' marks, with each part as a related location and the sum as a hint, counting the parts the variant shows (§3.2); `exam.answer-lines` warns at an answer whose `lines` is below 1 or above 40, which sets no lines.
- **Page furniture**: *Turn over* on every right-hand page except the last (`turn-over: true`), *Question N continues on the next page* when a question splits (`continuation-note: true`), and *Total for Question N: M marks* as a trailer.
- **Templates**: `markscheme-box` for answers, a framed box; `badge` for mark codes; and `markscheme-table` for questions and parts, which sets each as a row of a table (number, what the variant shows of its body, marks), as exam boards do: a project chooses it with `template: markscheme-table` and keeps the answers with `show-only` (§6.2). The default templates set a question's number beside its body, with *(Total for Question N: M marks)* after it when it gives `marks`, and a part's number beside its body, with its marks in brackets in a column at the right of its first line, 1em clear of its text (*[2]*). Decision recorded: D-609-1 = B, the marks at the right margin level with the end of the part's text, as UK exam boards print them; the default template gives that place once block trailers are laid out (#83), and the first line until then.
- **Targets**: DOCX maps questions to multi-level numbered paragraph styles and answer space to ruled lines; PPTX shows questions on slides with answers as steps.
- **Counters**: `question` counts through the paper and `part` is scoped to `question` and `part` (§4.5), so parts nest: *1*, *(a)*, *(i)*, *(ii)*, *(b)*. The default stylesheet numbers them `question { numbering: "1"; }`, `part { numbering: "(a)"; }` and `part part { numbering: "(i)"; }`; a numbering group shares them as `shared-counters = ["question", "part"]` (§6.1).
- **Variants**: the component's default stylesheet shows answers as answer space and leaves out mark codes and notes for the marker in every variant except `markscheme`, which shows answers in a `markscheme-box`, mark codes as badges and notes in italics (§6.2). `#answer(lines: n)` sets `rule-lines: n` (§6.3), and the mark scheme shows the answer without them; an answer without `lines` is as tall as its content. Decision recorded: D-73-2 = A (this look, a trailer only for a question that gives `marks`, a three-column mark-scheme table, and template words as written, with §16.1's open questions).

### 13.2 Multi-column layout

The `multicol` component adds the properties `columns`, `column-gap`, `column-rule`, `column-fill`, `column-span` and `footnote-columns`, and implements them as a layout container (§3.3).

```
section.two-col { columns: 2; column-gap: 6mm; column-rule: 0.4pt $rule; }
glossary        { columns: 3; }
```

- **Column sets**: `columns: n` is a container trigger. It opens a column set at the element's position, which can start mid-page below single-column material and ends at the element's end, at a page break, or where the column count changes. On `page` it sets the whole body in columns.
- **Extent**: a column set takes the extent of its element (`extend`, §7.1), so a set can run across the body and a margin column; its notes then follow the keepout rules of §7.6, and the margin on a side the set covers receives none while the set is there.
- **Breaks and spanning**: `break-before: column` forces a column break; `column-span: all` on a block inside a set spans all columns and splits the set into a balanced segment above and a new segment below.
- **Fill**: `column-fill: balance` (the default) balances the final segment of a set; `auto` fills in order.
- **Balancing**: within a set the column width is constant, so lines are broken once and balancing works on the vertical list of lines, glue and penalties. The balancer binary-searches the smallest height *h* at which the material fits into *n* columns, between total height ÷ *n* and the region height, then scores candidate heights within one line of the minimum by break cost (widows, orphans, keeps, a heading at a column foot) and takes the cheapest. With a baseline grid, *h* is quantised to grid lines. A column's footnotes are set at its foot (§3.3, D-84-1 = B), so each candidate height leaves room for the notes anchored in its columns; notes at the page's foot are negotiated with the core at each candidate height once containers place notes there.
- **Floats and notes**: column floats sit at the top or bottom of one column and count toward its height; spanning floats run across all columns and split the set into segments. Notes from the leftmost column go to the left margin and from the rightmost to the right margin when both have note columns; otherwise to the configured side. `footnote-columns: per-column` asks the core for a footnote area under each column.
- **State**: the resume state records the segment and the column reached, so a column set takes part in incremental layout like any page.
- **Targets**: DOCX uses continuous section breaks with `w:cols`, which Word balances before a continuous break; a set at the end of the document gets an extra continuous section. Word balances by its own line breaks and keeps widow, orphan and keep settings, so its columns can differ by a few lines from Folio's (§16.2). PPTX sets `numCol` on the text body.
- Unequal column widths are planned; the container interface already accepts a width per column.

### 13.3 Plot

The `plot` component is a graphic generator for function and data plots: scatter, line, bar, histogram, error bars and fits.

```
#plot(x: (0, 4, "t", "s"), y: (0, 20, "v", "m s^-1"))[
  #series(data: csv("assets/trolley.csv"), x: "t", y: "v", errors: "dv", class: "measured")
  #fit(of: "measured", model: linear)
  #series(fn: t => 4.9 * t, domain: (0, 4), class: "answer")
] <fig:vt>
```

```
plot            { width: 100%; aspect: 3/2; font-size: 9pt; axis-style: left-bottom; }
plot gridline   { stroke: 0.3pt $rule; display: none; }
series          { stroke-width: 1pt; palette: $series-palette; }
series.measured { stroke: none; symbol: cross 3pt; }
fit             { stroke: 0.8pt dashed $series-2; show-equation: true; }

@variant exam {
  series.answer, fit { display: none; }    // students draw the line themselves
  plot gridline      { display: block; }   // graph paper on the exam only
}
```

- Child elements (`axis`, `tick`, `gridline`, `series`, `point`, `errorbar`, `fit`, `legend`) are addressable by selectors.
- Axis titles take a quantity and a unit and are formatted by the stylesheet (`v / m s⁻¹` or `v (m s⁻¹)`).
- Function plots sample adaptively, refining where curvature exceeds a tolerance at the output resolution; editing a data file redraws only that plot.
- A series can depend on an animation parameter (§10.3), for example to grow a velocity–time graph alongside a moving object.

### 13.4 Countdown timer

The `timer` component provides `#countdown`, a dynamic element (§10.5).

```
#countdown(duration: 5min, start: on-step(2), warn-at: 1min) <timer:task>
```

```
countdown          { font: $mono; font-size: 48pt; reserve: "00:00"; }
countdown:warning  { color: $warn; }
countdown:expired  { color: $alert; state-effect: pulse 1s; }
@target pdf, pptx, docx { countdown { fallback: text("5 minutes"); } }
```

- Fields: `duration`, `start` (§10.3: `on-step(n)`, `on-click`, `on(<label>)` or `manual`), `warn-at`, `pausable`, and `retrigger: restart | ignore` (default `restart`).
- Pausing: when `pausable` is true, `Control(Pause)` and `Control(Resume)` from the pause key or the presenter view (§10.5) pause and resume a running or paused countdown and never retrigger it, and a click on the countdown pauses or resumes it unless its start is `on-click`, in which case a click is a trigger and follows `retrigger`. When `pausable` is false, the countdown does not accept `Control` and a click only triggers it. With `start: manual`, the start key starts a waiting countdown.
- Signature: the states `waiting`, `running`, `paused`, `warning` and `expired`, which are mutually exclusive (a paused countdown inside its warning period is `paused`), usable as paint-only pseudo-classes; the published values `remaining` (default `duration`) and `elapsed` (default 0), each ranging from 0 to `duration`; and acceptance of `Control` when `pausable` is true.
- Live regions bind its values with `bind: (left: <timer:task>.remaining)`.
- The default stylesheet formats the time with tabular figures, so `reserve: auto` (§10.5), measured at 0 and `duration`, covers every value; a stylesheet that switches to proportional figures should set `reserve` to a string such as `"00:00"`.

### 13.5 Inputs

The `inputs` component provides the controls of §10.6 (`slider`, `stepper`, `toggle`, `choice` and `button`) as runtime behaviours whose view publishes a value. Their binding, scope, static rendering and accessibility are specified in §10.6; this component adds their templates, styling and keyboard handling.

```
slider            { width: 60%; track-color: $rule; thumb-color: $accent; label-position: before; }
slider:dragging   { thumb-color: $accent-strong; }
@target pdf, pptx, docx { slider { fallback: caption; } }   // "Launch angle: 45°"
```

- Signatures: every control has the states `focused` and `disabled`; sliders and steppers also have `dragging`. The published value is the control's value, and for `button` its press count.
- A slider shows its value formatted by the stylesheet (`45°`, `12 m s⁻¹`).
- `button` presses can be bound by live regions (for example to draw a new random sample) and used as triggers with `start: on(<label>)`.
- `#inputs[...]` groups controls inside a `#slide` and is their scope (§10.6).

### 13.6 Planned components

These are not specified here; the table records what each needs from the core, so that the core provides it from the start.

| Component | Purpose | What the core must already provide |
| --- | --- | --- |
| Circuits | Circuit diagrams on a snapping grid, with symbol sets chosen by stylesheet; first-party and native, with third-party symbol libraries as package or WebAssembly components | Graphic generators with label placement; editor drag handles with grid snapping |
| Diagrams | Node-and-edge diagrams with automatic layout | Graphic generators that can request text measurements |
| Physics drawings | Forces, resolved components, rays, lenses, field lines | Graphic generators; continuous animation; inputs |
| Simulations | Interactive models on live slides | Runtime behaviour with a drawing view, continuous ticking and inputs |
| Native Office graphics | Editable Office charts and shapes | Target mappings that can emit DrawingML and chart parts |

## 14. Quality

### 14.1 Performance targets

Reference machine: the project's `folio` cloud environment, a container with four cores of an Intel Xeon at 2.10 GHz and 16 GB of memory, fonts cached. The maintainer chose it at the M1 close (A-336-1) because a laptop's load is too unpredictable to measure against, and there is no other dedicated machine. Its figures vary: at the M1 close, two runs back to back on one container differed by up to 12% at the 95th percentile, and by a third for the typing session of 40 keystrokes. Each milestone's close records its figures in `tests/README.md`. Reference document: 100 A4 pages with 30 figures, 400 display equations and 20 tables; reference deck: 40 slides with 150 steps.

| Scenario | Target (p95) | Hard limit |
| --- | --- | --- |
| Editor typing: core returns the edited paragraph's display list | 5 ms | 10 ms |
| Editor typing: keystroke to pixels on screen | 2 frames (33 ms at 60 Hz) | 3 frames |
| Structural visual edit (insert a question, drag a figure) to repaint | 50 ms | 120 ms |
| Edit inside one paragraph, preview repaint | 30 ms | 80 ms |
| Edit that reflows all following pages | 150 ms to the first visible page, the rest in the background | 600 ms |
| Re-balance of one column set | 2 ms | 10 ms |
| Live presentation: next step on screen (step layouts precomputed) | 1 frame | 2 frames |
| Live presentation: continuous animation | 60 frames per second | 30 frames per second |
| Live input (slider drag) to repainted region, typical plot, in process (browser clients add a websocket round trip) | 1 frame | 3 frames |
| Cold full compile to PDF | 1.5 s | 4 s |
| Warm full compile to PDF | 400 ms | 1 s |
| Stylesheet edit (body font size) | 400 ms | 1 s |
| DOCX or PPTX export, warm | 150 ms | 500 ms |
| Three variants, warm, in parallel | 1.3× one variant | 2× |
| Peak memory of the core process | 300 MB | 600 MB |

The typing rows hold for a source without syntax errors. While a file has one, an edit parses the whole file (§14.2), about 6 ms on the reference document, so the parse is kept correct before it is kept fast; parsing only from the first erroneous or edited item is follow-up work (D-334-1 = C). These are release criteria: the three editor rows for the Folio Studio beta (S2, §15), the others for 1.0. Benchmarks run on every merge on a dedicated runner; the regression gate uses instruction counts (Gungraun, formerly `iai-callgrind`), which are stable on shared hardware, and fails above 3%. Wall-clock targets are checked nightly on the reference machine.

### 14.2 Testing

- **Golden files** for layout, OOXML (normalised XML) and animation (the sequence of step states). Layout has two kinds: text dumps of the fragment tree, which say what moved and where its source is, and page images that `folio-render` draws at 72 dpi, which show what a reader sees. Images are compared pixel by pixel and may differ by 2 levels of 255 in a channel, for rounding that a renderer update or another platform may bring; a failing test writes the image it got for review. Each page's display list also goes through the wire format and back unchanged.
- **Office checks**: outputs opened in Word and PowerPoint on a licensed self-hosted Windows runner, and in LibreOffice on standard CI, for repair prompts, style integrity and animation playback. Standard CI also validates every DOCX and PPTX output against the OOXML schemas with the Open XML SDK validator, which runs on Linux, so schema errors are caught on every merge.
- **Leak tests** (§6.4) on every variant of the test corpus: every build of every corpus project passes the leak check, and fixtures that leak hidden content into alternate descriptions, bookmarks, metadata and boxes are caught.
- **Determinism** (§2.4): the test corpus, every variant and target, is built in two processes that differ in build strategy (fresh worlds one at a time, or parallel builds on one world after an edit and its revert), thread count, hash seeds, time zone, locale, `SOURCE_DATE_EPOCH` and working directory, and the outputs and diagnostics are compared byte for byte. The SHA-256 digests of the outputs are recorded in the repository, so a build on another machine or operating system is compared with the machine that recorded them.
- **Component conformance**: every component passes the `folio-component` suite (determinism, fallbacks for every target, incremental invalidation, runtime replay from event logs).
- **Editor tests**: end-to-end tests drive Folio Studio, including IME composition (Polish, Chinese pinyin), accessibility-tree snapshots, and undo and redo round trips against the source.
- **Fuzzing** of every stage that a project's files reach: the parser and incremental reparsing (sequences of edits, from seeds dense with syntax errors), the style matcher, evaluation and the document tree, a whole build through pages and PDF with stylesheets generated from the property registry (huge, zero, negative and non-finite values), and the reading of `folio.toml` and `folio.lock`. A property value that is not finite, or a length longer than the limit of §5.1, is an error where a stylesheet declares it, and is left out where it is too long only at an element's font size, so no stage after Style sees one. Property tests for line breaking, balancing and table track sizing.
- **Incremental reparsing** equals a full parse of the same text after every edit. A node's parse can depend on text outside it, through unclosed delimiters and the parser's depth limit, so a reparse is kept only when neither the old tree nor the new one has a syntax error and no reparsed node lies 64 or more levels deep. Otherwise the file is parsed in full, which keeps the span numbers of the top-level items the edit left alone. The `reparse` fuzz target and its regressions check this.
- **Incremental differential test** (§2.3): random sequences of edits to the content and stylesheets of the test corpus, applied in place to one world. After each edit, every build's outputs, diagnostics and span maps must equal those of a world built afresh from the same texts. This catches stale results in the shaping, line-break and page caches, which live outside the query database. Counted-query tests check that what an edit leaves unchanged is reused.
- `#![forbid(unsafe_code)]` everywhere except `folio-node` (the bindings need unsafe code) and font memory-mapping, both isolated and audited. Only font-cache files that the compiler wrote are mapped (§2.5); a mapped file changed against its read-only permission, as root or its owner can, is the accepted risk.

### 14.3 Security

- **Scripts and package components** run in the evaluator's sandbox with resource limits (§4.4); opening someone else's project runs nothing else.
- **Images** come from files the author may not have made, so reading one has limits. A raster file has at most 8,192 × 8,192 pixels and takes at most 256 MB (256 × 2²⁰ bytes) decoded, at four bytes a pixel or more (a 16-bit RGBA PNG takes eight); the distinct rasters an SVG or PDF figure holds count together against the same 256 MB, each once however often it is drawn, sized by its header or dictionary before it is decoded; as often as they are drawn, an SVG drawing's rasters decode at most 1 GB, and a PDF figure's page draws within a fixed amount of work. SVG drawings read images only from `data:` URLs, never from files. A PDF figure's page is read once, through the converter of §11.1, before any build uses it: a form XObject that draws itself and a page that takes more work to draw than a fixed limit make it unreadable, and arrays or dictionaries nested more than 256 deep are not read. Such a file is an error that says the image cannot be read, the same in `folio check` and `folio build`.
- **WebAssembly components** (after 1.0) run in `wasmtime` with fuel and memory limits and no system access.
- **Native components** are compiled into the binary and come only from the Folio project or a source build; there is no dynamic loading of native code.
- **Packages and components** are pinned by hash and have no build scripts.
- **Toolchains**: releases are paused (decision D-75-6): development stays private, Release 0.1 is not cut and nothing is published, no release key exists, `RELEASE_KEYS` is empty and `folio toolchain install` installs nothing. The release tools stay in the tree, and what this bullet describes applies when releases resume. `folio toolchain install` is the only way a compiler version is added. It downloads only from the Folio project's release channel and verifies each binary's signature before installing it. Building a project never installs anything; a pin below the oldest version that still receives security fixes is a warning.
  - The release channel is the project's GitHub releases. A release holds one binary per platform (`folio-{arch}-{os}`), and the channel's latest release holds `channel.toml`, which names the oldest version that still receives security fixes (`security-fixes-from`) and carries a `serial`, a whole number that each publish of the file raises. Each file has a `.sig` beside it: an Ed25519 signature, by a release key, of the file's path in the channel and the SHA-256 hash of its bytes. Signing the path binds a binary to its version and platform.
  - The public release keys are compiled into the compiler, which installs a version only when both its binary and `channel.toml` verify with one of them. A binary appears in the toolchain cache (`toolchains/` in Folio's cache directory, beside the font cache) whole or not at all, and, where the file system can lock, an install never removes a binary that another install put in place.
  - Nothing in a signature orders two copies of `channel.toml`, so the serial does. Installing refuses a `channel.toml` whose serial is lower than that of the last one installed, or equal to it with other bytes, before it downloads the binary. A transport cannot then replay an older, validly signed copy to lower `security-fixes-from`. The serial is required: no release predates it. Installing stores a verified copy before it downloads the binary, so a failed download keeps it, and fetches it again even when the version is installed already, so installing refreshes `security-fixes-from`. The stored copy and its signature are one file, replaced under a lock only by a higher serial. Every format of `channel.toml` keeps `serial`, so a copy stored by a newer compiler in a later format still counts. A stored copy that does not verify with the running compiler's keys (another channel's, or one signed with a retired key) gives no serial, so that a stray file cannot block installs.
  - The oldest fixed version is the later of the one compiled into the running compiler and the one in the last `channel.toml` installed, which is verified again whenever it is read. The version that hands a build to the pinned one gives the warning, because the pinned version may predate it.
  - Downloads go through the system's `curl` (shipped with Windows, macOS and Linux), over HTTPS only and with no `.curlrc` read, so Folio carries no TLS stack; the signature, not the transport, is what makes a download trusted. A transfer gives up when it moves under 1,000 bytes a second for a minute or has run for an hour, which still lets a 100 MB binary through a school network at 30 kB/s; no retry starts after an hour, so a transfer that never finishes ends after about two hours.
  - The release key's private half is kept only on the maintainer's own machine, and the maintainer signs each release by hand there; nobody else signs, and no cloud session, agent or CI holds the key. Decision recorded: D-75-3 = A. The Linux and Windows binaries are built in cloud sessions with the release scripts (`scripts/release/`, `docs/release.md`); there is no hosted CI, and the binaries are not code-signed for Windows or macOS. Decision recorded: D-75-4 = C. Release 0.1 ships no macOS binary: macOS users build from source until a later release adds `folio-aarch64-macos`, built on the maintainer's Mac with the same scripts, and `folio toolchain install` on macOS finds no binary for 0.1. Decision recorded: D-75-5, which replaces the macOS part of D-75-4. The Linux binary links the build machine's glibc, which for 0.1 means glibc 2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40 or later); older systems build from source, and the release notes say so. Decision recorded: D-544-1 = A. The scripts build with the locked dependencies from a clean checkout of the release commit, record each binary's SHA-256, never write a `channel.toml` with a serial at or below the last published one (they check what the channel publishes), and sign only the version of the checkout they are built from, with a key that its `RELEASE_KEYS` holds. The tool that makes the key writes its private half only to a new file outside any repository and prints only the public half.
- **Servers**: the preview and `folio present` listen on localhost only, with a random session token and an origin check on the websocket. The token is 32 random bytes from the operating system, drawn when the server starts and never written to disk; every request carries it, and is refused unless its `Host` header names the server itself, so that a site whose name resolves to `127.0.0.1` cannot reach it (DNS rebinding). A websocket request with an `Origin` header is refused unless the origin is the preview's own; one without comes from a program rather than a browser page and is let through on its token. The viewer's page forbids scripts, styles and connections from anywhere else and sends no referrer.
- **Electron**: context isolation, sandboxed renderer, no Node integration in the renderer, a strict Content-Security-Policy, no remote content; external links open in the system browser.

## 15. Roadmap

A first usable release (exam and mark scheme to PDF, with math, variants and live preview) comes after M2, so that the page layout of M3 is shaped by documents written with it. Releases are paused (decision D-75-6, §14.3): no release is cut while they are, so the releases this section names after M2 and M3 and the calendar of §15.1 wait for them to resume; development stays private until a later stage, and the milestones go on as planned. Release 0.1 sets figures in the flow only; floats, margin notes, text wrap and exam page furniture arrive with M3. The decisions that are most expensive to change are tested first: the Office assumptions of §16.2 in M0. Slides follow, because lessons are a primary document type, and then Word output. The component interface is prototyped together with the page builder and proven by the first-party components before it is opened to others. The acceptance exam (a physics exam, and its mark scheme from M2) applies from M1, and the acceptance lesson (20 animated slides with a timer and a slider-driven graph) from M4. The acceptance exam is the corpus project `tests/corpus/acceptance` (§14.2): an A-level physics paper with maths, quantities, numbered questions and figures, references, page references and footnotes. Its golden pages were reviewed by hand once and gate every change after; M1's preview check times an edit to it served by `folio watch`.

The scope of 1.0 fits the team of §15.1. Folio Studio follows 1.0 as a track of its own (S1 and S2 below). Until then authors write source by hand or design documents with AI coding agents, which work through the same files and the command line: diagnostics as JSON (§12), `folio query`, the language server and the rendered pages. Teaching Assistant, a separate teaching application, uses the renderer of M1 (`folio-render`) and comments on rendered documents (§16.1) before Folio Studio exists. PDF/A and CMYK output move after 1.0.

1. **M0 — Skeleton.** Parser (started from `typst-syntax`), evaluator, style cascade, Knuth–Plass line breaking, single-column tagged PDF through krilla, deterministic output with `folio.lock` for fonts and the compiler pin, span maps and node identity, and the component host with the element, property and template extension points. Hand-written DOCX and PPTX files test the Office assumptions of §16.2, and the effort is estimated per milestone (§15.1). *Exit:* a 10-page document compiles in under 200 ms; each Office assumption in §16.2 is confirmed, or the design that depends on it is revised; the estimate exists.
2. **M1 — Math, preview, diagnostics.** OpenType math, quantities and units, references, footnotes, `folio watch` with browser preview (display lists) and source sync, and language-server diagnostics. *Exit:* the acceptance exam renders correctly; the preview updates within 80 ms of an edit.
3. **M2 — Structure and variants.** Elements and templates, tables (§7.4, which the exam component's mark-scheme table also needs), variants with numbering groups, answer space, the leak check for PDF (with provenance), local overrides, strict mode and promotion, and the exam component. *Exit:* exam and mark scheme from one source with matching numbering and totals; the leak check passes. **Release 0.1: exam and mark scheme to PDF** (paused, decision D-75-6).
4. **M3 — Page layout.** Floats, margin notes, baseline grid, running marks and exam page furniture, together with prototypes of the layout-container interface and the two-part flow state. *Exit:* layout golden tests pass; a prototype column container passes the incremental-layout tests. **Release 0.2: PDF page layout.**
5. **M4 — Slides.** Slides and steps, PDF step pages, PPTX with masters, placeholders, slide fitting and static content, with steps mapped to split slides only. Graphic primitives, `#draw`, `#animate` in its static form (final state), and a minimal plot component (function and data series); element schemas, signatures and static fallbacks of the timer and inputs components; static evaluation of live regions (defaults and samples) with the compile-time overflow check; the leak check for PPTX. *Exit:* the acceptance lesson prints as step pages and opens in PowerPoint without repair.
6. **M5 — DOCX.** Style mapping, numbering with gaps, OMML, fields, anchored margin notes, templates, and the leak check for DOCX. *Exit:* files open in Word without repair, and changing a main style in Word's style pane restyles all its instances.
7. **M6 — Components and graphics.** The layout-container and graphic-generator interfaces stabilised; the multicol component; the full plot component; package components pinned in the lockfile. *Exit:* both components pass the conformance suite; the balancing default is chosen on example documents.
8. **M7 — Animation and live.** PPTX native effects and shape swaps, the live target with presenter view, continuous animation, the runtime behaviour of the timer and inputs components, core-mediated triggers, live regions, the browser client protocol, and the leak check for live clients. *Exit:* the acceptance lesson plays in PowerPoint and in `folio present`, including the timer and the slider-driven graph.
9. **M8 — 1.0.** PDF/UA-2 on PDF 2.0, the performance targets of §14.1 other than the editor's, and a security review. *Exit:* the targets are met on the reference machine, the acceptance documents build as PDF/UA-2, and the security review's findings are fixed.

**Folio Studio** follows 1.0 in two milestones:

1. **S1 — Editor core.** First the typing prototype: EditContext input in Electron, passed through `folio-node` and the utility process, re-breaking a paragraph and drawing it on the canvas. If it misses the editor-typing targets of §14.1, the editor architecture of §12.4 is revised before the rest of S1. Then buffers and transactions, editability classes, hit-testing, EditContext input, editor extensions to display lists (caret, selection, handles) and `folio-node`. *Exit:* 1,000 scripted visual edits round-trip to source that recompiles to identical output; typing reaches the screen within two frames.
2. **S2 — Folio Studio beta.** Page editing, inspector, style panel, variant switcher, step strip, structural math, source pane, and an accessibility review of the app. *Exit:* the acceptance documents can be written in the app without opening source, and the editor targets of §14.1 are met.

**Every milestone's exit** also includes a dependency review: for `harfrust`, `icu_segmenter`, `salsa`, `lsp-server` and `krilla` (§2.2), the latest release, recent activity, and any notice of deprecation or a successor (§16.2). At the close of M3 and M7 the review also checks krilla's releases for the features that M4 and M8 need (§16.2), so that a missing one is known a milestone ahead.

**After 1.0**, in no fixed order: Folio Studio (S1 and S2 above); PDF/A and CMYK output (§11.1); the WebAssembly component tier and the planned components of §13.6; native Office charts and shapes; contour wrap and unequal columns; comments and tracked changes in Folio Studio, exported as Word comments and revisions; HTML and EPUB output, including standalone live presentations; Word citation fields; a LaTeX import tool; a package registry.

### 15.1 Effort

The team is one maintainer, part-time, with AI coding agents that write the code and review it (`/code-review`). The agents are not the constraint: M0's 23 tasks took 23 pull requests and about 24 hours from the first merge to the last (24 and 25 November 2026). The constraint is the maintainer's time, so the estimate counts the maintainer's hours, by the checking each task needs:

| Class | Maintainer's work | Hours |
| --- | --- | --- |
| Tested | Review and merge a pull request whose tests define correctness | 1 |
| Judged | Inspect output on real documents and ask for corrections, two or three rounds | 3 |
| External | Check output in Word, PowerPoint, PDF viewers, browsers or assistive technology | 3 |
| Acceptance | Write the acceptance exam or lesson and check it | 6 |
| Research | Decide from measurements or a prototype | 1.5 |
| Release | Release notes and signing; the first release also settles the name and the release key (§16.1) | 3 to 6 |

M0's tested tasks took about an hour each, which calibrates that class; the other figures are judgements. Each milestone's close adds 2 hours: the dependency review, the determinism check on Windows and macOS (§16.2) and the benchmarks. The high figure is twice the likely one and covers rework and failed assumptions.

| Milestone | Tasks | Likely hours | High |
| --- | --- | --- | --- |
| M1 — Math, preview, diagnostics | 17 | 35 | 70 |
| M2 — Structure and variants, Release 0.1 | 18 | 31 | 62 |
| M3 — Page layout, Release 0.2 | 11 | 25 | 50 |
| M4 — Slides | 18 | 41 | 82 |
| M5 — DOCX | 12 | 36 | 72 |
| M6 — Components and graphics | 10 | 21 | 42 |
| M7 — Animation and live | 13 | 33 | 66 |
| M8 — 1.0 | 4 | 17 | 34 |
| **M1 to 1.0** | **103** | **239** | **478** |
| S1 — Editor core | 11 | 23 | 46 |
| S2 — Folio Studio beta | 12 | 39 | 78 |

- Reuse is assumed as in §2.2: Typst's parser (done in M0), krilla and Typst's math layout. The adaptation of the math layout was confirmed in M1 (§16.2).
- The assumption checks of M0 add no redesign. The Office assumptions held, page transitions became an enhancement that nothing depends on, and krilla's missing features are contributed upstream or patched in a vendored copy (§16.2), which is agent work.
- Studio's figures are the least certain, because every screen needs the maintainer's judgement.
- Calendar time follows from the hours available. At 4, 8 or 15 hours a week, Release 0.1 (66 hours) comes about 17, 8 or 4 weeks after M0, and 1.0 about 60, 30 or 16 weeks after, by the likely figures.

## 16. Open questions and assumptions

### 16.1 Open questions

- **Column balancing with displays.** When columns hold displays or figures of very different heights, should the balancer prefer equal heights or fewer awkward breaks? The balancer exposes a weight (`balance-weight`), and the default will be chosen from side-by-side comparisons on example documents in M6.
- **Extent beyond one margin column.** Whether `extend` should also accept a length or `page` (to the paper's edge, for full-bleed figures), whether a keepout should push notes up when no interval remains rather than only forward, and how notes in an extended column set should choose between the two margins when both have note columns. The first version covers one margin column per side.
- **PPTX animation coverage.** Which step patterns in real lessons map to native effects, which to shape swaps and which need split slides (§10.4); to be measured on the acceptance lesson.
- **Continuous animation outside the live renderer.** Whether PDF and PPTX should offer sampled frames (a few pages, or a sequence of shapes) in addition to the final state and motion paths.
- **Evaluation budgets.** Whether time-dependent drawings and live regions evaluate within one frame for typical lessons, or whether components must provide precompiled paths by default.
- **Live documents.** 1.0 supports inputs on slides only. Whether worksheets with live inputs, viewed in Folio Studio or a browser, follow later, and with which scoping element.
- **WebAssembly tier timing.** After 1.0, or earlier if third-party components are needed sooner.
- **Renderer in WebAssembly.** Whether `folio-render` and `folio-runtime`, compiled to WebAssembly, draw display lists in Folio Studio's renderer, in Teaching Assistant and in browser clients, replacing a separate TypeScript Canvas 2D renderer and preparing standalone HTML presentations (§15). Both crates are kept free of tokio and threads so that either path stays open. Teaching Assistant's use of the renderer informs the decision in M1, and the typing prototype at the start of S1 confirms it for Folio Studio. The browser preview of M1 draws with Canvas 2D from glyph bitmaps the server rasterises (§12.2), which `folio-render` compiled to WebAssembly could replace without a change to the wire format.
- **Comments for Teaching Assistant.** Teaching Assistant (§15) needs comments on rendered documents before Folio Studio: a reader selects text or an element on a page and attaches a remark, which `folio-render` draws over the display list. Open are where comments are stored (beside the source, never in it, as §12.4 keeps source clean), how they stay anchored across edits (node identity is runtime-only and never saved, §12.4, so an anchor needs a span with surrounding text), whether they export as Word comments and PDF annotations, and in which milestone, set by when Teaching Assistant needs them.
- **Name.** "Folio" stays a working name and is not published, because it conflicts in Folio's own field. In November 2026, on crates.io, `folio` and `folio-cli` were taken, and `folio-core`, `folio-pdf`, `folio-text` and at least nine other `folio-*` crates belonged to an unrelated Rust PDF library. OFDBox published a document engine with layout, PDF and DOCX crates as `ofdbox-folio-*`. On npm, `folio` was taken, and `@stll/folio-*` was a browser editor for Word documents. "Folio Studio" named a web book-layout tool that exports EPUB, PDF and DOCX. Folio is also a 1957 typeface, whose US trademark Bauer Types holds for fonts, and FOLIO is a widely used open-source library platform. Releases are paused (decision D-75-6), so nothing is published under any name. When they resume, Release 0.1 ships under the working name, as a GitHub release of the project's repository only, with nothing published on crates.io or npm; the crates keep `publish = false`. This departs from the earlier plan to rename before 0.1: the new name, which also replaces "Folio Studio", is chosen before the first public release, and is checked on crates.io, npm, and the EUIPO and USPTO registers. Decision recorded: D-75-1 = C.
- **Release key.** Paused with releases (decision D-75-6): no key exists, `RELEASE_KEYS` stays empty and `folio toolchain install` refuses to install anything. When releases resume, the first release creates one Ed25519 release key and compiles its public half into the compiler (`RELEASE_KEYS`); its private half is kept only on the maintainer's machine, and only the maintainer signs (§14.3; decision D-75-3 = A). Several keys may be trusted at once, so a key can be rotated by one release that trusts both.
- **LaTeX input for a whole project.** LaTeX is written per formula (`$:tex …$`, §8.1). Open is whether a project should be able to read every `$…$` as LaTeX, and where that switch lives: a `folio.toml` key such as `[math] input = "tex"`, with a `$:native …$` mode back to native math, or a directive per file. The switch changes how a file is parsed, so a stylesheet cannot hold it. To revisit if teachers want to migrate whole LaTeX projects.
- **Computed totals in templates.** An aggregate is a value of the whole build (§3.2), so a question's trailer shows the marks the question gives, not those computed from its parts when it gives none. Open is whether aggregates should be callable per instance, such as a question's own total, or templates should read a computed field (#477).
- **Words in templates.** A template's text is written as is, and only `term()` follows the language of its element's text (§5.3), so in a Polish paper the exam's trailer reads *(Total for zad. 2: 4 marks)*. Open is a primitive that shows a component's locale string by key, such as `word(total-for)` (#479).
- **The notes column of the mark-scheme table.** A template places only its element's own fields and slots (§5.3), so `markscheme-table` sets a part's answers and notes in one cell rather than notes in a column of their own. Open is a primitive that places the instances of one element in a body, such as `slot(body, markscheme-note)` (#478).

The licence, once an open question here, is settled: Folio's own code is licensed under the Apache License 2.0 (`LICENSE`; decision D-75-2 = A), which every workspace crate's `license` field names. It allows the Apache-2.0 code derived from Typst (§2.2), whose attribution `NOTICE` records. The binary also carries the CSL styles and locales that hayagriva builds in for citations (§4.5): they stay in the binary as CC BY-SA 3.0 data, carried alongside the Apache-2.0 code and credited in `NOTICE` (decision D-61-6 = C, #530). A release carries `LICENSE`, `NOTICE` and the licence texts of every crate its binaries are built from, of the Rust standard library and, for Windows, of the MinGW-w64 runtime beside the binaries.

### 16.2 Assumptions to verify

| Assumption | Section | Verification |
| --- | --- | --- |
| Word and LibreOffice set an extended block, and a column set in it, as a continuous section with different left and right margins. Margin-note text boxes stay clear of it | §7.1, §7.6, §11.2 | Generate pages in `tests/office` with a margin-note text box above and below a continuous section with wider margins, and open them in Word and LibreOffice. If a text box overlaps, give the extended block a wrap exclusion for the box |
| LibreOffice and Keynote show the image fallback of OMML inside `a14:m` (or render the OMML) | §8.3 | Open `tests/office/pptx/math-a14.pptx` in each |
| `harfrust`, `icu_segmenter`, `salsa`, `lsp-server` and `krilla` stay maintained | §2.2 | Review at the close of each milestone (§15). All five were maintained at the M0 review (`tests/pdf/README.md`); krilla had not released for six months, though its `main` branch was active. At the M1 review (27 November 2026) all five were maintained again, none with a notice of deprecation or a successor: `harfrust` 0.16.1 pinned, 0.16.2 released that day and taken (D-336-1, #405; the corpus's shaped paragraphs, layout goldens and digests did not change); `icu_segmenter` 2.4.0, `salsa` 0.28.6 and `lsp-server` 0.10.0 current; `krilla` 0.8.2 and `krilla-svg` 0.8.1 current but now nearly six months without a release, with `main` still active (48 commits since September). The crates M1 added to the output path and front ends were maintained too: the `hayro-*` crates (0.7 pinned, the version krilla 0.8 uses; 0.9 released in November, hundreds of commits since September), `usvg` and `resvg` (0.47 pinned for krilla; 0.50 released), `notify` 9.0.0 and `tokio-tungstenite` 0.30.0 current (its `tungstenite` core active). The exception is `lsp-types` 0.97.0, which the language server uses with `lsp-server`: it has not released or changed since June 2024, and rust-analyzer moved to `gen-lsp-types` (#393). `krilla-svg` brings in `rustybuzz` and `ttf-parser`, which are unmaintained (#294). At the M2 review (29 November 2026) all five were maintained, none with a notice of deprecation or a successor: `harfrust` 0.16.2, `icu_segmenter` 2.4.0 and `lsp-server` 0.10.0 current; `salsa` 0.28.6 pinned, 0.28.7 released the day before and taken, with `gungraun` 0.20.0 moved to 0.20.1 (the benchmarks' harness, which brings in `nix` for them only; #589); `krilla` 0.8.2 and `krilla-svg` 0.8.1 still current, now nearly six months without a release, but `main` active (about 60 commits since 0.8.2, the latest that day; no release pending). Of the crates M2 added, `hayagriva` 0.10.1 is likewise without a release since June, with `main` active (the latest commit the day before; no release pending; its advisory ignores: #516), and `saphyr-parser` 0.4.1 current. The patched `hayro-*` crates are 0.7 (the version krilla 0.8 writes embedded pages with, through `hayro-write`); 0.9 was released on 2 November 2026 with fixes for panics, stack overflows and allocations on malformed files, but it bounds neither what a stream decompresses to (#376) nor the recursion of functions and colour spaces (#382), and krilla 0.8 still reads embedded pages with 0.7, so moving would mean two patched copies of `hayro-syntax`. Folio stays on 0.7 until krilla moves to a newer hayro (decision recorded: D-589-1 = A): #376 and #382 are fixed as small patches on the 0.7 copies, and the move is reviewed again at the close of M3 with krilla's releases. `lsp-types` is unchanged (#393) |
| `krilla` gains what Folio needs beyond 0.8.2: page transitions by M4; MathML structure elements, associated files on structure elements, PDF/UA-2 and the corrected PDF 2.0 namespace (fixed on `main`) by M8 | §8.3, §10.4, §11.1 | Contribute upstream; `pdf-writer`, which krilla writes with, has the primitives. Check krilla's releases at the close of M3 and M7 (§15). If a feature is not released in time, `folio-pdf` uses a patched krilla vendored in the repository until a release has it |
| A dated revision of ISO 19005-4 lets base PDF/A-4 embed MathML files added for accessibility | §11.1 | Check when ISO/DIS 19005-4.2 is published (at the close of voting in late 2026); then attach the MathML file under base PDF/A-4 too |
| The dependencies on the output path give the same bytes on every platform. The SVG path (`usvg`, `svgtypes`, `kurbo`, `tiny-skia-path`, `resvg`, `tiny-skia`) and the reading of converted PDF figures (`hayro-interpret`, `hayro-syntax`; #304; `moxcms`, `hayro-jpeg2000`, with one multiply-add form and no CPU-dispatched SIMD; #312) are patched to call `libm` (D-300-1), and the corpus gives the same digests on x86-64 and aarch64 Linux; `crates/folio-pdf/tests/data/colour.pdf` gives the same conversion on aarch64 and on x86-64 with and without SSE 4.1, AVX2 and FMA. krilla itself (sweep gradients, which Folio does not draw) and `skrifa` (colour-glyph transforms and hinting) still call the system's maths library; `zune-jpeg` and `hayro-jbig2` keep SIMD paths chosen by CPU, which compute in integers; the tiny-skia SIMD paths differ only for NaN and out-of-range inputs | §2.4 | The determinism check (§14.2) compares the corpus with digests recorded on another machine. Run it on aarch64, Windows and macOS at the close of each milestone (`tests/README.md` describes the aarch64 run under emulation), and add a corpus document when Folio starts to use one of those features. At the M2 close (29 November 2026, #589) the check passed on x86-64 Linux in `scripts/check.sh`. The aarch64 run is the one made earlier under QEMU, when the patched crates came in (#300, #304, #312), and it passed; it was not repeated. Windows was checked earlier too, and passed. The macOS run is the maintainer's, and is still open (#316, A-316-2) |

The benchmarks at the M2 close (29 November 2026, #589). The instruction counts of `scripts/bench.sh` against `main` (`3b6588f`) moved by −0.2% to +1.6% after `salsa` 0.28.7 and `gungraun` 0.20.1: no regression. Gungraun's runner must match the library, so the baseline ran with `gungraun-runner` 0.20.0 and the branch with 0.20.1. `scripts/bench.sh --wall` ran on the reference machine (`tests/README.md`): 4 cores of an Intel Xeon at 2.10 GHz and 16 GB; the reference document had 98 pages. It ran twice on the branch, back to back, and once on `main` for comparison. p95 figures, run 1 / run 2 / `main`:

| Scenario | p95 | Limit | Status |
| --- | --- | --- | --- |
| `m0-exit` | 45.4 / 41.1 / 44.4 ms | 200 ms | ok |
| `reference-full` | 346.0 / 360.7 / 337.3 ms | 1,000 ms (target 400 ms) | ok |
| `reference-edit` | 253.3 / 242.1 / 238.4 ms | 600 ms | ok |
| `preview-edit` | **102.1 / 92.0 / 89.5 ms** | 80 ms | over the limit, on `main` too |
| `watch-edit` (M1 exit check) | 37.8 / 35.2 / 32.8 ms | 80 ms | ok |
| `watch-paint` | 43.5 / 46.6 / 40.7 ms | 80 ms | ok |
| `watch-image` | 13.3 / 13.2 / 13.1 ms | 80 ms | ok |
| `check-edit` | 108.0 / 120.6 / 97.9 ms | | reported |
| `stylesheet-edit` | 255.9 / 243.8 / 253.1 ms | 1,000 ms (target 400 ms) | ok |
| three variants against one | 1.37× / 1.35× / 1.32× | 2× (target 1.3×) | over the target, within the limit |
| typing, 40 characters, edit to pages | **130.9 / 112.5 / 121.8 ms** | 80 ms | over the limit, on `main` too |

The gated checks pass: `m0-exit` and `watch-edit`, the M1 exit check. Against the figures recorded after #409 (`tests/README.md`), every scenario is slower here, `m0-exit` by about half and `preview-edit` and typing by about two thirds. `main` is as slow as the branch, so the change came during M2 or from the machine, not from the dependency updates. Emit takes 130 ms (median) of the 275 ms full build. Finding the cause is #647. `scripts/fuzz.sh 60` ran every one of its 14 targets for a minute on the same machine, with no failures.

Typst's math layout was adapted to Folio's math tree in M1, which confirms that assumption (§8.2): the glyph, script, fraction, radical, delimiter, accent and table layout of Typst 0.15.1 carried over with its rules, and what Typst's content model and intermediate form gave it (classes, sizes, cramped styles, stretch requests, spacing) is read off the tree instead.

The Office assumptions below were verified in M0 with hand-written files opened in Word and PowerPoint 16.0 (Microsoft 365, build 20527). The files, the scripts that measure them and the measurements are in `tests/office`.

| Verified assumption | Section | Result |
| --- | --- | --- |
| Word balances columns before a continuous section break | §13.2 | Confirmed, mid-page, on the last page of a set that crosses pages, and with three columns. Word balances by its own line breaks and keeps widow and orphan control, so columns can differ by a few lines. A set at the end of the document stays unbalanced without the extra section |
| Exact line spacing approximates a baseline grid in Word | §7.3 | Confirmed when every block is a whole number of grid lines; Word's document grid adds nothing under exact spacing and does not snap back after an off-grid block, so §7.3 pads blocks instead |
| Start overrides and `SEQ` resets reproduce gapped numbering | §11.2 | Confirmed, before and after a field update, with the instance boundaries of §11.2: a start override holds for its whole instance, so a gap in a lower level also ends the instance at the next higher-level item |
| OMML inside `a14:m` renders in PowerPoint | §8.3 | Confirmed for display and inline equations, and kept on save; versions before Microsoft 365 were not available to test |
| PowerPoint covers the effect vocabulary of §10.2 | §10.4 | Confirmed: every entrance, exit and emphasis effect, paragraph-level effects, a motion path, and simultaneous swaps of shapes and of pictures read back as native effects and survive a save |
| Chained motion paths approximate physical timing | §10.3 | Confirmed: PowerPoint moves at a uniform speed in fractions of the slide's width and height, so the writer can predict the deviation; it falls with the square of the number of segments |

The PDF assumptions below were verified in M0 with files written by a krilla 0.8.2 prototype and validated with veraPDF 1.30.4, and for viewers from their source code and documentation, with Acrobat on Windows also driven on screen. The files, the prototype and the results are in `tests/pdf`.

| Verified assumption | Section | Result |
| --- | --- | --- |
| krilla embeds PDF figures as form XObjects | §11.1 | Confirmed: one form XObject that keeps the page's content, fonts and text. krilla refuses it under every PDF/A and PDF/UA level, and veraPDF confirms that the embedded page's marked content breaks PDF/UA-1, so §11.1 converts figures to vector paths under those levels |
| PDF 2.0 MathML structure elements are usable; MathML associated files need PDF/A-4f | §8.3, §11.1 | Confirmed: structure elements pass PDF/A-4, PDF/UA-2 and WTPDF 1.0; an associated file fails base PDF/A-4 (rule 6.9-3) and passes PDF/A-4f. NVDA reads structure elements in Acrobat, Foxit and Firefox, and associated files in Foxit and Firefox only; JAWS reads neither yet. PDF/UA-2 requires MathML for mathematics, so §8.3 writes structure elements at every PDF/A-4 level |
| PDF viewers used in classrooms honour page transitions | §10.4 | Does not hold: browser viewers, Apple devices and whiteboard software ignore them; Acrobat on Windows, Foxit, Okular, Evince and pdfpc play them only in full-screen or presentation mode. On screen, Acrobat on Windows played all eleven styles in full screen and none in normal view. §10.4 keeps the transition as an enhancement that nothing depends on |

## Appendix A. Why the stylesheet language is a CSS-like hybrid

Three designs were compared: **A**, CSS-like declarative rules with no computation; **B**, Typst-style rules written in the same expression language as content and evaluated in order; and **C**, CSS-like rules with expressions allowed only in property values and render templates. Folio uses C, because editor write-back and Office style mapping both need rules that can be read and rewritten without running code.

| Criterion | A. CSS-like | B. Expression language | C. Hybrid |
| --- | --- | --- | --- |
| Expressiveness | Low: no arithmetic, conditions or reuse beyond tokens | Full | Enough: computed values, templates, tokens |
| Static inspection (lint, strict mode, "which rule styles this?") | Complete without evaluation | Only after evaluation | Complete for rule structure |
| Editor write-back | Lossless | Unreliable for arbitrary code | Lossless for rules; templates edited as code |
| Mapping to Word styles and PowerPoint layouts | Direct | Weak where rules return arbitrary content | Direct for rules; templates follow §5.3 |
| Incremental restyling | Fast, invalidation per property | Slower, order-dependent | Fast, plus memoised values |
| Content/style separation | Strong | Weak | Strong |
| Syntaxes to learn | Two | One | Two, with a small style side |

The risks of C are a boundary between values and templates that needs a precise grammar, and pressure to add loops or conditionals over rules; reusable rule sets belong in package components instead. In practice an author meets several syntaxes: markup, script, stylesheet rules, render templates, and native and LaTeX math.
