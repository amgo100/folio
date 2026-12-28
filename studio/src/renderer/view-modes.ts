// What the window shows of the build (#153, #1570): its pages, a deck's
// slides or the variant's Word outline, chosen in the view switch, and
// another variant's pages beside the first.

import type { FolioEditorElement } from "@folio/editor/element";
import { type DocxOutlineView, PressGate } from "@folio/panels";

import { StudioClient } from "./client.ts";
import { ComparePane } from "./compare.ts";
import { element } from "./dom.ts";
import type { Frame } from "./frame.ts";
import type { WindowHost } from "./host.ts";
import type { Views } from "./views.ts";

/** What the window shows of the build: its pages, a deck's slides, or the Word outline. */
export type View = "pages" | "slides" | "outline";

/** What the views see of the window. */
export interface ModesHost extends WindowHost {
  readonly frame: Frame;
  readonly views: Views;
  readonly outline: DocxOutlineView | null;
  readonly compareEditor: FolioEditorElement;
  /** Gives another port to the core, for the side-by-side view. */
  readonly connect: () => Promise<MessagePort>;
  /** The project's revision and epoch the window follows it from. */
  readonly revision: number;
  readonly epoch: number;
  /** Says why an edit asked for on the pages was not made. */
  refused(why: string): void;
  /** Sizes the editors to their pages. */
  fit(): void;
}

/** The view shown, and the variant beside. */
export class ViewModes {
  view: View = "pages";
  compare: ComparePane | null = null;
  private readonly host: ModesHost;
  // Counts the comparisons begun and ended, so that one whose port opens late is dropped.
  private compareToken = 0;
  /** Keeps the view switch as it is while one of its views is pressed (#1880). */
  private readonly viewPress = new PressGate(element("view"));

  constructor(host: ModesHost) { this.host = host; }

  /** Back to the pages alone, as a project opens. */
  reset(): void {
    this.closeCompare();
    this.view = "pages";
    this.host.views.outlineInCentre(false);
    document.body.classList.remove("view-slides");
  }

  /**
   * Fills the view switcher and the variants another view can show: the
   * slides where the variant's builds include a deck (PPTX or live), the
   * Word outline where they include DOCX.
   */
  show(): void {
    const panels = this.host.panels;
    const view = element("view");
    const compare = element<HTMLSelectElement>("compare");
    if (!panels) {
      this.viewPress.cancel();
      view.replaceChildren();
      compare.replaceChildren();
      this.host.frame.setAvailable("dock", "outline", false);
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
    this.host.frame.setAvailable("dock", "outline", targets.includes("docx") && this.view !== "outline");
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
    this.host.views.showCompare();
  }

  /**
   * Shows the build's pages, the deck's slides (the live build, else the
   * PDF build's step pages) or the Word outline, which is read as it is
   * shown.
   */
  async setView(view: View): Promise<void> {
    const panels = this.host.panels;
    if (!panels) return;
    this.view = view;
    // The Word outline in the centre, in place of the pages (#1570); its
    // dock tab is offered again in the other views.
    if (view === "outline" && this.host.frame.showing("dock", "outline")) this.host.frame.select("dock", "source");
    this.host.views.outlineInCentre(view === "outline");
    if (this.host.outline) this.host.outline.shown = view === "outline" || this.host.frame.showing("dock", "outline");
    // Slides: the navigator's slide sorter and the step cards under the slide.
    document.body.classList.toggle("view-slides", view === "slides");
    if (view === "slides") this.host.frame.select("navigator", "slides");
    else this.host.frame.release("navigator");
    // Only a build the variant declares is laid out.
    const targets = panels.builds.targets(panels.build.variant);
    const target = view === "slides" && targets.includes("live") ? "live"
      : targets.includes("pdf") ? "pdf" : null;
    if (target !== null && panels.build.target !== target) await panels.builds.choose({ target });
    this.show();
    this.host.views.showSlides();
  }

  /** Shows another variant's pages beside the first, editable too; null ends it. */
  async compareWith(variant: string | null): Promise<void> {
    // A pane opened again keeps how the panes scroll and the menu's choice.
    this.closeCompare(variant === null);
    const entry = this.host.info?.entry;
    if (variant === null) return;
    if (!entry || !this.host.session) {
      this.closeCompare();
      return;
    }
    // A later choice, or another project, while the port opens wins.
    const token = this.compareToken;
    const client = new StudioClient(await this.host.connect());
    if (token !== this.compareToken || entry !== this.host.info?.entry || !this.host.session) {
      client.close();
      return;
    }
    const pane: ComparePane = new ComparePane(client, this.host.compareEditor, variant, entry, this.host.revision, this.host.epoch,
      this.host.failed,
      // Changes it missed: the variant is opened again, as of now.
      () => { if (this.compare === pane) void this.compareWith(variant); });
    pane.session.onRefused = (why) => this.host.refused(why);
    this.compare = pane;
    document.body.classList.add("comparing");
    this.host.fit();
    this.show();
  }

  private closeCompare(ended = true): void {
    this.compareToken += 1;
    this.compare?.close();
    this.compare = null;
    document.body.classList.remove("comparing");
    if (ended) {
      this.host.views.endCompare();
      // The menu offers the variant again, so choosing it compares anew.
      element<HTMLSelectElement>("compare").value = "";
    }
    this.host.views.showCompare();
  }
}
