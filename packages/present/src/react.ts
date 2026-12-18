// A thin React wrapper of `<folio-slide>`. It takes React as an argument,
// so that the package depends on no version of it.

import { defineFolioSlide, type FolioSlideElement, type SlideSource } from "./element.ts";
import type { PresentWindow } from "./window.ts";

/** The props of the React `FolioSlide`. */
export interface FolioSlideProps {
  /** The window whose step it shows and whose input it sends. */
  presentWindow: PresentWindow | null;
  /** Where its glyphs and figures come from. */
  source: SlideSource | null;
  /** The window's step, or the next step in a presenter window. */
  show?: "current" | "next";
  /** Whether pointer input goes to the slide's elements. */
  interactive?: boolean;
  /** Whether pointer input moves the presenter's pointer instead. */
  laser?: boolean;
  className?: string;
  style?: unknown;
}

/** The parts of React the wrapper uses. */
export interface ReactLike {
  createElement(type: string, props: Record<string, unknown>): unknown;
  useRef<T>(initial: T): { current: T };
  useEffect(effect: () => void | (() => void), deps: unknown[]): void;
}

/** Makes the `FolioSlide` component for a copy of React. */
export function createFolioSlide(React: ReactLike): (props: FolioSlideProps) => unknown {
  defineFolioSlide();
  return function FolioSlide(props: FolioSlideProps) {
    const ref = React.useRef<FolioSlideElement | null>(null);
    React.useEffect(() => {
      if (ref.current) ref.current.source = props.source;
    }, [props.source]);
    React.useEffect(() => {
      if (ref.current) ref.current.presentWindow = props.presentWindow;
    }, [props.presentWindow]);
    const attributes: Record<string, unknown> = {
      ref,
      show: props.show ?? "current",
      class: props.className,
      style: props.style,
    };
    if (props.interactive) attributes["interactive"] = "";
    if (props.laser) attributes["laser"] = "";
    return React.createElement("folio-slide", attributes);
  };
}
