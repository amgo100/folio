// A thin React wrapper of the panels' web components. It takes React as an
// argument, so that the package depends on no version of it.

import type { Extension } from "@codemirror/state";
import { definePanels, type FolioSourcePaneElement } from "./element.ts";
import { defineLocalFormatting } from "./formatting-element.ts";
import type { LocalFormatting } from "./formatting.ts";
import { defineToolbar } from "./toolbar-element.ts";
import type { Toolbar } from "./toolbar.ts";
import type { Model, Panels } from "./models.ts";

/** The parts of React the wrapper uses. */
export interface ReactLike {
  createElement(type: string, props: Record<string, unknown>): unknown;
  useRef<T>(initial: T): { current: T };
  useEffect(effect: () => void | (() => void), deps: unknown[]): void;
}

/** The props of a panel: the model it draws. */
export interface PanelProps<M extends Model> {
  model: M | null;
  className?: string;
  style?: unknown;
}

/** The props of the source pane. */
export interface SourcePaneProps {
  panels: Panels | null;
  /** The file it shows. */
  path: string | null;
  /** Extensions beside the pane's own, read when the file opens. */
  extensions?: Extension;
  className?: string;
  style?: unknown;
}

/** The React components of the panels, for a copy of React. */
export interface PanelComponents {
  BuildSwitcher: (props: PanelProps<Panels["builds"]>) => unknown;
  Diagnostics: (props: PanelProps<Panels["diagnostics"]>) => unknown;
  Inspector: (props: PanelProps<Panels["inspector"]>) => unknown;
  StylePanel: (props: PanelProps<Panels["styles"]>) => unknown;
  InsertMenu: (props: PanelProps<Panels["insert"]>) => unknown;
  StepStrip: (props: PanelProps<Panels["steps"]>) => unknown;
  /** The semantic toolbar (`<folio-toolbar>`), over a `Toolbar` the host makes. */
  Toolbar: (props: PanelProps<Toolbar>) => unknown;
  /** The local formatting panel (`<folio-local-formatting>`), over a `LocalFormatting` the host makes. */
  LocalFormatting: (props: PanelProps<LocalFormatting>) => unknown;
  SourcePane: (props: SourcePaneProps) => unknown;
}

/** Makes the panels' components for a copy of React. */
export function createPanels(React: ReactLike): PanelComponents {
  definePanels();
  defineToolbar();
  defineLocalFormatting();
  const panel = <M extends Model>(tag: string) => function Panel(props: PanelProps<M>) {
    const ref = React.useRef<(HTMLElement & { model: M | null }) | null>(null);
    React.useEffect(() => {
      const el = ref.current;
      if (el && el.model !== props.model) el.model = props.model;
      return () => {
        if (el) el.model = null;
      };
    }, [props.model]);
    return React.createElement(tag, { ref, class: props.className, style: props.style });
  };
  function SourcePane(props: SourcePaneProps) {
    const ref = React.useRef<FolioSourcePaneElement | null>(null);
    React.useEffect(() => {
      const el = ref.current;
      if (!el) return;
      el.extensions = props.extensions ?? [];
      el.panels = props.panels;
      el.path = props.path;
      return () => {
        el.panels = null;
      };
    }, [props.panels, props.path, props.extensions]);
    return React.createElement("folio-source-pane", { ref, class: props.className, style: props.style });
  }
  return {
    BuildSwitcher: panel("folio-build-switcher"),
    Diagnostics: panel("folio-diagnostics"),
    Inspector: panel("folio-inspector"),
    StylePanel: panel("folio-style-panel"),
    InsertMenu: panel("folio-insert-menu"),
    StepStrip: panel("folio-step-strip"),
    Toolbar: panel<Toolbar>("folio-toolbar"),
    LocalFormatting: panel<LocalFormatting>("folio-local-formatting"),
    SourcePane,
  };
}
