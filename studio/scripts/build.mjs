// Builds Folio Studio into `dist/` without a bundler. `tsc` only checks
// the types (`npm run typecheck`); this script writes the JavaScript:
//
// - Every file of `src/` with its types stripped (`node:module`'s
//   `stripTypeScriptTypes`, so Studio's TypeScript is erasable syntax
//   only), `.ts` as `.js` and `.cts` as `.cjs`, and the renderer's page
//   and styles copied.
// - The modules the renderer imports by name (`@folio/editor`,
//   `@folio/panels`, `@folio/viewer`, `@folio/client`, CodeMirror and what
//   they import) copied into `dist/renderer/lib/` by their path in the
//   repository, TypeScript stripped too, every import in them and in the
//   renderer's own files rewritten to a path the app's scheme serves, since
//   a sandboxed page resolves no package names. The main, preload and core
//   processes resolve packages as Node does, and import none written in
//   TypeScript.
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(root, "..");
const src = join(root, "src");
const dist = join(root, "dist");
const renderer = join(dist, "renderer");

rmSync(dist, { recursive: true, force: true });

/** `import … from "x"`, `export … from "x"`, `import "x"` and `import("x")`. */
const IMPORT = /(\bfrom\s*|\bimport\s*\(?\s*)(["'])([^"'\n]+)\2/g;

function strip(text, file) {
  try {
    return stripTypeScriptTypes(text, { mode: "strip" });
  } catch (e) {
    throw new Error(`${file}: ${e.message}`);
  }
}

/** A relative `.ts` import as the stripped file's name. */
const jsName = (spec) => spec.replace(/\.c?ts$/, (ext) => (ext === ".cts" ? ".cjs" : ".js"));

// Studio's own files.
const walk = (dir) => readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
  e.isDirectory() ? walk(join(dir, e.name)) : [join(dir, e.name)]);
for (const file of walk(src)) {
  const out = join(dist, relative(src, file));
  mkdirSync(dirname(out), { recursive: true });
  if (/\.c?ts$/.test(file) && !file.endsWith(".d.ts")) {
    const text = strip(readFileSync(file, "utf8"), file)
      .replace(IMPORT, (whole, head, q, spec) => (spec.startsWith(".") ? `${head}${q}${jsName(spec)}${q}` : whole));
    writeFileSync(jsName(out), text);
  } else if (/\.(html|css|woff2)$/.test(file) || /[\\/]fonts[\\/][^\\/]+\.(txt|md)$/.test(file)) {
    copyFileSync(file, out);
  }
}

// The renderer's modules: each file reached from the renderer's own,
// copied once, its imports rewritten to absolute paths on the app's scheme.
const lib = join(renderer, "lib");
const copied = new Map();

function served(file) {
  const rel = relative(repo, file).split(sep).join("/");
  if (rel.startsWith("..")) throw new Error(`${file} is outside the repository`);
  return `/lib/${rel.replace(/\.ts$/, ".js")}`;
}

/** Resolves an import as Node resolves an ES module's (the `import` condition). */
function resolveFrom(spec, from) {
  const fail = (why) => new Error(`${relative(repo, from)}: cannot resolve "${spec}": ${why}`);
  if (spec.startsWith(".")) {
    const file = join(dirname(from), spec);
    if (!existsSync(file)) throw fail("no such file");
    return realpathSync(file);
  }
  const parts = spec.split("/");
  const name = spec.startsWith("@") ? parts.slice(0, 2).join("/") : parts[0];
  const subpath = `.${spec.slice(name.length)}`;
  let dir = dirname(from);
  for (;;) {
    const candidate = join(dir, "node_modules", name);
    if (existsSync(join(candidate, "package.json"))) {
      const pkg = JSON.parse(readFileSync(join(candidate, "package.json"), "utf8"));
      const target = exported(pkg, subpath);
      if (!target) throw fail(`${name} exports no ${subpath}`);
      return realpathSync(join(candidate, target));
    }
    const up = dirname(dir);
    if (up === dir) throw fail("no package of that name");
    dir = up;
  }
}

/** The file a package's `exports` (or `module`, `main`) gives for a subpath. */
function exported(pkg, subpath) {
  const pick = (value) => {
    if (typeof value === "string") return value;
    if (Array.isArray(value)) return value.map(pick).find(Boolean) ?? null;
    if (value && typeof value === "object") {
      for (const key of ["browser", "import", "module", "default"]) if (key in value) return pick(value[key]);
    }
    return null;
  };
  const exports = pkg.exports;
  if (exports !== undefined) {
    const map = typeof exports === "string" || Object.keys(exports).every((k) => !k.startsWith("."))
      ? { ".": exports } : exports;
    if (subpath in map) return pick(map[subpath]);
    return null;
  }
  if (subpath !== ".") return subpath;
  return pkg.module ?? pkg.main ?? "index.js";
}

function link(text, from) {
  return text.replace(IMPORT, (whole, head, q, spec) => {
    if (spec.startsWith("/")) return whole;
    if (spec.startsWith("node:") || spec === "electron") {
      throw new Error(`${relative(repo, from)}: the renderer cannot import "${spec}"`);
    }
    return `${head}${q}${copy(resolveFrom(spec, from))}${q}`;
  });
}

function copy(file) {
  const known = copied.get(file);
  if (known) return known;
  const url = served(file);
  copied.set(file, url);
  let text = readFileSync(file, "utf8");
  if (file.endsWith(".ts")) text = strip(text, file);
  const out = join(lib, url.slice("/lib/".length));
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, link(text, file));
  return url;
}

for (const file of walk(renderer).filter((f) => f.endsWith(".js") && !f.startsWith(lib))) {
  // Relative imports among the renderer's own files stay; the source file
  // stands in for resolving names, since dist sits beside src.
  const source = join(src, relative(dist, file)).replace(/\.js$/, ".ts");
  const text = readFileSync(file, "utf8").replace(IMPORT, (whole, head, q, spec) => {
    if (spec.startsWith(".") || spec.startsWith("/")) return whole;
    return link(`${head}${q}${spec}${q}`, source);
  });
  writeFileSync(file, text);
}

// The core process's TypeScript packages: @folio/present's controller
// (presentation mode, #154), which Node cannot load as TypeScript, is
// copied beside the core with its types stripped, and the core's import
// of it pointed there. Its own imports are relative, so they are kept,
// renamed to `.js`, except that of @folio/viewer, whose compiled modules
// are copied beside it: the controller reads which pictures a list names.
const presentSrc = join(repo, "packages", "present", "src");
const presentOut = join(dist, "core", "lib", "present");
const viewerDist = join(repo, "packages", "viewer", "dist");
const viewerOut = join(dist, "core", "lib", "viewer");
mkdirSync(presentOut, { recursive: true });
for (const name of ["index.ts", "controller.ts", "window.ts", "protocol.ts"]) {
  const text = strip(readFileSync(join(presentSrc, name), "utf8"), name)
    .replace(IMPORT, (whole, head, q, spec) => {
      if (spec === "@folio/viewer") return `${head}${q}../viewer/index.js${q}`;
      if (!spec.startsWith(".")) throw new Error(`packages/present/src/${name}: the core cannot import "${spec}"`);
      return `${head}${q}${jsName(spec)}${q}`;
    });
  writeFileSync(join(presentOut, jsName(name)), text);
}
mkdirSync(viewerOut, { recursive: true });
for (const name of readdirSync(viewerDist).filter((f) => f.endsWith(".js"))) {
  copyFileSync(join(viewerDist, name), join(viewerOut, name));
}
for (const file of walk(join(dist, "core")).filter((f) => f.endsWith(".js") && !f.startsWith(join(dist, "core", "lib")))) {
  const text = readFileSync(file, "utf8").replace(IMPORT, (whole, head, q, spec) =>
    (spec === "@folio/present" ? `${head}${q}${relative(dirname(file), join(presentOut, "index.js")).split(sep).join("/").replace(/^(?!\.)/, "./")}${q}` : whole));
  writeFileSync(file, text);
}
