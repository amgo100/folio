// Folio Studio's page (SPEC §12.4, #145): defines the web components, wires
// the title bar's buttons and the main process's calls, and starts the
// window (`window.ts`) once the core process answers. The page runs
// sandboxed, without Node; the main process is reached only through the few
// calls the preload script exposes (`bridge.ts`).

import { defineFolioEditor } from "@folio/editor/element";
import { defineDefinitionsPanel } from "@folio/panels/definitions-element";
import { definePanels } from "@folio/panels/element";
import { defineLocalFormatting } from "@folio/panels/formatting-element";
import { definePageMirror } from "@folio/panels/mirror-element";
import { defineStepEditor } from "@folio/panels/step-element";
import { defineStyleEditors } from "@folio/panels/style-element";
import { defineTargetViews } from "@folio/panels/targets-element";
import { defineToolbar } from "@folio/panels/toolbar-element";

import { corePort } from "./bridge.ts";
import { StudioClient } from "./client.ts";
import { element } from "./dom.ts";
import { NewProjectDialog } from "./new-project.ts";
import type { View } from "./view-modes.ts";
import { StudioWindow } from "./window.ts";

declare global {
  interface Window {
    folioStudio?: StudioWindow;
  }
}

/** Shows Studio's version, commit and system (#2029). */
async function showAbout(): Promise<void> {
  element("about-text").textContent = await window.studio.about();
  element("about-copy").textContent = "Copy";
  element<HTMLDialogElement>("about").showModal();
}

async function main(): Promise<void> {
  defineFolioEditor();
  definePanels();
  defineStyleEditors();
  defineToolbar();
  defineLocalFormatting();
  defineStepEditor();
  defineTargetViews();
  definePageMirror();
  defineDefinitionsPanel();
  // A toolbar button used gives the page the keyboard back, for typing on,
  // as Escape does; Alt+F10 moves the keyboard into the toolbar (#1569).
  // Before the button acts: a list or dialog it opens gives the keyboard
  // back to what had it, and the toolbar draws its buttons anew, so that a
  // button would be gone by then (#2043).
  element("semantic").addEventListener("click", () => element("editor").focus(), { capture: true });
  element("semantic").addEventListener("folio-toolbar-escape", () => element("editor").focus());
  const show = (text: string) => { element("status").textContent = text; };
  // Opening and problems work before the core answers, and without one:
  // a missing core is a problem the main process reports.
  element("open").addEventListener("click", async () => {
    const problem = await window.studio.openProject();
    if (problem) show(problem);
  });
  const newProject = new NewProjectDialog(element<HTMLDialogElement>("new-project"), window.studio, show);
  element("new-project-button").addEventListener("click", () => void newProject.open());
  element("about-close").addEventListener("click", () => element<HTMLDialogElement>("about").close());
  element("about-copy").addEventListener("click", () => {
    // By the selection: the window has no clipboard permission.
    getSelection()?.selectAllChildren(element("about-text"));
    if (document.execCommand("copy")) element("about-copy").textContent = "Copied";
  });
  // Until the window has a core, which About must not wait for: without one
  // it says so.
  let running: StudioWindow | null = null;
  window.studio.onCommand((command) => {
    if (running) running.command(command);
    else if (command === "about") void showAbout();
    else if (command === "new-project") void newProject.open();
  });
  window.studio.onProblem((problem) => (running ? running.problem(problem) : show(problem)));
  window.studio.onPresentationEnded(() => running?.presentationEnded());
  const { problem } = await window.studio.status();
  if (problem) show(problem);
  const studio = new StudioWindow(new StudioClient(await corePort()), corePort,
    { newProject: () => newProject.open(), about: showAbout });
  running = studio;
  document.addEventListener("keydown", (e) => {
    if (e.key !== "F10" || !e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    e.preventDefault();
    studio.commands.focusToolbar();
  }, true);
  window.folioStudio = studio;
  element("save").addEventListener("click", () => void studio.save());
  element("pin-move").addEventListener("click", () => void studio.movePin().catch((e) => show(e instanceof Error ? e.message : String(e))));
  element("zoom-in").addEventListener("click", () => studio.pages.stepZoom(1));
  element("zoom-out").addEventListener("click", () => studio.pages.stepZoom(-1));
  // The view switch: a click or an arrow key chooses a view.
  const views = element("view");
  views.addEventListener("click", (e) => {
    const radio = (e.target as Element).closest<HTMLElement>("[data-view]");
    if (radio) void studio.setView(radio.dataset.view as View);
  });
  views.addEventListener("keydown", (e) => {
    const radios = [...views.querySelectorAll<HTMLButtonElement>("[data-view]")];
    const at = radios.indexOf(document.activeElement as HTMLButtonElement);
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (at < 0 || step === 0 || radios.length < 2) return;
    e.preventDefault();
    const next = radios[(at + step + radios.length) % radios.length]!;
    void studio.setView(next.dataset.view as View).then(() =>
      views.querySelector<HTMLElement>(`[data-view="${next.dataset.view}"]`)?.focus());
  });
  element("search").addEventListener("click", () => studio.openPalette());
  element("present").addEventListener("click", () => studio.command("present"));
  element("export").addEventListener("click", () => studio.command("export"));
  element("problems").addEventListener("click", () => studio.frame.select("dock", "problems", true));
  element("dock-toggle").addEventListener("click", () => studio.commands.toggleDock());
  // Ctrl+` opens and closes the dock where the menu does not take it first.
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.code === "Backquote") {
      e.preventDefault();
      studio.commands.toggleDock();
    }
  });
  element<HTMLSelectElement>("compare").addEventListener("change", (e) =>
    void studio.compareWith((e.target as HTMLSelectElement).value || null));
  window.studio.onFlush((core) => studio.flush(core));
  // A page loaded again leaves its buffers with the core, but not what it
  // has not handed over: that goes first (#2033).
  // A link leads nowhere here (`guardContents`), and is no reload.
  let reloading = false;
  let leading = false;
  (window as unknown as { navigation?: EventTarget }).navigation?.addEventListener("navigate", (e) => {
    leading = (e as Event & { navigationType: string }).navigationType !== "reload";
    setTimeout(() => { leading = false; }, 1000);
  });
  window.addEventListener("beforeunload", (e) => {
    if (reloading || leading || !studio.holding) return;
    e.preventDefault();
    const again = () => {
      reloading = true;
      window.location.reload();
    };
    void Promise.race([studio.flush(), new Promise((r) => setTimeout(r, 5000))]).then(again, again);
  });
  await studio.run();
}

void main();
