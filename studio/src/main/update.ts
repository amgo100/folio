// Updates of an installed Studio (#158, #1541; docs/studio-packaging.md):
// electron-updater reads the latest GitHub release of the repository that
// app-update.yml names (electron-builder.yml's `publish`) and downloads a
// newer version in the background. Before it may be installed, the
// download is checked against its release signature (`update-verify.ts`):
// only then is it installed when the app quits, with a system
// notification. Nothing happens in a build run from the checkout, on
// macOS until the app is signed (Squirrel.Mac refuses an unsigned
// update), while Studio trusts no release key, or with
// FOLIO_STUDIO_UPDATES=off.

import { app, net, Notification } from "electron";
import { readFile } from "node:fs/promises";

import { RELEASE_KEYS, vetUpdate } from "./update-verify.js";

/** What electron-updater reports of a downloaded update. */
interface Downloaded {
  version: string;
  downloadedFile: string;
}

/** What Studio uses of electron-updater's `autoUpdater`. */
interface AutoUpdater {
  logger: unknown;
  autoDownload: boolean;
  autoInstallOnAppQuit: boolean;
  on(event: "error", listener: (e: Error) => void): unknown;
  on(event: "update-downloaded", listener: (info: Downloaded) => void): unknown;
  checkForUpdates(): Promise<unknown>;
  /** Runs the downloaded installer, as electron-updater's own quit handler does. */
  install(isSilent?: boolean, isForceRunAfter?: boolean): boolean;
}

/** Whether this run checks for updates. */
export function updatesEnabled(): boolean {
  return app.isPackaged
    && process.platform !== "darwin"
    && process.env.FOLIO_STUDIO_UPDATES !== "off"
    && RELEASE_KEYS.length > 0;
}

/** The text at a URL, through Electron's network stack (the system's proxy settings). */
async function fetchText(url: string): Promise<string> {
  const response = await net.fetch(url, { redirect: "follow" });
  if (!response.ok) throw new Error(`${response.status} ${response.statusText} from ${url}`);
  return response.text();
}

/** Checks for a newer release once; a failure (offline, no release yet, a refused update) is logged, never shown. */
export async function checkForUpdates(): Promise<void> {
  if (!updatesEnabled()) return;
  const warn = (e: unknown) => console.warn(`update check failed: ${e instanceof Error ? e.message : String(e)}`);
  let autoUpdater: AutoUpdater;
  try {
    // Loaded only here, so a run from the checkout never reads it; named
    // through a variable, as its declarations need @types/semver.
    const name = "electron-updater";
    autoUpdater = ((await import(name)) as { default: { autoUpdater: AutoUpdater } }).default.autoUpdater;
  } catch (e) {
    warn(e);
    return;
  }
  autoUpdater.logger = null;
  autoUpdater.autoDownload = true;
  // electron-updater's own quit handler would install a download as soon
  // as it lands: it is never added, and the update is installed on quit
  // by Studio's handler below once its signature is checked.
  autoUpdater.autoInstallOnAppQuit = false;
  // Every failure, the download's after the check too, is an error event;
  // the check's own rejection is the same error.
  autoUpdater.on("error", warn);
  autoUpdater.on("update-downloaded", (info) => {
    vetUpdate(info.version, info.downloadedFile, { keys: RELEASE_KEYS, read: (file) => readFile(file), fetchText })
      .then((refused) => {
        if (refused !== null) {
          console.warn(`update ${info.version} refused: ${refused}`);
          return;
        }
        // As electron-updater's handler: silently, on a clean quit only.
        app.once("quit", (_event, exitCode) => {
          if (exitCode === 0) autoUpdater.install(true, false);
        });
        if (Notification.isSupported()) {
          new Notification({
            title: "Folio Studio update ready",
            body: `Version ${info.version} will be installed when Studio quits.`,
          }).show();
        }
      })
      .catch(warn);
  });
  await autoUpdater.checkForUpdates().catch(() => {});
}
