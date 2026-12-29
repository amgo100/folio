// Presentation mode's windows (SPEC §12.4, #154): Studio presents the
// variant its window shows as `folio present` does, with an audience
// window, full screen on a second display where there is one, and a
// presenter window with the current and next step, the speaker notes and
// the clock. Each window gets two ports to the core process, one to the
// session controller and one for its glyphs; closing either window, or
// Escape in it, ends the presentation.

import { BrowserWindow, MessageChannelMain, screen, type MessagePortMain } from "electron";

import type { MainMessage, SlideStep } from "../shared/messages.ts";
import { ORIGIN, webPreferences } from "./security.js";

type Role = "audience" | "presenter";

/** The windows of the presentation running, if one runs. */
export class PresentWindows {
  private windows = new Map<Role, BrowserWindow>();
  /** The id of the presentation running, which the core's messages name. */
  private id = 0;
  /** Told once the presentation running has ended. */
  private onEnd: (() => void) | null = null;
  private readonly preload: string;
  private readonly toCore: (message: MainMessage, ports: MessagePortMain[]) => void;
  private readonly show: boolean;

  constructor(preload: string, toCore: (message: MainMessage, ports: MessagePortMain[]) => void, show = true) {
    this.preload = preload;
    this.toCore = toCore;
    this.show = show;
  }

  /** Whether a presentation runs. */
  get running(): boolean {
    return this.windows.size > 0;
  }

  /** The window of a role, for tests. */
  window(role: Role): BrowserWindow | null {
    return this.windows.get(role) ?? null;
  }

  /**
   * Presents `variant`, ending a presentation that runs. `onEnd` is told
   * once this one has ended, unless another took its place.
   */
  start(variant: string | null, start: SlideStep | null = null, onEnd: (() => void) | null = null): void {
    this.onEnd = null;
    this.end();
    this.onEnd = onEnd;
    this.id += 1;
    const displays = screen.getAllDisplays();
    const primary = screen.getPrimaryDisplay();
    const other = displays.find((d) => d.id !== primary.id);
    // The presenter first, so that on one display the audience is in front.
    this.open("presenter", variant, start, primary.workArea, false);
    this.open("audience", variant, start, (other ?? primary).bounds, true);
  }

  /** The core ended presentation `id`: its windows close, where it is the one running. */
  ended(id: number): void {
    if (id === this.id) this.end();
  }

  /** Ends the presentation: both windows close. */
  end(): void {
    const windows = [...this.windows.values()];
    if (windows.length > 0) this.toCore({ type: "present-end", id: this.id }, []);
    this.windows.clear();
    for (const w of windows) if (!w.isDestroyed()) w.close();
    const told = this.onEnd;
    this.onEnd = null;
    told?.();
  }

  /** Whether `contents` is a presentation window's. */
  owns(contents: Electron.WebContents): boolean {
    return [...this.windows.values()].some((w) => !w.isDestroyed() && w.webContents === contents);
  }

  private open(role: Role, variant: string | null, start: SlideStep | null, area: Electron.Rectangle,
    fullScreen: boolean): void {
    const window = new BrowserWindow({
      x: area.x,
      y: area.y,
      width: fullScreen ? area.width : Math.min(1200, area.width),
      height: fullScreen ? area.height : Math.min(800, area.height),
      show: this.show,
      fullscreen: fullScreen && this.show,
      autoHideMenuBar: true,
      title: role === "audience" ? "Folio Studio — Audience" : "Folio Studio — Presenter",
      backgroundColor: role === "audience" ? "#000000" : "#1e1e1e",
      // A video that a step or the presenter's window starts plays in the
      // audience's, though nobody pressed anything there.
      webPreferences: { ...webPreferences(this.preload), autoplayPolicy: "no-user-gesture-required" },
    });
    window.setMenuBarVisibility(false);
    this.windows.set(role, window);
    window.on("closed", () => {
      // One window closed ends the presentation.
      if (this.windows.get(role) === window) this.end();
    });
    window.webContents.once("did-finish-load", () => {
      if (window.isDestroyed()) return;
      const control = new MessageChannelMain();
      const calls = new MessageChannelMain();
      this.toCore({ type: "present", id: this.id, role, variant, start }, [control.port1, calls.port1]);
      window.webContents.postMessage("studio:present-ports", role, [control.port2, calls.port2]);
    });
    void window.loadURL(`${ORIGIN}/present.html?role=${role}`);
  }
}

