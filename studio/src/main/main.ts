// The entry of Folio Studio's main process: `electron . [project folder]`.

import { Studio } from "./app.js";
import { checkForUpdates } from "./update.js";

// The arguments that are not switches, after the executable and, when
// Electron runs the app from its folder (`electron . <project>`), the app's.
const args = process.argv.slice(1).filter((a) => !a.startsWith("-")).slice(process.defaultApp ? 1 : 0);
const studio = new Studio({ project: args[0] });
studio.start();
studio.whenReady().then(() => checkForUpdates()).catch((e: unknown) => {
  console.error(e);
  process.exitCode = 1;
});
