// A project folder as the main process holds it (SPEC §12.4): its files
// read for the core process, changes on disk reported to it, and the files
// a save writes. The core process classifies the files as a folder's are
// (hidden files and the builds' outputs are not read); here only what no
// project reads is left out: hidden directories, `node_modules` and files
// too large to be sources.

import { type FSWatcher, watch } from "node:fs";
import { link, lstat, mkdir, readdir, readFile, realpath, rename, rm, rmdir, stat, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, sep } from "node:path";

import type { ProjectFile } from "../shared/messages.js";

/** The largest file read into the core process, in bytes. */
export const MAX_FILE = 64 * 1024 * 1024;
/** How long the watcher waits for a burst of changes to end, in ms. */
export const SETTLE = 100;

/** Whether a project path is one the main process leaves out. */
export function skipped(path: string): boolean {
  const parts = path.split("/");
  return parts.some((part, i) => (part.startsWith(".") && part.length > 1)
    || (i < parts.length - 1 && part === "node_modules"));
}

/** A path on disk as a project path, `/` between parts; null outside the root. */
export function projectPath(root: string, file: string): string | null {
  const rel = relative(root, file);
  if (rel === "" || rel.startsWith("..") || rel.includes(`..${sep}`)) return null;
  return rel.split(sep).join("/");
}

/** A project path on disk under `root`; null for one that would leave it. */
export function diskPath(root: string, path: string): string | null {
  const parts = path.split("/");
  if (parts.some((p) => p === "" || p === "." || p === "..") || path.includes("\\")) return null;
  return join(root, ...parts);
}

/** Whether a real path is a real folder or inside it, a drive's root among them. */
export function within(folder: string, target: string): boolean {
  const rel = relative(folder, target);
  return !isAbsolute(rel) && rel !== ".." && !rel.startsWith(`..${sep}`);
}

/**
 * Every file of a project folder, by project path, in a stable order.
 * Links are followed where they stay inside the folder, as Folio's loader
 * follows them, except a link to a directory the walk is inside of. The
 * paths of what is left out but there (a file over `MAX_FILE`, a link out
 * of the folder) go into `held`, where one is given. `root` may be a
 * folder inside the project's, which `project` names: links may lead
 * anywhere in that. With `watched`, a file or folder that goes while the
 * folder is read is left out (#1859): the watcher hears of it if it comes
 * back. Without it, as when a project opens, the read fails.
 */
export async function readProject(root: string, held?: string[], project = root, watched = false): Promise<ProjectFile[]> {
  const out: ProjectFile[] = [];
  const real = await realpath(project);
  const inside = (target: string) => within(real, target);
  // The real directories the walk is inside of, so that a link back up ends.
  const walking = new Set<string>();
  for (let at = root; at !== project; at = dirname(at)) walking.add(await realpath(dirname(at)));
  const walk = async (dir: string) => {
    const target = await realpath(dir);
    if (walking.has(target)) return;
    walking.add(target);
    const entries = await readdir(dir, { withFileTypes: true });
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      const file = join(dir, entry.name);
      const path = projectPath(root, file);
      if (path === null || skipped(path)) continue;
      let directory = entry.isDirectory();
      let plain = entry.isFile();
      if (entry.isSymbolicLink()) {
        try {
          if (!inside(await realpath(file))) {
            held?.push(path);
            continue;
          }
          const info = await stat(file);
          directory = info.isDirectory();
          plain = info.isFile();
        } catch {
          continue;
        }
      }
      try {
        if (directory) await walk(file);
        else if (plain && (await stat(file)).size <= MAX_FILE) {
          out.push({ path, bytes: new Uint8Array(await readFile(file)) });
        } else if (plain) {
          held?.push(path);
        }
      } catch (e) {
        if (!watched || (e as NodeJS.ErrnoException).code !== "ENOENT") throw e;
      }
    }
    walking.delete(target);
  };
  await walk(root);
  return out;
}

/**
 * Watches a project folder, reporting the files that changed after each
 * burst of changes settles: their bytes, or null for a file that is gone.
 */
export class ProjectWatcher {
  private watcher: FSWatcher | null;
  private pending = new Set<string>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  // Flushes one after another, so a slow read never reports older bytes
  // after a later flush reported newer ones.
  private flushing: Promise<void> = Promise.resolve();

  /**
   * Watches `root`; `onError` hears of a watcher that failed (the folder
   * gone, the system out of watches), which then stops.
   */
  private readonly root: string;
  private readonly report: (files: { path: string; bytes: Uint8Array | null }[]) => void;
  private readonly onError: (problem: string) => void;

  constructor(root: string, report: (files: { path: string; bytes: Uint8Array | null }[]) => void,
    onError: (problem: string) => void = () => {}) {
    this.root = root;
    this.report = report;
    this.onError = onError;
    this.watcher = watch(root, { recursive: true }, (_event, name) => {
      if (!name) return;
      const path = projectPath(root, join(root, name.toString()));
      if (path === null || skipped(path)) return;
      this.touch(path);
    });
    this.watcher.on("error", (e) => {
      this.close();
      onError(`The project folder is no longer watched: ${e.message}`);
    });
  }

  /**
   * Reads a file again once the burst of changes it is part of settles.
   * What a read under way has of it is older, and is not reported.
   */
  touch(path: string): void {
    if (!this.watcher) return;
    this.pending.add(path);
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      this.flushing = this.flushing.then(() => this.flush()).catch((e: unknown) => {
        this.onError(`A change in the project folder was not read: ${e instanceof Error ? e.message : String(e)}`);
      });
    }, SETTLE);
  }

  close(): void {
    this.watcher?.close();
    this.watcher = null;
    if (this.timer) clearTimeout(this.timer);
  }

  private async flush(): Promise<void> {
    const paths = [...this.pending].sort();
    this.pending.clear();
    const files: { path: string; bytes: Uint8Array | null }[] = [];
    for (const path of paths) {
      const file = diskPath(this.root, path);
      if (!file) continue;
      try {
        // A link that leads out of the project is left out, as when it is
        // opened: gone, for what stood there before.
        if (!within(await realpath(this.root), await realpath(file))) {
          files.push({ path, bytes: null });
          continue;
        }
        const info = await stat(file);
        if (info.isDirectory()) {
          // A directory that appeared: its files, as a fresh read finds them.
          for (const inner of await readProject(file, undefined, this.root, true)) {
            files.push({ path: `${path}/${inner.path}`, bytes: inner.bytes });
          }
        } else if (!(await readdir(dirname(file))).some((n) => n.normalize("NFC") === basename(file).normalize("NFC"))) {
          // Found under another case of its name, on a file system that
          // folds case: by this name it is gone (a rename of case).
          files.push({ path, bytes: null });
        } else if (info.isFile() && info.size <= MAX_FILE) {
          files.push({ path, bytes: new Uint8Array(await readFile(file)) });
        }
      } catch {
        files.push({ path, bytes: null });
      }
      if (!this.watcher) return;
    }
    // One that changed while these were read is read again by the next flush.
    const latest = files.filter((f) => !this.pending.has(f.path));
    if (latest.length > 0 && this.watcher) this.report(latest);
  }
}

let written = 0;

/**
 * Writes a file a save or an export made, through a hidden temporary file
 * beside it, which the watcher leaves out. Refused where a link on the way
 * leads out of the project's folder, as `folio build` refuses its outputs
 * there: the project names where its builds write (`[output] path`), and
 * may be someone else's. A link at the file itself is replaced.
 */
export async function writeProjectFile(root: string, path: string, bytes: Uint8Array): Promise<void> {
  const file = diskPath(root, path);
  if (!file) throw new Error(`not a path in the project: ${path}`);
  await folderInside(root, file);
  for (;;) {
    const temporary = join(dirname(file), `.${basename(file)}.folio-${process.pid}-${++written}.tmp`);
    try {
      // Only a new file: a link planted at the name is not followed.
      await writeFile(temporary, bytes, { flag: "wx" });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "EEXIST") continue;
      await rm(temporary, { force: true }).catch(() => {});
      throw error;
    }
    try {
      return await rename(temporary, file);
    } catch (error) {
      // An autosave tries again and again: it leaves no copy each time.
      await rm(temporary, { force: true }).catch(() => {});
      throw error;
    }
  }
}

/** Why an autosave did not write a file: it changed on disk since it was last read. */
export class ChangedOnDisk extends Error {}

/**
 * Writes a file an autosave made (#2033), as `writeProjectFile` does, but
 * only over what the file was last known to hold (`over`, null for no
 * file): the watcher may not have told of a change yet.
 */
export async function autosaveProjectFile(root: string, path: string, bytes: Uint8Array, over: Uint8Array | null): Promise<void> {
  const file = diskPath(root, path);
  if (!file) throw new Error(`not a path in the project: ${path}`);
  const held = await readFile(file).catch((e: NodeJS.ErrnoException) => {
    if (e.code === "ENOENT") return null;
    throw e;
  });
  if (held === null ? over !== null : !held.equals(bytes) && !(over !== null && held.equals(over))) {
    throw new ChangedOnDisk(`${path} changed on disk`);
  }
  await writeProjectFile(root, path, bytes);
}

/** What a build reads a file as, by folio-node's kinds, in the command line's words. */
const READ_AS: Record<string, string> = {
  content: "a content file", stylesheet: "a stylesheet", data: "a data file", image: "an image", template: "an Office template",
};

/**
 * Writes a build's output as `writeProjectFile` does, but never over a file
 * that a build reads or tries to read (`read`), as `folio build` refuses it
 * (#1826): by its path, whatever its case, or on disk, through a link on
 * the way or as the target of a link that a build reads.
 */
export async function writeOutput(root: string, path: string, bytes: Uint8Array,
  read: { path: string; kind: string }[]): Promise<void> {
  const file = diskPath(root, path);
  if (!file) throw new Error(`not a path in the project: ${path}`);
  const folded = (p: string) => p.normalize("NFC").toLowerCase();
  // Where a file's name stands, through the links to its folder; null
  // where the folder is not there.
  const place = (p: string) => realpath(dirname(p)).then((dir) => folded(join(dir, basename(p))), () => null);
  const output = await place(file);
  for (const { path: other, kind } of read) {
    let same = folded(other) === folded(path);
    const source = diskPath(root, other);
    if (!same && output !== null && source) {
      const target = await realpath(source).then(folded, () => null);
      same = target === output || await place(source) === output;
    }
    if (same) throw new Error(`cannot write \`${path}\`: a build reads \`${other}\` as ${READ_AS[kind] ?? "a file"}`);
  }
  await writeProjectFile(root, path, bytes);
}

/**
 * Refuses a file of the project whose folder a link on the way leads out
 * of the project's, as reads refuse it. A folder that is not there is one
 * inside the last on the way that is.
 */
async function checkInside(root: string, file: string): Promise<void> {
  const real = await realpath(root);
  // The nearest folder on the way that is there, through its links.
  let at = dirname(file);
  while (at !== root && !(await lstat(at).then(() => true, () => false))) at = dirname(at);
  const reached = await realpath(at);
  if (!within(real, reached)) throw new Error(`${relative(root, file)} would be outside the project`);
}

/** Where a file goes: its folder made, and refused outside the project (`checkInside`). */
async function folderInside(root: string, file: string): Promise<void> {
  await checkInside(root, file);
  await mkdir(dirname(file), { recursive: true });
}

/**
 * Makes a new file of the project (#1568), never replacing one there:
 * created only where nothing has its name (case folded too, where the
 * file system folds it).
 */
export async function createProjectFile(root: string, path: string, bytes: Uint8Array): Promise<void> {
  const file = diskPath(root, path);
  if (!file) throw new Error(`not a path in the project: ${path}`);
  await folderInside(root, file);
  try {
    await writeFile(file, bytes, { flag: "wx" });
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === "EEXIST") throw new Error(`${path} is there already`);
    throw e;
  }
}

/**
 * Moves a file of the project to another path (#1568) in one step, its
 * folders made. Never replaces another file: a file at `to` is refused
 * unless it is `from` itself, as a change of case alone names it on a file
 * system that folds case.
 */
export async function renameProjectFile(root: string, from: string, to: string): Promise<void> {
  const source = diskPath(root, from);
  const target = diskPath(root, to);
  if (!source || !target) throw new Error(`not a path in the project: ${source ? to : from}`);
  await checkInside(root, source);
  const refused = () => new Error(`${to} is there already: ${from} was not renamed`);
  const there = await lstat(target).catch(() => null);
  const self = await lstat(source);
  if (there) {
    // Only the file itself, by another case of its name: not another hard
    // link to it, which a rename would leave.
    const sameName = from.normalize("NFC").toLowerCase() === to.normalize("NFC").toLowerCase();
    if (!sameName || there.ino !== self.ino || there.dev !== self.dev) throw refused();
    await rename(source, target);
    return;
  }
  await folderInside(root, target);
  // A link fails where a file came in the meantime, which a rename would
  // replace; then the old name goes. Where the file system has no links,
  // and for a link (which `link` may follow), a rename.
  if (self.isSymbolicLink()) {
    await rename(source, target);
    return;
  }
  try {
    await link(source, target);
  } catch (e) {
    const code = (e as NodeJS.ErrnoException).code;
    if (code === "EEXIST") throw refused();
    if (code !== "EPERM" && code !== "ENOTSUP" && code !== "ENOSYS" && code !== "EXDEV") throw e;
    await rename(source, target);
    return;
  }
  await rm(source);
}

/** Removes a file of the project, not one a link on the way leads out to. */
export async function removeProjectFile(root: string, path: string): Promise<void> {
  const file = diskPath(root, path);
  if (!file) throw new Error(`not a path in the project: ${path}`);
  await checkInside(root, file);
  await rm(file, { force: true });
}

/**
 * Writes a template's files into a folder (#160), as `folio new` does: the
 * folder may hold other files, but nothing is written when it holds a
 * `folio.toml` or any file the template would write, a file is never
 * replaced, and a folder on the way must be a folder, not a file or a
 * link, so that every file is written inside the folder, or none. When a
 * write fails, what it created is removed. Answers why nothing was
 * written, or null.
 */
export async function writeTemplate(
  root: string, files: { path: string; text: string }[],
): Promise<string | null> {
  // `lstat`, which follows no link: a link at a file's place is taken.
  const kind = async (file: string) => lstat(file).then(
    (info) => (info.isDirectory() ? "directory" : "other"), () => null);
  const disk: { file: string; parts: string[]; text: string }[] = [];
  for (const { path, text } of files) {
    const file = diskPath(root, path);
    if (!file) return `the template writes ${path}, which is not a path in a project`;
    disk.push({ file, parts: path.split("/"), text });
  }
  const taken: string[] = [];
  for (const [i, { file }] of disk.entries()) if (await kind(file) !== null) taken.push(files[i]!.path);
  if (!taken.includes("folio.toml") && await kind(join(root, "folio.toml")) !== null) taken.unshift("folio.toml");
  for (const { parts } of disk) {
    for (let n = 1; n < parts.length; n++) {
      const dir = join(root, ...parts.slice(0, n));
      const found = await kind(dir);
      if (found === null) break;
      if (found !== "directory") return `${dir} is not a folder, so no project was created in ${root}`;
    }
  }
  if (taken.length > 0) {
    return `${root} already holds ${taken.join(", ")}, so no project was created there: choose another folder`;
  }
  const createdDirs: string[] = [];
  const createdFiles: string[] = [];
  try {
    // A folder the dialog was given a new name for (`promptToCreate`) is
    // made here.
    // `stat`, which follows a link: the folder the user chose may be one.
    const top = await stat(root).then((info) => (info.isDirectory() ? "directory" : "other"), () => null);
    if (top === "other") return `${root} is not a folder, so no project was created there`;
    if (top === null) {
      await mkdir(root, { recursive: true });
      createdDirs.push(root);
    }
    for (const { file, parts, text } of disk) {
      for (let n = 1; n < parts.length; n++) {
        const dir = join(root, ...parts.slice(0, n));
        if (await kind(dir) !== null) continue;
        await mkdir(dir);
        createdDirs.push(dir);
      }
      // A file that appeared since the check is not replaced; one this
      // created and could not fill is removed with the rest.
      try {
        await writeFile(file, text, { flag: "wx" });
      } catch (e) {
        if ((e as NodeJS.ErrnoException).code !== "EEXIST") createdFiles.push(file);
        throw e;
      }
      createdFiles.push(file);
    }
  } catch (e) {
    for (const file of createdFiles.reverse()) await rm(file, { force: true }).catch(() => {});
    for (const dir of createdDirs.reverse()) await rmdir(dir).catch(() => {});
    return e instanceof Error ? e.message : String(e);
  }
  return null;
}
