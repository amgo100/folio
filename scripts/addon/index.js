// Loads the folio-node addon built for this system (scripts/addon/,
// docs/addon.md). The package holds one binary per system it was built
// for, named as napi-rs names them; this file picks the one for the
// process's platform and architecture, and fails, naming what the package
// holds, on a system it was not built for.
"use strict";

const { existsSync, readdirSync } = require("node:fs");
const { join } = require("node:path");

function platformName() {
  const { platform, arch } = process;
  if (platform === "linux") {
    // A glibc build does not load under musl (Alpine), and the package
    // holds no musl build.
    const report = process.report && process.report.getReport();
    const glibc = report && report.header && report.header.glibcVersionRuntime;
    return `linux-${arch}-${glibc ? "gnu" : "musl"}`;
  }
  if (platform === "win32") return `win32-${arch}-msvc`;
  return `${platform}-${arch}`;
}

const name = platformName();
const file = join(__dirname, `folio-node.${name}.node`);
if (!existsSync(file)) {
  const built = readdirSync(__dirname)
    .filter((f) => f.startsWith("folio-node.") && f.endsWith(".node"))
    .map((f) => f.slice("folio-node.".length, -".node".length));
  throw new Error(
    `this folio-node package has no binary for ${name}; it was built for ` +
      (built.length ? built.join(", ") : "no system") +
      " (build one with scripts/addon/build.sh or build.ps1)",
  );
}
module.exports = require(file);
