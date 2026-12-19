// A stand-in step core for the step editor's tests: answers from the text
// of @folio/editor's toy editing core (`toy.mjs`) as folio-node's
// `Project` answers (API 0.2.17). Each `#slide` has two steps (as the toy
// deck manifest says), its controls are its `#uncover(on: "N-")` calls,
// and a `#live(samples: "a=1 b=2; a=3")` region writes its samples in one
// string, which the toy reads and writes (folio-node writes them as Folio
// does: a list of dictionaries).

import { calls } from "./toy.mjs";

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;
const unquote = (s) => s.replace(/^"|"$/gu, "");

/** A step core over the editing core's `main.fol`. */
export function stepCore(editing) {
  const log = [];
  const text = () => editing.files.get("main.fol");
  const controls = () => {
    const all = calls(text());
    const slides = all.filter((c) => c.name === "slide");
    return slides.map((s, index) => ({
      index,
      place: { path: "main.fol", range: { start: s.start + 1, end: s.end } },
      steps: 2,
      transition: null,
      controls: all.filter((c) => c.name === "uncover" && c.start > s.start && c.end <= s.end).map((c) => {
        const on = c.fields.find(([n]) => n === "on");
        const steps = unquote(on[1]);
        const at = text().indexOf(on[1], c.start);
        const effect = c.fields.find(([n]) => n === "entrance");
        return {
          kind: "uncover",
          place: { path: "main.fol", range: { start: c.start + 1, end: c.end } },
          steps,
          first: Number.parseInt(steps, 10),
          spec: { field: "on", range: { start: bytes(text().slice(0, at)), end: bytes(text().slice(0, at)) + bytes(on[1]) }, text: on[1] },
          entrance: effect ? unquote(effect[1]) : null,
          exit: null,
          emphasis: null,
        };
      }),
    }));
  };
  const control = (byte) => controls().flatMap((s) => s.controls).find((c) => c.place.range.start === byte);
  const region = (byte) => calls(text()).find((c) => c.name === "live" && c.start <= byte && byte <= c.end);
  const core = {
    log,
    deckSteps() {
      log.push(["deckSteps"]);
      const slides = controls();
      return slides.length === 0 ? null : slides;
    },
    moveStep(build, path, byte, end, to) {
      log.push(["moveStep", byte, to]);
      const c = control(byte);
      if (!c) throw new Error("no step control is there");
      return { files: [{ path, range: c.spec.range, text: `"${to}-"` }], label: null };
    },
    setSteps(build, path, byte, end, steps) {
      log.push(["setSteps", byte, steps]);
      const c = control(byte);
      if (!c) throw new Error("no step control is there");
      if (!/^\d+(-\d*)?$/u.test(steps)) throw new Error(`\`${steps}\` is not a step specification`);
      return { files: [{ path, range: c.spec.range, text: `"${steps}"` }], label: null };
    },
    formatElement(build, path, byte, end, property, value) {
      log.push(["formatElement", byte, property, value]);
      const c = control(byte);
      if (!c || property !== "entrance") throw new Error("not in the toy");
      const t = text();
      const close = t.indexOf(")", c.place.range.start);
      const at = bytes(t.slice(0, close));
      return { files: [{ path, range: { start: at, end: at }, text: `, entrance: "${value}"` }], label: null };
    },
    liveSamples(build, path, byte) {
      log.push(["liveSamples", byte]);
      const c = region(byte);
      if (!c) throw new Error("no live region is there");
      const field = c.fields.find(([n]) => n === "samples");
      const samples = field
        ? unquote(field[1]).split(";").map((s) => s.trim().split(/\s+/u).filter(Boolean).map((kv) => kv.split("=")))
        : [];
      return { region: { path, range: { start: c.start + 1, end: c.end } }, written: null, samples, params: ["angle", "speed"] };
    },
    setSamples(build, path, byte, end, samples) {
      log.push(["setSamples", byte, samples]);
      const c = region(byte);
      if (!c) throw new Error("no live region is there");
      for (const s of samples) for (const [name] of s) {
        if (name !== "angle" && name !== "speed") throw new Error(`the region takes no input \`${name}\``);
      }
      const t = text();
      const field = c.fields.find(([n]) => n === "samples");
      const written = `"${samples.map((s) => s.map(([k, v]) => `${k}=${v}`).join(" ")).join("; ")}"`;
      if (field) {
        const at = bytes(t.slice(0, t.indexOf(field[1], c.start)));
        return { files: [{ path, range: { start: at, end: at + bytes(field[1]) }, text: written }], label: null };
      }
      const at = c.start + "#live".length;
      return { files: [{ path, range: { start: at, end: at } , text: `(samples: ${written})` }], label: null };
    },
  };
  return core;
}
