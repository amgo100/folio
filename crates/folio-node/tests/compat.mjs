// The compatibility test of folio-node's API (#1385, SPEC §12.4): checks
// that an addon serves a host written against a recorded API surface.
//
//     node tests/compat.mjs <path to folio.node> <surface.json> [--exact] [project directory]
//
// The surface records an API version and the names the host calls: each
// export, and the methods and getters of each class. The addon must be
// `compatible()` with that version and offer every recorded name. A host
// runs it against the surface it pins; `cargo test -p folio-node` runs it
// with `--exact` against `tests/api-surface.json`, so that a change to the
// API changes that file, its version and `API.md` with it. Given a project
// directory, it also checks the compiler-pin policy (D-1385-2): a project
// pinned to another compiler still builds, with a `compiler-pin` warning.

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";

const args = process.argv.slice(2);
const exact = args.includes("--exact");
const [addonPath, surfacePath, root] = args.filter((a) => a !== "--exact");
const require = createRequire(import.meta.url);
const addon = require(addonPath);
const surface = JSON.parse(readFileSync(surfacePath, "utf8"));

// The versions.
const { api, compiler } = addon.version();
assert.match(api, /^\d+\.\d+\.\d+$/);
assert.match(compiler, /^\d+\.\d+\.\d+/);
assert.equal(addon.compatible(surface.api), true, `the addon's API ${api} does not serve ${surface.api}`);
assert.throws(() => addon.compatible("1.0"));
if (exact) assert.equal(api, surface.api, "the API version and the recorded surface differ");

// The surface.
const names = (value) =>
  value.prototype && Object.getOwnPropertyNames(value.prototype).length > 1
    ? Object.getOwnPropertyNames(value.prototype).filter((n) => n !== "constructor").sort()
    : "function";
const offered = Object.fromEntries(Object.keys(addon).sort().map((k) => [k, names(addon[k])]));
for (const [name, members] of Object.entries(surface.exports)) {
  assert.ok(name in offered, `the addon has no export \`${name}\``);
  if (members === "function") {
    assert.equal(typeof addon[name], "function", `\`${name}\` is not a function`);
  } else {
    for (const member of members) {
      assert.ok(
        Array.isArray(offered[name]) && offered[name].includes(member),
        `\`${name}\` has no \`${member}\``,
      );
    }
  }
}
if (exact) {
  assert.deepEqual(offered, surface.exports, "the addon's API differs from the recorded surface: update it, the API version and API.md");
}

// The compiler-pin policy.
if (root) {
  const files = (dir) =>
    readdirSync(dir)
      .sort()
      .flatMap((name) => {
        const path = join(dir, name);
        return statSync(path).isDirectory() ? files(path) : [path];
      });
  const all = files(root).map((path) => [relative(root, path).split(sep).join("/"), path]);
  const text = (name) => {
    const found = all.find(([p]) => p === name);
    return found ? readFileSync(found[1], "utf8") : null;
  };
  const manifest = text("folio.toml");
  const other = "9.9.9";
  assert.notEqual(compiler, other);
  const project = new addon.Project(
    manifest.replace(/^compiler = ".*"$/m, `compiler = "${other}"`),
    text("folio.lock"),
  );
  for (const [path, disk] of all) {
    if (path === "folio.toml" || path === "folio.lock") continue;
    if (path.endsWith(".fol") || path.endsWith(".fsty")) {
      project.setSource(path, readFileSync(disk, "utf8"));
    } else {
      project.setFile(path, readFileSync(disk));
    }
  }
  assert.deepEqual(project.pin(), { pinned: other, compiler, matches: false, movable: false });
  const [build] = project.builds();
  const built = project.compile(build.target, build.variant, build.version);
  assert.equal(built.hasErrors, false, built.diagnostics);
  assert.ok(Buffer.isBuffer(built.output));
  const pinned = JSON.parse(built.diagnostics).filter((d) => d.code === "compiler-pin");
  assert.equal(pinned.length, 1, built.diagnostics);
  assert.equal(pinned[0].severity, "warning");

  const entry = project.entry();
  assert.throws(() => project.setEntry("folio.toml"));
  assert.equal(project.entry(), entry);
  project.setSource("lessons/one.fol", "= One\n");
  project.setEntry("lessons/one.fol");
  assert.equal(project.entry(), "lessons/one.fol");
  project.setEntry(null);
  assert.equal(project.entry(), entry);

  project.setManifest(manifest);
  assert.equal(project.pin().matches, compiler === project.pin().pinned);
}

console.log(`ok: API ${api} serves ${surface.api}`);
