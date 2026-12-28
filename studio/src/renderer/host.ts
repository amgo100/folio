// What every part of Folio Studio's window sees of it: the core, the
// project open and the status bar. A part that needs more says so in an
// interface of its own, which extends this one.

import type { EditorSession } from "@folio/editor";
import type { Panels } from "@folio/panels";

import type { ProjectInfo } from "../shared/messages.ts";
import type { StudioClient } from "./client.ts";

export interface WindowHost {
  readonly client: StudioClient;
  readonly info: ProjectInfo | null;
  /** The project's session and panels, null while none is open. */
  readonly session: EditorSession | null;
  readonly panels: Panels | null;
  /** Says a message in the status bar. */
  status(text: string): void;
  /** Says an error there; it can be handed over as a function. */
  readonly failed: (error: unknown) => void;
}
