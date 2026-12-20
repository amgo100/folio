// The Definitions panel (SPEC §12.4, #160): the `#let` constants,
// formulas and functions written at the top level of a project's content
// files, as a headless model on an `EditorSession` of @folio/editor. It
// lists each definition with its parameters, its expression as written,
// what a value evaluates to and how often its name is read, and sets,
// adds and removes definitions by editing the source through the
// session, so each change is an undo step like any other edit, and a
// teacher keeps a lesson's formulas without opening the source.
//
// The core answers each change with the replacement of the file's text
// that makes it (`Project.definitionEdit` in `folio-node`), refusing
// what the file would not read back as written.

import type { EditorSession } from "@folio/editor";
import { Model } from "./models.ts";
import { makeChange, message, type StyleChange } from "./style.ts";

/** A top-level definition, as the core lists it. */
export interface LetDefinition {
  /** The content file. */
  path: string;
  name: string;
  /** A function's parameters as written between its parentheses; null for a value. */
  params: string | null;
  /** The expression, or a function's body, as written. */
  expr: string;
  /** The bytes of its binding, from `let` to its expression's end: `start` is its key. */
  start: number;
  end: number;
  exprStart: number;
  exprEnd: number;
  /** What a value evaluates to, as `repr` writes it. */
  value: string | null;
  /** How many times the content files read its name. */
  uses: number;
}

/** A change to the definitions. */
export type DefinitionChange =
  | { kind: "set"; path: string; start: number; params?: string | null; expr: string }
  | { kind: "add"; path: string; name: string; params?: string | null; expr: string }
  | { kind: "remove"; path: string; start: number };

type Maybe<T> = T | Promise<T>;

/** What the Definitions panel needs of a core. */
export interface DefinitionsCore {
  /** The definitions, values as the build of `variant` and `version` evaluates them. */
  definitions(variant: string | null, version: string | null): Maybe<LetDefinition[]>;
  /** The change that makes a change to them. */
  edit(change: DefinitionChange): Maybe<StyleChange>;
}

/** The parts of `folio-node`'s `Project` (API 0.2.34) the Definitions panel uses. */
export interface AddonDefinitionsProject {
  definitions(variant: string | null, version: string | null): unknown;
  definitionEdit(change: DefinitionChange): unknown;
}

/** The Definitions panel's core on a `folio-node` `Project`. */
export function addonDefinitionsCore(project: AddonDefinitionsProject): DefinitionsCore {
  return {
    definitions: (variant, version) => project.definitions(variant, version) as LetDefinition[],
    edit: (change) => project.definitionEdit(change) as StyleChange,
  };
}

/** What a definition is set to, or a new one written as. */
export interface DefinitionDraft {
  /** A function's parameters (empty for a function of none); null for a value. */
  params: string | null;
  expr: string;
}

/**
 * The key of a definition that lasts across edits before it: its file,
 * name and how many of that name come before it, with what it was written
 * as when the key was made (`start`, `params`, `expr`), which tell twins of
 * one name apart after a reading the panel has not had yet.
 */
export interface DefinitionKey {
  path: string; name: string; nth: number;
  start?: number; params?: string | null; expr?: string;
}

/** The definitions of a project, by file, kept as its sources change. */
export class DefinitionsPanel extends Model {
  /** Every definition, the entry file's first. */
  definitions: LetDefinition[] = [];
  /** Why the last change or reading failed, until the next succeeds. */
  error: string | null = null;
  /** Whether `error` is a reading's, which the next reading that succeeds clears. */
  private readFailed = false;
  /** The definition being edited, and what it is being set to, kept across redraws. */
  editing: { key: DefinitionKey; draft: DefinitionDraft } | null = null;
  /** A new definition being written, and the file it goes in. */
  adding: { path: string; name: string; draft: DefinitionDraft } | null = null;
  /** The file new definitions go in while none is listed: the entry file. */
  readonly entry: string | null;
  private variantShown: string | null;
  private versionShown: string | null;
  private readonly session: EditorSession;
  private readonly core: DefinitionsCore;
  private readonly unsubscribe: () => void;
  private chain: Promise<unknown> = Promise.resolve();
  /** A reading after edits, waiting for them to pause. */
  private pending: ReturnType<typeof setTimeout> | null = null;
  /** How long edits pause before the definitions are read again, in ms. */
  private readonly delay: number;
  /** Called with each failure of a call to the core or the session. */
  onError: (error: unknown) => void = (error) => console.error(error);

  /**
   * `delay`: how long edits of the sources pause before the definitions
   * are read again (300 ms by default, as the editor lays pages out after
   * typing), so that typing on the pages never waits on the evaluation
   * that reading takes. `entry`: the file a panel offers to define in
   * while none holds a definition.
   */
  constructor(session: EditorSession, core: DefinitionsCore,
    options: { variant?: string | null; version?: string | null; delay?: number; entry?: string | null } = {}) {
    super();
    this.session = session;
    this.core = core;
    this.variantShown = options.variant ?? null;
    this.versionShown = options.version ?? null;
    this.delay = options.delay ?? 300;
    this.entry = options.entry ?? null;
    this.unsubscribe = session.subscribe((change) => {
      // A value can read a data file or another file the session does not
      // hold, and a reload or an external change lays the pages out again:
      // any edit or new layout reads the definitions again.
      if (change.kind === "text" || change.kind === "layout") this.textChanged();
    });
  }

  /** The variant whose evaluation gives the values. */
  get variant(): string | null {
    return this.variantShown;
  }

  set variant(variant: string | null) {
    this.show(variant, this.versionShown);
  }

  /** The version of a shuffled paper whose evaluation gives the values. */
  get version(): string | null {
    return this.versionShown;
  }

  /** Values as the build of `variant` and `version` evaluates them. */
  show(variant: string | null, version: string | null): void {
    if (variant === this.variantShown && version === this.versionShown) return;
    this.variantShown = variant;
    this.versionShown = version;
    void this.refresh();
  }

  /** The files that hold definitions, in the order listed, with theirs. */
  get files(): { path: string; definitions: LetDefinition[] }[] {
    const out: { path: string; definitions: LetDefinition[] }[] = [];
    for (const d of this.definitions) {
      const last = out[out.length - 1];
      if (last?.path === d.path) last.definitions.push(d);
      else out.push({ path: d.path, definitions: [d] });
    }
    return out;
  }

  /** A definition's key. */
  keyOf(definition: LetDefinition): DefinitionKey {
    const nth = this.definitions.filter((d) => d.path === definition.path && d.name === definition.name
      && d.start < definition.start).length;
    return { path: definition.path, name: definition.name, nth,
      start: definition.start, params: definition.params, expr: definition.expr };
  }

  /**
   * The definition a key names among `among`: the only one of its name,
   * else of those still written as the key recorded the one nearest where
   * it stood, else the `nth`.
   */
  find(key: DefinitionKey, among: LetDefinition[] = this.definitions): LetDefinition | null {
    const same = among.filter((d) => d.path === key.path && d.name === key.name);
    if (same.length <= 1 || key.expr === undefined) return same[same.length === 1 ? 0 : key.nth] ?? null;
    const written = same.filter((d) => d.expr === key.expr && d.params === key.params);
    if (written.length === 0) return same[key.nth] ?? null;
    const at = key.start ?? 0;
    return written.reduce((best, d) => Math.abs(d.start - at) < Math.abs(best.start - at) ? d : best);
  }

  /** Reads the definitions again. */
  refresh(): Promise<void> {
    return this.queue(() => this.reload());
  }

  /** Starts editing a definition, from what it is now. */
  startEdit(definition: LetDefinition): void {
    this.editing = { key: this.keyOf(definition), draft: { params: definition.params, expr: definition.expr } };
    this.adding = null;
    this.changed();
  }

  /** Starts writing a new definition in a file. */
  startAdd(path: string, func = false): void {
    this.adding = { path, name: "", draft: { params: func ? "x" : null, expr: "" } };
    this.editing = null;
    this.changed();
  }

  /** Stops editing or adding, keeping nothing. */
  cancel(): void {
    this.editing = null;
    this.adding = null;
    this.changed();
  }

  /** Sets the definition being edited to its draft; whether it was made. */
  async commitEdit(): Promise<boolean> {
    const editing = this.editing;
    if (editing === null) return false;
    const made = await this.set(editing.key, editing.draft);
    if (made && this.editing === editing) {
      this.editing = null;
      this.changed();
    }
    return made;
  }

  /** Writes the new definition; whether it was made. */
  async commitAdd(): Promise<boolean> {
    const adding = this.adding;
    if (adding === null) return false;
    const made = await this.add(adding.path, adding.name, adding.draft);
    if (made && this.adding === adding) {
      this.adding = null;
      this.changed();
    }
    return made;
  }

  /** Sets a definition's parameters and expression; whether it was made. */
  set(key: DefinitionKey, draft: DefinitionDraft): Promise<boolean> {
    return this.change(`Set ${key.name}`, key.path, (now) => {
      const found = this.find(key, now);
      if (found === null) throw new Error(`${key.name} is no longer defined`);
      return { kind: "set", path: key.path, start: found.start, params: paramsOf(draft), expr: draft.expr };
    });
  }

  /** Adds a definition to a file; whether it was made. */
  add(path: string, name: string, draft: DefinitionDraft): Promise<boolean> {
    return this.change(`Define ${name.trim()}`, path, () =>
      ({ kind: "add", path, name: name.trim(), params: paramsOf(draft), expr: draft.expr }));
  }

  /** Removes a definition; whether it was made. */
  remove(key: DefinitionKey): Promise<boolean> {
    return this.change(`Remove ${key.name}`, key.path, (now) => {
      const found = this.find(key, now);
      if (found === null) throw new Error(`${key.name} is no longer defined`);
      return { kind: "remove", path: key.path, start: found.start };
    });
  }

  /** Stops following the session. */
  dispose(): void {
    this.unsubscribe();
    if (this.pending !== null) clearTimeout(this.pending);
    this.pending = null;
  }

  /** Reads the definitions again once edits pause, once for edits that come together. */
  private textChanged(): void {
    if (this.pending !== null) clearTimeout(this.pending);
    this.pending = setTimeout(() => {
      this.pending = null;
      void this.queue(() => this.reload());
    }, this.delay);
  }

  /**
   * Makes a change once the session's edits before it reach the core, as
   * an undo step of its own. Definitions are keyed by bytes, which edits
   * move, so `make` is given them as they are now.
   */
  private change(label: string, path: string, make: (now: LetDefinition[]) => DefinitionChange): Promise<boolean> {
    return this.queue(async () => {
      try {
        for (let tries = 0; tries < 8; tries++) {
          await this.session.drained();
          const against = this.session.text(path) ?? (await this.session.load(path));
          const now = await this.core.definitions(this.variantShown, this.versionShown);
          const answer = await this.core.edit(make(now));
          // Made against the text the session holds, with no edit of its
          // own waiting; else asked again.
          if (this.session.busy || this.session.text(path) !== against) continue;
          if (answer.files.length > 0 && !(await makeChange(this.session, answer, label))) {
            throw new Error(`${label}: the editor refused the edit`);
          }
          this.error = null;
          this.readFailed = false;
          await this.reload();
          return true;
        }
        throw new Error(`${label}: the source kept changing`);
      } catch (error) {
        this.error = message(error);
        this.readFailed = false;
        this.changed();
        return false;
      }
    });
  }

  private async reload(): Promise<void> {
    try {
      this.definitions = await this.core.definitions(this.variantShown, this.versionShown);
      // A reading that failed before is past.
      if (this.readFailed) this.error = null;
      this.readFailed = false;
    } catch (error) {
      this.error = message(error);
      this.readFailed = true;
    }
    this.changed();
  }

  /** Runs calls one after another, so each sees the one before. */
  private queue<T>(task: () => Promise<T>): Promise<T> {
    const run = this.chain.then(task, task);
    this.chain = run.catch((error) => this.onError(error));
    return run;
  }
}

/** A draft's parameters as a change gives them: null for a value, empty for a function of none. */
function paramsOf(draft: DefinitionDraft): string | null {
  return draft.params === null ? null : draft.params.trim();
}

/** How a definition reads: `g = 9.81`, `height(x, u: 1) = …`. */
export function definitionText(definition: { name: string; params: string | null; expr: string }): string {
  const head = definition.params === null ? definition.name : `${definition.name}(${definition.params})`;
  return `${head} = ${definition.expr}`;
}

/** Whether a value's evaluation says more than its expression: `19.62` for `g * 2`. */
export function showsValue(definition: LetDefinition): boolean {
  return definition.value !== null && definition.value.trim() !== definition.expr.trim();
}
