// What the components a project uses add to the window (SPEC §3.2, §12.4,
// #1563), placed through the frame's regions (`frame.ts`): each status
// item a `<folio-status-item>` in the status bar, each summary panel a
// `<folio-summary-panel>` tab of the navigator, the commands in the
// palette, and the variant shown in its role's word and colour beside the
// build switcher and as the accent of the pages. The window knows no
// component: the exam's marks, its outline of questions and the colours of
// the paper and the mark scheme come from its declarations.

import {
  type ContributionsModel, type SummaryRow, type VariantRole,
} from "@folio/panels";
import { contributionKey, defineContributions, SUMMARY_ROW_EVENT } from "@folio/panels/contributions-element";
import type { Frame } from "./frame.ts";
import type { Command } from "./palette.ts";

/** Where a navigator tab of a summary panel is kept: before the window's own. */
const PANEL_ORDER = -1;

/** The id of a summary panel's navigator tab. */
export function panelTab(key: string): string {
  return `contrib:${key}`;
}

/** The components' contributions, placed in the window and kept in step with the model. */
export class ContributionsView {
  private readonly statusItems = new Map<string, () => void>();
  private readonly panelTabs = new Map<string, () => void>();
  private readonly stops: (() => void)[] = [];
  readonly model: ContributionsModel;
  private readonly frame: Frame;
  private readonly chip: HTMLElement;
  private readonly variant: () => string | null;
  private readonly go: (row: SummaryRow) => void;

  /**
   * `chip`: the element beside the build switcher that names the
   * variant's role; `variant`: the variant shown; `go`: leads the pages
   * to a summary row's instance.
   */
  constructor(model: ContributionsModel, frame: Frame, chip: HTMLElement, variant: () => string | null,
    go: (row: SummaryRow) => void) {
    this.model = model;
    this.frame = frame;
    this.chip = chip;
    this.variant = variant;
    this.go = go;
    defineContributions();
    this.stops.push(model.subscribe(() => this.place()));
    this.place();
  }

  /** The palette's commands of the components: `Exam: Question with parts`. */
  commands(disabled?: string): Command[] {
    return this.model.current.commands.map((c): Command => ({
      id: `contrib:${contributionKey(c)}`,
      title: `${title(c.component)}: ${c.label}`,
      disabled,
      run: () => this.model.run(c),
    }));
  }

  /** Reads the contributions again. */
  refresh(): Promise<void> {
    return this.model.refresh();
  }

  /** The role of the variant shown, if a component gives it one. */
  role(): VariantRole | null {
    return this.model.role(this.variant());
  }

  /** Places what the model has now, and takes away what it no longer has. */
  place(): void {
    const { status, panels } = this.model.current;
    const items = new Set(status.map(contributionKey));
    for (const [key, remove] of this.statusItems) {
      if (!items.has(key)) {
        remove();
        this.statusItems.delete(key);
      }
    }
    status.forEach((item, i) => {
      const key = contributionKey(item);
      if (this.statusItems.has(key)) return;
      const element = document.createElement("folio-status-item");
      element.setAttribute("item", key);
      element.className = "contribution";
      element.dataset.contribution = key;
      (element as HTMLElement & { model: ContributionsModel | null }).model = this.model;
      this.statusItems.set(key, this.frame.addStatus({ element, side: "start", order: 10 + i }));
    });
    const tabs = new Set(panels.map(contributionKey));
    for (const [key, remove] of this.panelTabs) {
      if (!tabs.has(key)) {
        remove();
        this.panelTabs.delete(key);
      }
    }
    panels.forEach((panel, i) => {
      const key = contributionKey(panel);
      if (this.panelTabs.has(key)) return;
      const section = document.createElement("section");
      section.dataset.contribution = key;
      const element = document.createElement("folio-summary-panel");
      element.setAttribute("panel", key);
      element.setAttribute("aria-label", panel.title);
      (element as HTMLElement & { model: ContributionsModel | null }).model = this.model;
      element.addEventListener(SUMMARY_ROW_EVENT, (event) => {
        // The pages lead to the instance, rather than its source.
        event.preventDefault();
        this.go((event as CustomEvent<SummaryRow>).detail);
      });
      section.append(element);
      this.panelTabs.set(key, this.frame.addTab("navigator",
        { id: panelTab(key), title: panel.title, panel: section, order: PANEL_ORDER + i / 100 }));
    });
    this.showRole();
  }

  /** Shows the variant's role beside the build switcher and as the pages' accent. */
  showRole(): void {
    const role = this.role();
    const root = document.documentElement;
    this.chip.hidden = role === null;
    this.chip.textContent = role?.label ?? "";
    this.chip.title = role ? `The ${role.label.toLowerCase()} (variant ${role.variant})` : "";
    if (role) {
      root.style.setProperty("--variant-colour", role.colour);
      root.dataset.variantRole = role.variant;
    } else {
      root.style.removeProperty("--variant-colour");
      delete root.dataset.variantRole;
    }
  }

  /** Takes everything away, and stops the model following the session. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    this.model.dispose();
    for (const remove of this.statusItems.values()) remove();
    for (const remove of this.panelTabs.values()) remove();
    this.statusItems.clear();
    this.panelTabs.clear();
    this.chip.hidden = true;
    document.documentElement.style.removeProperty("--variant-colour");
    delete document.documentElement.dataset.variantRole;
  }
}

/** A component's name as the palette heads its commands: `exam` as `Exam`. */
function title(component: string): string {
  return component.charAt(0).toUpperCase() + component.slice(1);
}
