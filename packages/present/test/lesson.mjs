// The acceptance lesson opened from memory with the real addon, for the
// tests that drive it.

import { createRequire } from "node:module";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";

function files(dir) {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
      const path = join(dir, name);
      return statSync(path).isDirectory() ? files(path) : [path];
    });
}

/** A session of the `slides` variant of the project in `root`, its project and its text files. */
export function openSession(addonPath, root) {
  const { Project, PresentSession } = createRequire(import.meta.url)(addonPath);
  const all = files(root).map((path) => [relative(root, path).split(sep).join("/"), path]);
  const text = (name) => {
    const found = all.find(([p]) => p === name);
    return found ? readFileSync(found[1], "utf8") : null;
  };
  const project = new Project(text("folio.toml"), text("folio.lock"));
  for (const [path, disk] of all) {
    if (path === "folio.toml" || path === "folio.lock") continue;
    if (path.endsWith(".fol") || path.endsWith(".fsty")) project.setSource(path, readFileSync(disk, "utf8"));
    else project.setFile(path, readFileSync(disk));
  }
  return { core: new PresentSession(project, "slides"), project, text };
}
