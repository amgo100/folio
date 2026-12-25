// A stand-in core for the editor's tests, with the shape of `EditorCore`:
// buffers with undo groups as `folio-node`'s `Editor` keeps them, and a
// layout of its own, one page on which each non-empty line of the source is
// a line of text 6 pt a grapheme wide and 14 pt high, every grapheme a
// caret stop. Its display lists are blank pages of the right size. Like the
// core, `insertText` escapes what markup would read (here `*`), so that the
// text the core writes may differ from the text typed.

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;
const graphemes = new Intl.Segmenter("en", { granularity: "grapheme" });

/** The UTF-16 index of a byte offset of `text`, checked to be a character boundary. */
function at(text, offset) {
  let n = 0;
  let i = 0;
  for (const ch of text) {
    if (n === offset) return i;
    n += bytes(ch);
    i += ch.length;
  }
  if (n === offset) return text.length;
  throw new Error(`${offset} is not a character boundary of the text`);
}

/** The smallest replacement that turns `a` into `b`, in bytes of `a`. */
function diff(a, b) {
  let p = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  let s = 0;
  while (s < a.length - p && s < b.length - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;
  // Keep surrogate pairs whole.
  if (p > 0 && /[\ud800-\udbff]/u.test(a[p - 1] ?? "")) p--;
  if (s > 0 && /[\udc00-\udfff]/u.test(a[a.length - s] ?? "")) s--;
  return { start: bytes(a.slice(0, p)), end: bytes(a.slice(0, a.length - s)), text: b.slice(p, b.length - s) };
}

/** A blank display list `width` × `height` points, in the wire format of `folio_render::wire`. */
export function blankList(width, height) {
  const out = [0x46, 0x44, 0x4c, 3, 0];
  for (const v of [width, height]) {
    const x = new Uint8Array(4);
    new DataView(x.buffer).setFloat32(0, v, true);
    out.push(...x);
  }
  out.push(0, 0, 0); // The list's span; no items.
  return Uint8Array.from(out);
}

export const PAGE = { width: 300, height: 400, left: 10, top: 10, advance: 6, line: 14 };

/** The caret map of the toy layout of `files` (path → text), as the core's `to_json` gives it. */
export function caretData(files) {
  const paths = [...files.keys()];
  const lines = [];
  const stops = [];
  const segments = [];
  paths.forEach((path, file) => {
    const text = files.get(path);
    let offset = 0;
    for (const source of text.split("\n")) {
      if (source.trim() !== "") {
        const line = lines.length;
        const top = PAGE.top + line * PAGE.line;
        const parts = [...graphemes.segment(source)].map((g) => g.segment);
        lines.push({ page: 0, top, bottom: top + PAGE.line, left: PAGE.left,
          right: PAGE.left + parts.length * PAGE.advance, size: 11 });
        let o = offset;
        parts.forEach((g, k) => {
          const x = PAGE.left + k * PAGE.advance;
          stops.push({ page: 0, line, x, file, offset: o, rtl: false });
          segments.push({ line, file, start: o, end: o + bytes(g), left: x, right: x + PAGE.advance });
          o += bytes(g);
        });
        stops.push({ page: 0, line, x: PAGE.left + parts.length * PAGE.advance, file, offset: o, rtl: false });
      }
      offset += bytes(source) + 1;
    }
  });
  return { paths, lines, stops, segments };
}

/** A toy core on `files` (path → text). */
export function toyCore(files) {
  files = new Map(Object.entries(files));
  const history = new Map(); // path → { undo: [], redo: [] }
  const calls = [];
  const state = (path) => {
    const h = history.get(path);
    return {
      revision: h.revision,
      modified: h.undo.length > 0,
      undoLabel: h.undo.at(-1)?.label ?? null,
      redoLabel: h.redo.at(-1)?.label ?? null,
    };
  };
  const buffer = (path) => {
    if (!history.has(path)) throw new Error(`\`${path}\` is not open for editing`);
    return history.get(path);
  };
  // An operation as the replacement it makes, on `text`.
  const replacement = (text, op) => {
    const check = (o) => {
      at(text, o);
      return o;
    };
    switch (op.op) {
      case "editSource":
      case "replaceText":
        return { start: check(op.range.start), end: check(op.range.end), text: op.text };
      // Text on one line, whatever markup it holds.
      case "replaceSelection": {
        const { start, end } = op.range;
        if (text.slice(at(text, start), at(text, end)).includes("\n")) throw new Error(`the range ${start}..${end} reaches across blocks`);
        if (core.refuse && op.text !== "") throw new Error(`byte ${start} is not in the text of markup`);
        return { start, end, text: op.text.replaceAll("*", "\\*") };
      }
      case "insertText":
        if (core.refuse) throw new Error(`byte ${op.at} is not in the text of markup`);
        if (/[\r\n]/u.test(op.text)) throw new Error("insertText takes no line breaks");
        return { start: check(op.at), end: op.at, text: op.text.replaceAll("*", "\\*") };
      case "splitBlock":
        return { start: check(op.at), end: op.at, text: "\n\n" };
      // The shortcuts' operations, roughly: delimiters around the range
      // (or off it, where they stand just outside it), a heading marker at
      // the line's start, and two spaces of indentation.
      case "toggleEmphasis": {
        const d = op.style === "strong" ? "*" : "_";
        const { start, end } = op.range;
        if (start === end) throw new Error("nothing to style");
        const s = at(text, check(start));
        const e = at(text, check(end));
        if (text[s - 1] === d && text[e] === d) {
          return [{ start: start - 1, end: start, text: "" }, { start: end, end: end + 1, text: "" }];
        }
        return [{ start, end: start, text: d }, { start: end, end, text: d }];
      }
      case "setBlockKind": {
        const line = bytes(text.slice(0, text.lastIndexOf("\n", at(text, check(op.at)) - 1) + 1));
        const marker = op.kind === "heading" ? "=".repeat(op.level ?? 1) + " " : op.kind === "list" ? "- " : op.kind === "enum" ? "+ " : "";
        return { start: line, end: line, text: marker };
      }
      case "indentItem": {
        const line = bytes(text.slice(0, text.lastIndexOf("\n", at(text, check(op.at)) - 1) + 1));
        if (line === 0) throw new Error("no item before it");
        return op.outdent ? { start: line, end: line + 2, text: "" } : { start: line, end: line, text: "  " };
      }
      default:
        throw new Error(`the toy core does not make \`${op.op}\``);
    }
  };
  const apply = (text, r) => text.slice(0, at(text, r.start)) + r.text + text.slice(at(text, r.end));
  const core = {
    /** Refuses `insertText`, as the core does outside markup. */
    refuse: false,
    calls,
    files,
    open(path) {
      calls.push(["open", path]);
      if (!files.has(path)) throw new Error(`no source \`${path}\``);
      if (!history.has(path)) history.set(path, { undo: [], redo: [], revision: 0 });
      return { text: files.get(path), state: state(path) };
    },
    transact(path, label, ops, group) {
      calls.push(["transact", path, label, ops, group]);
      const h = buffer(path);
      const before = files.get(path);
      let text = before;
      const changes = [];
      for (const op of ops) {
        const made = replacement(text, op);
        const rs = Array.isArray(made) ? made : [made];
        const next = [...rs].reverse().reduce(apply, text);
        if (next !== text) changes.push(rs);
        text = next;
      }
      files.set(path, text);
      if (changes.length > 0) {
        const last = h.undo.at(-1);
        // As folio-edit's buffer: no merge into a step once saved after it.
        if (group !== null && last && last.group === group && h.redo.length === 0 && h.saved !== h.revision) {
          last.after = text;
        }
        else h.undo.push({ label, group, before, after: text });
        h.redo = [];
        h.revision++;
      }
      return { path, changes, state: state(path) };
    },
    undo(path) {
      calls.push(["undo", path]);
      const h = buffer(path);
      const step = h.undo.pop();
      if (!step) return { path, changes: [], state: state(path) };
      h.redo.push(step);
      h.revision++;
      files.set(path, step.before);
      return { path, changes: [[diff(step.after, step.before)]], state: state(path) };
    },
    redo(path) {
      calls.push(["redo", path]);
      const h = buffer(path);
      const step = h.redo.pop();
      if (!step) return { path, changes: [], state: state(path) };
      h.undo.push(step);
      h.revision++;
      files.set(path, step.after);
      return { path, changes: [[diff(step.before, step.after)]], state: state(path) };
    },
    /** Marks the buffer saved, as an autosave does. */
    save(path) {
      buffer(path).saved = buffer(path).revision;
    },
    /** Makes the next layouts fail while `fail` is true. */
    fail: false,
    layout() {
      calls.push(["layout"]);
      if (this.fail) throw new Error("the build failed");
      return { lists: [blankList(PAGE.width, PAGE.height)], caret: caretData(files) };
    },
    glyphs() {
      return null;
    },
  };
  return core;
}

/**
 * A toy core that sets `perPage` lines on a page. With `parts`, it answers
 * the caret maps of the pages asked for (`EditorCore.carets`), and its
 * layouts have none; without, each layout has the whole map.
 */
export function pagedCore(files, perPage, parts) {
  const core = toyCore(files);
  let whole = null;
  let token = 0;
  core.layout = () => {
    core.calls.push(["layout"]);
    if (core.fail) throw new Error("the build failed");
    whole = paged(caretData(core.files), perPage);
    const count = Math.max(1, ...whole.lines.map((l) => l.page + 1));
    const lists = Array.from({ length: count }, () => blankList(PAGE.width, PAGE.height));
    return { lists, token: ++token, ...(parts ? {} : { caret: whole }) };
  };
  if (!parts) return core;
  core.carets = (request, of) => {
    if (of !== undefined && of !== token) return null;
    const pages = wanted(whole, request);
    core.calls.push(["carets", pages]);
    return only(whole, pages);
  };
  return core;
}

/** The map `data` of one page set `perPage` lines to a page. */
function paged(data, perPage) {
  const page = (line) => Math.floor(line / perPage);
  const lines = data.lines.map((l, i) => {
    const top = PAGE.top + (i % perPage) * PAGE.line;
    return { ...l, page: page(i), top, bottom: top + PAGE.line };
  });
  return { ...data, lines, stops: data.stops.map((s) => ({ ...s, page: page(s.line) })) };
}

/** The pages `request` asks for, as `folio::caret::CaretPages` finds them. */
function wanted(whole, request) {
  const { stops, lines, segments, paths } = whole;
  const pages = new Set(request.pages ?? []);
  const add = (stop) => stop && pages.add(stop.page);
  const of = (path) => stops.filter((s) => paths[s.file] === path);
  if (request.at) {
    const { path, offset } = request.at;
    const own = of(path);
    add(own.find((s) => s.offset === offset)
      ?? own.filter((s) => s.offset > offset).sort((a, b) => a.offset - b.offset)[0]
      ?? own.filter((s) => s.offset < offset).sort((a, b) => b.offset - a.offset)[0]);
  }
  if (request.range) {
    const { path, start, end } = request.range;
    for (const s of of(path)) if (s.offset >= start && s.offset <= end) add(s);
    for (const g of segments) if (paths[g.file] === path && g.start < end && g.end > start) pages.add(lines[g.line].page);
  }
  if (request.around !== undefined) {
    pages.add(request.around);
    add(stops.findLast((s) => s.page < request.around));
    add(stops.find((s) => s.page > request.around));
  }
  if (request.file !== undefined) add(of(request.file)[0]);
  if (request.first) add(stops[0]);
  if (request.last) add(stops.at(-1));
  return [...pages].filter((p) => !(request.have ?? []).includes(p)).sort((a, b) => a - b);
}

/** The part of `whole` on `pages`, numbered as a map of its own. */
function only(whole, pages) {
  const at = new Map();
  const lines = whole.lines.filter((l, i) => pages.includes(l.page) && at.set(i, at.size));
  return {
    pages,
    paths: whole.paths,
    lines,
    stops: whole.stops.filter((s) => at.has(s.line)).map((s) => ({ ...s, line: at.get(s.line) })),
    segments: whole.segments.filter((g) => at.has(g.line)).map((g) => ({ ...g, line: at.get(g.line) })),
  };
}
