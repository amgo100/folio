// Builds Folio Studio's installers with electron-builder (#158;
// docs/studio-packaging.md): the app's build, the folio-node package that
// scripts/addon builds, and the runtime modules main and core load, staged
// in release/app, then electron-builder with electron-builder.yml. The
// installers land in release/out, unsigned; nothing is published.
//
// Usage: node scripts/package.mjs [--addon <package-dir>] [--allow-dirty] [-- <electron-builder args>]
//   --addon        a folio-node package directory built by scripts/addon
//                  (by default this script runs scripts/addon/build.sh;
//                  on Windows, build one with build.ps1 and name it here)
//   --allow-dirty  passed to scripts/addon/build.sh, for a rehearsal from
//                  a checkout with uncommitted changes
//   after --       electron-builder's own arguments (by default the
//                  running system's targets in electron-builder.yml)
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const studio = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const root = resolve(studio, "..");
const release = join(studio, "release");
const app = join(release, "app");

let addon = null;
let allowDirty = false;
let builderArgs = null;
const args = process.argv.slice(2);
for (let i = 0; i < args.length; i++) {
  const arg = args[i];
  if (arg === "--addon") {
    if (i + 1 >= args.length) fail("--addon needs a package directory");
    addon = resolve(args[++i]);
  } else if (arg === "--allow-dirty") {
    allowDirty = true;
  } else if (arg === "--") {
    builderArgs = args.slice(i + 1);
    break;
  } else {
    fail(`usage: node scripts/package.mjs [--addon <package-dir>] [--allow-dirty] [-- <electron-builder args>]`);
  }
}

function fail(message) {
  console.error(message);
  process.exit(2);
}

function run(command, commandArgs, options = {}) {
  console.log(`==> ${command} ${commandArgs.join(" ")}`);
  return execFileSync(command, commandArgs, { stdio: "inherit", ...options });
}

function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

// The addon: one package of one commit's binaries (docs/addon.md).
if (!addon) {
  if (process.platform === "win32") {
    fail("on Windows, build the addon with scripts\\addon\\build.ps1 and pass its package with --addon");
  }
  // On a Mac, both architectures electron-builder.yml builds for.
  const targets = process.platform === "darwin" ? ["aarch64-apple-darwin", "x86_64-apple-darwin"] : [];
  const out = execFileSync(join(root, "scripts", "addon", "build.sh"), [...(allowDirty ? ["--allow-dirty"] : []), ...targets], {
    stdio: ["ignore", "pipe", "inherit"],
    encoding: "utf8",
  });
  process.stdout.write(out);
  const built = /^built folio-node .* into (.+)$/m.exec(out);
  if (!built) fail("scripts/addon/build.sh did not say where it built the package");
  addon = built[1];
}
const addonManifest = join(addon, "package.json");
if (!existsSync(addonManifest) || readJson(addonManifest).name !== "@folio/node") {
  fail(`${addon} is not a folio-node package built by scripts/addon`);
}
const binaries = readdirSync(addon).filter((f) => f.startsWith("folio-node.") && f.endsWith(".node"));
if (binaries.length === 0) fail(`${addon} holds no folio-node binary`);
// The binaries the running system's installers need (electron-builder.yml).
const needed = { linux: ["linux-x64-gnu"], win32: ["win32-x64-msvc"], darwin: ["darwin-arm64", "darwin-x64"] }[process.platform] ?? [];
const missing = needed.filter((system) => !binaries.includes(`folio-node.${system}.node`));
if (builderArgs === null && missing.length > 0) {
  fail(`${addon} has no folio-node binary for ${missing.join(" or ")}, which this system's installers need`);
}

// Studio's version is the compiler's, as a release ships both from one tag.
const cargo = readFileSync(join(root, "Cargo.toml"), "utf8");
const version = /\[workspace\.package\][^[]*?\nversion = "([^"]+)"/.exec(cargo)?.[1];
if (!version) fail("cannot read the compiler version from Cargo.toml");

// The workspace's packages first (@folio/client and @folio/viewer build
// their dist/, which Studio's type check and build read), then Studio.
run("npm", ["run", "build", "--workspaces", "--if-present"], { cwd: root, shell: process.platform === "win32" });

// The staged app: its build, a package.json naming its entry, and the
// modules it loads at run time, copied from the workspace's node_modules
// as the lockfile pinned them.
rmSync(app, { recursive: true, force: true });
mkdirSync(app, { recursive: true });
cpSync(join(studio, "dist"), join(app, "dist"), { recursive: true });
const studioManifest = readJson(join(studio, "package.json"));
const runtime = ["@folio/client", "electron-updater"];
writeFileSync(
  join(app, "package.json"),
  JSON.stringify(
    {
      name: "folio-studio",
      productName: "Folio Studio",
      version,
      description: "Folio's desktop editor (SPEC §12.4).",
      license: studioManifest.license,
      author: { name: "Folio" },
      homepage: "https://github.com/amgo100/folio",
      type: "module",
      main: studioManifest.main,
      // Electron's app id on Linux, matched by the installed .desktop file.
      desktopName: "folio-studio.desktop",
      dependencies: Object.fromEntries([
        ...runtime.map((name) => [name, packageVersion(findPackage(name, studio))]),
        ["@folio/node", readJson(addonManifest).version],
      ]),
    },
    null,
    2,
  ) + "\n",
);

/** The directory of the package `name` as Node resolves it from `from`. */
function findPackage(name, from) {
  for (let dir = from; ; dir = dirname(dir)) {
    const candidate = join(dir, "node_modules", name);
    if (existsSync(join(candidate, "package.json"))) return realpathSync(candidate);
    if (dirname(dir) === dir) fail(`cannot find ${name} from ${from}`);
  }
}

function packageVersion(dir) {
  return readJson(join(dir, "package.json")).version;
}

/**
 * Copies `name`, resolved from `from`, and the packages it depends on into
 * `into`'s node_modules: at the top where that name is free, else nested
 * under the package that needs the other version.
 */
const placed = new Map();
function copyPackage(name, from, into) {
  const source = findPackage(name, from);
  const version = packageVersion(source);
  const top = placed.get(name);
  let target;
  if (top === undefined) {
    target = join(app, "node_modules", name);
    placed.set(name, version);
  } else if (top === version) {
    return;
  } else {
    target = join(into, "node_modules", name);
  }
  const manifest = readJson(join(source, "package.json"));
  if (source.startsWith(join(root, "packages"))) {
    // A workspace package: its manifest and its built output.
    mkdirSync(target, { recursive: true });
    cpSync(join(source, "package.json"), join(target, "package.json"));
    cpSync(join(source, "dist"), join(target, "dist"), { recursive: true });
  } else {
    cpSync(source, target, {
      recursive: true,
      dereference: true,
      filter: (path) => !path.slice(source.length).split(/[\\/]/).includes("node_modules"),
    });
  }
  for (const dependency of Object.keys(manifest.dependencies ?? {})) {
    copyPackage(dependency, source, target);
  }
}
for (const name of runtime) copyPackage(name, studio, app);
cpSync(addon, join(app, "node_modules", "@folio", "node"), { recursive: true, dereference: true });

// electron-builder, on Electron as the workspace pins it; for the running
// system's targets, Electron's own unpacked build is used, not downloaded.
// It is of one architecture, and a Mac's targets are of two.
const electron = join(root, "node_modules", "electron");
const builder = ["--config", "electron-builder.yml", "--publish", "never", `-c.electronVersion=${packageVersion(electron)}`];
if (builderArgs === null) {
  builderArgs = [{ linux: "--linux", win32: "--win", darwin: "--mac" }[process.platform]];
  if (!builderArgs[0]) fail(`no installers are configured for ${process.platform}`);
  if (process.platform !== "darwin" && existsSync(join(electron, "dist"))) builder.push(`-c.electronDist=${join(electron, "dist")}`);
}
const cli = join(root, "node_modules", "electron-builder", "cli.js");
run(process.execPath, [cli, ...builder, ...builderArgs], { cwd: studio });
console.log(`\nFolio Studio ${version} with ${binaries.join(", ")}: ${join(release, "out")}`);
