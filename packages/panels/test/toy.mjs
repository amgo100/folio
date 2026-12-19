// A stand-in core for the panels' tests: @folio/editor's toy editing core
// (`packages/editor/test/toy.mjs`) with the panels' calls answered from
// its text. Calls are `#name(field: value, ...)[body]`; a call's node id
// is its `#`'s byte offset plus one, as long as the text before it stays
// the same length. It makes the operations the panels use as plain text
// edits: `setField`, `removeField`, `setClass`, `insertElement` and
// `wrapIn`.

import { toyCore } from "../../editor/test/toy.mjs";

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;

/** The UTF-16 index of a byte offset. */
function at(text, offset) {
  let n = 0;
  let i = 0;
  for (const ch of text) {
    if (n >= offset) return i;
    n += bytes(ch);
    i += ch.length;
  }
  return text.length;
}

/** Every call of `text`: name, the bytes of the call, of its arguments, and the arguments. */
export function calls(text) {
  const out = [];
  const re = /#([A-Za-z][\w.]*)(\(([^()]*)\))?(\[)?/g;
  for (let m; (m = re.exec(text));) {
    const start = m.index;
    let end = start + m[0].length;
    if (m[4]) {
      let depth = 1;
      while (end < text.length && depth > 0) {
        if (text[end] === "[") depth++;
        else if (text[end] === "]") depth--;
        end++;
      }
    }
    const args = m[2] !== undefined ? { start: start + 1 + m[1].length, end: start + 1 + m[1].length + m[2].length } : null;
    const fields = (m[3] ?? "").split(",").map((s) => s.trim()).filter(Boolean).map((s) => {
      const i = s.indexOf(":");
      return [s.slice(0, i).trim(), s.slice(i + 1).trim()];
    });
    out.push({
      name: m[1],
      start: bytes(text.slice(0, start)),
      end: bytes(text.slice(0, end)),
      args: args && { start: bytes(text.slice(0, args.start)), end: bytes(text.slice(0, args.end)) },
      fields,
    });
  }
  return out;
}

const SCHEMAS = {
  question: { kind: "block", fields: [["marks", "int", null], ["placement", 'choice("top", "bottom")', '"top"']], body: "blocks" },
  part: { kind: "block", fields: [["marks", "int", "none"]], body: "blocks" },
  slide: { kind: "slide", fields: [], body: "blocks" },
  strong: { kind: "inline", fields: [], body: "inline" },
  link: { kind: "inline", fields: [["href", "str", null]], body: "inline" },
};

/** The panels' core and the editing core on `files` (path → text). */
export function toyPanels(files) {
  const editing = toyCore(files);
  const text = (path) => editing.files.get(path);
  const panelCalls = [];
  const transact = editing.transact.bind(editing);
  // The panels' operations as the edits they make.
  editing.transact = (path, label, ops, group) => {
    const out = [];
    for (const op of ops) {
      const t = text(path);
      const call = "node" in op ? calls(t).find((c) => c.start + 1 === op.node) : null;
      if ("node" in op && !call) throw new Error(`no node ${op.node}`);
      const setFields = (fields) => {
        const written = `(${fields.map(([n, v]) => `${n}: ${v}`).join(", ")})`;
        const from = call.args ? call.args.start : call.start + 1 + bytes(call.name);
        const to = call.args ? call.args.end : from;
        out.push({ op: "editSource", range: { start: from, end: to }, text: written });
      };
      if (op.op === "setField") {
        const fields = call.fields.filter(([n]) => n !== op.field);
        const i = call.fields.findIndex(([n]) => n === op.field);
        fields.splice(i < 0 ? fields.length : i, 0, [op.field, op.value]);
        setFields(fields);
      } else if (op.op === "removeField") {
        setFields(call.fields.filter(([n]) => n !== op.field));
      } else if (op.op === "setClass") {
        const fields = call.fields.filter(([n]) => n !== "class");
        if (op.classes.length) fields.push(["class", `"${op.classes.join(" ")}"`]);
        setFields(fields);
      } else if (op.op === "insertElement") {
        const fields = op.fields ?? [];
        let call = `#${op.callee}`;
        if (fields.length) call += `(${fields.map(([n, v]) => `${n}: ${v}`).join(", ")})`;
        if (op.body === null || op.body === undefined) call += fields.length ? "" : "()";
        else call += `[${op.body}]`;
        out.push({ op: "editSource", range: { start: op.at, end: op.at }, text: call });
      } else if (op.op === "wrapIn") {
        const inner = new TextDecoder().decode(encoder.encode(t).slice(op.range.start, op.range.end));
        out.push({ op: "editSource", range: op.range, text: `#${op.callee}[${inner}]` });
      } else {
        out.push(op);
      }
    }
    return transact(path, label, out, group);
  };
  const element = (c) => ({ name: c.name, node: c.start + 1, range: { start: c.start, end: c.end }, kind: SCHEMAS[c.name]?.kind ?? null });
  const around = (path, byte, end = byte) => calls(text(path)).filter((c) => c.start <= byte && end <= c.end)
    .sort((a, b) => (b.end - b.start) - (a.end - a.start));
  const panels = {
    calls: panelCalls,
    /** Each `inspect` waits this long, in ms, when set: for answers that arrive out of order. */
    delays: [],
    builds() {
      panelCalls.push(["builds"]);
      return [
        { variant: "paper", version: null, target: "pdf" },
        { variant: "paper", version: null, target: "docx" },
        { variant: "scheme", version: null, target: "pdf" },
      ];
    },
    complete(path, byte) {
      panelCalls.push(["complete", path, byte]);
      const t = text(path);
      const before = new TextDecoder().decode(encoder.encode(t).slice(0, byte));
      const m = /#(\w*)$/.exec(before);
      if (!m) return null;
      const items = Object.keys(SCHEMAS).filter((n) => n.startsWith(m[1]))
        .map((n) => ({ label: n, kind: "element", detail: "toy", insert: n }));
      return { range: { start: byte - bytes(m[1]), end: byte }, items };
    },
    hover(path, byte) {
      panelCalls.push(["hover", path, byte]);
      const c = around(path, byte).pop();
      if (!c || byte > c.start + 1 + bytes(c.name)) return null;
      return { range: { start: c.start + 1, end: c.start + 1 + bytes(c.name) }, text: `# \`${c.name}\`\n\nA toy element.` };
    },
    async inspect(build, path, byte, end) {
      panelCalls.push(["inspect", build.variant, path, byte, end]);
      const delay = panels.delays.shift();
      if (delay) await new Promise((r) => setTimeout(r, delay));
      const chain = around(path, byte, end ?? byte);
      const c = chain.pop();
      if (!c) return null;
      const schema = SCHEMAS[c.name] ?? { kind: null, fields: [], body: "none" };
      const fields = schema.fields.map(([name, type, def]) => {
        const w = c.fields.find(([n]) => n === name);
        return { name, type, default: def, required: def === null, positional: false, written: w ? { text: w[1], range: { start: 0, end: 0 }, positional: false } : null };
      });
      const cls = c.fields.find(([n]) => n === "class");
      if (cls) fields.push({ name: "class", type: "universal", default: null, required: false, positional: false, written: { text: cls[1], range: { start: 0, end: 0 }, positional: false } });
      return {
        element: element(c),
        label: null,
        call: true,
        fields,
        classes: cls ? cls[1].replaceAll('"', "").split(/\s+/).filter(Boolean) : [],
        body: schema.body,
        ancestors: chain.map(element),
      };
    },
    styles(build, path, byte, end) {
      panelCalls.push(["styles", build.variant, path, byte, end]);
      const c = around(path, byte, end ?? byte).pop();
      if (!c) return null;
      const decl = { path: "main.fsty", range: { start: 0, end: 18 }, text: "space-before: 6pt", selector: c.name, origin: "project", specificity: [0, 0, 1], override: false, fits: true };
      return {
        element: { name: c.name, label: null, path, range: { start: c.start, end: c.end } },
        properties: [
          { name: "space-before", group: "spacing", value: build.variant === "scheme" ? "9pt" : "6pt", source: "declared", declaration: decl, overridden: [{ ...decl, path: null, range: null, origin: "base", selector: "*" }] },
          { name: "space-after", group: "spacing", value: "0pt", source: "initial", declaration: null, overridden: [] },
          { name: "font-weight", group: "font", value: "400", source: "inherited", declaration: null, overridden: [] },
        ],
      };
    },
    insertable() {
      panelCalls.push(["insertable"]);
      return Object.entries(SCHEMAS).map(([name, s]) => ({
        name,
        detail: name === "strong" ? "built in" : "component `exam`",
        kind: s.kind,
        required: s.fields.filter(([, , d]) => d === null).map(([n, t]) => ({ name: n, type: t })),
        body: s.body,
      }));
    },
    check(build) {
      panelCalls.push(["check", build.variant, build.target]);
      const out = [];
      for (const [path, t] of editing.files) {
        for (const m of t.matchAll(/TODO/g)) {
          // As the file on disk counts them: a byte order mark before the
          // text of a file named so.
          const mark = path.endsWith("bom.fol") ? 3 : 0;
          const start = bytes(t.slice(0, m.index)) + mark;
          const before = t.slice(0, m.index).split(/\r\n|\n/);
          const line = before.length;
          const column = [...before[before.length - 1]].length + 1;
          out.push({
            severity: "warning", code: "todo", message: "a TODO is left", hints: [],
            location: { path, bytes: { start, end: start + 4 }, start: { line, column }, end: { line, column: column + 4 } },
          });
        }
      }
      if (build.variant === "scheme") out.push({ severity: "error", code: null, message: "the scheme fails", hints: [], location: null });
      return out;
    },
    deckManifest(build) {
      panelCalls.push(["deckManifest", build.variant]);
      const slides = calls(text("main.fol")).filter((c) => c.name === "slide");
      if (slides.length === 0) return null;
      const pages = [];
      const out = slides.map((s, index) => {
        const first = pages.length;
        for (let step = 1; step <= 2; step++) pages.push({ index: pages.length, label: `${index + 1}${"ab"[step - 1]}`, slide: index, step, kind: "step" });
        return { index, label: null, steps: 2, title: `Slide ${index + 1}`, first_page: first };
      });
      return { pages, slides: out };
    },
  };
  return { editing, panels };
}

export { at };
