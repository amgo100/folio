// Stand-ins for the local formatting panel's tests (`formatting.test.mjs`,
// `formatting-element.test.mjs`) over the toy cores (`toy.mjs`,
// `style-toy.mjs`): the question's call holds one `override`, which the
// style core writes as folio-node's `Project.formatElement` does in local
// mode and the panels core reads back as local declarations, as
// `Project.styles` answers them.

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;

/** The overrides written on the question's call, as a dictionary's entries. */
export function written(main) {
  const m = /override: \(([^)]*)\)/u.exec(main);
  if (!m) return [];
  return m[1].split(",").map((e) => e.trim()).filter(Boolean).map((e) => {
    const [property, ...value] = e.split(":");
    return [property.trim(), value.join(":").trim()];
  });
}

/** Makes the panels core's computed style show the call's overrides. */
export function readOverrides(core, editing) {
  const styles = core.styles.bind(core);
  core.styles = (build, path, byte, end) => {
    const answer = styles(build, path, byte, end);
    if (!answer) return answer;
    const main = editing.files.get("main.fol");
    // The question's whole call, from its `#`, as the core gives it (the
    // toy's call ends early once it has a parenthesised argument).
    if (answer.element.name === "question") answer.element.range = { start: 0, end: bytes(main) - 1 };
    // Inside the call, as the core points at the entry (the toy's call
    // ends early once it has a parenthesised argument).
    const at = answer.element.range.start + 1;
    for (const [property, value] of written(main)) {
      const declaration = { path: "main.fol", range: { start: at, end: at + 1 }, text: `${property}: ${value}`, selector: null, origin: "local", specificity: null, override: true, fits: true };
      // The toy's own value, where it has one, as the declaration under it.
      const under = answer.properties.find((p) => p.name === property);
      const overridden = under ? [{ ...declaration, path: "main.fsty", text: `${property}: ${under.value}`, origin: "project", override: false }] : [];
      answer.properties = answer.properties.filter((p) => p.name !== property);
      answer.properties.push({ name: property, group: "font", value, source: "declared", declaration, overridden });
    }
    return answer;
  };
}

/** Makes the style core write a property into the call's one `override`, or take it out. */
export function writeOverrides(style, editing, formatting = { kind: "overrides" }) {
  style.formatElement = (build, path, byte, end, property, value) => {
    style.calls.push(["formatElement", path, byte, end, property, value]);
    if (formatting.kind === "classes-only") throw new Error("strict mode without an overrides sheet");
    const main = editing.files.get("main.fol");
    const entries = written(main).filter(([p]) => p !== property);
    if (value !== null) entries.push([property, value]);
    const text = entries.length ? `, override: (${entries.map(([p, v]) => `${p}: ${v}`).join(", ")})` : "";
    const old = /, override: \([^)]*\)/u.exec(main);
    const start = old ? bytes(main.slice(0, old.index)) : main.indexOf("marks: 3") + "marks: 3".length;
    const stop = old ? start + bytes(old[0]) : start;
    return { files: [{ path: "main.fol", range: { start, end: stop }, text }], label: null };
  };
}
