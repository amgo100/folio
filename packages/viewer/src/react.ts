// A thin React wrapper of `<folio-page>`. It takes React as an argument, so
// that the package depends on no version of it.

import { defineFolioPage, type FolioPageElement, PAINTED_EVENT } from "./element.js";
import type { Painted } from "./page.js";

/** The props of the React `FolioPage`. */
export interface FolioPageProps {
  /** The port of the core that sends this page's lists. */
  port?: MessagePort | null;
  /** Called after each paint. */
  onPainted?: (painted: Painted) => void;
  className?: string;
  style?: unknown;
}

/** The parts of React the wrapper uses. */
export interface ReactLike {
  createElement(type: string, props: Record<string, unknown>): unknown;
  useRef<T>(initial: T): { current: T };
  useEffect(effect: () => void | (() => void), deps: unknown[]): void;
}

/** Makes the `FolioPage` component for a copy of React. */
export function createFolioPage(React: ReactLike): (props: FolioPageProps) => unknown {
  defineFolioPage();
  return function FolioPage(props: FolioPageProps) {
    const ref = React.useRef<FolioPageElement | null>(null);
    React.useEffect(() => {
      if (ref.current) ref.current.port = props.port ?? null;
    }, [props.port]);
    React.useEffect(() => {
      const el = ref.current;
      const handler = props.onPainted;
      if (!el || !handler) return;
      const listener = (e: Event) => handler((e as CustomEvent<Painted>).detail);
      el.addEventListener(PAINTED_EVENT, listener);
      return () => el.removeEventListener(PAINTED_EVENT, listener);
    }, [props.onPainted]);
    return React.createElement("folio-page", { ref, class: props.className, style: props.style });
  };
}
