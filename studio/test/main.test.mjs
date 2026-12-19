// The main process's pure parts: the security settings and the app's
// scheme (`security.ts`), and the project folder (`project.ts`).
import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  CSP, isAllowedRequest, isAppUrl, isExternalUrl, ORIGIN, resolvePath, webPreferences,
} from "../dist/main/security.js";
import { diskPath, ProjectWatcher, projectPath, readProject, skipped, writeProjectFile } from "../dist/main/project.js";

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
  assert.doesNotMatch(CSP, /unsafe-eval|https?:/);
  // Only styles may be inline, for the shared modules' shadow roots.
  assert.deepEqual(CSP.split("; ").filter((d) => d.includes("unsafe-inline")), ["style-src 'self' 'unsafe-inline'"]);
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
  assert.equal(resolvePath("/", roots), "/app/renderer/index.html");
  assert.equal(resolvePath("/app.js", roots), "/app/renderer/app.js");
  assert.equal(resolvePath("/modules/viewer/page.js", roots), "/pkg/viewer/page.js");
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
    const files = await readProject(root);
    await rm(outside, { recursive: true, force: true });
    assert.deepEqual(files.map((f) => f.path), ["folio.toml", "linked/a.fsty", "styles/a.fsty"]);

    const reports = [];
    const changed = new Promise((resolve) => {
      const watcher = new ProjectWatcher(root, (files) => {
        reports.push(files);
        watcher.close();
        resolve();
      });
    });
    await new Promise((r) => setTimeout(r, 50));
    await writeProjectFile(root, "main.fol", new TextEncoder().encode("Hello.\n"));
    await changed;
    assert.equal(await readFile(join(root, "main.fol"), "utf8"), "Hello.\n");
    const paths = reports.flat().map((f) => f.path);
    assert.ok(paths.includes("main.fol"), `the watcher reports the write (${paths})`);
    assert.ok(paths.every((p) => !p.startsWith(".")), "the temporary file is hidden from it");
    await assert.rejects(writeProjectFile(root, "../outside.fol", new Uint8Array()));
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
