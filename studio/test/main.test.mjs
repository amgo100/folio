// The main process's pure parts: the security settings and the app's
// scheme (`security.ts`), and the project folder (`project.ts`).
import assert from "node:assert/strict";
import fsPromises, { link, mkdtemp, mkdir, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { readFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  CSP, isAllowedPermission, isAllowedRequest, isAppUrl, isExternalUrl, isPlayerRequest, ORIGIN, PLAYERS, policyOf,
  resolvePath, webPreferences,
} from "../dist/main/security.js";
import {
  createProjectFile, diskPath, ProjectWatcher, projectPath, readProject, removeProjectFile, renameProjectFile, skipped, within, writeOutput, writeProjectFile, writeTemplate,
} from "../dist/main/project.js";

test("windows are isolated, sandboxed and without Node", () => {
  const prefs = webPreferences("/preload.cjs");
  assert.equal(prefs.contextIsolation, true);
  assert.equal(prefs.sandbox, true);
  assert.equal(prefs.nodeIntegration, false);
  assert.equal(prefs.nodeIntegrationInWorker, false);
  assert.equal(prefs.nodeIntegrationInSubFrames, false);
  assert.equal(prefs.webSecurity, true);
  assert.equal(prefs.webviewTag, false);
  assert.equal(prefs.allowRunningInsecureContent, false);
});

test("the policy allows the app's own scripts and nothing remote", () => {
  assert.match(CSP, /default-src 'none'/);
  assert.match(CSP, /script-src 'self'(;|$)/);
  assert.match(CSP, /connect-src 'none'/);
  // Fonts only from the app's own files (#1567).
  assert.match(CSP, /font-src 'self'(;|$)/);
  assert.doesNotMatch(CSP, /unsafe-eval|https?:/);
  // Only styles may be inline, for the shared modules' shadow roots.
  assert.deepEqual(CSP.split("; ").filter((d) => d.includes("unsafe-inline")), ["style-src 'self' 'unsafe-inline'"]);
});

test("only a presentation's page may show frames, the videos' players", () => {
  assert.equal(policyOf("/index.html"), CSP);
  assert.match(CSP, /frame-src 'none'/);
  const policy = policyOf("/present.html");
  assert.match(policy, new RegExp(`frame-src ${PLAYERS.join(" ")};`));
  assert.equal(policy.replace(/frame-src [^;]*/, "frame-src 'none'"), CSP);
  // The page says the same of itself.
  const html = readFileSync(new URL("../src/renderer/present.html", import.meta.url), "utf8");
  assert.ok(html.includes(`frame-src ${PLAYERS.join(" ")};`));
});

test("only a player in a presentation's page reaches the web", () => {
  const top = (url) => ({ url, parent: null });
  const inside = (parent, url = "about:blank") => ({ url, parent });
  const page = top(`${ORIGIN}/present.html?role=audience`);
  const player = inside(page, `${PLAYERS[0]}/embed/x`);
  assert.equal(isPlayerRequest(`${PLAYERS[0]}/embed/x`, "subFrame", inside(page)), true);
  assert.equal(isPlayerRequest("https://example.com/", "subFrame", inside(page)), false);
  assert.equal(isPlayerRequest("https://example.com/video", "media", player), true);
  assert.equal(isPlayerRequest("https://example.com/frame", "subFrame", inside(player)), true);
  assert.equal(isPlayerRequest("http://example.com/video", "media", player), false);
  assert.equal(isPlayerRequest("file:///etc/passwd", "xhr", player), false);
  // The page itself asks for nothing, nor does a frame of another page.
  assert.equal(isPlayerRequest(`${PLAYERS[0]}/x`, "xhr", page), false);
  assert.equal(isPlayerRequest(`${PLAYERS[0]}/embed/x`, "subFrame", inside(top(`${ORIGIN}/index.html`))), false);
  assert.equal(isPlayerRequest(`${PLAYERS[0]}/embed/x`, "subFrame", null), false);
});

test("a renderer may write text to the clipboard, fill the screen, and has no other permission by itself", () => {
  assert.equal(isAllowedPermission("fullscreen"), true);
  assert.equal(isAllowedPermission("clipboard-sanitized-write"), true);
  for (const other of ["clipboard-read", "media", "geolocation", "notifications", "openExternal"]) {
    assert.equal(isAllowedPermission(other), false, other);
  }
});

test("only a presentation's windows may use a camera, and none the microphone", () => {
  const ask = (page, ...media) => isAllowedPermission("media", { url: `${ORIGIN}/${page}`, media });
  assert.equal(ask("present.html?role=audience", "video"), true);
  assert.equal(ask("present.html?role=audience", "audio"), false);
  assert.equal(ask("present.html?role=audience", "video", "audio"), false);
  assert.equal(ask("present.html"), false);
  assert.equal(ask("index.html", "video"), false);
  assert.equal(isAllowedPermission("media", { url: "https://example.com/present.html", media: ["video"] }), false);
  assert.equal(isAllowedPermission("media", { url: undefined, media: ["video"] }), false);
});

test("only the app's scheme, blobs and data reach the network stack", () => {
  assert.equal(isAllowedRequest(`${ORIGIN}/index.html`), true);
  assert.equal(isAllowedRequest("blob:folio-studio://app/1234"), true);
  assert.equal(isAllowedRequest("https://example.com/"), false);
  assert.equal(isAllowedRequest("file:///etc/passwd"), false);
  assert.equal(isAllowedRequest("ws://localhost:1"), false);
  assert.equal(isAllowedRequest("not a url"), false);
  assert.equal(isAppUrl(`${ORIGIN}/index.html`), true);
  assert.equal(isAppUrl("folio-studio://other/index.html"), false);
  assert.equal(isExternalUrl("https://example.com/"), true);
  assert.equal(isExternalUrl("mailto:someone@example.com"), true);
  assert.equal(isExternalUrl("file:///etc/passwd"), false);
  assert.equal(isExternalUrl("javascript:alert(1)"), false);
});

test("the scheme serves the build and the shared modules, and nothing outside them", () => {
  const roots = { renderer: "/app/renderer", modules: { viewer: "/pkg/viewer" } };
  assert.equal(resolvePath("/", roots), join("/app/renderer/index.html"));
  assert.equal(resolvePath("/app.js", roots), join("/app/renderer/app.js"));
  assert.equal(resolvePath("/modules/viewer/page.js", roots), join("/pkg/viewer/page.js"));
  assert.equal(resolvePath("/modules/client/index.js", roots), null);
  assert.equal(resolvePath("/modules/constructor/x.js", roots), null);
  assert.equal(resolvePath("/../main/app.js", roots), null);
  assert.equal(resolvePath("/%2e%2e/main/app.js", roots), null);
  assert.equal(resolvePath("/modules/viewer/../../secret.js", roots), null);
  assert.equal(resolvePath("/a%5c..%5csecret.js", roots), null);
  assert.equal(resolvePath("/%E0", roots), null);
});

test("project paths stay inside the folder", () => {
  assert.equal(projectPath("/p", "/p/styles/a.fsty"), "styles/a.fsty");
  assert.equal(projectPath("/p", "/q/a.fol"), null);
  assert.equal(projectPath("/p", "/p"), null);
  assert.equal(diskPath("/p", "styles/a.fsty"), join("/p", "styles", "a.fsty"));
  assert.equal(diskPath("/p", "../a.fol"), null);
  assert.equal(diskPath("/p", "a//b"), null);
  assert.equal(skipped(".git/config"), true);
  assert.equal(skipped("node_modules/x/a.fol"), true);
  assert.equal(skipped("main.fol"), false);
  assert.equal(skipped("assets/.hidden.png"), true);
});

test("a folder is read, written and watched", async () => {
  const root = await mkdtemp(join(tmpdir(), "studio-test-"));
  try {
    await writeFile(join(root, "folio.toml"), "[project]\n");
    await mkdir(join(root, "styles"));
    await writeFile(join(root, "styles", "a.fsty"), "p {}\n");
    await mkdir(join(root, ".git"));
    await writeFile(join(root, ".git", "HEAD"), "x");
    // Links inside the folder are followed; one out of it, or back up, is not.
    await symlink(join(root, "styles"), join(root, "linked"));
    await symlink(root, join(root, "styles", "up"));
    const outside = await mkdtemp(join(tmpdir(), "studio-outside-"));
    await writeFile(join(outside, "secret.fol"), "x");
    await symlink(join(outside, "secret.fol"), join(root, "secret.fol"));
    const held = [];
    const files = await readProject(root, held);
    await rm(outside, { recursive: true, force: true });
    assert.deepEqual(files.map((f) => f.path), ["folio.toml", "linked/a.fsty", "styles/a.fsty"]);
    assert.deepEqual(held, ["secret.fol"], "the link out is there, so no new file takes its name");

    const reports = [];
    const changed = new Promise((resolve) => {
      const watcher = new ProjectWatcher(root, (files) => {
        reports.push(files);
        // A report of the writes above alone may come first (#1882).
        if (!files.some((f) => f.path === "main.fol")) return;
        watcher.close();
        resolve();
      });
    });
    await new Promise((r) => setTimeout(r, 50));
    await writeProjectFile(root, "main.fol", new TextEncoder().encode("Hello.\n"));
    await changed;
    assert.equal(await readFile(join(root, "main.fol"), "utf8"), "Hello.\n");
    const paths = reports.flat().map((f) => f.path);
    assert.ok(paths.every((p) => !p.startsWith(".")), "the temporary file is hidden from it");
    await assert.rejects(writeProjectFile(root, "../outside.fol", new Uint8Array()));
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("the watcher reports a file touched while it is read once, as it is then (#1968)", async () => {
  const root = await mkdtemp(join(tmpdir(), "studio-touch-"));
  let watcher = null;
  try {
    await writeFile(join(root, "main.fol"), "one");
    const reports = [];
    const reported = new Promise((resolve) => {
      watcher = new ProjectWatcher(root, (files) => {
        reports.push(...files.filter((f) => f.path === "main.fol").map((f) => new TextDecoder().decode(f.bytes)));
        if (reports.includes("two")) resolve();
      });
    });
    // Touched as the first read of it starts, and written once that ends.
    const flush = watcher.flush.bind(watcher);
    let flushes = 0;
    watcher.flush = async () => {
      const reading = flush();
      if (flushes++ > 0) return reading;
      watcher.touch("main.fol");
      await reading;
      await writeProjectFile(root, "main.fol", new TextEncoder().encode("two"));
      watcher.touch("main.fol");
    };
    watcher.touch("main.fol");
    await reported;
    assert.deepEqual(reports, ["two"]);
  } finally {
    watcher?.close();
    await rm(root, { recursive: true, force: true });
  }
});

test("an export never replaces a file a build reads", async () => {
  const root = await mkdtemp(join(tmpdir(), "studio-output-"));
  try {
    const bytes = new TextEncoder().encode("%PDF-");
    await mkdir(join(root, "data"));
    await writeFile(join(root, "main.fol"), "keep");
    await writeFile(join(root, "data", "marks.csv"), "keep");
    await symlink(join(root, "data"), join(root, "out"), "junction");
    const read = [
      { path: "main.fol", kind: "content" },
      { path: "data/marks.csv", kind: "data" },
      { path: "missing.png", kind: "image" },
    ];
    const refused = async (path, reads, as, list = read) => assert.rejects(writeOutput(root, path, bytes, list),
      { message: `cannot write \`${path}\`: a build reads \`${reads}\` as ${as}` });
    await refused("main.fol", "main.fol", "a content file");
    // In another case, which some file systems take for the same file.
    await refused("Data/Marks.CSV", "data/marks.csv", "a data file");
    // Named by a build, and not there.
    await refused("missing.png", "missing.png", "an image");
    // Through a link to its folder.
    await refused("out/marks.csv", "data/marks.csv", "a data file");
    // Through a link that a build reads (making one to a file takes a
    // privilege on Windows).
    if (process.platform !== "win32") {
      await symlink(join(root, "data", "marks.csv"), join(root, "alias.csv"));
      await refused("data/marks.csv", "alias.csv", "a data file", [{ path: "alias.csv", kind: "data" }]);
    }
    assert.equal(await readFile(join(root, "main.fol"), "utf8"), "keep");
    assert.equal(await readFile(join(root, "data", "marks.csv"), "utf8"), "keep");
    // Anything else is written, its folder made, and written again.
    await writeOutput(root, "new/main.pdf", bytes, read);
    await writeOutput(root, "new/main.pdf", bytes, read);
    assert.equal(await readFile(join(root, "new", "main.pdf"), "utf8"), "%PDF-");
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("a folder holds what is under it, a file system's root too", () => {
  assert.equal(within("/p", "/p"), true);
  assert.equal(within("/p", "/p/a"), true);
  assert.equal(within("/p", "/p/..a"), true);
  assert.equal(within("/p", "/pq"), false);
  assert.equal(within("/p", "/"), false);
  assert.equal(within("/", "/a"), true);
});

test("the watcher does not follow a link out of the folder", async () => {
  const root = await mkdtemp(join(tmpdir(), "studio-watch-"));
  const outside = await mkdtemp(join(tmpdir(), "studio-outside-"));
  try {
    await writeFile(join(outside, "secret.csv"), "x");
    await mkdir(join(root, "data"));
    await writeFile(join(root, "data", "own.csv"), "own");
    const reports = [];
    const changed = new Promise((resolve) => {
      const watcher = new ProjectWatcher(root, (files) => {
        reports.push(...files);
        if (!reports.some((f) => f.path === "last.fol")) return;
        watcher.close();
        resolve();
      });
    });
    await new Promise((r) => setTimeout(r, 50));
    await symlink(join(outside, "secret.csv"), join(root, "file.csv"));
    await symlink(outside, join(root, "folder"));
    // One that stays inside the project is followed, in a new folder too.
    await mkdir(join(root, "new"));
    await symlink(join(root, "data"), join(root, "new", "data"));
    // One back up to the project does not read it all again.
    await symlink(root, join(root, "new", "up"));
    await writeFile(join(root, "last.fol"), "");
    await changed;
    // macOS may still report `data/own.csv`, written just before the watcher
    // started (#1882): a file of the project, which may be heard of twice.
    const read = reports.filter((f) => f.bytes !== null && f.path !== "data/own.csv").map((f) => f.path);
    assert.deepEqual([...new Set(read.filter((p) => p.endsWith(".csv")))], ["new/data/own.csv"]);
  } finally {
    await rm(root, { recursive: true, force: true });
    await rm(outside, { recursive: true, force: true });
  }
});

test("a file deleted while its watched folder is read is left out, and the others are kept (#1859)", async () => {
  const root = await mkdtemp(join(tmpdir(), "studio-vanish-"));
  const read = fsPromises.readFile;
  try {
    await mkdir(join(root, "styles"));
    for (const name of ["a", "b", "c"]) await writeFile(join(root, "styles", `${name}.fsty`), name);
    // `b` goes after its folder was listed, just before it is read.
    fsPromises.readFile = async (file, ...rest) => {
      if (String(file).endsWith("b.fsty")) await rm(file, { force: true });
      return read(file, ...rest);
    };
    syncBuiltinESMExports();
    const styles = join(root, "styles");
    assert.deepEqual((await readProject(styles, undefined, root, true)).map((f) => f.path), ["a.fsty", "c.fsty"]);
    // A project that opens is not watched yet: it does not open without the file.
    await writeFile(join(styles, "b.fsty"), "b");
    await assert.rejects(readProject(root), { code: "ENOENT" });
  } finally {
    fsPromises.readFile = read;
    syncBuiltinESMExports();
    await rm(root, { recursive: true, force: true });
  }
});

test("a template is written as folio new writes one, or not at all (#160)", async () => {
  const dir = await mkdtemp(join(tmpdir(), "studio-template-"));
  const files = [
    { path: "folio.toml", text: "a" },
    { path: "main.fol", text: "b" },
    { path: "styles/exam.fsty", text: "c" },
  ];
  try {
    // A link on the way would lead outside the folder: nothing is written.
    const outside = join(dir, "outside");
    const project = join(dir, "project");
    await mkdir(outside);
    await mkdir(project);
    await symlink(outside, join(project, "styles"));
    assert.match(await writeTemplate(project, files), /is not a folder/u);
    await assert.rejects(readFile(join(project, "folio.toml")));
    await rm(join(project, "styles"));

    // A file in the place of a folder deeper on the way: nothing is written.
    const failing = [...files.slice(0, 2), { path: "deep/x/y.fsty", text: "d" }];
    await writeFile(join(project, "deep"), "in the way");
    assert.match(await writeTemplate(project, failing), /is not a folder/u);
    await assert.rejects(readFile(join(project, "main.fol")));
    await rm(join(project, "deep"));

    await writeFile(join(project, "plan.txt"), "mine");
    assert.equal(await writeTemplate(project, files), null);
    assert.equal(await readFile(join(project, "styles/exam.fsty"), "utf8"), "c");
    assert.equal(await readFile(join(project, "plan.txt"), "utf8"), "mine");
    // A folder not made yet is made.
    assert.equal(await writeTemplate(join(dir, "new/exam"), files), null);
    assert.equal(await readFile(join(dir, "new/exam/main.fol"), "utf8"), "b");
    // Again: the folder holds a project.
    assert.match(await writeTemplate(project, files), /already holds folio\.toml, main\.fol, styles\/exam\.fsty/u);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("a file is renamed in one step, never over another (#1568)", async () => {
  const root = await mkdtemp(join(tmpdir(), "studio-rename-"));
  try {
    await writeFile(join(root, "notes.fol"), "Notes.\n");
    await writeFile(join(root, "other.fol"), "Other.\n");
    await renameProjectFile(root, "notes.fol", "parts/Notes.fol");
    assert.equal(await readFile(join(root, "parts", "Notes.fol"), "utf8"), "Notes.\n");
    await assert.rejects(readFile(join(root, "notes.fol")));
    // A change of case alone keeps the file, whether the file system folds case or not.
    await renameProjectFile(root, "parts/Notes.fol", "parts/notes.fol");
    assert.equal(await readFile(join(root, "parts", "notes.fol"), "utf8"), "Notes.\n");
    await assert.rejects(renameProjectFile(root, "parts/notes.fol", "other.fol"), /there already/);
    assert.equal(await readFile(join(root, "other.fol"), "utf8"), "Other.\n");
    assert.equal(await readFile(join(root, "parts", "notes.fol"), "utf8"), "Notes.\n");
    // A new file is made only where none is.
    await createProjectFile(root, "styles/new.fsty", new TextEncoder().encode("p {}\n"));
    assert.equal(await readFile(join(root, "styles", "new.fsty"), "utf8"), "p {}\n");
    await assert.rejects(createProjectFile(root, "other.fol", new Uint8Array()), /there already/);
    assert.equal(await readFile(join(root, "other.fol"), "utf8"), "Other.\n");
    // Two hard links to one file are two files: neither replaces the other.
    await link(join(root, "other.fol"), join(root, "same.fol"));
    await assert.rejects(renameProjectFile(root, "other.fol", "same.fol"), /there already/);
    // Nothing is made or moved through a link out of the folder.
    const outside = await mkdtemp(join(tmpdir(), "studio-outside-"));
    await symlink(outside, join(root, "out"));
    await assert.rejects(createProjectFile(root, "out/x.fsty", new Uint8Array()), /outside the project/);
    await assert.rejects(renameProjectFile(root, "other.fol", "out/other.fol"), /outside the project/);
    assert.deepEqual(await readdir(outside), []);
    // Nor is a save or an export written there, or a file there moved in
    // or removed (#166): the project's `[output] path` may name the link.
    await writeFile(join(outside, "theirs.pdf"), "theirs");
    await assert.rejects(writeProjectFile(root, "out/theirs.pdf", new Uint8Array()), /outside the project/);
    await assert.rejects(writeProjectFile(root, "out/new/a.pdf", new Uint8Array()), /outside the project/);
    // Links at the names a save's temporary file may take are left alone.
    const planted = [];
    for (let n = 1; n <= 200; n++) {
      planted.push(symlink(join(outside, "theirs.pdf"), join(root, `.last.fol.folio-${process.pid}-${n}.tmp`)));
    }
    await Promise.all(planted);
    await writeProjectFile(root, "last.fol", new TextEncoder().encode("mine"));
    assert.equal(await readFile(join(root, "last.fol"), "utf8"), "mine");
    assert.equal(await readFile(join(outside, "theirs.pdf"), "utf8"), "theirs");
    await assert.rejects(renameProjectFile(root, "out/theirs.pdf", "mine.pdf"), /outside the project/);
    await assert.rejects(renameProjectFile(root, "gone/a.fsty", "b.fsty"));
    await assert.rejects(readdir(join(root, "gone")));
    await assert.rejects(removeProjectFile(root, "out/theirs.pdf"), /outside the project/);
    assert.deepEqual(await readdir(outside), ["theirs.pdf"]);
    assert.equal(await readFile(join(outside, "theirs.pdf"), "utf8"), "theirs");
    // A link that stays in the folder is followed, and a file whose folder
    // is gone is removed already.
    await symlink(join(root, "styles"), join(root, "looks"));
    await writeProjectFile(root, "looks/a.fsty", new TextEncoder().encode("a"));
    assert.equal(await readFile(join(root, "styles", "a.fsty"), "utf8"), "a");
    await removeProjectFile(root, "looks/a.fsty");
    await assert.rejects(readFile(join(root, "styles", "a.fsty")));
    await removeProjectFile(root, "gone/a.fsty");
    await rm(outside, { recursive: true, force: true });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
