// Finishes Studio's build after `tsc`: copies the renderer's page and
// styles into `dist/renderer`, and points the renderer's imports of the
// shared modules at the paths the app's scheme serves them on
// (`/modules/<name>/…`, `src/main/protocol.ts`), since a sandboxed page
// resolves no package names. Fails on any other bare import.
import { copyFileSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, "dist", "renderer");
for (const file of ["index.html", "style.css"]) {
  copyFileSync(join(root, "src", "renderer", file), join(out, file));
}

const modules = { "@folio/viewer": "/modules/viewer/index.js", "@folio/client": "/modules/client/index.js" };
for (const name of readdirSync(out).filter((f) => f.endsWith(".js"))) {
  const path = join(out, name);
  const text = readFileSync(path, "utf8").replace(/(from\s+|import\s+)"([^"]+)"/g, (whole, head, spec) => {
    if (spec.startsWith(".") || spec.startsWith("/")) return whole;
    const mapped = modules[spec];
    if (!mapped) throw new Error(`${name}: the renderer cannot import "${spec}"`);
    return `${head}"${mapped}"`;
  });
  writeFileSync(path, text);
}
