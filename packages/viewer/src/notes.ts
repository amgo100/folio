// Speaker notes with their format (SPEC §11.4): draws the blocks of a note,
// as the presenter views of `folio present` and Studio show them.

/** A run of text of one format, or a formula. What is not there is false. */
export interface NoteRun {
  /** Its text, line breaks as line feeds; a formula's as it is read out. */
  text: string;
  strong?: boolean;
  emph?: boolean;
  code?: boolean;
  /** The address of the link it is in. */
  link?: string;
  /**
   * The formula it is: a MathML `math` element, or `null` for one too large;
   * whether it stands on lines of its own; and in a deck's manifest its
   * source as written.
   */
  math?: { mathml: string | null; display: boolean; source?: string };
}

/** A block of a speaker note. */
export type NoteBlock =
  | { type: "paragraph"; runs: NoteRun[] }
  | { type: "heading"; level: number; runs: NoteRun[] }
  | { type: "list"; items: NoteItem[] };

/** An item of a list; its `number` is `null` in a list without numbers. */
export interface NoteItem {
  number: number | null;
  blocks: NoteBlock[];
}

/** A formula's element, or `null` where its MathML cannot be read. */
function formula(mathml: string, doc: Document): Element | null {
  const read = new DOMParser().parseFromString(mathml, "application/xml").documentElement;
  if (read.localName !== "math" || read.namespaceURI !== "http://www.w3.org/1998/Math/MathML") return null;
  return doc.importNode(read, true);
}

function drawRun(run: NoteRun, doc: Document): Node {
  const math = run.math?.mathml ? formula(run.math.mathml, doc) : null;
  if (math && run.math?.display) math.setAttribute("display", "block");
  let node: Node = math ?? doc.createTextNode(run.text);
  const inside = (name: string) => {
    const around = doc.createElement(name);
    around.append(node);
    node = around;
    return around;
  };
  if (run.code) inside("code");
  if (run.emph) inside("em");
  if (run.strong) inside("strong");
  // Not a link to follow, which would leave the presentation.
  if (run.link) inside("u").title = run.link;
  return node;
}

/**
 * The elements that show a note's blocks: `p`, `h3` and the headings below it,
 * `ul` and `ol`, with `strong`, `em`, `code`, `u` and `math` in them. Line
 * breaks are line feeds, which `white-space: pre-wrap` shows.
 */
export function drawNotes(blocks: readonly NoteBlock[], doc: Document = document): HTMLElement[] {
  return blocks.map((block) => {
    if (block.type === "list") {
      const list = doc.createElement(block.items.some((item) => item.number !== null) ? "ol" : "ul");
      for (const item of block.items) {
        const li = doc.createElement("li");
        if (item.number !== null) li.value = item.number;
        li.append(...drawNotes(item.blocks, doc));
        list.append(li);
      }
      return list;
    }
    const level = block.type === "heading" ? Math.min(Math.max(block.level, 1) + 2, 6) : 0;
    const element = doc.createElement(level ? `h${level}` : "p");
    element.append(...block.runs.map((run) => drawRun(run, doc)));
    return element;
  });
}
