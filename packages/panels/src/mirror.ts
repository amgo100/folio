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
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      try {
        return { nodes: await this.core.pageMirror(build, page), error: null };
      } catch (error) {
        return { nodes: null, error: message(error) };
      }
    });
    if (answer === "stale") return;
    this.nodes = answer.value.nodes;
    this.error = answer.value.error;
    this.changed();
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
