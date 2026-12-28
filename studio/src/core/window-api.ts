// What a window may ask of the core process (SPEC §12.4, #140), over its own
// port: `windowApi`, made of one function for each part of the window, whose
// calls `StudioCore` answers, or folio-node through it. What a window's calls
// share, the pages it laid out last, is its `LaidPages`.

import type { Build } from "@folio/panels";

import {
  type AddonPages, type AddonProject, apiAtLeast, type CommentArea, type Misspelling, type Place, type ShownComment,
  type StudioCore, type WindowTyping,
} from "./studio-core.ts";

/**
 * The calls a window may make over its port, as an object for
 * @folio/client's `serve`: methods only, so that nothing else of the core
 * is reachable. Each window is numbered, so that it is not told of its own
 * edits; glyphs come from the pages a layout's token names, as
 * @folio/editor's `KeptPages` keeps them: the latest pages of each font key.
 */
export function windowApi(core: StudioCore, window: number): object {
  const laid = new LaidPages();
  return Object.assign(Object.create(null) as object,
    projectCalls(core, window),
    bufferCalls(core, window, laid),
    drawingCalls(core, window),
    formulaCalls(core, window),
    layoutCalls(core, laid),
    blockCalls(core, laid),
    floatCalls(core, laid),
    selectionCalls(core, laid),
    noteCalls(core, laid),
    tableCalls(core, laid),
    spellingCalls(core, laid),
    inspectionCalls(core),
    sourceCalls(core, laid),
    commentCalls(core),
    areaCalls(core, laid),
    outputCalls(core),
    styleCalls(core),
    stepCalls(core));
}

/** An element on the pages, as the display lists name it: a node of the sources and its instance. */
interface PageRef { source: bigint; instance: bigint }

/** A build as a panel or the editor names it, its parts left out filled in. */
const buildOf = (b: Partial<Build>) => ({ target: b.target ?? "pdf", variant: b.variant ?? null, version: b.version ?? null });

/** The pages a window laid out last, and what its later calls read of that layout. */
class LaidPages {
  pages: AddonPages | null = null;
  /** The layout's number, by which the window names it. */
  token = 0;
  /** The typing fast path of the build laid out. */
  typing: WindowTyping | null = null;
  /** The sources' revision when the pages were laid out. */
  revision = -1;
  build: { target: string; variant: string | null; version: string | null } | null = null;
  /** Whether the pages hold what the variant hides, faded (#153). */
  ghosted = false;
  /** The words the last spelling check found, and the layout it was of. */
  spelled: { token: number; places: Place[] } | null = null;
  /** The font key of each layout's pages, by its token. */
  private readonly fonts = new Map<number, string>();
  /** The latest pages of each font key, which draw its glyphs. */
  private readonly byFonts = new Map<string, AddonPages>();

  /** Numbers the layout of `pages`, and keeps them for the glyphs of their fonts. */
  keepFonts(): void {
    const { fonts, byFonts } = this;
    const pages = this.pages!;
    // Without a font key, pages answer only for themselves.
    const key = pages.fonts ?? `#${this.token + 1}`;
    fonts.set(++this.token, key);
    if (fonts.size > 1024) fonts.delete(fonts.keys().next().value!);
    byFonts.delete(key);
    byFonts.set(key, pages);
    if (byFonts.size > 4) byFonts.delete(byFonts.keys().next().value!);
  }

  /** The pages that draw the glyphs of the layout `token` names, while they are kept. */
  keptOf(token: number): AddonPages | undefined {
    return this.byFonts.get(this.fonts.get(token) ?? "\0");
  }

  /** The index of an element on the pages, where the addon finds it. */
  elementOf(ref: PageRef): number | null {
    return this.pages?.elementOf?.(`${ref.source}:${ref.instance}`) ?? null;
  }
}

/** The project as a whole: its files, its settings, and what other windows did. */
function projectCalls(core: StudioCore, window: number) {
  return {
    info: () => core.info(),
    addFile: (name: string, bytes: Uint8Array, taken: string[]) => core.addFile(name, bytes, taken),
    filePaths: () => core.filePaths(),
    // The navigator's Files tab (#1568).
    newFile: (path: string, text: string) => core.newFile(path, text),
    renameFile: (from: string, to: string) => core.renameFile(from, to),
    deleteFile: (path: string) => core.deleteFile(path),
    // Project settings (#160).
    settings: () => core.settings(),
    editSettings: (change: unknown) => core.editSettings(change),
    changes: (since: number, epoch: number) => core.changes(window, since, epoch),
    save: (path: string) => core.save(path),
    saved: (paths: string[]) => core.saved(paths),
    composing: (open: boolean) => core.setComposing(window, open === true),
  };
}

/** @folio/editor's core: the buffers' transactions. */
function bufferCalls(core: StudioCore, window: number, laid: LaidPages) {
  return {
    open: (path: string) => core.openBuffer(path),
    transact: (path: string, label: string, ops: unknown[], group: number | null) =>
      core.transact(window, path, label, correction(core, path, ops), group, laid.typing),
    copyMarkup: (path: string, range: { start: number; end: number }, shown: unknown[]) => core.copyMarkup(path, range, shown),
    undo: (path: string) => core.undo(window, path),
    redo: (path: string) => core.redo(window, path),
  };
}

/** The graphic editor (#156): a drawing read as parts, and its drags. */
function drawingCalls(core: StudioCore, window: number) {
  return {
    graphic: (b: Build, path: string, at: number) => {
      // An addon before 0.2.16 reads no drawing: a double click on the pages
      // finds none; one before 0.2.29 none on a version's pages, which it
      // would read on the variant's.
      const project = core.panels;
      const { target, variant, version } = buildOf(b);
      if (version !== null && !apiAtLeast(core.info().api, "0.2.29")) return null;
      return project.graphic ? project.graphic(target, variant, path, at, version) : null;
    },
    graphicLabel: (b: Build, path: string, at: number, part: number, x: number, y: number) => {
      const project = core.panels;
      if (!project.graphicLabel) throw new Error("this addon cannot edit drawings: it needs folio-node 0.2.16 or later");
      const { target, variant, version } = buildOf(b);
      return project.graphicLabel(target, variant, path, at, part, x, y, version);
    },
    graphicEdit: (path: string, label: string, op: unknown, group: number | null) =>
      core.graphicEdit(window, path, label, op, group),
  };
}

/** The maths editor (#155). */
function formulaCalls(core: StudioCore, window: number) {
  return {
    mathFormula: (path: string, at: number) => core.mathFormula(path, at),
    mathText: (path: string) => core.bufferText(path),
    mathEdit: (path: string, label: string, op: unknown, group: number | null) =>
      core.mathEdit(window, path, label, op, group),
    // An addon before 0.2.26 says nothing of a formula: its caret is still said.
    formulaSpeech: (b: Build, path: string, at: number) => {
      const { target, variant, version } = buildOf(b);
      return core.panels.formulaSpeech?.(target, variant, version, path, at) ?? null;
    },
  };
}

/** @folio/editor's core: a build's pages, their caret maps and their glyphs. */
function layoutCalls(core: StudioCore, laid: LaidPages) {
  return {
    layout: (b: Build & { ghosts?: boolean }) => {
      const built = buildOf(b);
      // Pages with what the variant hides faded in (#153) type through
      // the full path: the fast path lays out the variant's own pages.
      const ghosts = b.ghosts === true;
      laid.pages = core.pages(built, ghosts);
      laid.ghosted = ghosts;
      laid.revision = core.sourcesRevision;
      laid.build = built;
      // The fast path goes on from these pages.
      laid.typing = ghosts ? null : core.settleTyping(built, laid.typing);
      laid.keepFonts();
      const lists = laid.pages.lists.map((l) => new Uint8Array(l));
      // The window asks for the caret maps of the pages it shows (`carets`).
      if (laid.pages.caretPages) return { lists, token: laid.token };
      const caret = typeof laid.pages.caret === "string" ? JSON.parse(laid.pages.caret) as unknown : laid.pages.caret;
      return { lists, caret, token: laid.token };
    },
    carets: (request: object, of?: number) => {
      if (!laid.pages?.caretPages || (of !== undefined && of !== laid.token)) return null;
      return JSON.parse(laid.pages.caretPages(request)) as unknown;
    },
    glyphs: (font: number, size: number, glyphs: string[], of?: number) => {
      if (of === undefined) return laid.pages?.glyphs(font, size, glyphs) ?? null;
      // Fonts no longer kept: the viewer asks again later.
      const kept = laid.keptOf(of);
      if (!kept) throw new Error("the pages of that layout are no longer kept: ask again");
      return kept.glyphs(font, size, glyphs);
    },
    typedCaret: () => core.typedCaret(laid.typing),
    canShowHidden: () => core.canShowHidden,
  };
}

/**
 * Block handles (#150) over the pages the window laid out last, and the
 * navigator's outline (#1568) of them. A drop on pages of an older revision
 * of the sources is refused by the addon.
 */
function blockCalls(core: StudioCore, laid: LaidPages) {
  return {
    blockAt: (page: number, x: number, y: number) => laid.pages?.blockAt?.(page, x, y) ?? null,
    handles: (page: number, request: { block: number | null; dragged: number | null }) => {
      if (!laid.pages?.overlay) throw new Error("the addon draws no handles");
      // The addon takes a field left out, not null, for none.
      return new Uint8Array(laid.pages.overlay(page, { block: request.block ?? undefined, dragged: request.dragged ?? undefined }));
    },
    dropBlock: (dragged: PageRef, target: PageRef) => {
      const shown = laid.pages;
      const project = core.panels;
      if (!shown || !project.dropBlock) return null;
      const block = laid.elementOf(dragged);
      const index = laid.elementOf(target);
      return block === null || index === null ? null : project.dropBlock(shown, block, index);
    },
    // The navigator's outline (#1568) of the pages the window laid out
    // last, named by their layout's token; null where the addon has none,
    // the pages show what the variant hides, or the sources have changed
    // since (the next layout reads it again).
    outline: () => {
      const shown = laid.pages;
      const project = core.panels;
      if (!shown || laid.ghosted || !project.outline || laid.revision !== core.sourcesRevision) return null;
      return { token: laid.token, entries: project.outline(shown) };
    },
    // An outline entry dragged onto another: a drop as the page's handles make it.
    outlineDrop: (of: number, dragged: number, target: number) => {
      const shown = laid.pages;
      const project = core.panels;
      if (of !== laid.token || !shown || !project.dropBlock) return null;
      return project.dropBlock(shown, dragged, target);
    },
  };
}

/** Floats (#150): their placements and widths, as style changes. */
function floatCalls(core: StudioCore, laid: LaidPages) {
  return {
    floatTargets: (page: number, ref: PageRef) => {
      const shown = laid.pages;
      if (!shown?.floatTargets) return [];
      const index = laid.elementOf(ref);
      return index === null ? [] : shown.floatTargets(page, index);
    },
    formatFloat: (ref: PageRef, set: [string, string | null][]) => {
      const shown = laid.pages;
      const index = laid.elementOf(ref);
      if (!shown || index === null || !core.panels.formatFloat) throw new Error("the float is not on the pages laid out last");
      return core.panels.formatFloat(shown, index, set);
    },
    resizeObject: (ref: PageRef, page: number, width: number) => {
      const shown = laid.pages;
      const index = laid.elementOf(ref);
      if (!shown || index === null || !core.panels.resizeObject) throw new Error("the float is not on the pages laid out last");
      return core.panels.resizeObject(shown, index, page, width);
    },
  };
}

/** Inputs and live regions chosen on the page for the step editor. */
function selectionCalls(core: StudioCore, laid: LaidPages) {
  return {
    selectableAt: (page: number, x: number, y: number, anywhere: boolean) => {
      const shown = laid.pages;
      if (!shown || !core.panels.selectableAt) return null;
      return core.panels.selectableAt(shown, page, x, y, anywhere);
    },
  };
}

/**
 * Margin notes (#150): added by a click in the margin column, moved by a
 * drag to the body line they are anchored after.
 */
function noteCalls(core: StudioCore, laid: LaidPages) {
  return {
    marginColumn: (page: number) => laid.pages?.marginColumn?.(page) ?? null,
    marginNotes: () => laid.pages?.marginNotes?.() ?? [],
    noteAnchor: (page: number, x: number, y: number, ref?: PageRef) => {
      const shown = laid.pages;
      if (!shown || !core.panels.noteAnchor) return null;
      const index = ref ? laid.elementOf(ref) : undefined;
      if (index === null) return null;
      return core.panels.noteAnchor(shown, page, x, y, index);
    },
    addNote: (page: number, x: number, y: number, kind: string) => {
      const shown = laid.pages;
      if (!shown || !core.panels.addNote) return null;
      return core.panels.addNote(shown, page, x, y, kind);
    },
    moveNote: (ref: PageRef, page: number, x: number, y: number) => {
      const shown = laid.pages;
      const index = laid.elementOf(ref);
      if (!shown || index === null || !core.panels.moveNote) return null;
      return core.panels.moveNote(shown, index, page, x, y);
    },
  };
}

/**
 * Table columns (#150): a grid's column edges on the page, and the
 * `column-tracks` a drag of one writes, as a style change.
 */
function tableCalls(core: StudioCore, laid: LaidPages) {
  return {
    tableColumns: (page: number, x: number, y: number) => {
      const shown = laid.pages;
      const found = shown && core.panels.tableColumns ? core.panels.tableColumns(shown, page, x, y) : null;
      if (!found) return null;
      const [source, instance] = found.span.split(":");
      return { grid: { source: BigInt(source!), instance: BigInt(instance!) }, x: found.x, y: found.y,
        width: found.width, height: found.height, edges: found.edges };
    },
    resizeColumn: (ref: PageRef, page: number, edge: number, x: number) => {
      const shown = laid.pages;
      const index = laid.elementOf(ref);
      if (!shown || index === null || !core.panels.resizeColumn) throw new Error("the table is not on the pages laid out last");
      return core.panels.resizeColumn(shown, index, page, edge, x);
    },
  };
}

/** Spell checking (#148). */
function spellingCalls(core: StudioCore, laid: LaidPages) {
  return {
    // The misspelled words of the build the window
    // laid out last, with each page's squiggles over those pages, while
    // the sources are as they were laid out (a save changes none); null
    // otherwise, or with an addon before API 0.2.9.
    spelling: async () => {
      const project = core.panels;
      const fresh = () => laid.pages !== null && laid.build !== null && laid.revision === core.sourcesRevision;
      if (!fresh() || !laid.pages!.overlay || !project.spelling) return null;
      const asked = laid.token;
      const { target, variant, version } = laid.build!;
      // Off the core's thread where the addon can, so that a keystroke
      // meanwhile is answered at once; an edit cancels it.
      // Any change of the project cancels the job, a save or a buffer
      // opened too: while the pages are still the sources', it is asked
      // again, and at last checked here.
      let misspellings: Misspelling[] | null = null;
      for (let attempt = 0; misspellings === null; attempt++) {
        try {
          misspellings = project.spellingAsync && attempt < 3
            ? await project.spellingAsync(target, variant, version)
            : project.spelling(target, variant, version);
        } catch (e) {
          if (!fresh() || laid.token !== asked) return null;
          if (!project.spellingAsync || attempt >= 3) throw e;
        }
      }
      if (!fresh() || laid.token !== asked) return null;
      laid.spelled = { token: asked, places: misspellings.map(({ path, start, end }) => ({ path, start, end })) };
      return { token: asked, misspellings };
    },
    // The squiggles over one page of the layout `of` names, for the words
    // `spelling` found in it: a page a call, so that a keystroke waits for
    // one page's at most. Null once that layout is no longer the last.
    squiggles: (of: number, page: number) => {
      if (!laid.pages?.overlay || !laid.spelled || laid.spelled.token !== of || laid.token !== of
        || laid.revision !== core.sourcesRevision || page < 0 || page >= laid.pages.lists.length) {
        return null;
      }
      return new Uint8Array(laid.pages.overlay(page, { misspellings: laid.spelled.places }));
    },
    suggest: (lang: string, word: string) => core.panels.suggest?.(lang, word) ?? [],
  };
}

/** @folio/panels' core: the language features, the inspector and the insert menu. */
function inspectionCalls(core: StudioCore) {
  return {
    builds: () => core.panels.builds(),
    complete: (path: string, byte: number) => core.panels.complete(path, byte),
    hover: (path: string, byte: number) => core.panels.hover(path, byte),
    inspect: (b: Build, path: string, byte: number, end?: number) =>
      core.panels.inspect(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null),
    styles: (b: Build, path: string, byte: number, end?: number) =>
      core.panels.styles(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null),
    insertable: () => core.panels.insertable(),
    // An addon before API 0.2.12 has no forms or menu: the panels fall
    // back to a form of the fields' types and to `insertable`.
    inspectorForm: (b: Build, path: string, byte: number, end?: number, lang?: string) => {
      const project = core.panels;
      if (!project.inspectorForm) return null;
      return project.inspectorForm(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null, lang ?? null);
    },
    insertMenu: (lang?: string) => core.panels.insertMenu?.(lang ?? null) ?? [],
    // What the project's components add to the window (#1563): none from
    // an addon before API 0.2.47.
    contributions: (b: Build, lang?: string) =>
      core.panels.contributions?.(buildOf(b).target, buildOf(b).variant, buildOf(b).version, lang ?? null) ?? null,
  };
}

/**
 * The source pane (#157), labels, and what the pages say: an addon before
 * API 0.2.14 finds no definitions, renames nothing and finds no source on
 * the pages.
 */
function sourceCalls(core: StudioCore, laid: LaidPages) {
  return {
    definition: (path: string, byte: number) => core.panels.definition?.(path, byte) ?? [],
    // The labels a reference can name (#160).
    labels: (b: Build) => {
      const project = core.panels;
      if (!project.labels) throw new Error("this addon lists no labels: it needs folio-node 0.2.33 or later");
      const { target, variant } = buildOf(b);
      return project.labels(target, variant);
    },
    rename: (path: string, byte: number, to: string) => {
      const project = core.panels;
      if (!project.rename) throw new Error("this addon cannot rename labels: it needs folio-node 0.2.14 or later");
      return project.rename(path, byte, to);
    },
    // A point of the pages the window laid out last, with what the variant
    // hides where they hold it (#153).
    sourceAt: (b: Build, page: number, x: number, y: number) => {
      const { target, variant, version } = buildOf(b);
      const project = core.panels;
      if (laid.ghosted) return project.ghostSourceAt?.(target, variant, version, page, x, y) ?? null;
      return project.sourceAt?.(target, variant, version, page, x, y) ?? null;
    },
    // The accessible mirror of the page a window shows (#158).
    pageMirror: (b: Build, page: number) => {
      const { target, variant, version } = buildOf(b);
      return core.panels.pageMirror?.(target, variant, version, page) ?? null;
    },
  };
}

/**
 * Comments (#173) and definitions (#160): what the sources hold of them, and
 * the changes that edit them, which the window makes through its session.
 */
function commentCalls(core: StudioCore) {
  return {
    comments: (path: string) => {
      const project = core.panels;
      if (!project.comments) throw new Error("this addon reads no comments: it needs folio-node 0.2.23 or later");
      return project.comments(path);
    },
    commentEdits: (path: string, change: unknown) => {
      const project = core.panels;
      if (!project.commentEdits) throw new Error("this addon reads no comments: it needs folio-node 0.2.23 or later");
      return project.commentEdits(path, change);
    },
    // The project's top-level `#let` constants and functions.
    definitions: (variant: string | null, version: string | null) => {
      const project = core.panels;
      if (!project.definitions) throw new Error("this addon lists no definitions: it needs folio-node 0.2.34 or later");
      return project.definitions(variant, version);
    },
    definitionEdit: (change: unknown) => {
      const project = core.panels;
      if (!project.definitionEdit) throw new Error("this addon lists no definitions: it needs folio-node 0.2.34 or later");
      return project.definitionEdit(change);
    },
  };
}

/** Where the pages the window laid out last show bytes of a source. */
function areaCalls(core: StudioCore, laid: LaidPages) {
  return {
    // Where the pages of the layout `of` names show each comment of a
    // source, read while the sources are as they were laid out, so that
    // the comments' bytes are the pages'; null once that layout is not the
    // last, or with an addon before API 0.2.23.
    commentAreas: (of: number, path: string): ShownComment[] | null => {
      const shown = laid.pages;
      const project = core.panels;
      if (!shown?.find || !project.comments || laid.token !== of || laid.revision !== core.sourcesRevision) return null;
      const comments = project.comments(path) as { start: number; end: number; resolved: boolean }[];
      return comments.map(({ start, end, resolved }) => ({ start, end, resolved, areas: shown.find!(path, start, end) }));
    },
    // Where the pages of the layout `of` names show bytes `start`..`end` of
    // a source: the object the floating toolbar stands beside (#1569); null
    // once that layout is not the last.
    sourceAreas: (of: number, path: string, start: number, end: number): CommentArea[] | null => {
      const shown = laid.pages;
      if (!shown?.find || laid.token !== of || laid.revision !== core.sourcesRevision) return null;
      return shown.find(path, start, end);
    },
    // The first page of the pages laid out last that shows bytes of a
    // source, where a summary row of a component leads (#1563); null where
    // none does, or with an addon before API 0.2.23.
    pageOf: (path: string, start: number, end: number): number | null => {
      // Only pages laid out from the sources as they are: bytes of an
      // earlier revision would name other places.
      if (laid.revision !== core.sourcesRevision) return null;
      const areas = laid.pages?.find?.(path, start, end) ?? [];
      return areas.length === 0 ? null : Math.min(...areas.map((a) => a.page));
    },
  };
}

/** Export (#158), and what a build gives: its Word outline, its diagnostics, its deck. */
function outputCalls(core: StudioCore) {
  return {
    // The builds written where the manifest puts them.
    exportBuilds: (builds: Build[] | null) => core.exportBuilds(builds),
    // The export dialog's list (#1571).
    exportPlan: () => core.exportPlan(),
    // The target views (#153): what a variant's Word document holds.
    docxOutline: (variant: string | null, version: string | null) => {
      const project = core.panels;
      if (!project.docxOutline) throw new Error("this addon has no DOCX outline: it needs folio-node 0.2.15 or later");
      return project.docxOutline(variant, version);
    },
    check: (b: Build) => {
      const { target, variant, version } = buildOf(b);
      return JSON.parse(core.panels.check(target, variant, version).diagnostics) as unknown;
    },
    deckManifest: (b: Build) => core.panels.deckManifest(buildOf(b).target, buildOf(b).variant),
  };
}

/**
 * @folio/panels' style and master editors (#152): the changes they answer,
 * which the window makes through its session.
 */
function styleCalls(core: StudioCore) {
  return {
    stylesheets: () => styling(core).stylesheets!(),
    styleRules: (path: string) => styling(core).styleRules!(path),
    setDeclaration: (rule: unknown, property: string, value: string | null) =>
      styling(core).setDeclaration!(rule, property, value),
    elementStyle: (b: Build, path: string, byte: number, end?: number) =>
      styling(core).elementStyle!(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null),
    formatElement: (b: Build, path: string, byte: number, end: number | undefined, property: string,
      value: string | null) =>
      styling(core).formatElement!(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null, property, value),
    promote: (path: string, byte: number, to: unknown) => styling(core).promote!(path, byte, to),
    masters: () => styling(core).masters!(),
    setMasterProperty: (sheet: string | null, target: unknown, property: string, value: string | null) =>
      styling(core).setMasterProperty!(sheet, target, property, value),
  };
}

/**
 * @folio/panels' step editor (#154): the changes it answers, which the
 * window makes through its session, as the style editor's.
 */
function stepCalls(core: StudioCore) {
  return {
    deckSteps: (b: Build) => stepping(core).deckSteps!(buildOf(b).target, buildOf(b).variant),
    moveStep: (b: Build, path: string, byte: number, end: number | undefined, to: number) =>
      stepping(core).moveStep!(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null, to),
    setSteps: (b: Build, path: string, byte: number, end: number | undefined, steps: string) =>
      stepping(core).setSteps!(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null, steps),
    liveSamples: (b: Build, path: string, byte: number, end?: number) =>
      stepping(core).liveSamples!(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null),
    setSamples: (b: Build, path: string, byte: number, end: number | undefined, samples: unknown) =>
      stepping(core).setSamples!(buildOf(b).target, buildOf(b).variant, path, byte, end ?? null, samples),
  };
}

/** The project, where its addon edits steps (API 0.2.17); else why not. */
function stepping(core: StudioCore): AddonProject {
  const project = core.panels;
  const calls = ["deckSteps", "moveStep", "setSteps", "liveSamples", "setSamples"] as const;
  if (calls.some((call) => typeof project[call] !== "function")) {
    throw new Error("this addon does not edit steps: it needs folio-node 0.2.17 or later");
  }
  return project;
}

/** The project, where its addon edits styles (API 0.2.11); else why not. */
function styling(core: StudioCore): AddonProject {
  const project = core.panels;
  const calls = ["stylesheets", "styleRules", "setDeclaration", "elementStyle", "formatElement", "promote",
    "masters", "setMasterProperty"] as const;
  if (calls.some((call) => typeof project[call] !== "function")) {
    throw new Error("this addon does not edit styles: it needs folio-node 0.2.11 or later");
  }
  return project;
}

/**
 * A spelling correction, as a window's session sends it through its queue
 * of calls: one operation `{ op: "correctSpelling", misspelling,
 * suggestion }`, expanded here into the operations that make it
 * (`Project.correction`), checked against the source as it stands, whatever
 * other windows did since, and made in the same step. Other operations as
 * they are.
 */
function correction(core: StudioCore, path: string, ops: unknown[]): unknown[] {
  const [op] = ops;
  const asked = op as { op?: string; misspelling?: Misspelling; suggestion?: unknown } | undefined;
  if (ops.length !== 1 || asked?.op !== "correctSpelling") return ops;
  const { misspelling, suggestion } = asked;
  if (!misspelling || typeof suggestion !== "string" || misspelling.path !== path) {
    throw new Error("a spelling correction names a misspelling of the file it edits and a suggestion");
  }
  const project = core.panels;
  if (!project.correction) throw new Error("this addon does not correct spelling");
  return project.correction(misspelling, suggestion);
}
