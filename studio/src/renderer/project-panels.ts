// The panels around the pages, made anew for each project opened: the
// inspector and the style editors, the definitions, the toolbar, what the
// project's components add, the outlines, the problems and a deck's steps.

import {
  ContributionsModel, DefinitionsPanel, DocxOutlineView, LocalFormatting, MasterEditor, PageMirror, type Panels,
  StepEditor, StyleEditor, type SummaryRow,
} from "@folio/panels";

import { ContributionsView } from "./contributions.ts";
import { element, setModel } from "./dom.ts";
import type { Frame, FrameChange } from "./frame.ts";
import { OutlineView } from "./outline.ts";
import { openToolbar, type ToolbarHost } from "./semantic-toolbar.ts";
import { showProblems } from "./status.ts";
import type { ViewModes } from "./view-modes.ts";
import type { Views } from "./views.ts";

/** What the panels see of the window. */
export interface ProjectPanelsHost extends ToolbarHost {
  readonly frame: Frame;
  readonly views: Views;
  readonly modes: ViewModes;
  /** Leads the pages to a point of a page, or to a component's summary row. */
  goTo(page: number, x: number, y: number): Promise<void>;
  goToRow(row: SummaryRow): Promise<void>;
}

/** The elements whose panels `close` empties. */
const PANELS = ["builds", "inspector", "styles", "style-editor", "local-formatting", "masters", "step-editor", "diagnostics", "steps",
  "outline", "mirror"];

/** The panels of the project open, null while none is. */
export class ProjectPanels {
  /** The Definitions panel (#160). */
  definitions: DefinitionsPanel | null = null;
  styleEditor: StyleEditor | null = null;
  masterEditor: MasterEditor | null = null;
  stepEditor: StepEditor | null = null;
  /** The Word outline of the variant. */
  outline: DocxOutlineView | null = null;
  /** The navigator's outline of the document (#1568). */
  docOutline: OutlineView | null = null;
  /** The accessible mirror of the page in view (#158). */
  mirror: PageMirror | null = null;
  /** What the project's components add to the window (#1563). */
  contributions: ContributionsView | null = null;
  private readonly host: ProjectPanelsHost;

  constructor(host: ProjectPanelsHost) { this.host = host; }

  /** Makes them for the project's panels and entry file; `stops` gets the calls that end some of them. */
  open(panels: Panels, entry: string, stops: (() => void)[]): void {
    setModel("builds", panels.builds);
    setModel("inspector", panels.inspector);
    setModel("styles", panels.styles);
    this.openStyles(panels, entry, stops);
    openToolbar(this.host, panels.session, panels, this.refusal, stops);
    this.openContributions(panels, stops);
    this.openOutlines(panels, stops);
    this.openProblems(panels, stops);
    this.openSteps(panels, stops);
  }

  /** Reads what the panels show, once the project's buffers are open. */
  async refresh(panels: Panels): Promise<void> {
    // An addon without style editing (before API 0.2.11) leaves the two editors empty.
    const unstyled = this.host.failed;
    await Promise.all([panels.refreshAll(), this.styleEditor?.refresh().catch(unstyled), this.masterEditor?.refresh().catch(unstyled),
      this.stepEditor?.refresh().catch(unstyled), this.definitions?.refresh()]);
  }

  /** Lets go of those `stops` does not end. */
  close(): void {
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
  }

  /** Empties the panels' elements. */
  clear(): void {
    for (const id of PANELS) setModel(id, null);
  }

  /** What the frame shows changed: the Word outline is read while it is in view. */
  framed(change: FrameChange): void {
    if (change.region === "dock") {
      // The outline is read while it shows: in the dock's tab, or in the
      // centre in the outline view (#1570).
      const shown = (!change.collapsed && change.tab === "outline") || this.host.modes.view === "outline";
      if (this.outline && this.outline.shown !== shown) this.outline.shown = shown;
      const toggle = element("dock-toggle");
      toggle.setAttribute("aria-expanded", String(!change.collapsed));
    }
  }

  /** Says a model's refused edit, its reason once in the status line. */
  private readonly refusal = (model: { error: string | null }): (() => void) => {
    let shown: string | null = null;
    return () => {
      if (model.error && model.error !== shown) this.host.status(model.error);
      shown = model.error;
    };
  };

  private openStyles(panels: Panels, entry: string, stops: (() => void)[]): void {
    const { client } = this.host;
    // The style editor follows the inspector's element; the master editor
    // reads the masters again as the stylesheets change.
    const styleEditor = new StyleEditor(panels, client);
    const masterEditor = new MasterEditor(panels, client);
    this.styleEditor = styleEditor;
    this.masterEditor = masterEditor;
    stops.push(styleEditor.subscribe(this.refusal(styleEditor)), masterEditor.subscribe(this.refusal(masterEditor)));
    // The project's `#let` constants, formulas and functions, edited
    // without opening the source (#160), valued as the variant shown.
    const definitions = new DefinitionsPanel(panels.session, {
      definitions: (variant, version) => client.definitions(variant, version),
      edit: (change) => client.definitionEdit(change),
    }, { variant: panels.build.variant, version: panels.build.version, entry });
    this.definitions = definitions;
    stops.push(panels.builds.subscribe(() => definitions.show(panels.build.variant, panels.build.version)),
      definitions.subscribe(this.refusal(definitions)), () => {
        definitions.dispose();
        if (this.definitions === definitions) this.definitions = null;
      });
    setModel("definitions", definitions);
    setModel("style-editor", styleEditor);
    setModel("masters", masterEditor);
    // The local formatting panel (#150): tracked overrides on the element at
    // the caret in local mode; it hides itself in strict mode.
    const local = new LocalFormatting(panels, styleEditor);
    stops.push(local.subscribe(this.refusal(local)), () => local.dispose());
    setModel("local-formatting", local);
  }

  /**
   * What the project's components add to the window (#1563): status items,
   * summary panels in the navigator, commands and variant roles.
   */
  private openContributions(panels: Panels, stops: (() => void)[]): void {
    const contributed = new ContributionsView(new ContributionsModel(panels), this.host.frame, element("variant-role"),
      () => panels.build.variant, (row) => void this.host.goToRow(row));
    this.contributions = contributed;
    // The roles' words and colours in the compare chip and the panes' heads.
    stops.push(contributed.model.subscribe(() => this.host.views.showCompare()));
    stops.push(panels.builds.subscribe(() => contributed.showRole()), () => {
      contributed.dispose();
      if (this.contributions === contributed) this.contributions = null;
    });
    void contributed.refresh();
  }

  private openOutlines(panels: Panels, stops: (() => void)[]): void {
    const { client, frame, modes, failed } = this.host;
    // The Word outline of the variant, read once shown and while it is.
    const outline = new DocxOutlineView(panels, client, { shown: frame.showing("dock", "outline") });
    this.outline = outline;
    setModel("outline", outline);
    // The navigator's outline (#1568): sections, slides, questions and parts.
    this.docOutline = new OutlineView(element("doc-outline"), panels.session, client,
      (page, x, y) => this.host.goTo(page, x, y), failed);
    // What the page in view shows, for screen readers.
    const mirror = new PageMirror(panels, client);
    this.mirror = mirror;
    setModel("mirror", mirror);
    // The variants another view can show beside this one, as the switcher lists them.
    stops.push(panels.builds.subscribe(() => modes.show()));
  }

  private openProblems(panels: Panels, stops: (() => void)[]): void {
    setModel("diagnostics", panels.diagnostics);
    // The problems' count in the status bar and on the dock's tab.
    const problems = () => showProblems(this.host.panels, this.host.frame);
    stops.push(panels.diagnostics.subscribe(problems));
    problems();
  }

  private openSteps(panels: Panels, stops: (() => void)[]): void {
    const { client, frame, modes, views } = this.host;
    setModel("steps", panels.steps);
    // The step editor: the slide's steps, its controls' effects and its
    // live regions' samples, shown for a deck.
    const stepEditor = new StepEditor(panels, client);
    this.stepEditor = stepEditor;
    stops.push(stepEditor.subscribe(this.refusal(stepEditor)));
    setModel("step-editor", stepEditor);
    const deck = () => {
      const isDeck = panels.steps.slides().length > 0;
      document.body.classList.toggle("no-deck", !isDeck);
      frame.setAvailable("navigator", "slides", isDeck);
      frame.setAvailable("context", "steps", isDeck);
      // The sorter is drawn only while it shows; entering Slides draws it.
      if (modes.view === "slides") views.showSlides();
    };
    stops.push(panels.steps.subscribe(deck));
    deck();
  }
}
