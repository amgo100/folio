// Folio Studio's window (SPEC §12.4, #145): the project edited in place.
// @folio/editor's `<folio-editor>` shows the pages of the build chosen and
// takes typing, clicks and selections into an `EditorSession`; the panels
// of @folio/panels (build switcher, inspector, style panel, diagnostics,
// step strip and the source pane) work on the same session. Both reach the
// core process through one MessagePort: the buffers, transactions, layout
// and language features are the core's. The window runs sandboxed, without
// Node; the main process is reached only through the few calls the preload
// script exposes (open, save's menu, problems). The style editor and the
// master editor (#152) change stylesheets through the same session, so
// their edits are undone, saved and shared with other windows as typing is.
// The view switcher (#153) shows the build's pages, a deck's slides or the
// variant's Word outline, and a second page editor shows another variant
// beside the first, both editing the same buffers.

import { Connection } from "@folio/client";
import {
  type BlockDrop, byteLength, type Chosen, type NoteCaret, type NoteRect, type TableColumns, type FloatTarget, type StyleChange as FloatChange, type CaretData, type CaretPages, type CaretRequest, type EditorCore, EditorSession, type HandleRequest, type InstanceRef, type Layout, type Op,
  sliceBytes,
} from "@folio/editor";
import { CHOOSE_EVENT, defineFolioEditor, type FolioEditorElement } from "@folio/editor/element";
import {
  type Build, type CommentChange, type Contributions, ContributionsModel, type SummaryRow, type CommentEdit, type Completion, type DeckManifest, type DocComment, type Definition, type DefinitionChange, DefinitionsPanel, type Diagnostic, type DocxOutline, DocxOutlineView,
  type ElementStyle, type Hover, type Insertable, type LetDefinition, type InspectorForm, type Inspection, MasterEditor, type Masters,
  type MasterTarget, type MenuEntry, type MirrorNode, PageMirror, Panels, type PanelsCore, PressGate, type PromoteTo, type Renaming, type RuleRef,
  type LiveSamples, type Sample, type SheetRule, type SlideSteps, type SourceAt, type StepChange, StepEditor,
  LocalFormatting, importedSource, isDataFile, type StyleChange, type StyleCore, StyleEditor, type Styles, type TargetCore, Toolbar,
} from "@folio/panels";
import { definePanels, type FolioSourcePaneElement } from "@folio/panels/element";
import { onUserEdit } from "@folio/panels/source";
import { defineStyleEditors } from "@folio/panels/style-element";
import { defineToolbar } from "@folio/panels/toolbar-element";
import { defineLocalFormatting } from "@folio/panels/formatting-element";
import { defineStepEditor } from "@folio/panels/step-element";
import { definePageMirror } from "@folio/panels/mirror-element";
import { defineTargetViews } from "@folio/panels/targets-element";
import { defineDefinitionsPanel } from "@folio/panels/definitions-element";
import type { FolioPageElement } from "@folio/viewer/element";
import type { Graphic, GraphicOp, StyleChange as GraphicChange } from "@folio/graphic-editor";
import type { MathCaret, MathFormula, MathOp } from "@folio/math-editor";

import type { BufferChange, Changes, DeclarableComponent, EditEvent, ProjectInfo } from "../shared/messages.ts";
import type { Exported, ExportPlan } from "../core/studio-core.ts";
import { ExportDialog } from "./export.ts";
import { pageInView, Views } from "./views.ts";
import { ComparePane, followComposition, receive } from "./compare.ts";
import { Frame, type FrameChange } from "./frame.ts";
import { type Outline, OutlineView } from "./outline.ts";
import { FilesView } from "./files.ts";
import { AskDialog } from "./ask.ts";
import { FloatingToolbar } from "./float-toolbar.ts";
import { type Command, Palette } from "./palette.ts";
import { TouchLog } from "./touches.ts";
import { DrawingEditing, OverlayLayers } from "./drawing.ts";
import { ContributionsView } from "./contributions.ts";
import { ShowHidden } from "./hidden.ts";
import { MathEditing } from "./math.ts";
import { type CommentArea, Comments, type CommentsCalls, type ShownComment } from "./comments.ts";
import { Spelling, type SpellingAnswer, type SpellingCore } from "./spelling.ts";
import { NewProjectDialog } from "./new-project.ts";
import { ImageDialog, markupText, stringLiteral } from "./assets.ts";
import { TableDialog, tableItem } from "./table.ts";
import { docCall, docCallsAt, docChanges, DocumentDialog, subjectText, titleText } from "./document.ts";
import { describe, LabelDialog, type LabelEntry, ReferenceDialog, referenceMarkup } from "./references.ts";
import { SettingsDialog, type Settings, type SettingsChange, type SettingsCore } from "./settings.ts";

/** What the preload script exposes (`preload.cts`). */
/** The data-file field an *Import…* reads the file into (#160). */
interface ImportTarget { field: string; file: string; reader: string | null; rest: string; fixed: boolean }

interface Bridge {
  connect(): void;
  openProject(): Promise<string | null>;
  /** The project templates (#160), with the components each declares. */
  templates(): Promise<{ name: string; what: string; declares: string[] }[]>;
  /** The first-party components a new project can declare (D-1602-1). */
  components(): Promise<DeclarableComponent[]>;
  /** Studio's version, commit and system (#2029). */
  about(): Promise<string>;
  /** Starts a project from a template, declaring `components` too: resolves with an error message, or null. */
  newProject(name: string, components?: string[]): Promise<string | null>;
  status(): Promise<{ root: string | null; problem: string | null }>;
  onCommand(listener: (command: string) => void): void;
  onProblem(listener: (problem: string) => void): void;
  /** Asks the window for what it still holds before it closes or another project opens (#2033). */
  onFlush(listener: (core: boolean) => Promise<string[]>): void;
  /** Presents a variant's slides (#154), from a slide and step where given (#1571). */
  present(variant: string | null, start?: { slide: number; step: number; part?: number } | null): void;
  /** Tells the window that the presentation ended. */
  onPresentationEnded(listener: () => void): void;
  /** Asks for an image or a data file to bring into the project (#160). */
  chooseFile(kind: "image" | "data"): Promise<{ name: string; bytes: Uint8Array; taken: string[] } | { error: string } | null>;
}

declare global {
  interface Window {
    studio: Bridge;
    folioStudio?: StudioWindow;
  }
}

/** What the status bar says while a presentation runs. */
const PRESENTING = "Presenting: Escape in a presentation window ends it.";

/** CSS pixels per point at 100%. */
const PX_PER_PT = 96 / 72;
const ZOOMS = [0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4];

/**
 * The core process as this window calls it (`windowApi` in
 * `studio-core.ts`): @folio/editor's core and @folio/panels' core on one
 * port, and the window's own calls. `build` is the build the pages are
 * laid out for, the same object the panels' build switcher changes.
 */
export class StudioClient implements SettingsCore, CommentsCalls, EditorCore, PanelsCore, SpellingCore, StyleCore, TargetCore {
  readonly build: Build = { target: "pdf", variant: null, version: null };
  /** Whether layouts show what the variant hides, faded (`hidden.ts`). */
  ghosts = false;
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]): Promise<T> { return this.connection.call<T>(0, method, args); }

  info(): Promise<ProjectInfo> { return this.call("info"); }
  /** The changes this window did not make, once the project is past `since`. */
  changes(since: number, epoch: number): Promise<Changes> { return this.call("changes", since, epoch); }
  save(path: string): Promise<EditEvent["state"]> { return this.call("save", path); }
  /** Tells the core whether an input method's composition is open: nothing is saved by itself meanwhile (#2033). */
  composing(open: boolean): Promise<void> { return this.call("composing", open); }
  /** What composes in this window: a session, or the document's own fields. */
  private readonly composers = new Set<object>();
  /** `who` opened a composition, or ended it; the core hears of the first and of the last. */
  composes(who: object, open: boolean): void {
    const before = this.composers.size > 0;
    if (open) this.composers.add(who);
    else this.composers.delete(who);
    const now = this.composers.size > 0;
    if (now !== before) void this.composing(now).catch(() => {});
  }

  // @folio/editor's core.
  /** The project's revision when a buffer was last opened: its text holds every change before. */
  openedAt = 0;
  async open(path: string) {
    const opened = await this.call<{ text: string; state: EditEvent["state"]; revision: number }>("open", path);
    this.openedAt = opened.revision;
    return opened;
  }
  transact(path: string, label: string, ops: Op[], group: number | null) {
    return this.call<EditEvent>("transact", path, label, ops, group);
  }
  undo(path: string) { return this.call<EditEvent>("undo", path); }
  // The drawing editor's calls (#156).
  graphic(build: Build, path: string, at: number) { return this.call<Graphic | null>("graphic", build, path, at); }
  graphicLabel(build: Build, path: string, at: number, part: number, x: number, y: number) {
    return this.call<GraphicChange>("graphicLabel", build, path, at, part, x, y);
  }
  graphicEdit(path: string, label: string, op: GraphicOp, group: number | null) {
    return this.call<EditEvent>("graphicEdit", path, label, op, group);
  }
  // The maths editor's calls (#155).
  mathFormula(path: string, at: number) { return this.call<MathFormula | null>("mathFormula", path, at); }
  mathText(path: string) { return this.call<string>("mathText", path); }
  mathEdit(path: string, label: string, op: MathOp, group: number | null) {
    return this.call<{ event: EditEvent; caret: MathCaret | null }>("mathEdit", path, label, op, group);
  }
  formulaSpeech(build: Build, path: string, at: number) { return this.call<string | null>("formulaSpeech", build, path, at); }
  redo(path: string) { return this.call<EditEvent>("redo", path); }
  layout() { return this.call<Layout>("layout", { ...this.build, ghosts: this.ghosts }); }
  canShowHidden() { return this.call<boolean>("canShowHidden"); }
  /** The labels a reference can name in the build edited (#160). */
  labels() { return this.call<LabelEntry[]>("labels", this.build); }
  // The navigator's Files tab (#1568).
  newFile(path: string, text: string) { return this.call<string>("newFile", path, text); }
  renameFile(from: string, to: string) { return this.call<string>("renameFile", from, to); }
  deleteFile(path: string) { return this.call<void>("deleteFile", path); }
  // The navigator's outline (#1568).
  outline() { return this.call<Outline | null>("outline"); }
  outlineDrop(token: number, dragged: number, target: number) {
    return this.call<{ path: string; ops: unknown[] } | null>("outlineDrop", token, dragged, target);
  }
  /** Writes a file into the project under `assets/` (#160): its path. */
  addFile(name: string, bytes: Uint8Array, taken: string[]) {
    // A view on a buffer one byte longer, so that the call copies the bytes
    // rather than transferring their buffer, which the core process's port
    // (a `MessagePortMain`) does not carry.
    const copy = new Uint8Array(new ArrayBuffer(bytes.byteLength + 1), 0, bytes.byteLength);
    copy.set(bytes);
    return this.call<string>("addFile", name, copy, taken);
  }
  /** The paths of the project's files (#160). */
  filePaths() { return this.call<string[]>("filePaths"); }
  // Project settings (#160).
  settings() { return this.call<Settings>("settings"); }
  editSettings(change: SettingsChange) { return this.call<Settings>("editSettings", change); }
  glyphs(font: number, size: number, glyphs: string[], token?: number) {
    return this.call<Uint8Array | null>("glyphs", font, size, glyphs, token);
  }
  /** The caret maps of the pages the window needs, of the pages laid out last (#1906). */
  carets(request: CaretRequest, token?: number) { return this.call<CaretPages | null>("carets", request, token); }
  /** The caret stops of the page the typing fast path set for the last edit. */
  typedCaret() { return this.call<CaretData | null>("typedCaret"); }
  // Block handles over the pages laid out last (#150).
  blockAt(page: number, x: number, y: number) { return this.call<number | null>("blockAt", page, x, y); }
  handles(page: number, request: HandleRequest) { return this.call<Uint8Array>("handles", page, request); }
  dropBlock(dragged: InstanceRef, target: InstanceRef) { return this.call<BlockDrop | null>("dropBlock", dragged, target); }
  floatTargets(page: number, element: InstanceRef) { return this.call<FloatTarget[]>("floatTargets", page, element); }
  formatFloat(element: InstanceRef, set: [string, string | null][]) { return this.call<FloatChange>("formatFloat", element, set); }
  resizeObject(element: InstanceRef, page: number, width: number) { return this.call<FloatChange>("resizeObject", element, page, width); }
  selectableAt(page: number, x: number, y: number, anywhere: boolean) { return this.call<Chosen | null>("selectableAt", page, x, y, anywhere); }
  marginColumn(page: number) { return this.call<NoteRect | null>("marginColumn", page); }
  marginNotes() { return this.call<string[]>("marginNotes"); }
  noteAnchor(page: number, x: number, y: number, note?: InstanceRef) { return this.call<NoteCaret | null>("noteAnchor", page, x, y, note); }
  addNote(page: number, x: number, y: number, kind: string) { return this.call<BlockDrop | null>("addNote", page, x, y, kind); }
  moveNote(note: InstanceRef, page: number, x: number, y: number) { return this.call<BlockDrop | null>("moveNote", note, page, x, y); }
  tableColumns(page: number, x: number, y: number) { return this.call<TableColumns | null>("tableColumns", page, x, y); }
  resizeColumn(grid: InstanceRef, page: number, edge: number, x: number) { return this.call<FloatChange>("resizeColumn", grid, page, edge, x); }

  // Spell checking of the pages laid out last.
  spelling() { return this.call<SpellingAnswer | null>("spelling"); }
  suggest(lang: string, word: string) { return this.call<string[]>("suggest", lang, word); }
  squiggles(token: number, page: number) { return this.call<Uint8Array | null>("squiggles", token, page); }

  // Comments in the sources (#173).
  comments(path: string) { return this.call<DocComment[]>("comments", path); }
  commentEdits(path: string, change: CommentChange) { return this.call<CommentEdit[]>("commentEdits", path, change); }
  commentAreas(token: number, path: string) { return this.call<ShownComment[] | null>("commentAreas", token, path); }
  sourceAreas(token: number, path: string, start: number, end: number) {
    return this.call<CommentArea[] | null>("sourceAreas", token, path, start, end);
  }

  // @folio/panels' core.
  builds() { return this.call<Build[]>("builds"); }
  complete(path: string, byte: number) { return this.call<Completion | null>("complete", path, byte); }
  hover(path: string, byte: number) { return this.call<Hover | null>("hover", path, byte); }
  inspect(build: Build, path: string, byte: number, end?: number) {
    return this.call<Inspection | null>("inspect", build, path, byte, end);
  }
  styles(build: Build, path: string, byte: number, end?: number) {
    return this.call<Styles | null>("styles", build, path, byte, end);
  }
  insertable() { return this.call<Insertable[]>("insertable"); }
  inspectorForm(build: Build, path: string, byte: number, end?: number, lang?: string) {
    return this.call<InspectorForm | null>("inspectorForm", build, path, byte, end, lang);
  }
  insertMenu(lang?: string) { return this.call<MenuEntry[]>("insertMenu", lang); }
  contributions(build: Build, lang?: string) { return this.call<Contributions | null>("contributions", build, lang); }
  pageOf(path: string, start: number, end: number) { return this.call<number | null>("pageOf", path, start, end); }
  // The accessible mirror and export (#158).
  pageMirror(build: Build, page: number) { return this.call<MirrorNode[] | null>("pageMirror", build, page); }
  exportBuilds(builds: Build[] | null) { return this.call<Exported>("exportBuilds", builds); }
  exportPlan() { return this.call<ExportPlan>("exportPlan"); }
  // The source pane's and *Edit source*'s questions (#157).
  definition(path: string, byte: number) { return this.call<Definition[]>("definition", path, byte); }
  rename(path: string, byte: number, to: string) { return this.call<Renaming>("rename", path, byte, to); }
  sourceAt(build: Build, page: number, x: number, y: number) {
    return this.call<SourceAt | null>("sourceAt", build, page, x, y);
  }
  check(build: Build) { return this.call<Diagnostic[]>("check", build); }

  // The Definitions panel's core (#160): the changes the window makes through its session.
  definitions(variant: string | null, version: string | null) {
    return this.call<LetDefinition[]>("definitions", variant, version);
  }
  definitionEdit(change: DefinitionChange) { return this.call<StyleChange>("definitionEdit", change); }
  deckManifest(build: Build) { return this.call<DeckManifest | null>("deckManifest", build); }

  // The style editors' core: the changes the window makes through its session.
  stylesheets() { return this.call<string[]>("stylesheets"); }
  styleRules(path: string) { return this.call<SheetRule[]>("styleRules", path); }
  setDeclaration(rule: RuleRef, property: string, value: string | null) {
    return this.call<StyleChange>("setDeclaration", rule, property, value);
  }
  elementStyle(build: Build, path: string, byte: number, end?: number) {
    return this.call<ElementStyle | null>("elementStyle", build, path, byte, end);
  }
  formatElement(build: Build, path: string, byte: number, end: number | undefined, property: string,
    value: string | null) {
    return this.call<StyleChange>("formatElement", build, path, byte, end, property, value);
  }
  promote(path: string, byte: number, to: PromoteTo) { return this.call<StyleChange>("promote", path, byte, to); }
  masters() { return this.call<Masters>("masters"); }
  setMasterProperty(sheet: string | null, target: MasterTarget, property: string, value: string | null) {
    return this.call<StyleChange>("setMasterProperty", sheet, target, property, value);
  }

  // The step editor's core (#154): changes the window makes through its session.
  deckSteps(build: Build) { return this.call<SlideSteps[] | null>("deckSteps", build); }
  moveStep(build: Build, path: string, byte: number, end: number | undefined, to: number) {
    return this.call<StepChange>("moveStep", build, path, byte, end, to);
  }
  setSteps(build: Build, path: string, byte: number, end: number | undefined, steps: string) {
    return this.call<StepChange>("setSteps", build, path, byte, end, steps);
  }
  liveSamples(build: Build, path: string, byte: number, end?: number) {
    return this.call<LiveSamples>("liveSamples", build, path, byte, end);
  }
  setSamples(build: Build, path: string, byte: number, end: number | undefined, samples: Sample[]) {
    return this.call<StepChange>("setSamples", build, path, byte, end, samples);
  }

  /** Closes the port: calls still waiting fail. */
  close(): void { this.connection.close(); }

  // The target views.
  docxOutline(variant: string | null, version: string | null) {
    return this.call<DocxOutline | null>("docxOutline", variant, version);
  }
}

/** What the window shows of the build: its pages, a deck's slides, or the Word outline. */
export type View = "pages" | "slides" | "outline";

/** Waits for the port to the core, which the preload script hands over as a window message. */
// Those waiting for a port to the core, served one port each, in the order
// they asked: the main process answers each `connect` with one port.
const waiting: ((port: MessagePort) => void)[] = [];
window.addEventListener("message", (event: MessageEvent) => {
  const data = event.data as { type?: string } | null;
  if (event.source !== window || event.origin !== window.location.origin) return;
  if (data?.type !== "studio:core-port" || !event.ports[0]) return;
  const next = waiting.shift();
  // A port nobody waits for is closed, so the core lets its window go.
  if (next) next(event.ports[0]);
  else event.ports[0].close();
});

function corePort(): Promise<MessagePort> {
  return new Promise((resolve) => {
    waiting.push(resolve);
    window.studio.connect();
  });
}

function element<T extends HTMLElement = HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`the page has no #${id}`);
  return found as T;
}

/** The window: a project edited in place. */
export class StudioWindow {
  readonly client: StudioClient;
  info: ProjectInfo | null = null;
  session: EditorSession | null = null;
  panels: Panels | null = null;
  spelling: Spelling | null = null;
  /** The comments panel and the comments drawn over the pages (#173). */
  comments: Comments | null = null;
  /** The Definitions panel (#160). */
  definitions: DefinitionsPanel | null = null;
  styleEditor: StyleEditor | null = null;
  masterEditor: MasterEditor | null = null;
  stepEditor: StepEditor | null = null;
  outline: DocxOutlineView | null = null;
  /** The accessible mirror of the page in view (#158). */
  mirror: PageMirror | null = null;
  /** The command palette (#158). */
  readonly palette: Palette;
  /** Project settings (#160). */
  readonly settings: SettingsDialog;
  /** The description and caption of an image inserted (#160). */
  readonly imageDialog: ImageDialog;
  /** Cross-references and labels (#160). */
  readonly referenceDialog: ReferenceDialog;
  readonly labelDialog: LabelDialog;
  /** The document's title and subject (#160). */
  readonly documentDialog: DocumentDialog;
  /** A table's size (#160). */
  readonly tableDialog: TableDialog;
  compare: ComparePane | null = null;
  /** The window's frame: the navigator, the panels, the dock and the status bar (#1567). */
  readonly frame: Frame;
  /** The export dialog (#1571). */
  readonly exporter: ExportDialog;
  /** The compare chip, the panes' heads, the slide sorter and the outline in the centre (#1570). */
  readonly views: Views;
  // Where the last *Edit source* went, for `state`.
  private edited: SourceAt["jump"] | null = null;
  // What the last export wrote, for `state`.
  private exported: Exported | null = null;
  // The point of a page the page menu was opened at.
  private menuAt: { page: number; x: number; y: number } | null = null;
  // Counts the comparisons begun and ended, so that one whose port opens late is dropped.
  private compareToken = 0;
  view: View = "pages";
  zoom = 1;
  /** The paths with buffers open in the session. */
  private readonly paths = new Set<string>();
  /** The paths the core said are not on disk after a save, or in conflict: a session may take them for saved, or not have them open. */
  private readonly unwritten = new Set<string>();
  /** How often each file's save did not reach the disk. */
  private readonly unwrittenTimes = new Map<string, number>();
  /** Each path's buffer revision when it was last saved. */
  private readonly saved = new Map<string, number>();
  private revision = 0;
  private epoch = 0;
  // The project whose buffers `paths` and `saved` describe.
  private loaded = 0;
  private stops: (() => void)[] = [];
  private readonly editor: FolioEditorElement;
  /** The overlays of the pages, by layer: spelling's squiggles and the drawing editor's marks. */
  private readonly overlays: OverlayLayers;
  private drawing: DrawingEditing | null = null;
  /** The navigator's outline of the document (#1568), while a project is open. */
  docOutline: OutlineView | null = null;
  /** Files this window is renaming or deleting, whose removal it reports itself. */
  private readonly moving = new Set<string>();
  /** The navigator's Files tab (#1568). */
  readonly files: FilesView;
  private readonly askDialog: AskDialog;
  /** Keeps the view switch as it is while one of its views is pressed (#1880). */
  private readonly viewPress = new PressGate(element("view"));
  private math: MathEditing | null = null;
  /** The "Show hidden" box's controller (#153), while a project is open. */
  hidden: ShowHidden | null = null;
  /** What the project's components add to the window (#1563). */
  contributions: ContributionsView | null = null;
  private readonly compareEditor: FolioEditorElement;
  private readonly source: FolioSourcePaneElement;
  /** Every touch of source (#160): the source pane, *Edit source* and fields written as source. */
  readonly touches = new TouchLog();
  /** Gives another port to the core, for the side-by-side view. */
  private readonly connect: () => Promise<MessagePort>;
  // The last paint of each page element, for `state`.
  private readonly painted = new WeakMap<Element, { exact: boolean; holes: boolean; paints: number }>();

  constructor(client: StudioClient, connect: () => Promise<MessagePort>) {
    this.client = client;
    this.connect = connect;
    this.frame = new Frame();
    this.frame.subscribe((change) => this.framed(change));
    this.exporter = new ExportDialog(this.client, {
      drained: async () => { await this.session?.drained(); },
      project: () => (this.info?.name || null),
      status: (text) => this.status(text),
      storage: window.localStorage,
    }, this.frame);
    // An input method composing in the source pane, as `followComposition`
    // tells of the pages. A field taken away while it composes may not say
    // that it ended: the next plain key does.
    document.addEventListener("compositionstart", () => this.client.composes(this, true), true);
    document.addEventListener("compositionend", () => this.client.composes(this, false), true);
    document.addEventListener("keydown", (e) => { if (!e.isComposing) this.client.composes(this, false); }, true);
    this.compareEditor = element<FolioEditorElement>("compare-editor");
    this.editor = element<FolioEditorElement>("editor");
    this.views = new Views({
      panels: () => this.panels,
      compared: () => (this.compare ? { variant: this.compare.variant, session: this.compare.session } : null),
      stopComparing: () => void this.compareWith(null),
      fit: () => this.fit(),
      role: (variant) => this.contributions?.model.role(variant) ?? null,
    });
    this.overlays = new OverlayLayers(this.editor, () => this.session?.view().lists ?? []);
    this.source = element<FolioSourcePaneElement>("source");
    // What a person types in the source pane is a touch of source.
    this.source.extensions = onUserEdit(() => this.touches.record({ kind: "source-pane", path: this.source.path,
      detail: null }));
    // A data-file field's *Import…* (#160): the file brought in, then read there.
    element("inspector").addEventListener("folio-import-data", (e) => {
      const target = (e as CustomEvent<ImportTarget>).detail;
      void this.importData(target).catch((err) => this.status(err instanceof Error ? err.message : String(err)));
    });
    element("inspector").addEventListener("folio-source-field", (e) => {
      const detail = (e as CustomEvent<{ field: string; value: string }>).detail;
      this.touches.pause();
      this.touches.record({ kind: "source-field", path: this.panels?.inspector.path ?? null,
        detail: `${detail.field}: ${detail.value}` });
    });
    // Leaving the pane ends a run of typing there.
    this.source.addEventListener("focusout", () => this.touches.pause());
    this.touches.subscribe(() => this.showTouches());
    this.imageDialog = new ImageDialog(element<HTMLDialogElement>("insert-image"));
    this.referenceDialog = new ReferenceDialog(element<HTMLDialogElement>("insert-reference"));
    this.labelDialog = new LabelDialog(element<HTMLDialogElement>("set-label"));
    this.documentDialog = new DocumentDialog(element<HTMLDialogElement>("document-properties"));
    this.tableDialog = new TableDialog(element<HTMLDialogElement>("insert-table"));
    this.askDialog = new AskDialog(element<HTMLDialogElement>("ask"));
    this.files = new FilesView(element("files"), this.client, {
      open: async (path) => {
        this.frame.select("dock", "source");
        await this.openSource(path);
      },
      importFile: (kind) => this.importFile(kind),
      ask: (question, value) => this.askDialog.ask(question, value),
      confirm: (question) => this.askDialog.confirm(question),
      status: (text) => this.status(text),
      statusLater: () => this.statusLater(),
      onError: (e) => this.status(e instanceof Error ? e.message : String(e)),
      moving: (path, on) => {
        if (on) this.moving.add(path);
        else this.moving.delete(path);
      },
      moved: async (from, to) => {
        this.paths.delete(from);
        // The source pane follows a file it shows: to its new name, or to
        // the entry file once it is deleted.
        if (element("source-path").textContent !== from) return;
        const next = to ?? this.info?.entry ?? null;
        if (next) await this.openSource(next);
      },
    });
    this.settings = new SettingsDialog(element<HTMLDialogElement>("settings"), this.client);
    this.palette = new Palette(element<HTMLDialogElement>("palette"),
      (e) => this.status(e instanceof Error ? e.message : String(e)));
    // The palette's own keys, where the menu does not have them first.
    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.code === "KeyP") {
        e.preventDefault();
        this.openPalette();
      }
    });
    // The mirror follows the page in view.
    element("pages").addEventListener("scroll", () => this.followPage(), { passive: true });
    this.editor.addEventListener("scroll", () => this.followPage(), { passive: true });
    // The pages' own menu: *Edit source* at the point right-clicked.
    this.editor.addEventListener("contextmenu", (e) => this.pageMenu(e));
    // An input or a live region chosen on the page: the inspector, and so
    // the step editor, takes it.
    this.editor.addEventListener(CHOOSE_EVENT, (e) => {
      const chosen = (e as CustomEvent<Chosen>).detail;
      void this.panels?.inspector.inspectElement(chosen.path, chosen.range, chosen.name);
    });
    element("edit-source").addEventListener("click", () => {
      const at = this.menuAt;
      this.closePageMenu();
      if (at) void this.editSource(at.page, at.x, at.y);
    });
    document.addEventListener("pointerdown", (e) => {
      if (!element("page-menu").contains(e.target as Node)) this.closePageMenu();
    });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") this.closePageMenu(); });
    element("schema-close").addEventListener("click", () => element<HTMLDialogElement>("schema").close());
    // Each page's paints are counted from its first, for `state`.
    const watch = (node: Node) => {
      const pages = node instanceof Element
        ? [...(node.matches("folio-page") ? [node] : []), ...node.querySelectorAll("folio-page")] : [];
      for (const page of pages) {
        if (this.painted.has(page)) continue;
        this.painted.set(page, { exact: false, holes: true, paints: 0 });
        page.addEventListener("folio-painted", (e) => {
          const d = (e as CustomEvent<{ exact: boolean; holes: boolean }>).detail;
          const paints = this.painted.get(page)!.paints + 1;
          this.painted.set(page, { exact: d.exact, holes: d.holes, paints });
        });
      }
    };
    const root = this.editor.shadowRoot;
    if (root) {
      new MutationObserver((records) => {
        for (const record of records) record.addedNodes.forEach(watch);
      }).observe(root, { childList: true, subtree: true });
      root.childNodes.forEach(watch);
    }
  }

  /** Follows the project: each change elsewhere comes into the session. */
  async run(): Promise<void> {
    for (;;) {
      // Whether a failure may have left what the window shows half made.
      let unsure = false;
      try {
        const info = await this.client.info();
        if (info.epoch !== this.epoch) {
          unsure = true;
          await this.load(info);
          continue;
        }
        const changes = await this.client.changes(this.revision, this.epoch);
        if (changes.epoch !== this.epoch || changes.lost) {
          // Another project, or changes this window missed: start again.
          this.epoch = -1;
          continue;
        }
        unsure = true;
        for (const change of changes.changes) {
          await this.receive(change);
          this.revision = change.revision;
        }
        this.revision = changes.revision;
      } catch (e) {
        // What went wrong is shown, and the window asks again a moment
        // later; where what it shows may be half made, it loads the project
        // again, keeping which buffers it edited.
        this.status(e instanceof Error ? e.message : String(e));
        if (unsure) this.epoch = -1;
        await new Promise((r) => setTimeout(r, 1000));
      }
    }
  }

  /** Shows a project: the entry file in the page editor and the source pane. */
  private async load(info: ProjectInfo): Promise<void> {
    for (const stop of this.stops.splice(0)) stop();
    this.views.dispose();
    this.info = info;
    this.epoch = info.epoch;
    this.revision = info.revision;
    if (info.epoch !== this.loaded) {
      // Another project: what this window edited was the last one's.
      this.paths.clear();
      this.unwritten.clear();
      this.saved.clear();
      this.touches.clear();
      this.exporter.reset();
      this.loaded = info.epoch;
    }
    this.spelling?.close();
    this.spelling = null;
    this.comments?.close();
    this.comments = null;
    this.overlays.clear();
    this.styleEditor?.dispose();
    this.masterEditor?.dispose();
    this.styleEditor = null;
    this.masterEditor = null;
    this.stepEditor?.dispose();
    this.stepEditor = null;
    this.outline?.dispose();
    this.outline = null;
    this.docOutline?.dispose();
    this.docOutline = null;
    this.mirror?.dispose();
    this.mirror = null;
    this.palette.close();
    this.closeCompare();
    this.view = "pages";
    this.views.outlineInCentre(false);
    document.body.classList.remove("view-slides");
    this.session = null;
    this.panels = null;
    this.showProblems();
    this.files.show([], null);
    this.editor.session = null;
    this.source.panels = null;
    for (const id of ["builds", "inspector", "styles", "style-editor", "local-formatting", "masters", "step-editor", "diagnostics", "steps", "outline",
      "mirror"]) {
      (element(id) as HTMLElement & { model: unknown }).model = null;
    }
    this.showPin(info.pin);
    const open = info.name !== "" && info.error === null && info.entry !== null;
    // The frame as it was last arranged for this project.
    this.frame.restore(open ? info.name : null);
    element("project-name").textContent = info.name || "Folio Studio";
    document.body.classList.toggle("no-project", !open);
    (element("save") as HTMLButtonElement).disabled = !open;
    if (!open) {
      this.status(info.name === "" ? "No project is open." : `${info.name} did not open: ${info.error ?? "it has no source"}`);
      return;
    }
    const entry = info.entry!;

    // The build edited: the first PDF build, as the switcher lists them.
    const builds = await this.client.builds();
    const first = builds.find((b) => b.target === "pdf") ?? builds[0];
    Object.assign(this.client.build, { target: first?.target ?? "pdf", variant: first?.variant ?? null,
      version: first?.version ?? null });

    const session = new EditorSession(this.client);
    session.onError = (e) => this.status(e instanceof Error ? e.message : String(e));
    session.onRefused = (why) => this.refused(why);
    // Components' words (form labels, help, menu entries) in the window's language.
    const panels = new Panels(session, this.client, this.client.build, { lang: navigator.language || "en" });
    this.session = session;
    this.panels = panels;
    this.stops.push(followComposition(session, this.client));
    this.stops.push(session.subscribe((change) => {
      if (change.event) {
        this.paths.add(change.event.path);
        // The state an edit answers with says whether the text is on disk.
        if (change.kind === "text") {
          this.unwritten.delete(change.event.path);
          if (this.refusal !== null && this.conflict !== null) element("status").textContent = this.conflictNews;
          this.refusal = null;
        }
      }
      if (change.kind === "text" || change.kind === "layout") this.showState();
      if (change.kind === "layout") {
        this.fit();
        this.refreshDataFiles();
        requestAnimationFrame(() => this.views.showHeads());
      }
      // The slide sorter's thumbnails and the slide in view (#1570).
      if (change.kind === "selection") this.views.caretMoved(session);
      if (this.view === "slides" && (change.kind === "layout" || change.kind === "selection")) this.views.showSlides();
    }));
    this.refreshDataFiles();
    this.stops.push(panels.subscribe((event) => {
      if (event.kind === "page") this.editor.revealPage(event.index);
      else if (event.kind === "reveal" && event.path !== this.source.path) {
        void this.openSource(event.path).then(() => panels.emit(event));
      } else if (event.kind === "schema") this.showSchema(event.name, event.text);
      else if (event.kind === "error") this.status(String(event.error));
    }));

    this.editor.session = session;
    this.spelling = new Spelling(session, this.client, this.overlays.layer("spelling"), element("spelling"),
      (e) => this.status(e instanceof Error ? e.message : String(e)));
    // Drawings edited on the pages (#156).
    const drawing = new DrawingEditing(session, this.client, this.editor, this.overlays,
      (text) => this.status(text), (e) => this.status(e instanceof Error ? e.message : String(e)));
    this.drawing = drawing;
    this.stops.push(() => {
      drawing.dispose();
      if (this.drawing === drawing) this.drawing = null;
    });
    // Formulas edited on the pages (#155).
    const math = new MathEditing(session, this.client, this.editor, this.overlays,
      (text) => this.status(text), (e) => this.status(e instanceof Error ? e.message : String(e)));
    this.math = math;
    this.stops.push(() => {
      math.dispose();
      if (this.math === math) this.math = null;
    });
    // Comments on the text, drawn over the pages (#173).
    const comments = new Comments(session, this.client, this.overlays.layer("comments"), element("comments"),
      (page) => this.editor.revealPage(page), (e) => this.status(e instanceof Error ? e.message : String(e)));
    this.comments = comments;
    // What the variant hides, faded in on request (#153).
    const hidden = new ShowHidden(element("ghosts"), this.client, session, (text) => this.status(text), () => {
      this.drawing?.close();
      this.math?.close();
    });
    this.hidden = hidden;
    this.stops.push(() => {
      hidden.dispose();
      if (this.hidden === hidden) this.hidden = null;
    });
    await session.open(entry);
    this.paths.add(entry);
    void comments.show(entry);
    const model = (id: string, value: unknown) => { (element(id) as HTMLElement & { model: unknown }).model = value; };
    model("builds", panels.builds);
    model("inspector", panels.inspector);
    model("styles", panels.styles);
    // The style editor follows the inspector's element; the master editor
    // reads the masters again as the stylesheets change.
    const styleEditor = new StyleEditor(panels, this.client);
    const masterEditor = new MasterEditor(panels, this.client);
    this.styleEditor = styleEditor;
    this.masterEditor = masterEditor;
    // A refused edit's reason, once in the status line.
    const failed = (model: { error: string | null }) => {
      let shown: string | null = null;
      return () => {
        if (model.error && model.error !== shown) this.status(model.error);
        shown = model.error;
      };
    };
    this.stops.push(styleEditor.subscribe(failed(styleEditor)), masterEditor.subscribe(failed(masterEditor)));
    // The project's `#let` constants, formulas and functions, edited
    // without opening the source (#160), valued as the variant shown.
    const client = this.client;
    const definitions = new DefinitionsPanel(session, {
      definitions: (variant, version) => client.definitions(variant, version),
      edit: (change) => client.definitionEdit(change),
    }, { variant: panels.build.variant, version: panels.build.version, entry });
    this.definitions = definitions;
    this.stops.push(panels.builds.subscribe(() => definitions.show(panels.build.variant, panels.build.version)),
      definitions.subscribe(failed(definitions)), () => {
        definitions.dispose();
        if (this.definitions === definitions) this.definitions = null;
      });
    model("definitions", definitions);
    model("style-editor", styleEditor);
    model("masters", masterEditor);
    // The local formatting panel (#150): tracked overrides on the element at
    // the caret in local mode; it hides itself in strict mode.
    const local = new LocalFormatting(panels, styleEditor);
    this.stops.push(local.subscribe(failed(local)), () => local.dispose());
    model("local-formatting", local);
    // The semantic toolbar (#150), floating at the selection (#1569): the
    // actions that fit what is selected; editing, references, formulas and
    // the insert menu are the window's own.
    const errors = (e: unknown) => this.status(e instanceof Error ? e.message : String(e));
    const toolbar = new Toolbar(panels, this.client, {
      ask: (question, value, optional) => this.askDialog.ask(question, value, optional),
      reference: () => this.insertReference().catch(errors),
      formula: async () => this.math?.insertAtCaret().catch(errors),
      editObject: async (object) => {
        const path = panels.inspector.path;
        if (!path) return;
        const opened = object.name === "math"
          ? this.math?.openElement(path, object.range.start)
          : this.drawing?.openElement(path, object.range.start);
        await opened?.then((made) => { if (!made) this.status(`This ${object.name} cannot be edited on the page.`); }, errors);
      },
      insert: async () => this.openPalette("Insert: "),
    });
    // Beside the caret's line and, for an object selected, beside where the
    // last layout shows its source (its glyphs, or its box where it has none).
    const editor = this.editor;
    let object: { key: string; areas: CommentArea[] } | null = null;
    const objectKey = () => {
      const o = toolbar.context === "object" ? toolbar.object : null;
      const path = panels.inspector.path;
      const token = session.token;
      return o && path !== null && token !== undefined
        ? { key: `${token}:${path}:${o.range.start}:${o.range.end}`, token, path, range: o.range } : null;
    };
    const objectRect = (): DOMRect | null => {
      const at = objectKey();
      const areas = at && object?.key === at.key ? object.areas : [];
      const page = areas[0]?.page;
      const rects = areas.filter((a) => a.page === page).map((a) => editor.pageRect(a.page, a)).filter((r) => r !== null);
      if (rects.length === 0) return null;
      const left = Math.min(...rects.map((r) => r.left));
      const top = Math.min(...rects.map((r) => r.top));
      return new DOMRect(left, top, Math.max(...rects.map((r) => r.right)) - left, Math.max(...rects.map((r) => r.bottom)) - top);
    };
    const union = (a: DOMRect | null, b: DOMRect | null): DOMRect | null => {
      if (!a || !b) return a ?? b;
      const left = Math.min(a.left, b.left);
      const top = Math.min(a.top, b.top);
      return new DOMRect(left, top, Math.max(a.right, b.right) - left, Math.max(a.bottom, b.bottom) - top);
    };
    const floating = new FloatingToolbar(element("semantic").parentElement as HTMLElement,
      { selectionRect: () => union(editor.selectionRect(), objectRect()) }, element("pages"), () => editor.focus());
    const readObject = async () => {
      const at = objectKey();
      if (!at || object?.key === at.key) return;
      const areas = await this.client.sourceAreas(at.token, at.path, at.range.start, at.range.end).catch(() => null);
      if (objectKey()?.key !== at.key || areas === null) return;
      object = { key: at.key, areas };
      floating.schedule();
    };
    const placed = () => {
      floating.schedule();
      void readObject();
    };
    this.stops.push(toolbar.subscribe(failed(toolbar)), toolbar.subscribe(placed), session.subscribe(placed),
      () => toolbar.dispose(), () => floating.dispose());
    model("semantic", toolbar);
    void toolbar.refresh();
    // What the project's components add to the window (#1563): status
    // items, summary panels in the navigator, commands and variant roles.
    const contributed = new ContributionsView(new ContributionsModel(panels), this.frame, element("variant-role"),
      () => panels.build.variant, (row) => void this.goToRow(row));
    this.contributions = contributed;
    // The roles' words and colours in the compare chip and the panes' heads.
    this.stops.push(contributed.model.subscribe(() => this.views.showCompare()));
    this.stops.push(panels.builds.subscribe(() => contributed.showRole()), () => {
      contributed.dispose();
      if (this.contributions === contributed) this.contributions = null;
    });
    void contributed.refresh();
    // The Word outline of the variant, read once shown and while it is.
    const outline = new DocxOutlineView(panels, this.client, { shown: this.frame.showing("dock", "outline") });
    this.outline = outline;
    model("outline", outline);
    // The navigator's outline (#1568): sections, slides, questions and parts.
    const docOutline = new OutlineView(element("doc-outline"), session, this.client,
      (page, x, y) => this.goTo(page, x, y), (e) => this.status(e instanceof Error ? e.message : String(e)));
    this.docOutline = docOutline;
    // What the page in view shows, for screen readers.
    const mirror = new PageMirror(panels, this.client);
    this.mirror = mirror;
    model("mirror", mirror);
    // The variants another view can show beside this one, as the switcher lists them.
    this.stops.push(panels.builds.subscribe(() => this.showViews()));
    model("diagnostics", panels.diagnostics);
    // The problems' count in the status bar and on the dock's tab.
    const problems = () => this.showProblems();
    this.stops.push(panels.diagnostics.subscribe(problems));
    problems();
    model("steps", panels.steps);
    // The step editor: the slide's steps, its controls' effects and its
    // live regions' samples, shown for a deck.
    const stepEditor = new StepEditor(panels, this.client);
    this.stepEditor = stepEditor;
    this.stops.push(stepEditor.subscribe(failed(stepEditor)));
    model("step-editor", stepEditor);
    const deck = () => {
      const isDeck = panels.steps.slides().length > 0;
      document.body.classList.toggle("no-deck", !isDeck);
      this.frame.setAvailable("navigator", "slides", isDeck);
      this.frame.setAvailable("context", "steps", isDeck);
      // The sorter is drawn only while it shows; entering Slides draws it.
      if (this.view === "slides") this.views.showSlides();
    };
    this.stops.push(panels.steps.subscribe(deck));
    deck();
    this.source.panels = panels;
    await this.openSource(entry);
    // Changes made before the entry's buffer was opened are in its text.
    this.revision = Math.max(this.revision, this.client.openedAt);
    // An addon without style editing (before API 0.2.11) leaves the two editors empty.
    const unstyled = (e: unknown) => this.status(e instanceof Error ? e.message : String(e));
    await Promise.all([panels.refreshAll(), styleEditor.refresh().catch(unstyled), masterEditor.refresh().catch(unstyled),
      stepEditor.refresh().catch(unstyled), definitions.refresh()]);
    this.showViews();
    document.title = `${info.name} — Folio Studio`;
    this.showState();
  }

  /**
   * Fills the view switcher and the variants another view can show: the
   * slides where the variant's builds include a deck (PPTX or live), the
   * Word outline where they include DOCX.
   */
  private showViews(): void {
    const panels = this.panels;
    const view = element("view");
    const compare = element<HTMLSelectElement>("compare");
    if (!panels) {
      this.viewPress.cancel();
      view.replaceChildren();
      compare.replaceChildren();
      this.frame.setAvailable("dock", "outline", false);
      return;
    }
    const { variant } = panels.build;
    const targets = panels.builds.targets(variant);
    const views: [View, string][] = [["pages", "Pages"]];
    if (targets.includes("pptx") || targets.includes("live")) views.push(["slides", "Slides"]);
    if (targets.includes("docx")) views.push(["outline", "Word outline"]);
    // The view switch: a radio group, arrows moving along it as along any.
    // Made again once one pressed has had its click (#1880).
    this.viewPress.run(() => view.replaceChildren(...views.map(([value, label]) => {
      const radio = document.createElement("button");
      radio.type = "button";
      radio.setAttribute("role", "radio");
      radio.className = "tb";
      radio.dataset.view = value;
      radio.textContent = label;
      const on = value === this.view;
      radio.setAttribute("aria-checked", String(on));
      radio.tabIndex = on ? 0 : -1;
      radio.disabled = views.length === 1;
      return radio;
    })));
    this.frame.setAvailable("dock", "outline", targets.includes("docx") && this.view !== "outline");
    // Another variant with pages: the pane beside lays out its PDF build.
    const others = panels.builds.variants.filter((v): v is string => v !== null && v !== variant
      && panels.builds.targets(v).includes("pdf"));
    const chosen = this.compare?.variant ?? "";
    compare.replaceChildren(new Option("—", ""),
      ...others.map((v) => new Option(v, v, false, v === chosen)));
    compare.disabled = others.length === 0;
    // A view the variant has not, or a comparison with itself, ends.
    if (!views.some(([v]) => v === this.view)) void this.setView("pages");
    if (this.compare && !others.includes(this.compare.variant ?? "")) this.closeCompare();
    this.views.showCompare();
  }

  /**
   * Shows the build's pages, the deck's slides (the live build, else the
   * PDF build's step pages) or the Word outline, which is read as it is
   * shown.
   */
  async setView(view: View): Promise<void> {
    const panels = this.panels;
    if (!panels) return;
    this.view = view;
    // The Word outline in the centre, in place of the pages (#1570); its
    // dock tab is offered again in the other views.
    if (view === "outline" && this.frame.showing("dock", "outline")) this.frame.select("dock", "source");
    this.views.outlineInCentre(view === "outline");
    if (this.outline) this.outline.shown = view === "outline" || this.frame.showing("dock", "outline");
    // Slides: the navigator's slide sorter and the step cards under the slide.
    document.body.classList.toggle("view-slides", view === "slides");
    if (view === "slides") this.frame.select("navigator", "slides");
    // Only a build the variant declares is laid out.
    const targets = panels.builds.targets(panels.build.variant);
    const target = view === "slides" && targets.includes("live") ? "live"
      : targets.includes("pdf") ? "pdf" : null;
    if (target !== null && panels.build.target !== target) await panels.builds.choose({ target });
    this.showViews();
    this.views.showSlides();
  }

  /** Shows another variant's pages beside the first, editable too; null ends it. */
  async compareWith(variant: string | null): Promise<void> {
    // A pane opened again keeps how the panes scroll and the menu's choice.
    this.closeCompare(variant === null);
    const entry = this.info?.entry;
    if (variant === null) return;
    if (!entry || !this.session) {
      this.closeCompare();
      return;
    }
    // A later choice, or another project, while the port opens wins.
    const token = this.compareToken;
    const client = new StudioClient(await this.connect());
    if (token !== this.compareToken || entry !== this.info?.entry || !this.session) {
      client.close();
      return;
    }
    const pane: ComparePane = new ComparePane(client, this.compareEditor, variant, entry, this.revision, this.epoch,
      (e) => this.status(e instanceof Error ? e.message : String(e)),
      // Changes it missed: the variant is opened again, as of now.
      () => { if (this.compare === pane) void this.compareWith(variant); });
    pane.session.onRefused = (why) => this.refused(why);
    this.compare = pane;
    document.body.classList.add("comparing");
    this.fit();
    this.showViews();
  }

  private closeCompare(ended = true): void {
    this.compareToken += 1;
    this.compare?.close();
    this.compare = null;
    document.body.classList.remove("comparing");
    if (ended) {
      this.views.endCompare();
      // The menu offers the variant again, so choosing it compares anew.
      element<HTMLSelectElement>("compare").value = "";
    }
    this.views.showCompare();
  }

  /**
   * *Edit source* (SPEC §12.4): opens the source pane where what page
   * `page` shows at `x`, `y` (points) is written, or the call, loop or
   * definition that made it. Resolves with whether there was a source.
   */
  async editSource(page: number, x: number, y: number): Promise<boolean> {
    const panels = this.panels;
    if (!panels) return false;
    const found = await panels.editSource(page, x, y);
    this.edited = found?.jump ?? null;
    if (found) {
      this.frame.select("dock", "source");
      this.touches.record({ kind: "edit-source", path: found.jump.path,
        detail: `${found.class} content, byte ${found.jump.range.start}` });
    }
    if (!found) this.status("Nothing written in a source is drawn there.");
    return found !== null;
  }

  /** Offers *Edit source* for the point of a page that was right-clicked. */
  private pageMenu(e: MouseEvent): void {
    const pages = [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []] as FolioPageElement[];
    const path = e.composedPath();
    const page = pages.findIndex((p) => path.includes(p));
    const at = page < 0 ? null : pages[page]!.pointAt(e.clientX, e.clientY);
    if (!at || !this.panels) return;
    e.preventDefault();
    const menu = element("page-menu");
    menu.style.left = `${e.clientX}px`;
    menu.style.top = `${e.clientY}px`;
    menu.hidden = false;
    this.menuAt = { page, x: at.x, y: at.y };
    element<HTMLButtonElement>("edit-source").focus();
  }

  private closePageMenu(): void {
    element("page-menu").hidden = true;
    this.menuAt = null;
  }

  /** Shows an element's schema page, where go-to-definition found no file that declares it. */
  private showSchema(name: string, text: string | null): void {
    element("schema-name").textContent = name;
    element("schema-text").textContent = text ?? "No schema page is written for this element.";
    const dialog = element<HTMLDialogElement>("schema");
    if (!dialog.open) dialog.showModal();
  }

  /** Shows a file in the source pane. */
  private async openSource(path: string): Promise<void> {
    element("source-path").textContent = path;
    element("source-path").title = path;
    this.paths.add(path);
    await this.source.open(path);
  }

  /** A change another window, the disk or a reload made. */
  private async receive(change: BufferChange): Promise<void> {
    const session = this.session;
    if (!session) return;
    let news: string | null = null;
    // A save that did not reach the disk, or a file changed there meanwhile.
    if (change.kind === "unsaved" || change.kind === "conflict") {
      this.saved.delete(change.path);
      this.unwritten.add(change.path);
      this.unwrittenTimes.set(change.path, (this.unwrittenTimes.get(change.path) ?? 0) + 1);
    } else if (change.kind === "saved" || change.kind === "reload" || change.kind === "removed"
      || (change.kind === "edit" && change.event?.state.modified === false)) {
      // An edit undone in another window too, of a file not open here.
      this.unwritten.delete(change.path);
    }
    if (change.kind === "saved" && change.event) {
      this.saved.set(change.path, change.event.state.revision);
    } else if (change.event && (change.kind === "edit" || change.kind === "reload")) {
      await receive(session, change);
      if (change.kind === "reload") {
        this.saved.set(change.path, change.event.state.revision);
        news = `${change.path} changed on disk and was reloaded.`;
      }
    } else if (change.kind === "settings") {
      await this.settingsChanged();
    } else if (change.kind === "files") {
      this.refreshDataFiles();
    } else if (change.kind === "conflict") {
      news = `${change.path} changed on disk; your unsaved edits are kept. Save to overwrite it.`;
    } else if (change.kind === "removed") {
      // A file this window renamed or deleted is not news.
      if (!this.moving.delete(change.path)) news = `${change.path} was removed from disk.`;
    }
    // Said after the document's state, which takes the same place.
    // A save, which comes by itself too, leaves the last message to be read,
    // as one that failed leaves the main process's reason.
    this.showState(change.kind === "saved" || change.kind === "unsaved");
    if (news !== null) this.status(news);
    if (change.kind === "conflict") {
      this.conflict = change.path;
      this.conflictNews = news ?? "";
    }
  }

  /**
   * `folio.toml` changed (#160): builds may have come or gone, and every
   * build may lay out differently. The builds are read again, the pages
   * laid out again, and a build that is gone gives way to the first.
   */
  private async settingsChanged(): Promise<void> {
    const panels = this.panels;
    if (!panels) return;
    // A dialog open here shows the file as it is now, so that its next
    // change starts from it.
    await this.settings.reload().catch(() => {});
    this.showPin((await this.client.info()).pin);
    await panels.builds.refresh();
    const { target, variant } = panels.build;
    const builds = panels.builds.builds;
    if (builds.length > 0 && !builds.some((b) => b.target === target && b.variant === variant)) {
      const first = builds.find((b) => b.variant === variant) ?? builds[0]!;
      await panels.builds.choose({ target: first.target, variant: first.variant, version: null });
    } else {
      await panels.session.invalidate();
      await panels.refreshAll();
    }
  }

  /** The paths whose buffers differ from what was saved. */
  modified(): string[] {
    const session = this.session;
    if (!session) return [];
    return [...new Set([...this.paths, ...this.unwritten])].filter((path) => {
      if (this.unwritten.has(path)) return true;
      const state = session.state(path);
      return state !== null && state.modified && this.saved.get(path) !== state.revision;
    });
  }

  /** Saves every modified buffer: the main process writes the files. */
  async save(): Promise<void> {
    const session = this.session;
    if (!session) return;
    await session.drained();
    const paths = this.modified();
    const failed: string[] = [];
    let told = false;
    for (const path of paths) {
      try {
        const times = this.unwrittenTimes.get(path);
        const state = await this.client.save(path);
        // The news that the disk refused it can come before this answer: it
        // has said why, and the file stays unsaved.
        if (this.unwrittenTimes.get(path) !== times) {
          told = true;
          continue;
        }
        this.saved.set(path, state.revision);
        this.unwritten.delete(path);
      } catch (e) {
        failed.push(`${path} (${e instanceof Error ? e.message : String(e)})`);
      }
    }
    this.showState(told);
    if (failed.length > 0) this.status(`Not saved: ${failed.join("; ")}`);
    else if (!told) this.status(paths.length === 0 ? "Nothing to save." : `Saved ${paths.join(", ")}.`);
  }

  /** Whether the window holds edits the core has not taken: calls waiting, a composition, a field being typed in. */
  get holding(): boolean {
    const sessions = [this.session, this.compare?.session];
    return sessions.some((s) => s && (s.busy || s.composition !== null)) || typedField() !== null
      || (this.math?.busy ?? false) || (this.drawing?.writing ?? false);
  }

  /**
   * Hands the core every edit the window still holds (#2033): the field
   * being typed in is left, which writes it, a composition is committed as
   * it stands, and the calls waiting are made. The files the window shows
   * as unsaved then; at once where the core has stopped.
   */
  async flush(core = true): Promise<string[]> {
    if (!core) {
      // An edit made since it stopped waits for an answer that never comes.
      const waiting = [this.session, this.compare?.session].some((s) => s?.busy)
        ? [element("source-path").textContent || this.info?.entry, this.session?.focus?.path].filter((p) => !!p) as string[] : [];
      return [...new Set([...this.modified(), ...waiting])];
    }
    typedField()?.blur();
    const sessions = [this.session, this.compare?.session].filter((s) => !!s);
    for (const session of sessions) {
      // Its keys that still wait may open it, change it or end it.
      await session.drained();
      const comp = session.composition;
      if (comp) await session.compositionCommit(sliceBytes(session.text(comp.path) ?? "", comp.start, comp.end));
    }
    // A field's change may ask the core for its edit before it makes it:
    // what the core was asked before is answered before `info`.
    for (let turn = 0; turn < 3; turn++) {
      // A formula's and a drawing's edits wait in queues of their own.
      await this.math?.drained();
      await this.drawing?.drained();
      await this.client.info();
      for (const session of sessions) await session.drained();
    }
    return this.modified();
  }

  /** Runs a menu command. */
  command(command: string): void {
    const session = this.session;
    const inEditor = document.activeElement === this.editor;
    if (command === "new-project") void newProject?.open();
    else if (command === "about") void showAbout();
    else if (command === "settings") void this.openSettings();
    else if (command === "insert-image") void this.insertImage().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "insert-reference") void this.insertReference().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "set-label") void this.setLabel().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "insert-table") void this.insertTable().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "document-properties") void this.documentProperties().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "import-data") void this.importData().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "zoom-in") this.stepZoom(1);
    else if (command === "zoom-out") this.stepZoom(-1);
    else if (command === "zoom-reset") this.setZoom(1);
    else if (command === "save") void this.save();
    else if (command === "palette") this.openPalette();
    else if (command === "toggle-dock") this.toggleDock();
    else if (command === "toggle-navigator") this.frame.setCollapsed("navigator", !this.frame.collapsed("navigator"));
    else if (command === "toggle-panels") this.frame.setCollapsed("context", !this.frame.collapsed("context"));
    else if (command === "export") void this.exporter.open();
    else if (command === "export-all") void this.exportBuilds(null).catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (command === "undo" || command === "redo") void this.history(command);
    else if (command === "select-all" && inEditor) void session?.selectAll();
    else if (command === "select-all" && document.activeElement === this.compareEditor) void this.compare?.session.selectAll();
    else if (command === "present") this.present();
    else if (command === "define-value" || command === "define-function") this.define(command === "define-function");
    else if (command === "formula") void this.math?.insertAtCaret().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
    else if (session) void this.format(session, command);
  }

  /**
   * Presents the slides of the variant this window shows, in presentation
   * mode (#154), from the slide and step at the page caret (#1571).
   */
  private present(): void {
    if (!this.session) return;
    window.studio.present(this.client.build.variant, this.presentFrom());
    this.status(PRESENTING);
  }

  /** The presentation ended: the status bar shows the document's state again, unless it has said something else since. */
  presentationEnded(): void {
    if (element("status").textContent !== PRESENTING) return;
    element("status").textContent = this.shownState = "";
    this.showState();
  }

  /** The slide, step and page of the step in view (the caret's, where it is in view), in a deck build; null elsewhere, which starts at the first. */
  presentFrom(): { slide: number; step: number; part?: number } | null {
    // The slide in view, else the caret's (#1570).
    const steps = this.panels?.steps;
    const at = steps?.current ?? null;
    const page = this.views.placeInView() ?? (at === null ? null : steps?.manifest?.pages[at] ?? null);
    return page ? { slide: page.slide, step: Math.max(1, page.step), part: page.part ?? 0 } : null;
  }

  /** Runs a Format menu command on the page's caret, then gives the page the keyboard. */
  private async format(session: EditorSession, command: string): Promise<void> {
    const heading = /^heading-([1-6])$/u.exec(command);
    if (command === "strong" || command === "emph") await session.toggleEmphasis(command);
    else if (heading) await session.setBlockKind("heading", Number(heading[1]));
    else if (command === "paragraph" || command === "list" || command === "enum") await session.setBlockKind(command);
    else if (command === "indent" || command === "outdent") await session.indentItem(command === "outdent");
    else if (command.startsWith("row-") || command.startsWith("column-") || command.startsWith("cell")) {
      const made = command === "row-above" || command === "row-below" ? await session.insertRow(command === "row-below")
        : command === "row-delete" ? await session.deleteRow()
        : command === "column-left" || command === "column-right" ? await session.insertColumn(command === "column-right")
        : command === "column-delete" ? await session.deleteColumn()
        : command === "cells-merge" ? await session.mergeCells()
        : await session.splitCell();
      // The menu says nothing by itself where the caret is in no table, or in one whose source the change cannot be made in.
      if (!made) this.status("This table cannot be changed here: put the caret in one of its rows, or select from one cell to another to merge them, or use Edit Source.");
    } else return;
    this.editor.focus();
  }

  /**
   * Undo or redo where the keyboard is: a panel's text field natively, and
   * everything else through the session, on the source pane's file when
   * the pane has the focus (the caret moved there first, so that the
   * session's own history takes the step).
   */
  private async history(which: "undo" | "redo"): Promise<void> {
    // The side-by-side view's own history where it has the keyboard.
    const session = document.activeElement === this.compareEditor && this.compare ? this.compare.session : this.session;
    let active: Element | null = document.activeElement;
    while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
    const field = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement
      || (active instanceof HTMLElement && active.isContentEditable && !this.source.contains(active)
        && !this.source.shadowRoot?.contains(active));
    if (field) {
      document.execCommand(which);
      return;
    }
    if (!session) return;
    // In a formula open on the pages, in turn with the keys typed in it.
    if (session === this.session && this.math?.open && document.activeElement === this.editor) {
      await this.math.history(which);
      return;
    }
    const pane = this.source.editor;
    const path = this.source.path;
    if (pane?.hasFocus && path && session.focus?.path !== path) {
      // The pane's own text up to its caret, line breaks as the file has them.
      const at = byteLength(pane.state.sliceDoc(0, pane.state.selection.main.head));
      await session.select(path, at, at);
    }
    await (which === "undo" ? session.undo() : session.redo());
  }

  setZoom(zoom: number): void {
    this.zoom = Math.min(4, Math.max(0.25, zoom));
    element("zoom").textContent = `${Math.round(this.zoom * 100)}%`;
    this.fit();
  }

  stepZoom(direction: 1 | -1): void {
    const at = ZOOMS.findIndex((z) => z >= this.zoom - 1e-6);
    const next = direction > 0 ? ZOOMS.find((z) => z > this.zoom + 1e-6) : ZOOMS[Math.max(0, at - 1)];
    this.setZoom(next ?? this.zoom);
  }

  /** Sizes the editor to the widest page at the zoom. */
  private fit(): void {
    const lists = this.session?.view().lists ?? [];
    // Panes that scroll apart are wider by their own scroll bar, so it hides no page.
    const gutter = (e: HTMLElement) => (this.views.together ? 0 : e.offsetWidth - e.clientWidth);
    const widest = Math.max(595, ...lists.map((l) => l.width));
    this.editor.style.width = `${Math.round(widest * PX_PER_PT * this.zoom) + gutter(this.editor)}px`;
    const other = this.compare?.session.view().lists ?? [];
    this.compareEditor.style.width =
      `${Math.round(Math.max(595, ...other.map((l) => l.width)) * PX_PER_PT * this.zoom) + gutter(this.compareEditor)}px`;
    this.followPage();
  }

  /** Mirrors the page that takes most of the view, as the view scrolls or the pages change. */
  private followPage(): void {
    const mirror = this.mirror;
    const pages = [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []];
    // The pages' scroller, or the editor's own where the compared panes scroll apart.
    const best = Math.max(0, pageInView(this.editor, this.views.together ? element("pages") : this.editor));
    element("page-place").textContent = pages.length > 0 ? `Page ${best + 1} of ${pages.length}` : "";
    if (!mirror) return;
    mirror.page = best;
    element("mirror").setAttribute("aria-label", `Text of page ${best + 1} of ${Math.max(pages.length, 1)}`);
  }

  /** Opens the command palette on the window's commands as they stand. */
  /**
   * Inserts an image (#160): a file chosen, its description and caption
   * asked for, the file written under `assets/` and a figure of it
   * inserted after the caret's block.
   */
  async insertImage(): Promise<void> {
    const panels = this.panels;
    if (!panels) return;
    const chosen = await window.studio.chooseFile("image");
    if (!chosen) return;
    if ("error" in chosen) {
      this.status(chosen.error);
      return;
    }
    const answer = await this.imageDialog.ask(chosen.name);
    if (!answer) return;
    const path = await this.client.addFile(chosen.name, chosen.bytes, chosen.taken);
    // A path is read from the calling file's folder, or from the project's
    // with a leading `/`: a file in a folder names it so.
    const from = panels.session.focus?.path ?? "";
    const named = from.includes("/") ? `/${path}` : path;
    const fields: [string, string][] = answer.caption ? [["caption", `[${markupText(answer.caption)}]`]] : [];
    const made = await panels.insert.insert({
      name: "figure", label: "Image", detail: "built in", kind: "float", required: [], body: "blocks",
      entry: null, fields, text: `#image(${stringLiteral(named)}, alt: ${stringLiteral(answer.alt)})`,
    });
    this.status(made ? `Inserted ${path}.` : `${path} is in the project, but no figure could be inserted here.`);
  }

  /**
   * Inserts a table after the caret's block (#160): a grid of empty pipe
   * rows, the caret in its first cell, which the table operations then
   * grow and shrink.
   */
  async insertTable(): Promise<void> {
    const panels = this.panels;
    const session = this.session;
    if (!panels || !session) return;
    const shape = await this.tableDialog.ask();
    if (!shape) return;
    const { fields, text } = tableItem(shape);
    const made = await panels.insert.insert({
      name: "grid", label: "Table", detail: "built in", kind: "block", required: [], body: "blocks",
      entry: null, fields, text,
    });
    if (!made) {
      this.status("No table can be inserted here.");
      return;
    }
    // The caret in the first cell: `insert` selects the body's first line,
    // the first row, whose first pipe it starts at.
    await session.drained();
    const range = session.range();
    const focus = session.focus;
    const source = focus ? session.text(focus.path) : null;
    if (range && source !== null) {
      const row = new TextDecoder().decode(new TextEncoder().encode(source).subarray(range.start, range.end));
      if (/^\|/u.test(row)) await session.select(range.path, range.start + 2, range.start + 2);
    }
    this.status(`Inserted a table of ${shape.rows} × ${shape.columns}: Format > Table adds rows and columns.`);
  }

  /**
   * Inserts a cross-reference at the caret (#160): a label chosen from
   * those the build shows, written `@label` where markup reads it as one.
   */
  async insertReference(): Promise<void> {
    const panels = this.panels;
    const session = this.session;
    if (!panels || !session) return;
    const chosen = await this.referenceDialog.ask(await this.client.labels());
    if (!chosen) return;
    await session.drained();
    const focus = session.focus;
    const text = focus ? session.text(focus.path) : null;
    if (!focus || text === null) return;
    const range = session.range();
    const [start, end] = range && range.path === focus.path ? [range.start, range.end] : [focus.offset, focus.offset];
    const bytes = new TextEncoder().encode(text);
    const decode = (b: Uint8Array) => new TextDecoder().decode(b);
    // Enough before the place to count the backslashes that end it.
    const before = decode(bytes.subarray(Math.max(0, start - 16), start)).replace(/^\uFFFD+/u, "");
    const after = [...decode(bytes.subarray(end, end + 4))][0] ?? "";
    const markup = referenceMarkup(chosen.label, chosen.form, before, after);
    await session.edit(focus.path, "Insert Reference", [{ op: "editSource", range: { start, end }, text: markup }]);
    await session.select(focus.path, start + new TextEncoder().encode(markup).length,
      start + new TextEncoder().encode(markup).length);
  }

  /**
   * Names the label of the element at the caret, renames it or removes it
   * (#160): the innermost block, float or other element around the caret
   * that is not a plain paragraph. A label another element has is refused,
   * a rename changes every reference to it, and a label that references
   * name is not removed.
   */
  async setLabel(): Promise<void> {
    const panels = this.panels;
    const session = this.session;
    if (!panels || !session) return;
    await panels.settled();
    const inspection = panels.inspector.inspection;
    const path = panels.inspector.path;
    const build = this.client.build;
    const element = inspection
      && [inspection.element, ...[...inspection.ancestors].reverse()]
        .find((e) => e.kind !== "inline" && e.name !== "paragraph");
    if (!inspection || !path || !element) {
      this.status("Put the caret in a heading, figure, question or other element to label it.");
      return;
    }
    // The element's own label, as the inspector reads it at its bytes.
    const own = element === inspection.element ? inspection
      : await this.client.inspect(build, path, element.range.start, element.range.end);
    const current = own && own.element.name === element.name ? own.label : null;
    const labels = await this.client.labels();
    const label = await this.labelDialog.ask(element.name, current);
    if (label === null || label === (current ?? "")) return;
    const written = current ? labels.find((e) => e.label === current) : undefined;
    if (current && (!written?.path || written.byte === null)) {
      this.status(`<${current}> is written more than once or made by a script: change it in the source.`);
      return;
    }
    if (label) {
      const taken = labels.find((e) => e.label === label);
      if (taken) {
        const what = taken.shown ? describe(taken).split(" · ")[0] : "an element another build shows";
        this.status(`<${label}> already names ${what}: choose another label.`);
        return;
      }
    }
    if (current && label && written?.path && written.byte !== null) {
      // A rename, which changes the references to it too.
      const renamed = await panels.rename(written.path, written.byte, label);
      if ("error" in renamed) this.status(renamed.error);
      else this.status(`Renamed <${current}> to <${label}>.`);
      return;
    }
    if (current && !label && written && written.references > 0) {
      const n = written.references;
      this.status(`${n} reference${n === 1 ? "" : "s"} name <${current}>: remove ${n === 1 ? "it" : "them"} first.`);
      return;
    }
    // Made once the calls before are made, at the element's bytes then,
    // which must still be the element's.
    const event = await session.editFrom(label ? "Set Label" : "Remove Label", async () => {
      const now = await this.client.inspect(build, path, element.range.start, element.range.end);
      if (!now || now.element.name !== element.name || now.element.range.start !== element.range.start
        || now.element.range.end !== element.range.end) {
        this.status("The element changed while its label was chosen: try again.");
        return null;
      }
      return { path, ops: [{ op: "setLabel", range: element.range, label: label || undefined } as never] };
    });
    if (event && label) this.status(`Labelled the ${element.name} <${label}>.`);
    else if (event) this.status(`Removed the label <${current}>.`);
    await panels.refreshAround();
  }

  /**
   * Shows the document's title and subject (#160), the fields of the entry
   * file's `#doc(..)` call, and writes those changed: the call's fields,
   * or a call at the top of the file where there is none.
   */
  async documentProperties(): Promise<void> {
    const session = this.session;
    if (!session) return;
    const { entry } = await this.client.settings();
    await session.load(entry);
    const build = this.client.build;
    // The call written now, as the inspector reads it at its `#`: none,
    // found, or a `#doc(` that is no call the inspector reads.
    type Read = { kind: "none" } | { kind: "unread" } | { kind: "found"; node: number; fields: { title: string | null; subject: string | null } };
    const read = async (): Promise<Read> => {
      const starts = docCallsAt(session.text(entry) ?? "");
      for (const at of starts) {
        const inspection = await this.client.inspect(build, entry, at + 1);
        if (!inspection || inspection.element.name !== "doc" || !inspection.call || inspection.element.node === null) continue;
        const written = (name: string) => inspection.fields.find((f) => f.name === name)?.written?.text ?? null;
        return { kind: "found", node: inspection.element.node, fields: { title: written("title"), subject: written("subject") } };
      }
      return starts.length ? { kind: "unread" } : { kind: "none" };
    };
    const before = await read();
    if (before.kind === "unread") {
      this.status("The document's #doc call could not be read: change it in the source.");
      return;
    }
    const fields = before.kind === "found" ? before.fields : { title: null, subject: null };
    const answer = await this.documentDialog.ask({ title: titleText(fields.title), subject: subjectText(fields.subject) }, fields);
    if (!answer) return;
    const event = await session.editFrom("Document Properties", async () => {
      const now = await read();
      if (now.kind !== before.kind) {
        this.status("The document's #doc call changed while the dialog was open: try again.");
        return null;
      }
      if (now.kind === "none") {
        const call = docCall(answer);
        return call === null ? null : { path: entry, ops: [{ op: "editSource", range: { start: 0, end: 0 }, text: call }] };
      }
      const changes = docChanges(now.fields, answer);
      const ops = (["title", "subject"] as const).flatMap((field) => {
        const value = changes[field];
        if (value === undefined) return [];
        return [value === null
          ? { op: "removeField", node: now.node, field }
          : { op: "setField", node: now.node, field, value }];
      });
      return ops.length ? { path: entry, ops: ops as never[] } : null;
    });
    if (event) this.status("Saved the document's properties.");
  }

  /**
   * Brings a data file into the project (#160), for scripts and plots to
   * read; with `target`, a data-file field of the inspected element set to
   * read it, where its reader takes it.
   */
  async importData(target: ImportTarget | null = null): Promise<void> {
    if (!this.session) return;
    const inspector = this.panels?.inspector ?? null;
    // The element inspected when the import was asked for.
    const node = inspector?.inspection?.element.node ?? null;
    const chosen = await window.studio.chooseFile("data");
    if (!chosen) return;
    if ("error" in chosen) {
      this.status(chosen.error);
      return;
    }
    const path = await this.client.addFile(chosen.name, chosen.bytes, chosen.taken);
    this.refreshDataFiles();
    if (target === null || inspector === null || inspector.inspection?.element.node !== node) {
      this.status(`Imported ${path}: plots and scripts read it by that path.`);
      return;
    }
    const written = importedSource(path, target);
    if ("error" in written) {
      this.status(`Imported ${path}, but ${written.error}.`);
      return;
    }
    const made = await inspector.setField(target.field, written.source);
    this.status(made ? `Imported ${path} and read it in ${target.field}.` : `Imported ${path}.`);
  }

  /** Whether the inspector's data files are being asked for, and whether to ask again then. */
  private dataFiles: "idle" | "asking" | "again" = "idle";

  /**
   * Gives the inspector the project's data files to pick from and the Files
   * tab its files, once for changes that come together.
   */
  private refreshDataFiles(): void {
    if (this.dataFiles !== "idle") {
      this.dataFiles = "again";
      return;
    }
    this.dataFiles = "asking";
    const done = () => {
      const again = this.dataFiles === "again";
      this.dataFiles = "idle";
      if (again) this.refreshDataFiles();
    };
    void this.client.filePaths().then((paths) => {
      if (this.panels) this.panels.inspector.dataFiles = paths.filter(isDataFile);
      this.files?.show(paths, this.info?.entry ?? null);
      done();
    }, done);
  }

  /**
   * Puts the caret at a point of a page (an outline entry's start, in
   * points) and brings it into view, the editor focused.
   */
  async goTo(page: number, x: number, y: number): Promise<void> {
    const session = this.session;
    if (!session) return;
    await session.click(page, x + 1, y + 1);
    this.editor.revealPage(page);
    const caret = this.editor.caretRect();
    const view = element("pages");
    if (caret) {
      const box = view.getBoundingClientRect();
      view.scrollTop += caret.top - box.top - box.height / 3;
    }
    this.editor.focus();
  }

  /** Brings an image or a data file into the project, without inserting it (#1568). */
  async importFile(kind: "image" | "data"): Promise<void> {
    if (!this.session) return;
    const chosen = await window.studio.chooseFile(kind);
    if (!chosen) return;
    if ("error" in chosen) {
      this.status(chosen.error);
      return;
    }
    const path = await this.client.addFile(chosen.name, chosen.bytes, chosen.taken);
    this.refreshDataFiles();
    this.status(`Imported ${path}.`);
  }

  /** Shows the project's settings (#160). */
  async openSettings(): Promise<void> {
    if (!this.session) return;
    await this.settings.open().catch((e) => this.status(e instanceof Error ? e.message : String(e)));
  }

  /** Moves the keyboard into the floating toolbar, where it is shown (#1569). */
  focusToolbar(): void {
    const box = element("semantic").parentElement;
    if (!this.session || !box || box.hidden) {
      this.status("The toolbar shows beside the caret on the page.");
      return;
    }
    (element("semantic") as HTMLElement & { focusToolbar(): void }).focusToolbar();
  }

    openPalette(query = ""): void {
    this.palette.show(this.commands(), query);
  }

  /**
   * Every action of the window (SPEC §12.4): the menu's, the views', the
   * builds', the variants beside and the exports, as they stand now.
   */
  commands(): Command[] {
    const panels = this.panels;
    const session = this.session;
    const mac = navigator.platform.startsWith("Mac");
    const key = (k: string) => (mac ? k.replace("Ctrl+", "⌘") : k);
    const closed = session === null ? "no project is open" : undefined;
    const out: Command[] = [
      { id: "new-project", title: "File: New Project…", shortcut: key("Ctrl+N"),
        run: () => newProject?.open() },
      { id: "open", title: "File: Open Project…", shortcut: key("Ctrl+O"),
        run: async () => { const problem = await window.studio.openProject(); if (problem) this.status(problem); } },
      { id: "settings", title: "File: Project Settings…", disabled: closed, run: () => this.openSettings() },
      { id: "document-properties", title: "File: Document Properties…", disabled: closed, run: () => this.documentProperties() },
      { id: "insert-image", title: "Insert: Image…", disabled: closed, run: () => this.insertImage() },
      { id: "import-data", title: "Insert: Data File…", disabled: closed, run: () => this.importData() },
      { id: "insert-table", title: "Insert: Table…", disabled: closed, run: () => this.insertTable() },
      { id: "insert-reference", title: "Insert: Cross-Reference…", disabled: closed, run: () => this.insertReference() },
      { id: "set-label", title: "Insert: Label for This Element…", disabled: closed, run: () => this.setLabel() },
      // The elements the insert menu offers at the caret, which the floating toolbar's Insert… lists (#1569).
      ...(panels?.insert.items ?? []).filter((item) => item.kind !== "inline" && item.name !== "grid" && item.name !== "figure")
        .map((item, i): Command => ({ id: `insert-element-${i}`, title: `Insert: ${item.label}`,
          run: async () => {
            if (panels && !(await panels.insert.insert(item))) this.status(`${item.label} cannot be inserted here.`);
          } })),
      { id: "focus-toolbar", title: "View: Focus the Toolbar", shortcut: "Alt+F10", disabled: closed,
        run: () => this.focusToolbar() },
      { id: "save", title: "File: Save", shortcut: key("Ctrl+S"), disabled: closed, run: () => this.save() },
      { id: "export", title: "File: Export…", shortcut: key("Ctrl+E"), disabled: closed, run: () => this.exporter.open() },
      { id: "export-all", title: "File: Export All Builds", disabled: closed, run: () => this.exportBuilds(null) },
      { id: "undo", title: "Edit: Undo", shortcut: key("Ctrl+Z"), disabled: closed, run: () => this.history("undo") },
      { id: "redo", title: "Edit: Redo", shortcut: mac ? "⇧⌘Z" : "Ctrl+Y", disabled: closed, run: () => this.history("redo") },
      { id: "select-all", title: "Edit: Select All on the Page", shortcut: key("Ctrl+A"), disabled: closed,
        run: () => session?.selectAll() },
      { id: "strong", title: "Format: Strong", shortcut: key("Ctrl+B"), disabled: closed,
        run: () => session && this.format(session, "strong") },
      { id: "emph", title: "Format: Emphasis", shortcut: key("Ctrl+I"), disabled: closed,
        run: () => session && this.format(session, "emph") },
      { id: "paragraph", title: "Format: Paragraph", shortcut: key("Ctrl+Shift+0"), disabled: closed,
        run: () => session && this.format(session, "paragraph") },
      ...[1, 2, 3, 4, 5, 6].map((level): Command => ({ id: `heading-${level}`, title: `Format: Heading ${level}`,
        shortcut: level <= 3 ? key(`Ctrl+Shift+${level}`) : undefined, disabled: closed,
        run: () => session && this.format(session, `heading-${level}`) })),
      { id: "formula", title: "Format: Formula", shortcut: "Alt+=", disabled: closed,
        run: () => this.math?.insertAtCaret() },
      { id: "list", title: "Format: Bulleted List", shortcut: key("Ctrl+Shift+8"), disabled: closed,
        run: () => session && this.format(session, "list") },
      { id: "enum", title: "Format: Numbered List", shortcut: key("Ctrl+Shift+7"), disabled: closed,
        run: () => session && this.format(session, "enum") },
      { id: "indent", title: "Format: Indent Item", shortcut: "Tab", disabled: closed,
        run: () => session && this.format(session, "indent") },
      { id: "outdent", title: "Format: Outdent Item", shortcut: "Shift+Tab", disabled: closed,
        run: () => session && this.format(session, "outdent") },
      ...([["row-above", "Insert Row Above"], ["row-below", "Insert Row Below"], ["row-delete", "Delete Row"],
        ["column-left", "Insert Column Left"], ["column-right", "Insert Column Right"], ["column-delete", "Delete Column"],
        ["cells-merge", "Merge Cells"], ["cell-split", "Split Cell"]] as const)
        .map(([id, title]): Command => ({ id, title: `Table: ${title}`, disabled: closed, run: () => session && this.format(session, id) })),
      { id: "define-value", title: "Format: New Definition", disabled: closed, run: () => this.define(false) },
      { id: "define-function", title: "Format: New Function", disabled: closed, run: () => this.define(true) },
      { id: "edit-source", title: "Go: Edit Source at the Caret", disabled: closed, run: () => this.editSourceAtCaret() },
      ...(this.contributions?.commands(closed) ?? []),
      { id: "toggle-dock", title: this.frame.collapsed("dock") ? "View: Show the Dock" : "View: Hide the Dock",
        shortcut: key("Ctrl+`"), run: () => this.toggleDock() },
      { id: "toggle-navigator", title: this.frame.collapsed("navigator") ? "View: Show the Navigator" : "View: Hide the Navigator",
        run: () => this.frame.setCollapsed("navigator", !this.frame.collapsed("navigator")) },
      { id: "toggle-panels", title: this.frame.collapsed("context") ? "View: Show the Panels" : "View: Hide the Panels",
        run: () => this.frame.setCollapsed("context", !this.frame.collapsed("context")) },
      { id: "problems", title: "View: Problems", run: () => this.frame.select("dock", "problems", true) },
      { id: "touches-clear", title: "View: Clear the Source-Touch Log", disabled: this.touches.touches.length === 0 ? "No source was touched." : undefined,
        run: () => this.touches.clear() },
      { id: "present", title: "View: Present", shortcut: "F5", disabled: closed, run: () => this.present() },
      { id: "zoom-in", title: "View: Zoom In", shortcut: key("Ctrl+="), run: () => this.stepZoom(1) },
      { id: "zoom-out", title: "View: Zoom Out", shortcut: key("Ctrl+-"), run: () => this.stepZoom(-1) },
      { id: "zoom-reset", title: "View: Actual Size", shortcut: key("Ctrl+0"), run: () => this.setZoom(1) },
      { id: "about", title: "Help: About Folio Studio…", run: () => showAbout() },
      { id: "focus-pages", title: "Go: Pages", run: () => this.editor.focus() },
      { id: "focus-source", title: "Go: Source Pane", run: () => this.source.editor?.focus() },
    ];
    if (!panels) return out;
    const { variant } = panels.build;
    const targets = panels.builds.targets(variant);
    out.push({ id: "view-pages", title: "View: Pages", run: () => this.setView("pages") });
    if (targets.includes("pptx") || targets.includes("live")) {
      out.push({ id: "view-slides", title: "View: Slides", run: () => this.setView("slides") });
    }
    if (targets.includes("docx")) {
      out.push({ id: "view-outline", title: "View: Word Outline", run: () => this.setView("outline") });
    }
    for (const other of panels.builds.variants) {
      if (other === null || other === variant || !panels.builds.targets(other).includes("pdf")) continue;
      out.push({ id: `compare-${other}`, title: `View: Show ${other} Beside`, run: () => this.compareWith(other) });
    }
    if (this.compare) out.push({ id: "compare-none", title: "View: Close the Variant Beside", run: () => this.compareWith(null) });
    for (const b of panels.builds.builds) {
      const name = [b.variant, b.version, b.target].filter(Boolean).join(" · ");
      out.push({ id: `build-${name}`, title: `Build: Edit ${name}`, run: () => panels.builds.choose(b) });
      if (b.target !== "live") {
        out.push({ id: `export-${name}`, title: `File: Export ${name}`, run: () => this.exportBuilds([b]) });
      }
    }
    return out;
  }

  /**
   * Exports builds where the manifest puts them, built with Studio's
   * compiler: says what was written, and where the project pins another
   * compiler, that the output may differ from what it promises.
   */
  async exportBuilds(builds: Build[] | null): Promise<Exported> {
    // What is typed is exported as the buffers hold it.
    await this.session?.drained();
    this.status("Exporting…");
    const exported = await this.client.exportBuilds(builds);
    this.exported = exported;
    this.exporter.record(exported);
    const written = exported.files.filter((f) => f.path !== null);
    const failed = exported.files.filter((f) => f.path === null);
    const name = (b: Build) => [b.variant, b.version, b.target].filter(Boolean).join(" ");
    let text = written.length === 0 ? "Nothing exported." : `Exported ${written.map((f) => f.path).join(", ")}.`;
    if (failed.length > 0) text += ` Not exported: ${failed.map((f) => `${name(f.build)} (${f.problem ?? "failed"})`).join("; ")}.`;
    const pin = exported.pin;
    if (pin && !pin.matches) text += ` Built with Folio ${pin.compiler}, not the pinned ${pin.pinned}: the output may differ.`;
    this.status(text);
    this.showPin(pin);
    return exported;
  }

  /** The toolbar's count of touches of source, shown once there is one. */
  private showTouches(): void {
    const count = element("touches");
    const n = this.touches.touches.length;
    count.hidden = n === 0;
    count.textContent = `Source touched ${n}×`;
    count.title = `Where source was needed (#160):\n${this.touches.text()}`;
  }

  /** The notice that the project pins another compiler than Studio's. */
  private showPin(pin: ProjectInfo["pin"]): void {
    const notice = element("pin");
    notice.hidden = !pin || pin.matches;
    if (pin && !pin.matches) {
      notice.textContent = `Folio ${pin.compiler} · pinned ${pin.pinned}`;
      notice.title = `This project pins Folio ${pin.pinned}. Studio builds and exports it with Folio ${pin.compiler}, `
        + "so its outputs may differ from those the pin promises; keep them with the version that built them.";
    }
    // Between pre-releases the project moves on by one press (D-2029-1).
    const move = element("pin-move");
    move.hidden = !pin?.movable;
    if (pin) move.textContent = `Pin Folio ${pin.compiler}`;
  }

  /** Pins Studio's compiler in `folio.toml`, in place of an older pre-release (D-2029-1). */
  async movePin(): Promise<void> {
    await this.client.editSettings({ op: "pinCompiler" });
  }

  /** *Edit source* at the page caret, as a right-click there does; whether it found a place. */
  /** Starts a new definition, a value or a function, in the entry file's Definitions (#160). */
  define(func: boolean): void {
    const entry = this.info?.entry;
    if (!this.definitions || !entry) return;
    this.definitions.startAdd(entry, func);
    this.frame.select("navigator", "definitions");
    const panel = element("definitions") as HTMLElement & { draw(): void };
    panel.draw();
    panel.scrollIntoView({ block: "nearest" });
    panel.shadowRoot?.querySelector<HTMLInputElement>("input[data-key^='new-name:']")?.focus();
  }

  /**
   * Leads the pages to a component's summary row (#1563): the caret at
   * the start of its instance, and the page that shows it in view.
   */
  async goToRow(row: SummaryRow): Promise<void> {
    const session = this.session;
    // The row where its instance stands now, read again if an edit came after it.
    const now = (await this.contributions?.model.locate(row)) ?? null;
    if (!now?.location || !session) return;
    const { path, bytes } = now.location;
    await session.select(path, bytes.start, bytes.start);
    const page = await this.client.pageOf(path, bytes.start, bytes.end);
    if (page !== null) this.editor.revealPage(page);
  }

  async editSourceAtCaret(): Promise<boolean> {
    const caret = this.session?.view().caret;
    if (!caret) {
      this.status("Put the caret in the pages first.");
      return false;
    }
    return this.editSource(caret.page, caret.x + 0.5, caret.y + caret.height / 2);
  }

  /** Opens the dock on its source, the keyboard in it, or closes it (Ctrl+`). */
  toggleDock(): void {
    if (this.frame.collapsed("dock")) {
      this.frame.setCollapsed("dock", false);
      if (this.frame.selected("dock") === "source") this.source.editor?.focus();
      else element("dock").querySelector<HTMLElement>("[role=tab][aria-selected=true]")?.focus();
    } else {
      this.frame.setCollapsed("dock", true);
      if (element("dock").contains(document.activeElement)) this.editor.focus();
    }
  }

  /** What the frame shows changed: the Word outline is read while it is in view. */
  private framed(change: FrameChange): void {
    if (change.region === "dock") {
      // The outline is read while it shows: in the dock's tab, or in the
      // centre in the outline view (#1570).
      const shown = (!change.collapsed && change.tab === "outline") || this.view === "outline";
      if (this.outline && this.outline.shown !== shown) this.outline.shown = shown;
      const toggle = element("dock-toggle");
      toggle.setAttribute("aria-expanded", String(!change.collapsed));
    }
  }

  /** The problems' count, in the status bar and on the dock's tab. */
  private showProblems(): void {
    const { errors, warnings, others } = this.panels?.diagnostics.counts ?? { errors: 0, warnings: 0, others: 0 };
    const total = errors + warnings + others;
    const parts = [errors > 0 ? `${errors} error${errors === 1 ? "" : "s"}` : "",
      warnings > 0 ? `${warnings} warning${warnings === 1 ? "" : "s"}` : "",
      others > 0 ? `${others} other${others === 1 ? "" : "s"}` : ""].filter(Boolean);
    const button = element("problems");
    button.textContent = total === 0 ? "No problems" : parts.join(" · ");
    button.dataset.severity = errors > 0 ? "error" : warnings > 0 ? "warning" : "none";
    this.frame.setBadge("dock", "problems", total === 0 ? null : String(total));
  }

  /** Shows the document's state; with `keep`, a message in the status bar stays. */
  private showState(keep = false): void {
    const modified = this.modified();
    (element("save") as HTMLButtonElement).disabled = this.session === null;
    const name = this.info?.name ?? "";
    document.title = `${modified.length > 0 ? "• " : ""}${name} — Folio Studio`;
    const entry = this.info?.entry;
    const state = this.session === null ? "" : modified.length > 0 ? "Unsaved changes" : "Saved";
    element("doc-state").textContent = entry && this.session ? `${entry} · ${state.toLowerCase()}` : "";
    element("save-state").textContent = state;
    element("build-state").dataset.state = this.session === null ? "none" : this.session.laidOut ? "built" : "building";
    const pages = this.session?.view().lists.length ?? 0;
    // A conflict stays in view until its edits are saved or undone, here or
    // in another window.
    const ended = this.conflict !== null && !modified.includes(this.conflict);
    if (ended) this.conflict = null;
    if (!this.session?.laidOut || this.conflict !== null) return;
    // So does why an edit was not made, until the next edit or message.
    if (this.refusal !== null && element("status").textContent === this.refusal) return;
    if (keep && !ended && element("status").textContent !== this.shownState) return;
    // The document's state, not a message: `statusLater` does not count it.
    element("status").textContent = this.shownState = `${name}: ${pages} page${pages === 1 ? "" : "s"}${modified.length > 0 ? " · unsaved changes" : ""}`;
  }

  /** The document's state as the status bar showed it last. */
  private shownState = "";

  /** Counts messages, each finished step's from when it finished. */
  private messages = 0;

  /** The file whose conflict with the disk the status bar shows, until another message. */
  private conflict: string | null = null;
  private conflictNews = "";

  /** Why the last edit asked for was refused, until one is made. */
  private refusal: string | null = null;

  /**
   * Says why an edit asked for on the pages was not made: the pages being
   * laid out again, as after an undo, do not write over it (#2042). A
   * conflict with the disk is said again after it.
   */
  refused(why: string): void {
    const conflict = this.conflict;
    this.status(why);
    this.conflict = conflict;
    this.refusal = why;
  }

  status(text: string): void {
    this.messages += 1;
    this.conflict = null;
    element("status").textContent = text;
  }

  /** Says a finished step's status later, unless a newer message or finished step came since this call (#1930). */
  private statusLater(): (text: string) => void {
    const at = ++this.messages;
    return (text) => {
      if (this.messages === at) this.status(text);
    };
  }

  /** What the window shows, for tests and the developer tools. */
  state(): {
    epoch: number; revision: number; laidOut: boolean; pages: number; modified: string[];
    text: string | null; source: string | null; diagnostics: number; status: string;
    pageOne: { exact: boolean; dark: number; width: number; paints: number } | null;
    inspector: string;
    styled: { name: string; formatting: string; rules: number } | null; masters: number;
    stepEditor: { slides: number; error: string | null } | null;
    squiggles: number; overlaid: number; misspellings: string[]; suggestions: string[] | null;
    comments: { text: string; resolved: boolean }[]; highlights: number;
    definitions: { name: string; params: string | null; expr: string; value: string | null }[];
    edited: SourceAt["jump"] | null;
    mirror: { page: number; text: string; html: string } | null;
    palette: string[] | null;
    settings: { lang: string; variants: string[]; groups: string[]; error: string } | null;
    touches: { kind: string; path: string | null; detail: string | null }[];
    exported: Exported | null;
    exportDialog: ReturnType<ExportDialog["state"]>;
    views: ReturnType<Views["state"]>;
    view: View; outline: { paragraphs: number; styles: string[] } | null;
    compare: { variant: string | null; laidOut: boolean; pages: number; text: string | null } | null;
    /** The caret's place in its source. */
    caret: { path: string; offset: number } | null;
    /** What the project's components add to the window (#1563). */
    contributions: Contributions | null;
  } {
    const session = this.session;
    const entry = this.info?.entry ?? null;
    return {
      epoch: this.epoch,
      revision: this.revision,
      laidOut: session?.laidOut ?? false,
      pages: session?.view().lists.length ?? 0,
      modified: this.modified(),
      text: entry && session ? session.text(entry) : null,
      source: this.source.editor?.state.sliceDoc() ?? null,
      diagnostics: this.panels?.diagnostics.items.length ?? 0,
      status: element("status").textContent ?? "",
      pageOne: this.pageOne(),
      inspector: [...element("inspector").shadowRoot?.children ?? []]
        .filter((e) => e.localName !== "style").map((e) => e.textContent ?? "").join("").trim(),
      styled: this.styleEditor?.element ? { name: this.styleEditor.element.name,
        formatting: this.styleEditor.element.formatting.kind, rules: this.styleEditor.element.rules.length } : null,
      stepEditor: this.stepEditor ? { slides: this.stepEditor.slides.length, error: this.stepEditor.error } : null,
      masters: (this.masterEditor?.masters?.pages.length ?? 0) + (this.masterEditor?.masters?.slides.length ?? 0),
      edited: this.edited,
      mirror: this.mirror?.nodes ? { page: this.mirror.page, text: this.mirror.text(),
        html: element("mirror").shadowRoot?.innerHTML ?? "" } : null,
      palette: this.palette.open ? this.palette.titles : null,
      settings: this.settings.state(),
      touches: this.touches.touches.map((t) => ({ ...t })),
      exported: this.exported,
      exportDialog: this.exporter.state(),
      views: this.views.state(),
      view: this.view,
      outline: this.outline?.outline ? { paragraphs: this.outline.outline.paragraphs.length,
        styles: this.outline.outline.styles.map((s) => s.name) } : null,
      compare: this.compare ? { variant: this.compare.variant, laidOut: this.compare.session.laidOut,
        pages: this.compare.session.view().lists.length, text: entry ? this.compare.session.text(entry) : null } : null,
      squiggles: this.spelling?.squiggles ?? 0,
      overlaid: [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []]
        .filter((p) => (p as FolioPageElement).overlay !== null).length,
      misspellings: this.spelling?.misspellings.map((m) => m.word) ?? [],
      suggestions: this.spelling?.offered?.suggestions ?? null,
      comments: this.comments?.panel.comments.map((c) => ({ text: c.text, resolved: c.resolved })) ?? [],
      definitions: this.definitions?.definitions.map((d) => ({ name: d.name, params: d.params, expr: d.expr,
        value: d.value })) ?? [],
      highlights: this.comments?.highlights ?? 0,
      caret: session?.focus ? { path: session.focus.path, offset: session.focus.offset } : null,
      contributions: this.contributions?.model.current ?? null,
    };
  }

  /** Page 1 as drawn: whether its last paint was exact, and how many of its pixels are dark. */
  private pageOne(): { exact: boolean; dark: number; width: number; paints: number } | null {
    const page = this.editor.shadowRoot?.querySelector("folio-page");
    const canvas = page?.shadowRoot?.querySelector("canvas");
    if (!page || !canvas) return null;
    const context = canvas.getContext("2d");
    let dark = 0;
    if (context && canvas.width > 0 && canvas.height > 0) {
      const data = context.getImageData(0, 0, canvas.width, canvas.height).data;
      for (let i = 0; i < data.length; i += 4) if (data[i]! < 128 && data[i + 3]! > 128) dark++;
    }
    const painted = this.painted.get(page) ?? { exact: false, holes: true, paints: 0 };
    return { exact: painted.exact && !painted.holes, dark, width: canvas.width, paints: painted.paints };
  }
}

/** The text field being typed in, through the shadow roots, where it is not a dialog's or an editor's. */
function typedField(): HTMLInputElement | HTMLTextAreaElement | null {
  let active = document.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  return active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? active : null;
}

/** The New Project dialog, which works before the core answers. */
let newProject: NewProjectDialog | null = null;

/** Shows Studio's version, commit and system (#2029). */
async function showAbout(): Promise<void> {
  element("about-text").textContent = await window.studio.about();
  element("about-copy").textContent = "Copy";
  element<HTMLDialogElement>("about").showModal();
}

async function main(): Promise<void> {
  defineFolioEditor();
  definePanels();
  defineStyleEditors();
  defineToolbar();
  defineLocalFormatting();
  defineStepEditor();
  defineTargetViews();
  definePageMirror();
  defineDefinitionsPanel();
  // A toolbar button used gives the page the keyboard back, for typing on,
  // as Escape does; Alt+F10 moves the keyboard into the toolbar (#1569).
  // Before the button acts: a list or dialog it opens gives the keyboard
  // back to what had it, and the toolbar draws its buttons anew, so that a
  // button would be gone by then (#2043).
  element("semantic").addEventListener("click", () => element("editor").focus(), { capture: true });
  element("semantic").addEventListener("folio-toolbar-escape", () => element("editor").focus());
  const show = (text: string) => { element("status").textContent = text; };
  // Opening and problems work before the core answers, and without one:
  // a missing core is a problem the main process reports.
  element("open").addEventListener("click", async () => {
    const problem = await window.studio.openProject();
    if (problem) show(problem);
  });
  newProject = new NewProjectDialog(element<HTMLDialogElement>("new-project"), window.studio, show);
  element("new-project-button").addEventListener("click", () => void newProject?.open());
  element("about-close").addEventListener("click", () => element<HTMLDialogElement>("about").close());
  element("about-copy").addEventListener("click", () => {
    // By the selection: the window has no clipboard permission.
    getSelection()?.selectAllChildren(element("about-text"));
    if (document.execCommand("copy")) element("about-copy").textContent = "Copied";
  });
  // Until the window has a core, which About must not wait for: without one
  // it says so.
  let running: StudioWindow | null = null;
  window.studio.onCommand((command) => {
    if (running) running.command(command);
    else if (command === "about") void showAbout();
    else if (command === "new-project") void newProject?.open();
  });
  window.studio.onProblem(show);
  window.studio.onPresentationEnded(() => running?.presentationEnded());
  const { problem } = await window.studio.status();
  if (problem) show(problem);
  const studio = new StudioWindow(new StudioClient(await corePort()), corePort);
  running = studio;
  document.addEventListener("keydown", (e) => {
    if (e.key !== "F10" || !e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    e.preventDefault();
    studio.focusToolbar();
  }, true);
  window.folioStudio = studio;
  element("save").addEventListener("click", () => void studio.save());
  element("pin-move").addEventListener("click", () => void studio.movePin().catch((e) => show(e instanceof Error ? e.message : String(e))));
  element("zoom-in").addEventListener("click", () => studio.stepZoom(1));
  element("zoom-out").addEventListener("click", () => studio.stepZoom(-1));
  // The view switch: a click or an arrow key chooses a view.
  const views = element("view");
  views.addEventListener("click", (e) => {
    const radio = (e.target as Element).closest<HTMLElement>("[data-view]");
    if (radio) void studio.setView(radio.dataset.view as View);
  });
  views.addEventListener("keydown", (e) => {
    const radios = [...views.querySelectorAll<HTMLButtonElement>("[data-view]")];
    const at = radios.indexOf(document.activeElement as HTMLButtonElement);
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (at < 0 || step === 0 || radios.length < 2) return;
    e.preventDefault();
    const next = radios[(at + step + radios.length) % radios.length]!;
    void studio.setView(next.dataset.view as View).then(() =>
      views.querySelector<HTMLElement>(`[data-view="${next.dataset.view}"]`)?.focus());
  });
  element("search").addEventListener("click", () => studio.openPalette());
  element("present").addEventListener("click", () => studio.command("present"));
  element("export").addEventListener("click", () => studio.command("export"));
  element("problems").addEventListener("click", () => studio.frame.select("dock", "problems", true));
  element("dock-toggle").addEventListener("click", () => studio.toggleDock());
  // Ctrl+` opens and closes the dock where the menu does not take it first.
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.code === "Backquote") {
      e.preventDefault();
      studio.toggleDock();
    }
  });
  element<HTMLSelectElement>("compare").addEventListener("change", (e) =>
    void studio.compareWith((e.target as HTMLSelectElement).value || null));
  window.studio.onFlush((core) => studio.flush(core));
  // A page loaded again leaves its buffers with the core, but not what it
  // has not handed over: that goes first (#2033).
  // A link leads nowhere here (`guardContents`), and is no reload.
  let reloading = false;
  let leading = false;
  (window as unknown as { navigation?: EventTarget }).navigation?.addEventListener("navigate", (e) => {
    leading = (e as Event & { navigationType: string }).navigationType !== "reload";
    setTimeout(() => { leading = false; }, 1000);
  });
  window.addEventListener("beforeunload", (e) => {
    if (reloading || leading || !studio.holding) return;
    e.preventDefault();
    const again = () => {
      reloading = true;
      window.location.reload();
    };
    void Promise.race([studio.flush(), new Promise((r) => setTimeout(r, 5000))]).then(again, again);
  });
  await studio.run();
}

void main();
