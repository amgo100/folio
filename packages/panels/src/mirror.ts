// The accessible mirror of the page view (SPEC §12.4, "Accessibility and
// platforms", #158): the page a host shows, as the nodes of the document's
// semantic tree that hold it, in reading order, for screen readers, which
// cannot read a page drawn on a canvas. A headless model, read again as
// the sources change (once typing pauses), as the pages are laid out again
// and as the host shows another page; `<folio-page-mirror>`
// (`./mirror-element`) draws it as a document of headings, paragraphs,
// lists, tables, figures and formulas.

import type { Build } from "./core.ts";
import { Model, type Panels } from "./models.ts";
import { Latest, message } from "./style.ts";

/** A node of a page's mirror. */
export interface MirrorNode {
  /**
   * What it is: `title`, `section`, `heading`, `paragraph`, `list`,
   * `item`, `label`, `caption`, `note`, `code`, `formula`, `figure`,
   * `group`, `table`, `row`, `header-cell` or `cell`.
   */
  role: string;
  /** A heading's level, 1 to 6. */
  level: number | null;
  /** A list's kind: `bulleted`, `numbered` or `terms`. */
  kind: string | null;
  /** Its own text on the page; a list item's marker; a figure's or formula's description. */
  text: string;
  /** The nodes it holds that the page shows, in reading order. */
  children: MirrorNode[];
  /**
   * Where its element is written, in bytes of the file (API 0.2.22 or
   * later; absent before, null for text no element holds).
   */
  place?: { path: string; start: number; end: number } | null;
}

/** What a screen reader hears of a node when the caret enters it. */
export function announcement(node: MirrorNode): string {
  const what: Record<string, string> = {
    title: "Title",
    heading: `Heading level ${node.level ?? 1}`,
    item: "List item",
    caption: "Caption",
    note: "Note",
    code: "Code",
    formula: "Formula",
    figure: "Figure",
    "header-cell": "Column header",
    cell: "Cell",
  };
  // A list item's text is its marker: what it says is its first paragraph's.
  let text = node.text;
  if (node.role === "item") {
    const first = (n: MirrorNode): string => n.children.map((c) => c.text || first(c)).find((t) => t) ?? "";
    text = first(node) || node.text;
  }
  const kind = what[node.role];
  return kind ? `${kind}: ${text}` : text;
}

/**
 * The node of `nodes` that holds the caret at `offset` of `path` most
 * tightly, or null: the deepest whose element's bytes take it in.
 */
export function nodeAt(nodes: MirrorNode[], path: string, offset: number): MirrorNode | null {
  let best: MirrorNode | null = null;
  const size = (n: MirrorNode) => n.place!.end - n.place!.start;
  const walk = (list: MirrorNode[]) => {
    for (const node of list) {
      const at = node.place;
      if (at && at.path === path && at.start <= offset && offset <= at.end && (node.text || node.children.length)
        && (!best || size(node) <= size(best))) best = node;
      walk(node.children);
    }
  };
  walk(nodes);
  return best;
}

type Maybe<T> = T | Promise<T>;

/** What the mirror asks of a core. */
export interface MirrorCore {
  /** The mirror of page `page` (from 0) of a build; null where there is no such page. */
  pageMirror(build: Build, page: number): Maybe<MirrorNode[] | null>;
}

/** The mirror's core on a `folio-node` `Project` (API 0.2.20 or later). */
export function addonMirrorCore(project: {
  pageMirror(target: string, variant: string | null, version: string | null, page: number): unknown;
}): MirrorCore {
  return {
    pageMirror: (b, page) => project.pageMirror(b.target, b.variant, b.version, page) as MirrorNode[] | null,
  };
}

/**
 * The mirror of the page a host shows of the panels' build: `page` is
 * set by the host as its view moves. `nodes` is null where the page has
 * none (a build that lays out no pages) and `error` says why the last
 * reading failed.
 */
export class PageMirror extends Model {
  nodes: MirrorNode[] | null = null;
  error: string | null = null;
  private shownPage = 0;
  private readonly latest = new Latest();
  readonly panels: Panels;
  readonly core: MirrorCore;
  private readonly stops: (() => void)[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly delay: number;

  constructor(panels: Panels, core: MirrorCore, options: { delay?: number } = {}) {
    super();
    this.panels = panels;
    this.core = core;
    this.delay = options.delay ?? 300;
    // The pages laid out again: after an edit here, in another view, or
    // of the build the switcher chose.
    this.stops.push(panels.session.subscribe((change) => {
      if (change.kind === "layout") this.later();
    }));
    this.stops.push(panels.builds.subscribe(() => this.later(0)));
    // The caret moved: say the node it entered (#164).
    this.stops.push(panels.session.subscribe((change) => {
      // Places are bytes of the text the mirror was read from: after an
      // edit they wait for the next reading.
      if (change.kind === "text") this.stale = true;
      if (change.kind === "selection") this.follow();
    }));
  }

  private readonly hearers = new Set<(text: string) => void>();
  private said: string | null = null;
  private stale = false;

  /**
   * Calls `hear` with what a screen reader should say as the caret enters
   * another node of the page mirrored: its role and text. Gives a function
   * that stops it.
   */
  announcements(hear: (text: string) => void): () => void {
    this.hearers.add(hear);
    return () => this.hearers.delete(hear);
  }

  /** Says the node the caret is in, where it is another than the last said. */
  private follow(): void {
    const focus = this.panels.session.focus;
    if (!focus || !this.nodes || this.stale) return;
    const node = nodeAt(this.nodes, focus.path, focus.offset);
    // A caret in no node, as past text typed since the mirror was read,
    // keeps the node said, so that it is not said again.
    if (!node?.place) return;
    const key = `${node.role}:${node.place.path}:${node.place.start}`;
    if (key === this.said) return;
    this.said = key;
    const text = announcement(node);
    for (const hear of this.hearers) hear(text);
  }

  /** The page mirrored, from 0. */
  get page(): number {
    return this.shownPage;
  }

  set page(page: number) {
    if (page === this.shownPage) return;
    this.shownPage = page;
    this.later(0);
  }

  /** Stops following the pages. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  /** Reads the mirror of the page again. */
  async refresh(): Promise<void> {
    const build = { ...this.panels.build };
    const page = this.shownPage;
    // Read once the edits so far are drained: the places it gives are theirs.
    let edited = false;
    const stop = this.panels.session.subscribe((change) => { if (change.kind === "text") edited = true; });
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      edited = false;
      try {
        return { nodes: await this.core.pageMirror(build, page), error: null };
      } catch (error) {
        return { nodes: null, error: message(error) };
      }
    });
    stop();
    if (answer === "stale") return;
    // An edit made while it was read leaves its places behind.
    this.stale = edited;
    this.nodes = answer.value.nodes;
    this.error = answer.value.error;
    this.changed();
    this.follow();
  }

  /** The text of the mirror, a line per node with text, for a host to search or test. */
  text(): string {
    const out: string[] = [];
    const walk = (nodes: MirrorNode[]) => {
      for (const node of nodes) {
        if (node.text) out.push(node.text);
        walk(node.children);
      }
    };
    walk(this.nodes ?? []);
    return out.join("\n");
  }

  private later(delay = this.delay): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.refresh().catch((e) => {
        this.error = message(e);
        this.changed();
      });
    }, delay);
  }
}
