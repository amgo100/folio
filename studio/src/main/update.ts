// Updates of an installed Studio (#158; docs/studio-packaging.md):
// electron-updater reads the latest GitHub release of the repository that
// app-update.yml names (electron-builder.yml's `publish`), downloads a
// newer version in the background and installs it when the app quits,
// with a system notification. Nothing happens in a build run from the
// checkout, on macOS until the app is signed (Squirrel.Mac refuses an
// unsigned update), or with FOLIO_STUDIO_UPDATES=off.

import { app } from "electron";

/** What Studio uses of electron-updater's `autoUpdater`. */
interface AutoUpdater {
  logger: unknown;
  on(event: "error", listener: (e: Error) => void): unknown;
  checkForUpdatesAndNotify(): Promise<unknown>;
}

/** Whether this run checks for updates. */
export function updatesEnabled(): boolean {
  return app.isPackaged && process.platform !== "darwin" && process.env.FOLIO_STUDIO_UPDATES !== "off";
}

/** Checks for a newer release once; a failure (offline, no release yet) is logged, never shown. */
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
  // Every failure, the download's after the check too, is an error event;
  // the check's own rejection is the same error.
  autoUpdater.on("error", warn);
  await autoUpdater.checkForUpdatesAndNotify().catch(() => {});
}
