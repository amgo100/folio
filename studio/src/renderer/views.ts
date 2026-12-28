// Studio's compare and view modes (SPEC §12.4, #1570, epic #1566), on the
// design canvas's comparison and lesson artboards:
//
// - Compare: the title bar's chip says which variant is compared with
//   which, each in its variant's colour, with a menu of the others and a
//   close button; each pane is headed by its variant and the page in view;
//   the two scroll together, or apart where *Scroll together* is off; and
//   the docked source follows the selection made in either pane.
// - Slides: the navigator's slide sorter, a thumbnail of each slide at its
//   last step with its number, title and steps, and under the slide the
//   step cards of the slide in view.
// - Word outline: the outline in the centre in place of the pages, and
//   back in the dock's tab when another view is chosen.
//
// Variants are coloured by the roles components give them (#1563), else by
// their order in the manifest, the first two in the canvas's blue and orange.

import type { EditorSession } from "@folio/editor";
import { type DeckManifest, type DeckPage, pageNow, type Panels, PressGate, slideNow } from "@folio/panels";
import type { FolioPageElement } from "@folio/viewer/element";

/** The variants' colours by order: the canvas's paper blue and mark-scheme orange first. */
export const VARIANT_COLOURS = ["#2F5BD3", "#B4540A", "#2E7D5B", "#7A3EB1", "#A3410B", "#0B6E8A"];

/** A variant's colour: by its place among the project's variants; grey for none. */
export function variantColour(variant: string | null, variants: readonly (string | null)[]): string {
  const at = variants.indexOf(variant);
  return at < 0 ? "#5B6470" : VARIANT_COLOURS[at % VARIANT_COLOURS.length]!;
}

/**
 * A variant's colour where components give some variants roles (#1563): its
 * role's colour, else by its place among the variants without one, from the
 * colours no role takes, so that no two variants share one.
 */
export function roleColour(variant: string | null, variants: readonly (string | null)[],
  role: (variant: string | null) => { colour: string } | null): string {
  const own = role(variant);
  if (own) return own.colour;
  const taken = new Set(variants.map((v) => role(v)?.colour.toLowerCase()).filter((c) => c !== undefined));
  const free = VARIANT_COLOURS.filter((c) => !taken.has(c.toLowerCase()));
  const plain = variants.filter((v) => role(v) === null);
  const at = plain.indexOf(variant);
  if (at < 0) return "#5B6470";
  const colours = free.length > 0 ? free : VARIANT_COLOURS;
  return colours[at % colours.length]!;
}

/** A variant's name as the window shows it: capitalised, or "Document" for a project without variants. */
export function variantLabel(variant: string | null): string {
  return variant === null ? "Document" : variant[0]!.toUpperCase() + variant.slice(1);
}

/**
 * The manifest's pages that a layout of `laid` pages shows, as the step
 * strip matches them: all of them for a live build, the step pages for an
 * editor that lays out steps alone, or each slide at its last step for a
 * PDF build; null where neither matches.
 */
export function shownPages(manifest: DeckManifest | null, laid: number): DeckPage[] | null {
  if (!manifest) return null;
  if (laid === manifest.pages.length) return manifest.pages;
  const steps = manifest.pages.filter((p) => p.kind === "step");
  if (laid === steps.length) return steps;
  const lastStep = new Map<number, number>();
  for (const p of steps) lastStep.set(p.slide, Math.max(lastStep.get(p.slide) ?? 0, p.step));
  const last = steps.filter((p) => p.step === lastStep.get(p.slide));
  return last.length === laid ? last : null;
}

/**
 * Each slide's thumbnail page, the page of the layout that shows it at its
 * last step (its first part), or null where the layout does not show it.
 */
export function thumbnailPages(manifest: DeckManifest, laid: number): Map<number, number> {
  const shown = shownPages(manifest, laid) ?? [];
  const out = new Map<number, number>();
  const best = new Map<number, number>();
  shown.forEach((p, page) => {
    if (p.kind !== "step" || (p.part ?? 0) !== 0) return;
    if ((best.get(p.slide) ?? 0) <= p.step) {
      best.set(p.slide, p.step);
      out.set(p.slide, page);
    }
  });
  return out;
}

/** The page of the editor most in view of `scroller`, from 0, or -1 where it shows none. */
export function pageInView(editor: HTMLElement, scroller: HTMLElement): number {
  const seen = pagesSeen(editor, scroller);
  let best = -1;
  let most = 0;
  seen.forEach((height, index) => {
    if (height > most) {
      most = height;
      best = index;
    }
  });
  return best;
}

/** How much of each page of the editor `scroller` shows, in pixels. */
function pagesSeen(editor: HTMLElement, scroller: HTMLElement): number[] {
  const view = scroller.getBoundingClientRect();
  return [...editor.shadowRoot?.querySelectorAll("folio-page") ?? []].map((page) => {
    const box = page.getBoundingClientRect();
    return Math.max(0, Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top));
  });
}

/** What the views need of the window. */
export interface ViewsHost {
  /** The panels of the build edited, or null without a project. */
  panels(): Panels | null;
  /** The session of the variant beside, while comparing. */
  compared(): { variant: string | null; session: EditorSession } | null;
  /** Ends the comparison, as the chip's close button asks. */
  stopComparing(): void;
  /** Sizes the panes to their pages again, as a pane's scroll bar comes or goes. */
  fit(): void;
  /** The word and colour a component gives a variant name (#1563), if any. */
  role?(variant: string | null): { label: string; colour: string } | null;
}

/** The compare chip, the panes' headers and the slide views, kept in step with the window. */
export class Views {
  private readonly host: ViewsHost;
  private readonly pages: HTMLElement;
  private readonly editor: HTMLElement;
  private readonly compareEditor: HTMLElement;
  private readonly heads: [HTMLElement, HTMLElement];
  private readonly sorter: HTMLElement;
  private readonly stepCards: HTMLElement;
  private readonly press: PressGate;
  private readonly outlineHost: HTMLElement;
  /** Where the outline lives in the dock, to put it back. */
  private outlineHome: { parent: Node; next: Node | null } | null = null;
  private stopCompare: (() => void) | null = null;
  /** The manifest the sorter and the step cards were last drawn from, which their slides and pages index. */
  private deck: DeckManifest | null = null;
  /** The slides drawn in the sorter, so that a change of layout alone redraws only the thumbnails. */
  private drawn = "";
  /**
   * The manifest page last chosen in the sorter or the step cards, the slide
   * in view until the person scrolls or the caret moves, since choosing only
   * scrolls the pages and leaves the caret where it was.
   */
  private chosen: number | null = null;
  /** When the person last pressed a key or the pointer in the pane beside. */
  private touchedBeside = -Infinity;
  /** The selection last seen, so a change that leaves it does not count as a move. */
  private caretAt = "";
  /** The manifest `chosen` indexes, so another build's deck does not take it. */
  private chosenIn: DeckManifest | null = null;
  private thumbs: FolioPageElement[] = [];
  /** The display list each thumbnail shows, so an unchanged one is not drawn again. */
  private thumbLists: unknown[] = [];
  /** The slide and steps the step cards were made for. */
  private cardsFor = "";

  constructor(host: ViewsHost) {
    this.host = host;
    this.pages = byId("pages");
    this.editor = byId("editor");
    this.compareEditor = byId("compare-editor");
    // Each pane's head: its variant and the page in view.
    const head = (id: string) => {
      const h = document.createElement("div");
      h.id = id;
      h.className = "pane-head";
      h.setAttribute("aria-hidden", "true");
      return h;
    };
    this.heads = [head("pane-head"), head("compare-head")];
    this.pages.prepend(this.heads[0], this.heads[1]);
    this.pages.addEventListener("scroll", () => this.scrolled(), { passive: true });
    this.editor.addEventListener("scroll", () => this.scrolled(), { passive: true });
    this.compareEditor.addEventListener("scroll", () => this.showHeads(), { passive: true });
    // A press, a drag with a button held and its release all count.
    for (const kind of ["pointerdown", "pointermove", "pointerup", "keydown"]) {
      this.compareEditor.addEventListener(kind, (e) => {
        if (e.type !== "pointermove" || (e as PointerEvent).buttons !== 0) this.touchedBeside = performance.now();
      }, { passive: true, capture: true });
    }
    // A scroll by the person, not by a choice, gives the slide in view back to the pages.
    for (const kind of ["wheel", "touchstart", "pointerdown", "keydown"]) {
      this.pages.addEventListener(kind, () => {
        this.chosen = null;
      }, { passive: true, capture: true });
    }
    byId("compare-close").addEventListener("click", () => this.host.stopComparing());
    const together = byId<HTMLInputElement>("compare-scroll");
    together.addEventListener("change", () => this.scrollTogether(together.checked));
    // The slide sorter, in the navigator's Slides tab above the step strip.
    this.sorter = document.createElement("div");
    this.sorter.id = "slide-sorter";
    this.sorter.className = "slide-sorter";
    this.sorter.setAttribute("role", "listbox");
    this.sorter.setAttribute("aria-label", "Slides");
    this.sorter.addEventListener("keydown", (e) => this.sorterKey(e));
    byId("steps").before(this.sorter);
    // The step cards of the slide in view, under the slides.
    this.stepCards = document.createElement("div");
    this.stepCards.id = "step-cards";
    this.stepCards.className = "step-cards";
    this.stepCards.setAttribute("role", "group");
    this.stepCards.setAttribute("aria-label", "Steps of the slide");
    this.pages.after(this.stepCards);
    this.press = new PressGate(this.sorter, this.stepCards);
    // Where the Word outline shows in the centre.
    this.outlineHost = document.createElement("div");
    this.outlineHost.id = "centre-outline";
    this.outlineHost.className = "centre-outline";
    this.outlineHost.setAttribute("role", "region");
    this.outlineHost.setAttribute("aria-label", "Word outline of the variant");
    this.pages.after(this.outlineHost);
  }

  private scrolling = 0;

  /** The heads and the slide in view follow the scroll, once a frame. */
  private scrolled(): void {
    if (this.scrolling) return;
    this.scrolling = requestAnimationFrame(() => {
      this.scrolling = 0;
      this.showHeads();
      if (document.body.classList.contains("view-slides")) this.showSlides();
    });
  }

  /** Whether the panes scroll together. */
  get together(): boolean {
    const body = document.body.classList;
    return !(body.contains("comparing") && body.contains("compare-apart"));
  }

  /** Comparing ends: the next comparison scrolls together again, as it starts. */
  endCompare(): void {
    document.body.classList.remove("compare-apart");
    byId<HTMLInputElement>("compare-scroll").checked = true;
    this.host.fit();
  }

  /** The panes scroll together, in the pages' one scroller, or apart, each in its own. */
  scrollTogether(on: boolean): void {
    const page = pageInView(this.editor, this.together ? this.pages : this.editor);
    document.body.classList.toggle("compare-apart", !on);
    byId<HTMLInputElement>("compare-scroll").checked = on;
    this.host.fit();
    // The page in view stays in view.
    const target = this.editor.shadowRoot?.querySelectorAll("folio-page")[Math.max(0, page)];
    target?.scrollIntoView({ block: "start" });
    this.showHeads();
  }

  /**
   * The chip and the heads as the window stands: the variant edited, the
   * one beside, and the choices of another.
   */
  showCompare(): void {
    const panels = this.host.panels();
    const compared = this.host.compared();
    const variants = panels?.builds.variants ?? [];
    const variant = panels?.build.variant ?? null;
    const colour = this.colour(variant, variants);
    document.body.style.setProperty("--variant-colour", colour);
    const pill = byId("compare-this");
    pill.textContent = this.label(variant);
    pill.style.setProperty("--pill-colour", colour);
    const select = byId<HTMLSelectElement>("compare");
    select.style.setProperty("--pill-colour", compared ? this.colour(compared.variant, variants) : "transparent");
    this.stopCompare?.();
    this.stopCompare = null;
    if (compared) {
      // The source follows the selection made in the pane beside.
      this.stopCompare = compared.session.subscribe((change) => {
        // Its pages laid out: its head names the page in view, a frame later.
        if (change.kind === "layout") requestAnimationFrame(() => this.showHeads());
        // Only a selection the person makes there: not one a relayout or an undo moves.
        if (change.kind !== "selection" || !this.compareEditor.matches(":focus-within, :focus")
          || performance.now() - this.touchedBeside > 2000) return;
        // The selection, or the caret alone, as its anchor and focus.
        const { anchor, focus } = compared.session;
        const session = panels?.session;
        if (!anchor || !focus || anchor.path !== focus.path || !session) return;
        if (selectionKey(session) === selectionKey(compared.session)) return;
        void session.select(focus.path, anchor.offset, focus.offset).catch(() => {});
      });
    }
    this.showHeads();
  }

  /** A variant's colour: its role's, else by its place among the project's variants. */
  private colour(variant: string | null, variants: readonly (string | null)[]): string {
    const role = this.host.role;
    return role ? roleColour(variant, variants, (v) => role(v)) : variantColour(variant, variants);
  }

  /** A variant's name as the window shows it: its role's word, else its name capitalised. */
  private label(variant: string | null): string {
    return this.host.role?.(variant)?.label ?? variantLabel(variant);
  }

  /** The panes' heads: each variant and the page in view. */
  showHeads(): void {
    const panels = this.host.panels();
    const compared = this.host.compared();
    const variants = panels?.builds.variants ?? [];
    const scroller = (editor: HTMLElement) => (this.together ? this.pages : editor);
    const head = (h: HTMLElement, variant: string | null, editor: HTMLElement, beside: boolean) => {
      const page = pageInView(editor, scroller(editor));
      h.style.setProperty("--pill-colour", this.colour(variant, variants));
      h.textContent = [this.label(variant), page >= 0 ? `page ${page + 1}` : null, beside ? "editable" : null]
        .filter(Boolean).join(" · ");
    };
    if (panels) head(this.heads[0], panels.build.variant, this.editor, false);
    if (compared) head(this.heads[1], compared.variant, this.compareEditor, true);
  }

  /** Moves the Word outline into the centre, or back into the dock. */
  outlineInCentre(on: boolean): void {
    const outline = byId("outline");
    if (on && outline.parentNode !== this.outlineHost) {
      this.outlineHome = { parent: outline.parentNode!, next: outline.nextSibling };
      this.outlineHost.append(outline);
    } else if (!on && this.outlineHome && outline.parentNode === this.outlineHost) {
      const { parent, next } = this.outlineHome;
      if (next && next.parentNode === parent) parent.insertBefore(outline, next);
      else parent.appendChild(outline);
      this.outlineHome = null;
    }
    document.body.classList.toggle("view-outline", on);
  }

  /** The slide sorter and the step cards, as the deck and the caret stand. */
  showSlides(): void {
    // Once a slide or a step pressed has had its click (#1880).
    this.press.run(() => this.drawSlides());
  }

  private drawSlides(): void {
    const panels = this.host.panels();
    const manifest = panels?.steps.manifest ?? null;
    const slides = manifest?.slides ?? [];
    this.deck = manifest;
    if (!panels || !manifest || slides.length === 0) {
      this.sorter.replaceChildren();
      this.stepCards.replaceChildren();
      this.forget();
      return;
    }
    const lists = panels.session.view().lists;
    const at = this.placeInView();
    // The slides: drawn again only when the deck's slides change.
    const key = JSON.stringify(slides.map((s) => [s.index, s.title, s.steps, s.first_page]));
    if (key !== this.drawn) {
      this.drawn = key;
      this.thumbs = [];
      this.thumbLists = [];
      this.sorter.replaceChildren(...slides.map((s) => {
        const item = document.createElement("div");
        item.className = "sorter-slide";
        item.setAttribute("role", "option");
        item.dataset.slide = String(s.index);
        item.tabIndex = -1;
        const number = document.createElement("span");
        number.className = "sorter-number";
        number.textContent = String(s.index + 1);
        const card = document.createElement("div");
        card.className = "sorter-card";
        const thumb = document.createElement("folio-page") as FolioPageElement;
        thumb.className = "sorter-thumb";
        const session = panels.session;
        thumb.useSource?.(async (font, size, glyphs) => (await session.core.glyphs(font, size, glyphs, session.token)) ?? null);
        this.thumbs[s.index] = thumb;
        const title = document.createElement("span");
        title.className = "sorter-title";
        title.textContent = s.title ?? `Slide ${s.index + 1}`;
        const steps = document.createElement("span");
        steps.className = "sorter-steps";
        steps.textContent = `${s.steps} step${s.steps === 1 ? "" : "s"}`;
        card.append(thumb, title, steps);
        item.append(number, card);
        item.setAttribute("aria-label", `${s.index + 1}: ${s.title ?? `Slide ${s.index + 1}`}, ${s.steps} step${s.steps === 1 ? "" : "s"}`);
        item.addEventListener("click", () => {
          const now = this.deck && slideNow(this.deck, s.index, this.host.panels()?.steps.manifest ?? null);
          if (now !== null) this.chooseSlide(now);
        });
        return item;
      }));
    }
    // The thumbnails, from the pages laid out.
    const pages = thumbnailPages(manifest, lists.length);
    for (const s of slides) {
      const page = pages.get(s.index);
      const list = page === undefined ? undefined : lists[page];
      if (list && this.thumbLists[s.index] !== list) {
        this.thumbLists[s.index] = list;
        this.thumbs[s.index]?.show(list);
      }
    }
    // The slide in view, chosen in the sorter.
    let focusable = false;
    for (const item of this.sorter.querySelectorAll<HTMLElement>(".sorter-slide")) {
      const on = at !== null && Number(item.dataset.slide) === at.slide;
      item.setAttribute("aria-selected", String(on));
      item.tabIndex = on ? 0 : -1;
      focusable ||= on;
    }
    if (!focusable) (this.sorter.querySelector<HTMLElement>(".sorter-slide"))?.setAttribute("tabindex", "0");
    // The step cards of the slide in view.
    const slide = at ? slides.find((s) => s.index === at.slide) : slides[0];
    if (!slide) {
      this.stepCards.replaceChildren();
      this.cardsFor = "";
      return;
    }
    // The steps the layout shows: each one, or only the last where it shows each slide once.
    const shown = shownPages(manifest, lists.length) ?? manifest.pages;
    const steps = shown.filter((p) => p.slide === slide.index && p.kind === "step" && (p.part ?? 0) === 0);
    // The cards are made again only for another slide, so a focused card
    // keeps its focus while the pages scroll.
    const cards = `${slide.index}:${steps.map((p) => p.index).join(",")}`;
    if (cards !== this.cardsFor) {
      this.cardsFor = cards;
      const head = document.createElement("span");
      head.className = "step-cards-head";
      head.textContent = `Slide ${slide.index + 1}${slide.title ? ` · ${slide.title}` : ""}`;
      this.stepCards.replaceChildren(head, ...steps.map((p) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "step-card";
        b.dataset.step = String(p.step);
        b.addEventListener("click", () => {
          const now = this.deck && pageNow(this.deck, p.index, this.host.panels()?.steps.manifest ?? null);
          if (now) this.choosePage(now.index);
        });
        return b;
      }));
    }
    for (const b of this.stepCards.querySelectorAll<HTMLButtonElement>(".step-card")) {
      const step = Number(b.dataset.step);
      const showing = at !== null && at.slide === slide.index && at.step === step;
      if (showing) b.setAttribute("aria-current", "step");
      else b.removeAttribute("aria-current");
      const text = showing ? `Step ${step} · showing` : `Step ${step}`;
      if (b.textContent !== text) b.textContent = text;
    }
  }

  /**
   * The deck's page in view: the page the caret is on where it is in view,
   * else the page most in view; null outside a deck.
   */
  placeInView(): DeckPage | null {
    const panels = this.host.panels();
    const manifest = panels?.steps.manifest ?? null;
    if (!panels || !manifest) return null;
    const shown = shownPages(manifest, panels.session.view().lists.length);
    if (!shown) return null;
    const chosen = this.chosen === null || this.chosenIn !== manifest ? undefined
      : manifest.pages.find((p) => p.index === this.chosen);
    if (chosen && shown.includes(chosen)) return chosen;
    const scroller = this.together ? this.pages : this.editor;
    const caret = panels.session.view().caret?.page ?? null;
    // The caret's page where at least half of the view or of the page shows it.
    const seen = pagesSeen(this.editor, scroller);
    const height = Math.min(scroller.clientHeight,
      this.editor.shadowRoot?.querySelectorAll("folio-page")[caret ?? -1]?.getBoundingClientRect().height ?? Infinity);
    const page = caret !== null && (seen[caret] ?? 0) * 2 >= height && height > 0 ? caret
      : pageInView(this.editor, scroller);
    return shown[page] ?? null;
  }

  /** Shows a slide: its first step, or its one page where the layout shows each slide at its last. */
  chooseSlide(slide: number): void {
    const panels = this.host.panels();
    const manifest = panels?.steps.manifest;
    if (!panels || !manifest) return;
    // Its first page that the layout shows: its last step where the layout shows each slide once.
    const shown = shownPages(manifest, panels.session.view().lists.length) ?? manifest.pages;
    const first = shown.find((p) => p.slide === slide && p.kind === "step" && (p.part ?? 0) === 0);
    if (first) this.choosePage(first.index);
  }

  /** Scrolls to a manifest page, which stays the slide in view until the person moves on. */
  private choosePage(index: number): void {
    const panels = this.host.panels();
    if (!panels) return;
    this.chosen = index;
    this.chosenIn = panels.steps.manifest;
    panels.steps.choose(index);
    this.showSlides();
  }

  /**
   * Called on a selection change, with the session: where the caret moved,
   * the slide in view follows it again; a change that leaves it, as a
   * relayout does, keeps the slide chosen.
   */
  caretMoved(session: EditorSession): void {
    const key = selectionKey(session);
    if (key === this.caretAt) return;
    this.caretAt = key;
    this.chosen = null;
    this.chosenIn = null;
  }

  private sorterKey(e: KeyboardEvent): void {
    const items = [...this.sorter.querySelectorAll<HTMLElement>(".sorter-slide")];
    const at = items.indexOf(document.activeElement as HTMLElement);
    const to = e.key === "ArrowDown" ? at + 1 : e.key === "ArrowUp" ? at - 1 : e.key === "Home" ? 0
      : e.key === "End" ? items.length - 1 : null;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (at >= 0) this.chooseSlide(Number(items[at]!.dataset.slide));
      return;
    }
    if (to === null || items.length === 0) return;
    e.preventDefault();
    const next = items[Math.max(0, Math.min(items.length - 1, to))]!;
    for (const item of items) item.tabIndex = item === next ? 0 : -1;
    next.focus();
    this.chooseSlide(Number(next.dataset.slide));
  }

  /** What the views show, for tests. */
  state(): { chip: string | null; together: boolean; heads: string[]; outlineInCentre: boolean;
    sorter: { slides: number; selected: number | null; thumbs: number }; stepCards: string[] } {
    const comparing = document.body.classList.contains("comparing");
    const selected = this.sorter.querySelector<HTMLElement>(".sorter-slide[aria-selected=true]");
    return {
      chip: comparing ? `${byId("compare-this").textContent} with ${byId<HTMLSelectElement>("compare").value}` : null,
      together: this.together,
      heads: comparing ? this.heads.map((h) => h.textContent ?? "") : [this.heads[0].textContent ?? ""],
      outlineInCentre: document.body.classList.contains("view-outline"),
      sorter: { slides: this.sorter.querySelectorAll(".sorter-slide").length,
        selected: selected ? Number(selected.dataset.slide) : null,
        thumbs: this.thumbs.filter((t) => t?.isConnected && t.clientHeight > 0).length },
      stepCards: [...this.stepCards.querySelectorAll(".step-card")].map((b) => b.textContent ?? ""),
    };
  }

  /** Lets go of the pane beside, as when the project closes. */
  dispose(): void {
    this.stopCompare?.();
    this.stopCompare = null;
    // What was drawn for the old session's deck is made again for the next.
    this.forget();
  }

  private forget(): void {
    this.press.cancel();
    this.sorter.replaceChildren();
    this.stepCards.replaceChildren();
    this.drawn = "";
    this.cardsFor = "";
    this.caretAt = "";
    this.thumbs = [];
    this.thumbLists = [];
    this.chosen = null;
    this.chosenIn = null;
  }
}

/** A session's selection as a key: the caret alone where anchor and focus agree. */
function selectionKey(session: EditorSession): string {
  const { anchor, focus } = session;
  return `${anchor?.path ?? ""}:${anchor?.offset ?? ""}:${focus?.path ?? ""}:${focus?.offset ?? ""}`;
}

function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const e = document.getElementById(id);
  if (!e) throw new Error(`#${id} is missing`);
  return e as T;
}
