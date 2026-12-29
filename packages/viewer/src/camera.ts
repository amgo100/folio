// A camera's live picture over the box a `#camera` keeps on a slide (SPEC
// §13.10): the picture itself, the choice of camera, and what stands in the
// box while there is none. The stream goes to the `<video>` and nowhere
// else: nothing is recorded or sent, and no sound is asked for.

import type { EmbedFactory, EmbedView } from "./embeds.ts";

/** What a `#camera` says of itself. */
export interface CameraFields {
  /** Part of the name of the camera to show, or null for the one last chosen. */
  device: string | null;
  /** Whether left and right are swapped, as in a mirror. */
  mirror: boolean;
  /** Whether the picture fills its box and is cut to it, or is shown whole. */
  crop: boolean;
  /** What the camera shows, for a screen reader. */
  alt: string;
}

/** A camera of this computer. Its label is empty until the window may use cameras. */
export interface Camera {
  id: string;
  label: string;
}

const STYLE = `
:host { display: block; position: relative; overflow: hidden; background: #111; color: #fff;
  font: 16px/1.4 system-ui, sans-serif; container-type: size; }
video { position: absolute; inset: 0; width: 100%; height: 100%; }
video.mirror { transform: scaleX(-1); }
[hidden] { display: none !important; }
.notice { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center;
  justify-content: center; gap: 0.6em; padding: 0.6em; text-align: center; font-size: clamp(9px, 5cqmin, 24px); }
.notice p { margin: 0; }
.bar { position: absolute; right: 8px; bottom: 8px; max-width: calc(100% - 16px); opacity: 0; transition: opacity 0.15s; }
:host(:hover) .bar, .bar:focus-within, .bar.needed { opacity: 1; }
select, button { font: inherit; font-size: 14px; max-width: 100%; padding: 4px 8px; color: #fff;
  background: rgba(20, 20, 20, 0.85); border: 1px solid #aaa; border-radius: 4px; }
select:focus-visible, button:focus-visible { outline: 2px solid #fff; outline-offset: 1px; }
`;

/** A camera chosen by hand. */
export interface Choice extends Camera {
  /** Whether it was chosen while the camera the document names was missing, and gives way to it. */
  standIn?: boolean;
}

/** Whether `camera` is one that `device` names. */
const isNamed = (camera: Camera, device: string | null): boolean => {
  const wanted = device?.trim().toLowerCase();
  return !!wanted && camera.label.toLowerCase().includes(wanted);
};

/** The places of the cameras a window shows now, by the key of the first of their `device`. */
const taken = new Map<string, Set<number>>();

/** The camera last shown at a place of this window: one shown for want of a choice is not swapped for another. */
const lastShown = new Map<string, Camera>();

/**
 * The camera to show of those there are: the one chosen by hand, else the
 * first whose name holds `device`, else, where nobody named or chose one, the
 * first. A camera named or chosen and not there gives null: another one, such
 * as the laptop's own, might show what it was not meant to.
 */
export function pickCamera(cameras: readonly Camera[], device: string | null, chosen: Choice | null): Camera | null {
  // By name where the id is another's: a browser may give each window ids
  // of its own.
  const kept = chosen && (cameras.find((c) => c.id === chosen.id)
    ?? cameras.find((c) => c.label !== "" && c.label === chosen.label));
  const named = cameras.find((c) => isNamed(c, device));
  if (kept && !(chosen.standIn && named)) return kept;
  if (named) return named;
  return device?.trim() || chosen ? null : cameras[0] ?? null;
}

/** What to say where a camera could not be opened. */
export function cameraProblem(error: unknown): string {
  switch ((error as { name?: string } | null)?.name) {
    case "NotAllowedError":
    case "SecurityError":
      return "This window may not use the camera. Allow it in the browser's or the system's settings.";
    case "NotFoundError":
    case "OverconstrainedError":
      return "No camera is connected.";
    case "NotReadableError":
    case "AbortError":
      return "The camera could not be started. Another program may be using it.";
    default:
      return "The camera could not be started.";
  }
}

function stop(stream: MediaStream | null): void {
  for (const track of stream?.getTracks() ?? []) track.stop();
}

/** Whether a list is open; where the browser cannot tell, it is taken to be. */
function isOpen(select: HTMLSelectElement): boolean {
  try {
    return select.matches(":open");
  } catch {
    return true;
  }
}

/** The embed of kind `camera`. It reports nothing. */
export const cameraEmbed: EmbedFactory = (fields) => new CameraView({
  device: typeof fields.device === "string" ? fields.device : null,
  mirror: fields.mirror === true,
  crop: fields.crop === true,
  alt: typeof fields.alt === "string" ? fields.alt : "",
});

/** A camera's picture, on from the start until `dispose`, but while it is held. */
export class CameraView implements EmbedView {
  readonly element: HTMLElement;
  readonly #video: HTMLVideoElement;
  readonly #notice: HTMLDivElement;
  readonly #text: HTMLParagraphElement;
  readonly #retry: HTMLButtonElement;
  readonly #bar: HTMLDivElement;
  readonly #select: HTMLSelectElement;
  readonly #device: string | null;
  #stream: MediaStream | null = null;
  /** The camera shown. */
  #current: string | null = null;
  /** The camera chosen in this window. */
  #choice: Choice | null = null;
  /**
   * Where the camera chosen is kept, which every window of the origin
   * reads: by its `device`, and among several of one on the slide, by which
   * it is of them.
   */
  readonly #key: string;
  readonly #release: () => void;
  /** The cameras last listed. */
  #known: readonly Camera[] = [];
  /** Counts the starts and stops, so that one overtaken leaves no camera on. */
  #run = 0;
  #paused = false;
  /** Whether the list has the focus from a press, not from Tab. */
  #pressed = false;
  #disposed = false;

  constructor(fields: CameraFields) {
    this.#device = fields.device;
    const base = `folio-camera:${(fields.device ?? "").trim().toLowerCase()}`;
    const places = taken.get(base) ?? new Set<number>();
    taken.set(base, places);
    let place = 0;
    while (places.has(place)) place += 1;
    places.add(place);
    this.#release = () => places.delete(place);
    this.#key = place === 0 ? base : `${base}#${place + 1}`;
    this.element = document.createElement("div");
    this.element.className = "folio-camera";
    const root = this.element.attachShadow({ mode: "open" });
    // Built through the object model: `folio present`'s policy lets no
    // <style> element through.
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(STYLE);
    root.adoptedStyleSheets = [sheet];
    this.#video = document.createElement("video");
    this.#video.muted = true;
    this.#video.autoplay = true;
    this.#video.playsInline = true;
    this.#video.disablePictureInPicture = true;
    this.#video.setAttribute("role", "img");
    this.#video.setAttribute("aria-label", fields.alt);
    this.#video.classList.toggle("mirror", fields.mirror);
    this.#video.style.objectFit = fields.crop ? "cover" : "contain";
    this.#notice = document.createElement("div");
    this.#notice.className = "notice";
    this.#text = document.createElement("p");
    this.#text.setAttribute("role", "status");
    this.#retry = document.createElement("button");
    this.#retry.type = "button";
    this.#retry.textContent = "Try again";
    this.#notice.append(this.#text, this.#retry);
    this.#bar = document.createElement("div");
    this.#bar.className = "bar";
    this.#select = document.createElement("select");
    this.#select.setAttribute("aria-label", "Camera");
    this.#bar.append(this.#select);
    root.append(this.#video, this.#notice, this.#bar);

    this.#retry.addEventListener("click", () => {
      this.#retry.blur();
      void this.#start();
    });
    this.#select.addEventListener("change", () => {
      this.#choose(this.#select.value);
      // The keys go back to the deck.
      this.#select.blur();
    });
    this.#select.addEventListener("pointerdown", () => { this.#pressed = true; });
    this.#select.addEventListener("blur", () => { this.#pressed = false; });
    // What the controls take must not also move the deck.
    for (const control of [this.#retry, this.#select] as HTMLElement[]) {
      for (const kind of ["pointerdown", "pointerup", "click"]) {
        control.addEventListener(kind, (event) => event.stopPropagation());
      }
      control.addEventListener("keydown", (event: KeyboardEvent) => {
        // A list closed on the camera already shown reports no change: the
        // next key is the deck's again.
        if (control === this.#select && this.#pressed && !isOpen(this.#select)) {
          control.blur();
          event.preventDefault();
          return;
        }
        if (event.key === "Escape") control.blur();
        // A list finds a camera by the letters typed, and moves by many keys.
        const own = control === this.#select ? event.key !== "Tab" : ["Escape", "Enter", " "].includes(event.key);
        if (own) event.stopPropagation();
      });
    }
    navigator.mediaDevices?.addEventListener("devicechange", this.#onDevices);
    window.addEventListener("storage", this.#onStorage);
    void this.#start();
  }

  /** The name of the camera shown, or null while none is. */
  get camera(): string | null {
    return this.#stream?.getVideoTracks()[0]?.label ?? null;
  }

  /** What the box says in place of a picture, or null while it shows one. */
  get notice(): string | null {
    return this.#notice.hidden ? null : this.#text.textContent;
  }

  /** A camera has no states. */
  update(): void {}

  /** Switches the camera off while the screen is blank, and on again. */
  pause(paused: boolean): void {
    if (paused === this.#paused) return;
    this.#paused = paused;
    if (paused) this.#stop();
    else void this.#start();
  }

  /** Switches the camera off for good. */
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#release();
    this.#stop();
    navigator.mediaDevices?.removeEventListener("devicechange", this.#onDevices);
    window.removeEventListener("storage", this.#onStorage);
  }

  #stop(): void {
    this.#run += 1;
    stop(this.#stream);
    this.#stream = null;
    this.#current = null;
    this.#video.srcObject = null;
  }

  async #start(): Promise<void> {
    this.#stop();
    if (this.#paused || this.#disposed) return;
    const device = this.#device;
    const run = this.#run;
    const over = () => run !== this.#run;
    this.#say("Starting the camera…", false);
    // Only a secure page has them: the app's own, https and 127.0.0.1.
    const media = navigator.mediaDevices as MediaDevices | undefined;
    if (!media?.getUserMedia) {
      this.#say("This window cannot use a camera.", false);
      return;
    }
    let stream: MediaStream | null = null;
    try {
      let cameras = await this.#cameras();
      if (over()) return;
      // Cameras have no names until the window may use one: the first is
      // opened to ask, and shown only if it turns out to be the one wanted.
      if (!cameras.some((c) => c.label)) {
        let failure: unknown = null;
        stream = await this.#open(null).catch((error) => {
          failure = error;
          return null;
        });
        cameras = await this.#cameras();
        if (over()) return stop(stream);
        // The first may be busy and the one wanted free, once they have names.
        if (failure !== null && !cameras.some((c) => c.label)) throw failure;
      }
      let chosen: Choice | null = this.#chosen();
      if (!chosen && !device?.trim()) {
        // The one the browser gave, which its prompt may have let the
        // presenter pick.
        const given = stream?.getVideoTracks()[0]?.getSettings().deviceId;
        chosen = cameras.find((c) => c.id === given) ?? null;
      }
      const camera = pickCamera(cameras, device, chosen);
      if (!camera) {
        stop(stream);
        this.#list(cameras, null);
        const missing = device?.trim() || chosen?.label;
        this.#say(cameras.length > 0 && missing
          ? `No camera named “${missing}” is connected.` : "No camera is connected.", true);
        return;
      }
      if (stream?.getVideoTracks()[0]?.getSettings().deviceId !== camera.id) {
        stop(stream);
        stream = null;
        stream = await this.#open(camera.id);
        if (over()) return stop(stream);
      }
      this.#stream = stream;
      this.#current = camera.id;
      lastShown.set(this.#key, camera);
      this.#list(cameras, camera.id);
      // Unplugged, or taken away in the browser's settings.
      stream!.getVideoTracks()[0]?.addEventListener("ended", () => {
        if (!over()) void this.#start();
      });
      this.#video.srcObject = stream;
      this.#notice.hidden = true;
      this.#bar.classList.remove("needed");
    } catch (error) {
      stop(stream);
      if (over()) return;
      this.#say(cameraProblem(error), true);
      const cameras = await this.#cameras().catch(() => []);
      if (!over()) this.#list(cameras, null);
    }
  }

  #open(id: string | null): Promise<MediaStream> {
    return navigator.mediaDevices.getUserMedia({
      audio: false,
      video: { width: { ideal: 1920 }, height: { ideal: 1080 }, ...(id === null ? {} : { deviceId: { exact: id } }) },
    });
  }

  async #cameras(): Promise<Camera[]> {
    const devices = await navigator.mediaDevices.enumerateDevices();
    return devices.filter((d) => d.kind === "videoinput").map((d) => ({ id: d.deviceId, label: d.label }));
  }

  #say(text: string, retry: boolean): void {
    this.#text.textContent = text;
    this.#retry.hidden = !retry;
    this.#notice.hidden = false;
  }

  /** The cameras to choose from, `shown` selected; nothing where there is no choice. */
  #list(cameras: readonly Camera[], shown: string | null): void {
    this.#known = cameras;
    const named = cameras.filter((c) => c.id !== "");
    const options = named.map((camera, i) => {
      const option = document.createElement("option");
      option.value = camera.id;
      option.textContent = camera.label || `Camera ${i + 1}`;
      return option;
    });
    if (shown === null) {
      const option = document.createElement("option");
      option.value = "";
      option.textContent = "Choose a camera";
      option.disabled = true;
      options.unshift(option);
    }
    this.#select.replaceChildren(...options);
    this.#select.value = shown ?? "";
    this.#bar.hidden = named.length < (shown === null ? 1 : 2);
    this.#bar.classList.toggle("needed", shown === null);
  }

  /** The camera last chosen by hand for this place, in any window of the origin, else the one last shown there. */
  #chosen(): Camera | null {
    try {
      const kept = JSON.parse(localStorage.getItem(this.#key) ?? "null");
      if (typeof kept?.id === "string" && typeof kept.label === "string") return kept;
    } catch {
      // A page without storage forgets the choice.
    }
    return this.#choice ?? lastShown.get(this.#key) ?? null;
  }

  #choose(id: string): void {
    const label = this.#select.selectedOptions[0]?.textContent ?? "";
    const standIn = !!this.#device?.trim() && !this.#known.some((c) => isNamed(c, this.#device));
    this.#choice = { id, label, standIn };
    try {
      localStorage.setItem(this.#key, JSON.stringify(this.#choice));
    } catch {
      // As above.
    }
    void this.#start();
  }

  /** The other window of the presentation chose a camera: this one shows it too. */
  readonly #onStorage = (event: StorageEvent): void => {
    if (event.key !== this.#key) return;
    if (event.newValue !== null) void this.#start();
  };

  /** A camera came or went. */
  readonly #onDevices = (): void => {
    if (this.#paused || this.#disposed) return;
    if (!this.#stream) {
      void this.#start();
      return;
    }
    const current = this.#current;
    void this.#cameras().then((cameras) => {
      if (!this.#stream || this.#current !== current) return;
      // The one shown may be gone, or the one it stands in for back.
      if (pickCamera(cameras, this.#device, this.#chosen())?.id !== current) void this.#start();
      else this.#list(cameras, current);
    });
  };
}
