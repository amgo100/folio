// A thin React wrapper of `<folio-editor>`. It takes React as an argument,
// so that the package depends on no version of it.

import type { EditEvent } from "./core.ts";
import { defineFolioEditor, EDIT_EVENT, type FolioEditorElement, SELECTION_EVENT } from "./element.ts";
import type { EditorSession } from "./session.ts";

/** The props of the React `FolioEditor`. */
export interface FolioEditorProps {
  /** The session it shows and drives. */
  session: EditorSession | null;
  /** Called after each change of the text, with the editing event. */
  onEdit?: (event: EditEvent) => void;
  /** Called after each move of the caret or the selection. */
  onSelection?: () => void;
  className?: string;
  style?: unknown;
}

/** The parts of React the wrapper uses. */
export interface ReactLike {
  createElement(type: string, props: Record<string, unknown>): unknown;
  useRef<T>(initial: T): { current: T };
  useEffect(effect: () => void | (() => void), deps: unknown[]): void;
}

/** Makes the `FolioEditor` component for a copy of React. */
export function createFolioEditor(React: ReactLike): (props: FolioEditorProps) => unknown {
  defineFolioEditor();
  return function FolioEditor(props: FolioEditorProps) {
    const ref = React.useRef<FolioEditorElement | null>(null);
    React.useEffect(() => {
      const el = ref.current;
      if (el && el.session !== props.session) el.session = props.session;
      return () => {
        if (el) el.session = null;
      };
    }, [props.session]);
    React.useEffect(() => {
      const el = ref.current;
      const onEdit = props.onEdit;
      const onSelection = props.onSelection;
      if (!el) return;
      const edit = (e: Event) => onEdit?.((e as CustomEvent<EditEvent>).detail);
      const selection = () => onSelection?.();
      el.addEventListener(EDIT_EVENT, edit);
      el.addEventListener(SELECTION_EVENT, selection);
      return () => {
        el.removeEventListener(EDIT_EVENT, edit);
        el.removeEventListener(SELECTION_EVENT, selection);
      };
    }, [props.onEdit, props.onSelection]);
    return React.createElement("folio-editor", { ref, class: props.className, style: props.style });
  };
}
