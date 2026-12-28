// The window's frame (#1567, the design canvas of #1566): three regions
// around the pages, the navigator on the left, the context panel on the
// right and the dock below the pages, each a set of tabs, resizable by its
// splitter and collapsible, and the status bar's items. The regions are a
// small API, so that later parts and components' Studio contributions
// (#1563) add tabs and status items without knowing the page's markup.
// What a person arranged (sizes, collapsed regions, open tabs) is kept per
// project.

/** The frame's regions. */
export type Region = "navigator" | "context" | "dock";

const REGIONS: Region[] = ["navigator", "context", "dock"];

/** A tab of a region: its title and the panel it shows. */
export interface Tab {
  /** Unique in its region; the key a layout is kept under. */
  id: string;
  title: string;
  /** The panel, moved into the region's body. */
  panel: HTMLElement;
  /** Where among the region's tabs it goes: before the first with a larger order. */
  order?: number;
}

/** Where a status item goes in the status bar. */
export interface StatusItem {
  element: HTMLElement;
  /** Before the bar's spacer, with the build's status, or after it. */
  side: "start" | "end";
  order?: number;
}

/** A change of what a region shows. */
export interface FrameChange {
  region: Region;
  /** The tab it shows, or null where none is available. */
  tab: string | null;
  collapsed: boolean;
}

interface RegionLayout {
  /** Width (navigator, context) or height (dock) in CSS pixels. */
  size: number;
  collapsed: boolean;
  tab: string | null;
}

/** The layout kept per project. */
export type Layout = Record<Region, RegionLayout>;

/** The layout a project starts with. */
export const DEFAULT_LAYOUT: Layout = {
  navigator: { size: 248, collapsed: false, tab: null },
  context: { size: 340, collapsed: false, tab: null },
  dock: { size: 240, collapsed: false, tab: null },
};

/** Each region's least and greatest size. */
const LIMITS: Record<Region, [number, number]> = {
  navigator: [180, 520],
  context: [260, 640],
  dock: [96, 720],
};

/** How far an arrow key moves a splitter. */
const STEP = 16;

const NAMES: Record<Region, string> = { navigator: "navigator", context: "panels", dock: "dock" };

/** Clamps a size to its region's limits. */
export function clampSize(region: Region, size: number): number {
  const [min, max] = LIMITS[region];
  return Math.round(Math.min(max, Math.max(min, size)));
}

/** A kept layout read back: anything missing or out of range is the default's. */
export function readLayout(text: string | null): Layout {
  const layout = structuredClone(DEFAULT_LAYOUT);
  if (!text) return layout;
  let kept: unknown;
  try {
    kept = JSON.parse(text);
  } catch {
    return layout;
  }
  if (typeof kept !== "object" || kept === null) return layout;
  for (const region of REGIONS) {
    const r = (kept as Record<string, unknown>)[region];
    if (typeof r !== "object" || r === null) continue;
    const { size, collapsed, tab } = r as Record<string, unknown>;
    if (typeof size === "number" && Number.isFinite(size)) layout[region].size = clampSize(region, size);
    if (typeof collapsed === "boolean") layout[region].collapsed = collapsed;
    if (typeof tab === "string") layout[region].tab = tab;
  }
  return layout;
}

interface RegionState {
  root: HTMLElement;
  list: HTMLElement;
  body: HTMLElement;
  toggle: HTMLButtonElement;
  splitter: HTMLElement;
  tabs: { id: string; order: number; button: HTMLButtonElement; panel: HTMLElement; available: boolean }[];
  layout: RegionLayout;
  /** The tab asked for before it was available, shown once it is. */
  awaited?: string | null;
}

/** The frame of a window's page: its regions and status bar. */
export class Frame {
  private readonly regions = new Map<Region, RegionState>();
  private readonly listeners = new Set<(change: FrameChange) => void>();
  private readonly statusBar: HTMLElement;
  private readonly spacer: HTMLElement;
  private project: string | null = null;
  private readonly storage: Storage | null;

  constructor(root: ParentNode = document, storage: Storage | null = globalThis.localStorage ?? null) {
    this.storage = storage;
    const status = root.querySelector<HTMLElement>(".statusbar");
    if (!status) throw new Error("the page has no status bar");
    this.statusBar = status;
    this.spacer = status.querySelector<HTMLElement>(".grow") ?? status.appendChild(document.createElement("span"));
    for (const region of REGIONS) {
      const element = root.querySelector<HTMLElement>(`[data-region="${region}"]`);
      const splitter = root.querySelector<HTMLElement>(`[data-splitter="${region}"]`);
      const list = element?.querySelector<HTMLElement>("[role=tablist]");
      const body = element?.querySelector<HTMLElement>(".region-body");
      const toggle = element?.querySelector<HTMLButtonElement>(".region-toggle");
      if (!element || !splitter || !list || !body || !toggle) throw new Error(`the page has no ${region} region`);
      const state: RegionState = { root: element, list, body, toggle, splitter, tabs: [],
        layout: { ...DEFAULT_LAYOUT[region] } };
      this.regions.set(region, state);
      // The panels the page declares, in its order.
      for (const panel of [...body.querySelectorAll<HTMLElement>(":scope > [data-tab]")]) {
        this.addTab(region, { id: panel.dataset.tab!, title: panel.dataset.title ?? panel.dataset.tab!, panel });
      }
      list.addEventListener("keydown", (e) => this.tabKey(region, e));
      toggle.addEventListener("click", () => this.setCollapsed(region, !state.layout.collapsed));
      this.splitterEvents(region, splitter);
      this.apply(region);
    }
  }

  /** Adds a tab to a region; gives a function that takes it away. */
  addTab(region: Region, tab: Tab): () => void {
    const state = this.region(region);
    if (state.tabs.some((t) => t.id === tab.id)) throw new Error(`the ${region} has a tab ${tab.id} already`);
    const order = tab.order ?? (state.tabs.length > 0 ? Math.max(...state.tabs.map((t) => t.order)) + 1 : 0);
    const key = `${region}-${tab.id}`;
    const button = document.createElement("button");
    button.type = "button";
    button.setAttribute("role", "tab");
    button.id = `tab-${key}`;
    button.className = "tab";
    button.dataset.tab = tab.id;
    button.setAttribute("aria-controls", `panel-${key}`);
    const title = document.createElement("span");
    title.textContent = tab.title;
    const badge = document.createElement("span");
    badge.className = "badge";
    badge.hidden = true;
    button.append(title, badge);
    button.addEventListener("click", () => this.select(region, tab.id));
    const panel = tab.panel;
    panel.id ||= `panel-${key}`;
    button.setAttribute("aria-controls", panel.id);
    panel.setAttribute("role", "tabpanel");
    panel.setAttribute("aria-labelledby", button.id);
    panel.classList.add("tab-panel");
    const entry = { id: tab.id, order, button, panel, available: true };
    const after = state.tabs.findIndex((t) => t.order > order);
    if (after < 0) {
      state.tabs.push(entry);
      state.list.append(button);
      state.body.append(panel);
    } else {
      state.list.insertBefore(button, state.tabs[after]!.button);
      state.body.insertBefore(panel, state.tabs[after]!.panel);
      state.tabs.splice(after, 0, entry);
    }
    this.apply(region);
    return () => {
      const at = state.tabs.indexOf(entry);
      if (at < 0) return;
      state.tabs.splice(at, 1);
      button.remove();
      panel.remove();
      this.apply(region);
    };
  }

  /**
   * Shows a tab: its region opened, and the keyboard on the tab where `focus`
   * is set. One that is not available yet is shown once it is, unless the
   * region is asked for something else before.
   */
  select(region: Region, tab: string, focus = false): void {
    const state = this.region(region);
    const found = state.tabs.find((t) => t.id === tab && t.available);
    state.awaited = found ? null : tab;
    if (!found) return;
    state.layout.tab = tab;
    state.layout.collapsed = false;
    this.apply(region);
    this.save();
    if (focus) found.button.focus();
  }

  /** No longer waits to show a tab of a region that was not available when asked for. */
  release(region: Region): void {
    this.region(region).awaited = null;
  }

  /** The tab a region shows, or null. */
  selected(region: Region): string | null {
    return this.shown(this.region(region))?.id ?? null;
  }

  /** Whether a region is collapsed. */
  collapsed(region: Region): boolean {
    return this.region(region).layout.collapsed;
  }

  /** Whether a region's tab is in view: available, chosen and the region open. */
  showing(region: Region, tab: string): boolean {
    return !this.collapsed(region) && this.selected(region) === tab;
  }

  setCollapsed(region: Region, collapsed: boolean): void {
    const state = this.region(region);
    state.awaited = null;
    if (state.layout.collapsed === collapsed) return;
    // A region collapsed with the keyboard inside it gives it to its toggle.
    const inside = state.body.contains(document.activeElement);
    state.layout.collapsed = collapsed;
    this.apply(region);
    this.save();
    if (collapsed && inside) state.toggle.focus();
  }

  /** Shows or hides a tab that only some projects have (a deck's steps, a variant's Word outline). */
  setAvailable(region: Region, tab: string, available: boolean): void {
    const found = this.region(region).tabs.find((t) => t.id === tab);
    if (!found || found.available === available) return;
    found.available = available;
    if (available && this.region(region).awaited === tab) this.select(region, tab);
    else this.apply(region);
  }

  /** A short count beside a tab's title; null takes it away. */
  setBadge(region: Region, tab: string, text: string | null): void {
    const found = this.region(region).tabs.find((t) => t.id === tab);
    const badge = found?.button.querySelector<HTMLElement>(".badge");
    if (!badge) return;
    badge.hidden = text === null;
    badge.textContent = text ?? "";
  }

  /** Puts an item in the status bar; gives a function that takes it away. */
  addStatus(item: StatusItem): () => void {
    const { element } = item;
    const order = item.order ?? 0;
    element.dataset.statusOrder = String(order);
    element.dataset.statusSide = item.side;
    const siblings = [...this.statusBar.children].filter((c): c is HTMLElement =>
      c instanceof HTMLElement && c.dataset.statusSide === item.side);
    const before = siblings.find((c) => Number(c.dataset.statusOrder) > order);
    if (before) this.statusBar.insertBefore(element, before);
    else if (item.side === "start") this.statusBar.insertBefore(element, this.spacer);
    else this.statusBar.append(element);
    return () => element.remove();
  }

  /** Calls `listener` with each change of what a region shows; gives a function that stops it. */
  subscribe(listener: (change: FrameChange) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /** Takes the layout kept for a project, or the default; `null` for no project. */
  restore(project: string | null): void {
    this.project = project;
    const layout = readLayout(project === null ? null : this.storage?.getItem(this.key(project)) ?? null);
    for (const region of REGIONS) {
      this.release(region);
      this.region(region).layout = layout[region];
      this.apply(region);
    }
  }

  /** The layout as it stands. */
  layout(): Layout {
    const layout = {} as Layout;
    for (const region of REGIONS) layout[region] = { ...this.region(region).layout, tab: this.selected(region) };
    return layout;
  }

  private key(project: string): string {
    return `folio-studio:frame:${project}`;
  }

  private save(): void {
    if (this.project === null || !this.storage) return;
    try {
      this.storage.setItem(this.key(this.project), JSON.stringify(this.layout()));
    } catch {
      // A full or refused store keeps the layout for this session only.
    }
  }

  private region(region: Region): RegionState {
    return this.regions.get(region)!;
  }

  /** The tab a region shows: its chosen one if available, else its first available. */
  private shown(state: RegionState) {
    const available = state.tabs.filter((t) => t.available);
    return available.find((t) => t.id === state.layout.tab) ?? available[0] ?? null;
  }

  /** Draws a region as its layout says, and tells the listeners. */
  private apply(region: Region): void {
    const state = this.region(region);
    const shown = this.shown(state);
    const { collapsed, size } = state.layout;
    for (const tab of state.tabs) {
      const on = tab === shown;
      tab.button.hidden = !tab.available;
      tab.button.setAttribute("aria-selected", String(on && !collapsed));
      // One tab of the list takes the keyboard: the one shown.
      tab.button.tabIndex = on ? 0 : -1;
      tab.panel.hidden = !on || collapsed;
    }
    state.root.classList.toggle("collapsed", collapsed);
    state.root.classList.toggle("empty", shown === null);
    state.root.style.setProperty("--region-size", `${size}px`);
    state.splitter.hidden = collapsed || shown === null;
    const [min, max] = LIMITS[region];
    state.splitter.setAttribute("aria-valuemin", String(min));
    state.splitter.setAttribute("aria-valuemax", String(max));
    state.splitter.setAttribute("aria-valuenow", String(size));
    state.splitter.setAttribute("aria-controls", state.root.id);
    const name = NAMES[region];
    state.toggle.setAttribute("aria-label", collapsed ? `Show the ${name}` : `Hide the ${name}`);
    state.toggle.title = state.toggle.getAttribute("aria-label")!;
    state.toggle.setAttribute("aria-expanded", String(!collapsed));
    const change: FrameChange = { region, tab: shown?.id ?? null, collapsed };
    for (const listener of this.listeners) listener(change);
  }

  /** Arrow keys, Home and End move along a tab list (WAI-ARIA's tabs pattern, activation on focus). */
  private tabKey(region: Region, e: KeyboardEvent): void {
    const state = this.region(region);
    const tabs = state.tabs.filter((t) => t.available);
    const at = tabs.findIndex((t) => t.button === document.activeElement);
    if (at < 0) return;
    const vertical = state.layout.collapsed && region !== "dock";
    const back = vertical ? "ArrowUp" : "ArrowLeft";
    const on = vertical ? "ArrowDown" : "ArrowRight";
    const next = e.key === on ? (at + 1) % tabs.length
      : e.key === back ? (at - 1 + tabs.length) % tabs.length
      : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -1;
    if (next < 0) return;
    e.preventDefault();
    this.select(region, tabs[next]!.id, true);
  }

  /** A splitter dragged by the pointer, or moved by arrow keys, sizes its region. */
  private splitterEvents(region: Region, splitter: HTMLElement): void {
    // The region grows towards the pages: the navigator rightwards, the
    // context panel leftwards and the dock upwards.
    const sign = region === "navigator" ? 1 : -1;
    const vertical = region === "dock";
    const resize = (size: number) => {
      const state = this.region(region);
      state.layout.size = clampSize(region, size);
      this.apply(region);
    };
    splitter.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      splitter.setPointerCapture(e.pointerId);
      const start = vertical ? e.clientY : e.clientX;
      const from = this.region(region).layout.size;
      splitter.classList.add("dragging");
      const move = (m: PointerEvent) => resize(from + sign * ((vertical ? m.clientY : m.clientX) - start));
      const end = () => {
        splitter.classList.remove("dragging");
        splitter.removeEventListener("pointermove", move);
        splitter.removeEventListener("pointerup", end);
        splitter.removeEventListener("pointercancel", end);
        this.save();
      };
      splitter.addEventListener("pointermove", move);
      splitter.addEventListener("pointerup", end);
      splitter.addEventListener("pointercancel", end);
    });
    splitter.addEventListener("keydown", (e) => {
      const size = this.region(region).layout.size;
      const grow = vertical ? "ArrowUp" : region === "navigator" ? "ArrowRight" : "ArrowLeft";
      const shrink = vertical ? "ArrowDown" : region === "navigator" ? "ArrowLeft" : "ArrowRight";
      const [min, max] = LIMITS[region];
      const next = e.key === grow ? size + STEP : e.key === shrink ? size - STEP
        : e.key === "Home" ? min : e.key === "End" ? max : null;
      if (next === null) return;
      e.preventDefault();
      resize(next);
      this.save();
    });
  }
}
