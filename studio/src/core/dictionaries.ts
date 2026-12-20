// Spell checking's dictionaries (SPEC §12.4, D-1587-1). folio-node carries
// none: the core loads those Studio ships into the addon when it starts.
// They come from the folder FOLIO_DICTIONARIES names, else from the first
// `dictionaries` folder beside the addon or in a folder above it: the
// @folio/node package holds one (scripts/addon), and in a checkout it is
// the repository's. Each language is `<name>.aff` with `<name>.dic.zz` or
// `<name>.dic`; the addon reads one the first time text in its language is
// checked, so loading them all costs only reading the files.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

/** What the core calls of folio-node to load dictionaries (API 0.2.47). */
export interface DictionaryAddon {
  loadDictionary?(name: string, aff: Uint8Array, dic: Uint8Array): void;
}

/** The folder of dictionaries for an addon at `addonPath`, or null. */
export function dictionaryFolder(addonPath: string, named = process.env.FOLIO_DICTIONARIES): string | null {
  if (named) return resolve(named);
  for (let dir = dirname(resolve(addonPath)); ; dir = dirname(dir)) {
    const candidate = join(dir, "dictionaries");
    if (affixFiles(candidate).length > 0) return candidate;
    if (dirname(dir) === dir) return null;
  }
}

function affixFiles(folder: string): string[] {
  try {
    return readdirSync(folder).filter((f) => f.endsWith(".aff")).sort();
  } catch {
    return [];
  }
}

/**
 * Loads every dictionary of `folder` into the addon; the names of those
 * loaded. A dictionary that cannot be read is left out with a warning, so
 * that spell checking never stops the core from starting.
 */
export function loadDictionaries(addon: DictionaryAddon, folder: string | null): string[] {
  if (!folder || !addon.loadDictionary) return [];
  const loaded: string[] = [];
  for (const file of affixFiles(folder)) {
    const name = file.slice(0, -".aff".length);
    try {
      const words = [`${name}.dic.zz`, `${name}.dic`].map((f) => join(folder, f)).find((f) => existsSync(f));
      if (!words) throw new Error(`it has no ${name}.dic.zz or ${name}.dic`);
      addon.loadDictionary(name, readFileSync(join(folder, file)), readFileSync(words));
      loaded.push(name);
    } catch (e) {
      console.warn(`Folio Studio: the dictionary ${name} in ${folder} was not loaded: ${e instanceof Error ? e.message : e}`);
    }
  }
  return loaded;
}
