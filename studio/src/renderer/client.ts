// The core process as Folio Studio's window calls it: the calls of
// @folio/editor's and @folio/panels' cores and the window's own, on one
// MessagePort (`windowApi` in the core process answers them).

import { Connection } from "@folio/client";
import type {
  BlockDrop, ByteRange, CaretData, CaretPages, CaretRequest, Chosen, CopiedMarkup, EditorCore, FloatTarget, HandleRequest, InstanceRef, Layout,
  NoteCaret, NoteRect, Op, StyleChange as FloatChange, TableColumns,
} from "@folio/editor";
import type { Graphic, GraphicOp, StyleChange as GraphicChange } from "@folio/graphic-editor";
import type { MathCaret, MathFormula, MathOp } from "@folio/math-editor";
import type {
  Build, CommentChange, CommentEdit, Completion, Contributions, DeckManifest, Definition, DefinitionChange, Diagnostic,
  DocComment, DocxOutline, ElementStyle, Hover, Insertable, Inspection, InspectorForm, LetDefinition, LiveSamples, Masters,
  MasterTarget, MenuEntry, MirrorNode, PanelsCore, PromoteTo, Renaming, RuleRef, Sample, SheetRule, SlideSteps, SourceAt,
  StepChange, StyleChange, StyleCore, Styles, TargetCore,
} from "@folio/panels";

import type { Exported, ExportPlan } from "../core/studio-core.ts";
import type { Changes, EditEvent, ProjectInfo, Saved } from "../shared/messages.ts";
import type { CommentArea, CommentsCalls, ShownComment } from "./comments.ts";
import type { Outline } from "./outline.ts";
import type { LabelEntry } from "./references.ts";
import type { Settings, SettingsChange, SettingsCore } from "./settings.ts";
import type { SpellingAnswer, SpellingCore } from "./spelling.ts";

/**
 * The core process as this window calls it (`windowApi` in
 * `window-api.ts`): @folio/editor's core and @folio/panels' core on one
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
  /** Whether `paths`, just saved, and every other file on its way to the disk reached it, once that is known. */
  saved(paths: string[]): Promise<Saved[]> { return this.call("saved", paths); }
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
  copyMarkup(path: string, range: ByteRange, shown: ByteRange[]) {
    return this.call<CopiedMarkup | null>("copyMarkup", path, range, shown);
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
