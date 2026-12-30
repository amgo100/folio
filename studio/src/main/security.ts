// Folio Studio's security settings (SPEC §12.4, §14.3): context isolation,
// a sandboxed renderer without Node, a strict content security policy, no
// remote content but the players of online videos on slides, and external links opened in the system browser. The
// smoke test (`smoke.ts`) checks each of them in a running window.

import { join, normalize, sep } from "node:path";
import type { Session, WebContents, WebFrameMain, WebPreferences } from "electron";

/** The scheme the app's own pages and scripts are served on (`protocol.ts`). */
export const SCHEME = "folio-studio";
/** The origin of the app's pages. */
export const ORIGIN = `${SCHEME}://app`;

/**
 * The pages an audience window may show in a slide: the players of the
 * `media` component's online videos (SPEC §13.10), as `folio present`'s does.
 */
export const PLAYERS = ["https://www.youtube-nocookie.com", "https://player.vimeo.com"];

/**
 * How Studio names itself to YouTube, which plays a video only for a page
 * that says where it is: an app's pages have no address on the web, so an
 * app gives its identifier (`electron-builder.yml`) as one.
 */
const REFERER = "https://org.folio.studio/";

/**
 * The policy of every page the app serves: its own scripts and styles,
 * images it makes from bytes (figures as blob URLs), and nothing else; no
 * inline script, no network, no frames, no plugins.
 */
export const CSP = [
  "default-src 'none'",
  "script-src 'self'",
  // The shared modules' web components style their shadow roots with
  // <style> elements, which only 'unsafe-inline' lets through; scripts stay
  // limited to the app's own files.
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' blob:",
  "connect-src 'none'",
  // The interface's own fonts (`renderer/fonts`, #1567).
  "font-src 'self'",
  "object-src 'none'",
  "media-src 'none'",
  "frame-src 'none'",
  "worker-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
].join("; ");

/** The policy of the page at a URL path: a presentation's may show the players. */
export function policyOf(path: string): string {
  return path === "/present.html" ? CSP.replace("frame-src 'none'", `frame-src ${PLAYERS.join(" ")}`) : CSP;
}

/** The web preferences of every window: a sandboxed renderer without Node. */
export function webPreferences(preload: string): WebPreferences {
  return {
    preload,
    contextIsolation: true,
    sandbox: true,
    nodeIntegration: false,
    nodeIntegrationInWorker: false,
    nodeIntegrationInSubFrames: false,
    webSecurity: true,
    allowRunningInsecureContent: false,
    webviewTag: false,
    experimentalFeatures: false,
    navigateOnDragDrop: false,
    spellcheck: false,
    safeDialogs: true,
  };
}

/**
 * The file a URL path names under `roots`: `/modules/<name>/…` under the
 * shared module `<name>`'s directory, anything else under the renderer's.
 * `null` for a path that would leave its directory.
 */
export function resolvePath(path: string, roots: { renderer: string; modules: Record<string, string> }):
  string | null {
  let base = roots.renderer;
  let rest: string;
  try {
    rest = decodeURIComponent(path).replace(/^\/+/, "");
  } catch {
    return null;
  }
  const module = rest.match(/^modules\/([a-z]+)\/(.*)$/);
  if (module) {
    const name = module[1]!;
    if (!Object.hasOwn(roots.modules, name)) return null;
    base = roots.modules[name]!;
    rest = module[2]!;
  }
  if (rest === "") rest = "index.html";
  if (rest.includes("\\") || rest.includes("\0")) return null;
  if (rest.split("/").some((part) => part === ".." || part === "." || part === "")) return null;
  const file = normalize(join(base, rest));
  return file.startsWith(normalize(base) + sep) ? file : null;
}

/** Whether a URL is one of the app's own pages or resources. */
export function isAppUrl(url: string): boolean {
  try {
    // By scheme and host: outside Chromium, which knows the scheme as a
    // standard one, a URL of an unknown scheme has no origin.
    const parsed = new URL(url);
    return parsed.protocol === `${SCHEME}:` && parsed.host === "app";
  } catch {
    return false;
  }
}

/** Whether a URL may be opened in the system browser. */
export function isExternalUrl(url: string): boolean {
  try {
    return ["http:", "https:", "mailto:"].includes(new URL(url).protocol);
  } catch {
    return false;
  }
}

/**
 * Requests a renderer may make: the app's scheme, and the blob and data
 * URLs a page makes of bytes it has. Everything else (the network, files)
 * is cancelled before it starts.
 */
export function isAllowedRequest(url: string): boolean {
  try {
    const { protocol } = new URL(url);
    return protocol === `${SCHEME}:` || protocol === "blob:" || protocol === "data:"
      || protocol === "devtools:";
  } catch {
    return false;
  }
}

/** The frame a request comes from, as far as `isPlayerRequest` reads it. */
type Asking = Pick<WebFrameMain, "url"> & { parent: Asking | null };

/**
 * Whether a request is a video's player's: a player's page that a
 * presentation's page shows in a frame, or what such a frame asks for over
 * HTTPS. The frames that the page shows itself are the players' alone, by
 * its policy and here; those in them are the players' own.
 */
export function isPlayerRequest(url: string, resourceType: string, frame: Asking | null | undefined): boolean {
  if (!frame?.parent || !URL.canParse(url)) return false;
  let page = frame.parent;
  while (page.parent) page = page.parent;
  if (!isAppUrl(page.url) || new URL(page.url).pathname !== "/present.html") return false;
  const { protocol, origin } = new URL(url);
  if (resourceType === "subFrame" && !frame.parent.parent) return PLAYERS.includes(origin);
  return protocol === "https:";
}

/** What asks for a permission: the page, and for `media` what it would use. */
export interface PermissionAsker {
  url: string | undefined;
  media: readonly (string | undefined)[];
}

/**
 * Whether a renderer has a permission: to put text on the clipboard, as a
 * copy does whose text the pages show a moment later than the keys, to fill
 * the screen, as a video's player does, and in a presentation's windows to
 * show a camera's picture, never to listen.
 */
export function isAllowedPermission(permission: string, asker?: PermissionAsker): boolean {
  if (permission === "clipboard-sanitized-write" || permission === "fullscreen") return true;
  if (permission !== "media" || !asker?.url || !isAppUrl(asker.url)) return false;
  return new URL(asker.url).pathname === "/present.html"
    && asker.media.length > 0 && asker.media.every((kind) => kind === "video");
}

/**
 * Denies every other permission and every request off the app's scheme in a
 * session, but a video's player's. `systemAllowsCamera` asks the system for a camera it guards itself.
 */
export function hardenSession(session: Session, systemAllowsCamera: () => Promise<boolean>): void {
  session.setPermissionRequestHandler((_contents, permission, callback, details) => {
    const media = "mediaTypes" in details ? details.mediaTypes ?? [] : [];
    const allowed = isAllowedPermission(permission, { url: details.requestingUrl, media });
    if (!allowed || permission !== "media") callback(allowed);
    else void systemAllowsCamera().then(callback, () => callback(false));
  });
  session.setPermissionCheckHandler((_contents, permission, _origin, details) =>
    isAllowedPermission(permission, { url: details.requestingUrl, media: [details.mediaType] }));
  session.setDevicePermissionHandler(() => false);
  session.webRequest.onBeforeRequest((details, callback) => {
    callback({
      cancel: !isAllowedRequest(details.url) && !isPlayerRequest(details.url, details.resourceType, details.frame),
    });
  });
  session.webRequest.onBeforeSendHeaders({ urls: PLAYERS.map((origin) => `${origin}/*`) }, (details, callback) => {
    const { requestHeaders } = details;
    if (details.resourceType === "subFrame") requestHeaders.Referer = REFERER;
    callback({ requestHeaders });
  });
  session.on("will-download", (event) => event.preventDefault());
  // Chromium's spell checker would download its dictionaries from Google;
  // Folio's runs in the core process (SPEC §12.4). Off, and should it ask
  // anyway, asking the app's scheme, which has none.
  session.setSpellCheckerEnabled(false);
  session.setSpellCheckerDictionaryDownloadURL(`${ORIGIN}/no-dictionaries/`);
}

/**
 * Keeps a window's contents on the app's pages: no navigation away, no new
 * windows, no `<webview>`; links to the web open in the system browser
 * through `openExternal`.
 */
export function guardContents(contents: WebContents, openExternal: (url: string) => void): void {
  contents.setWindowOpenHandler(({ url }) => {
    if (isExternalUrl(url)) openExternal(url);
    return { action: "deny" };
  });
  contents.on("will-navigate", (event, url) => {
    if (isAppUrl(url)) return;
    event.preventDefault();
    if (isExternalUrl(url)) openExternal(url);
  });
  contents.on("will-redirect", (event, url) => {
    if (!isAppUrl(url)) event.preventDefault();
  });
  contents.on("will-attach-webview", (event) => event.preventDefault());
}
