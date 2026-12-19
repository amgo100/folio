// @folio/viewer's hitTest and sourceAt against the core's
// `DisplayList::hit`, on pages of the corpus: run by
// `the_viewer_hit_tests_as_the_core_does` with the bundle's path, reading
// on stdin one line per page, its encoded list in hexadecimal and a JSON
// array of points with the core's hits and source, and printing what
// differs. Needs Node.js only.
"use strict";
const fs = require("fs");
const vm = require("vm");

// The bundle defines `<folio-page>`, a class of HTMLElement, which a
// script of Node does not have.
globalThis.HTMLElement = class {};
vm.runInThisContext(fs.readFileSync(process.argv[2], "utf8"));
const { decode, hitTest, sourceAt } = globalThis.FolioViewer;

let failures = 0;
let checked = 0;
for (const line of fs.readFileSync(0, "utf8").split("\n")) {
  if (line === "") continue;
  const [hex, json] = line.split(" ");
  const message = decode(Uint8Array.from(Buffer.from(hex, "hex")));
  if (message.kind !== "list") throw new Error("not a list");
  for (const { x, y, hits, source } of JSON.parse(json)) {
    checked++;
    const got = hitTest(message.list, x, y).map((h) => [h.item, h.glyph]);
    const at = sourceAt(message.list, x, y);
    const gotSource = at ? [at.item, at.glyph, at.source.toString()] : null;
    if (JSON.stringify(got) !== JSON.stringify(hits) || JSON.stringify(gotSource) !== JSON.stringify(source)) {
      if (failures++ < 10) {
        console.log(`at ${x}, ${y}: hits ${JSON.stringify(got)}, the core's ${JSON.stringify(hits)}; `
          + `source ${JSON.stringify(gotSource)}, the core's ${JSON.stringify(source)}`);
      }
    }
  }
}
console.log(`${checked} points, ${failures} differ`);
process.exit(failures === 0 && checked > 0 ? 0 : 1);
