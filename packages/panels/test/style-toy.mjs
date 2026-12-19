// A stand-in style core for the style editor's tests: answers from the
// text of @folio/editor's toy editing core (`toy.mjs`) as folio-node's
// `Project` answers (API 0.2.11), for a sheet `main.fsty` holding one
// `question` rule and a content file `main.fol` holding one question.

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;

/** A style core that answers from the editing core's text, as folio-node does. */
export function styleCore(editing, formatting = { kind: "overrides" }) {
  const calls = [];
  const sheet = () => editing.files.get("main.fsty");
  const rule = () => {
    const text = sheet();
    const start = text.indexOf("question {");
    const decls = [];
    for (const m of text.slice(start).matchAll(/([\w-]+): ([^;]+);/gu)) {
      const at = start + m.index;
      decls.push({
        property: m[1], value: m[2],
        range: { start: at, end: at + m[0].length },
        valueRange: { start: at + m[1].length + 2, end: at + m[1].length + 2 + bytes(m[2]) },
      });
    }
    return { path: "main.fsty", range: { start, end: text.length - 1 }, kind: "style", selector: "question", master: null, scopes: [], declarations: decls };
  };
  const core = {
    calls,
    stylesheets: () => ["main.fsty"],
    styleRules: () => [rule()],
    setDeclaration(ref, property, value) {
      calls.push(["setDeclaration", ref, property, value]);
      const r = rule();
      if (property === "colour") throw new Error("no property is called `colour`");
      if ("selector" in ref && ref.selector !== "question") {
        const text = sheet();
        return { files: [{ path: "main.fsty", range: { start: bytes(text), end: bytes(text) }, text: `\n${ref.selector} {\n  ${property}: ${value};\n}\n` }], label: null };
      }
      const d = r.declarations.find((x) => x.property === property);
      if (d && value !== null) return { files: [{ path: "main.fsty", range: d.valueRange, text: value }], label: null };
      if (d) return { files: [{ path: "main.fsty", range: { start: d.range.start - 2, end: d.range.end + 1 }, text: "" }], label: null };
      const end = r.declarations.at(-1).range.end;
      return { files: [{ path: "main.fsty", range: { start: end, end }, text: `\n  ${property}: ${value};` }], label: null };
    },
    elementStyle(build, path, byte, end) {
      calls.push(["elementStyle", path, byte, end]);
      const main = editing.files.get("main.fol");
      return {
        name: "question", label: null, classes: [...(main.match(/class: "([\w-]+)"/u)?.slice(1) ?? [])],
        range: { start: 1, end: bytes(main) - 1 }, call: true, formatting, rules: [rule()],
        suggestions: [{ path: "main.fsty", selector: "question", scopes: [] }],
      };
    },
    formatElement(build, path, byte, end, property, value) {
      calls.push(["formatElement", path, byte, end, property, value]);
      if (formatting.kind === "classes-only") throw new Error("strict mode without an overrides sheet");
      const main = editing.files.get("main.fol");
      const at = main.indexOf("marks: 3") + "marks: 3".length;
      return { files: [{ path: "main.fol", range: { start: at, end: at }, text: `, override: (${property}: ${value})` }], label: null };
    },
    promote(path, byte, to) {
      calls.push(["promote", path, byte, to]);
      throw new Error("no local override starts there");
    },
    masters() {
      return { pages: [{ master: { kind: "default", selector: "page" }, rules: [], header: [], footer: [] }], slides: [], layouts: [], pageProperties: ["page-size"], slideProperties: [] };
    },
    setMasterProperty(sheet, target, property, value) {
      calls.push(["setMasterProperty", sheet, target, property, value]);
      const text = editing.files.get("main.fsty");
      return { files: [{ path: "main.fsty", range: { start: bytes(text), end: bytes(text) }, text: `\n${target.master} {\n  ${property}: ${value};\n}\n` }], label: null };
    },
  };
  return core;
}

