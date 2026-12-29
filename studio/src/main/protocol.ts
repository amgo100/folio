// The app's own scheme (`folio-studio://app/`): the renderer's page, its
// scripts and the shared modules it imports, read from the build's
// directories, each answer carrying the content security policy. Nothing
// is served from outside those directories.

import { readFile } from "node:fs/promises";
import { extname } from "node:path";
import { protocol, type Session } from "electron";

import { policyOf, resolvePath, SCHEME } from "./security.js";

const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
};

/** Registers the scheme as a standard, secure one; before the app is ready. */
export function registerScheme(): void {
  protocol.registerSchemesAsPrivileged([
    { scheme: SCHEME, privileges: { standard: true, secure: true } },
  ]);
}

/** Serves the app's files on the scheme in a session. */
export function serveApp(session: Session, roots: { renderer: string; modules: Record<string, string> }): void {
  session.protocol.handle(SCHEME, async (request) => {
    const url = new URL(request.url);
    const file = url.host === "app" ? resolvePath(url.pathname, roots) : null;
    const type = file ? TYPES[extname(file)] : undefined;
    if (!file || !type) return new Response("not found", { status: 404 });
    try {
      const bytes = await readFile(file);
      return new Response(bytes, {
        headers: {
          "content-type": type,
          "content-security-policy": policyOf(url.pathname),
          "x-content-type-options": "nosniff",
          "cache-control": "no-store",
        },
      });
    } catch {
      return new Response("not found", { status: 404 });
    }
  });
}
