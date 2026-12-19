// Target views (SPEC §12.4, "Variants and targets", #153): what a variant
// becomes in a target other than its pages. The DOCX outline lists each
// paragraph of the Word document the variant's DOCX build writes, with the
// Word style it receives, read from the document the writer writes, so it
// follows the export's style mapping; a paragraph's place in the sources
// is revealed through the panels. A headless model, as the panels of
// `models.ts` are; `<folio-docx-outline>` draws it.

import type { ByteRange } from "./core.ts";
import { Model, type Panels } from "./models.ts";
import { Latest, message } from "./style.ts";

/** A paragraph of the Word document. */
export interface OutlineParagraph {
  /** The id of its Word style, in `DocxOutline.styles`. */
  style: string;
  /** Its text, without what Word numbers or draws itself. */
  text: string;
  /** 0 in the body, one more in each table cell or text box around it. */
  depth: number;
  /** Where its text is written. */
  source: ({ path: string } & ByteRange) | null;
}

/** A Word paragraph style the outline names. */
export interface OutlineStyle {
  id: string;
  /** As Word shows it: `Heading 1`, `Question 2`. */
  name: string;
  basedOn: string | null;
  /** Whether the document's Word template defines it. */
  reused: boolean;
}

/** The DOCX outline of a variant. */
export interface DocxOutline {
  paragraphs: OutlineParagraph[];
  styles: OutlineStyle[];
}

type Maybe<T> = T | Promise<T>;

/** What the target views ask of a core. */
export interface TargetCore {
  /** The DOCX outline of a variant and version; null where the build makes no document. */
  docxOutline(variant: string | null, version: string | null): Maybe<DocxOutline | null>;
}

/** The target views' core on a `folio-node` `Project` (API 0.2.15 or later). */
export function addonTargetCore(project: {
  docxOutline(variant: string | null, version: string | null): unknown;
}): TargetCore {
  return { docxOutline: (variant, version) => project.docxOutline(variant, version) as DocxOutline | null };
}

/**
 * The DOCX outline of the panels' variant, read again as the sources
 * change (once typing pauses) and as the build switcher picks another
 * variant. `paragraphs` is empty and `error` says why where the variant
 * makes no Word document.
 */
export class DocxOutlineView extends Model {
  outline: DocxOutline | null = null;
  /** Why there is no outline, or why the last reading failed. */
  error: string | null = null;
  /** The variant the outline is of. */
  variant: string | null = null;
  /** The version the outline is of. */
  version: string | null = null;
  private readonly latest = new Latest();
  readonly panels: Panels;
  readonly core: TargetCore;
  private readonly stops: (() => void)[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly delay: number;
  // Whether a host shows it: hidden, it reads nothing and is read again
  // when shown, if the sources or the variant changed meanwhile.
  private visible = true;
  private stale = false;

  /**
   * `shown: false` makes a view a host shows later: it reads the outline
   * when first shown.
   */
  constructor(panels: Panels, core: TargetCore, options: { delay?: number; shown?: boolean } = {}) {
    super();
    this.panels = panels;
    this.core = core;
    this.delay = options.delay ?? 300;
    if (options.shown === false) {
      this.visible = false;
      this.stale = true;
    }
    // Text edits, and pages laid out again for a file the session has not
    // opened (a stylesheet another window changed).
    this.stops.push(panels.session.subscribe((change) => {
      if (change.kind === "text" || change.kind === "layout") this.later();
    }));
    // The build switcher changes the panels' build in place.
    this.stops.push(panels.builds.subscribe(() => {
      const { variant, version } = this.panels.build;
      if (variant !== this.variant || version !== this.version) this.later(0);
    }));
  }

  /** Stops following the text and the build. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  /** Whether a host shows the outline; a hidden one is not read until shown again. */
  get shown(): boolean {
    return this.visible;
  }

  set shown(shown: boolean) {
    if (shown === this.visible) return;
    this.visible = shown;
    if (shown && this.stale) this.later(0);
  }

  /** Reads the outline again. */
  async refresh(): Promise<void> {
    const { variant, version } = this.panels.build;
    const answer = await this.latest.run(async () => {
      if (!this.panels.builds.targets(variant).includes("docx")) {
        return { outline: null, error: "This variant makes no Word document: the project declares no DOCX build of it." };
      }
      await this.panels.session.drained();
      try {
        return { outline: await this.core.docxOutline(variant, version), error: null };
      } catch (error) {
        return { outline: null, error: message(error) };
      }
    });
    if (answer === "stale") return;
    this.variant = variant;
    this.version = version;
    this.outline = answer.value.outline;
    this.error = answer.value.error
      ?? (answer.value.outline === null ? "This variant makes no Word document: see the diagnostics." : null);
    this.changed();
  }

  /** The name Word shows for a style id. */
  styleName(id: string): string {
    return this.outline?.styles.find((s) => s.id === id)?.name ?? id;
  }

  /** How many paragraphs each style styles, in the order first named. */
  counts(): { style: OutlineStyle; paragraphs: number }[] {
    const outline = this.outline;
    if (!outline) return [];
    return outline.styles.map((style) => ({
      style,
      paragraphs: outline.paragraphs.filter((p) => p.style === style.id).length,
    }));
  }

  /** Shows where a paragraph is written; false where it comes from no source. */
  reveal(paragraph: OutlineParagraph): boolean {
    const source = paragraph.source;
    if (!source) return false;
    this.panels.emit({ kind: "reveal", path: source.path, range: { start: source.start, end: source.end } });
    return true;
  }

  private later(delay = this.delay): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    if (!this.visible) {
      this.stale = true;
      return;
    }
    this.stale = false;
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.refresh().catch((e) => {
        this.error = message(e);
        this.changed();
      });
    }, delay);
  }
}
