// The player of an online video in a live presentation's audience window
// (SPEC §13.10): the site's own player in a frame, told by messages to play
// and to pause, which says what a person does in it. The core gives the
// site and the video's id, never an address: the address is made here, and
// no other site's page can be shown.
//
// Both sites publish their players' messages through a script of their own
// (YouTube's IFrame API, Vimeo's player.js), which a window's policy keeps
// out; the messages are few, so they are spoken here.

import type { EmbedFields, EmbedView } from "./embeds.ts";

/** What a player is doing, as a video's element knows it. */
type Playing = "playing" | "paused" | "ended";

/** What a player says: that it takes commands, what it does now, where it is. */
interface Said {
  ready?: boolean;
  /** That it has only now loaded: what it was told before may be lost. */
  loaded?: boolean;
  playing?: Playing;
  /** That it loads the video to play on. */
  buffering?: boolean;
  /** In seconds. */
  time?: number;
}

/** How a site's player is shown and spoken to. */
interface Site {
  origin: string;
  /** The page of the player for a video that starts `from` seconds in. */
  address(id: string, key: string | null, from: number): string;
  /** Asks the player whether it is there: sent until it answers. */
  hello: unknown;
  /** Sent once it answers. */
  greeting: unknown[];
  play: unknown[];
  pause: unknown[];
  seek(time: number): unknown[];
  heard(message: Record<string, unknown>): Said;
}

const youtube = (func: string, ...args: unknown[]) => JSON.stringify({ event: "command", func, args });

const SITES: Record<string, Site> = {
  youtube: {
    origin: "https://www.youtube-nocookie.com",
    address(id, _key, from) {
      const query = new URLSearchParams({ enablejsapi: "1", playsinline: "1", rel: "0", start: String(from) });
      // The page that speaks to the player; one of an app's own scheme has
      // no origin the site takes.
      if (/^https?:/.test(location.origin)) query.set("origin", location.origin);
      return `${this.origin}/embed/${encodeURIComponent(id)}?${query}`;
    },
    hello: JSON.stringify({ event: "listening", id: 1, channel: "widget" }),
    greeting: [youtube("addEventListener", "onStateChange")],
    play: [youtube("playVideo")],
    pause: [youtube("pauseVideo")],
    seek: (time) => [youtube("seekTo", time, true)],
    heard(message) {
      const info = message.info as { playerState?: unknown; currentTime?: unknown } | number | null | undefined;
      const state = typeof info === "object" ? info?.playerState : message.event === "onStateChange" ? info : undefined;
      const time = typeof info === "object" ? info?.currentTime : undefined;
      return {
        ready: true,
        loaded: message.event === "onReady",
        // -1 unstarted and 5 cued say nothing new.
        playing: state === 1 ? "playing" : state === 2 ? "paused" : state === 0 ? "ended" : undefined,
        buffering: state === 3,
        time: typeof time === "number" ? time : undefined,
      };
    },
  },
  vimeo: {
    origin: "https://player.vimeo.com",
    address(id, key, from) {
      const query = new URLSearchParams({ dnt: "1" });
      if (key) query.set("h", key);
      return `${this.origin}/video/${encodeURIComponent(id)}?${query}${from ? `#t=${from}s` : ""}`;
    },
    hello: { method: "ping" },
    greeting: ["play", "pause", "ended", "timeupdate"].map((value) => ({ method: "addEventListener", value })),
    play: [{ method: "play" }],
    pause: [{ method: "pause" }],
    seek: (value) => [{ method: "setCurrentTime", value }],
    heard(message) {
      const { event } = message;
      const seconds = (message.data as { seconds?: unknown } | undefined)?.seconds;
      return {
        ready: event === "ready" || message.method === "ping",
        playing: event === "play" ? "playing" : event === "pause" ? "paused"
          : event === "ended" || event === "finish" ? "ended" : undefined,
        time: event === "timeupdate" && typeof seconds === "number" ? seconds : undefined,
      };
    },
  },
};

/** How often a player that has not answered is asked again, in milliseconds. */
const ASK_EVERY = 250;
/** How long a player that has not answered a play is waited for before it is shown as it is. */
const ANSWER_WITHIN = 3000;
/**
 * How long after a command the player's words may still be of the time
 * before it, in milliseconds: until then only what was asked counts.
 */
const SETTLE = 1500;

/**
 * The player of a video: `playing`, `paused` or neither, as its element's
 * states say, and its reports are those words or `ended`. It is shown once
 * it answers, so that a window without a network keeps the still picture,
 * and over a poster only while the video is on.
 */
export function videoEmbed(fields: EmbedFields, report: (word: string) => void): EmbedView | null {
  const site = Object.hasOwn(SITES, String(fields.site)) ? SITES[String(fields.site)] : null;
  if (!site || typeof fields.id !== "string") return null;
  const from = typeof fields.from === "number" ? fields.from : 0;
  const to = typeof fields.to === "number" ? fields.to : null;

  const frame = document.createElement("iframe");
  frame.title = typeof fields.alt === "string" ? fields.alt : "Video";
  frame.allow = "autoplay; encrypted-media; fullscreen; picture-in-picture";
  // YouTube plays only where it is told the page's origin; the address,
  // which holds a session's token, stays here.
  frame.referrerPolicy = "strict-origin-when-cross-origin";
  frame.setAttribute("sandbox",
    "allow-scripts allow-same-origin allow-presentation allow-popups allow-popups-to-escape-sandbox");
  frame.tabIndex = -1;
  frame.src = site.address(fields.id, typeof fields.key === "string" ? fields.key : null, from);

  // What the element says, and whether the screen is blank.
  let wanted: "idle" | "playing" | "paused" = "idle";
  let held = false;
  let ready = false;
  // Shown although it has not answered, on a network that may refuse it.
  let late = false;
  // Whether it was ever told to play, or a person started it.
  let begun = false;
  // What the player last said, and what it was last told, until it has had
  // the time to do it.
  let said: Playing | null = null;
  let told: Playing | null = null;
  // What it said instead since it was told.
  let meanwhile: Playing | null = null;
  let settling: ReturnType<typeof setTimeout> | undefined;

  const post = (messages: unknown[]) => {
    for (const message of messages) frame.contentWindow?.postMessage(message, site.origin);
  };
  const asking = setInterval(() => post([site.hello]), ASK_EVERY);
  let waiting: ReturnType<typeof setTimeout> | undefined;

  const show = () => {
    const over = fields.poster === true && wanted === "idle";
    frame.style.visibility = (ready || late) && !over ? "visible" : "hidden";
  };

  /** Tells the element what a person did in the player. */
  const tell = () => {
    if (told || held || !said || said === (wanted === "idle" ? "ended" : wanted)) return;
    // A player that rests before it is played is no news.
    if (wanted === "idle" && said !== "playing") return;
    report(said);
  };

  const command = (next: Playing, messages: unknown[]) => {
    post(messages);
    told = next;
    said = null;
    meanwhile = null;
    clearTimeout(settling);
    settling = setTimeout(() => {
      // It did something else, as a player that may not start by itself.
      if (told && meanwhile) said = meanwhile;
      told = null;
      tell();
    }, SETTLE);
  };

  /** Has the player do what the element and the screen say. */
  const follow = () => {
    if (!ready) return;
    if (wanted === "playing" && !held) {
      begun = true;
      if (said !== "playing" || told) command("playing", site.play);
    } else if (wanted === "idle") {
      // Back at the start, for the next time.
      if (begun) command("paused", [...site.pause, ...site.seek(from), ...site.pause]);
      begun = false;
    } else if (begun && (said !== "paused" || told)) {
      command("paused", site.pause);
    }
  };

  const hear = (event: MessageEvent) => {
    if (event.source !== frame.contentWindow || event.origin !== site.origin) return;
    let message: unknown = event.data;
    if (typeof message === "string") {
      try {
        message = JSON.parse(message);
      } catch {
        return;
      }
    }
    if (typeof message !== "object" || message === null) return;
    const heard = site.heard(message as Record<string, unknown>);
    if (heard.ready && !ready) {
      ready = true;
      clearInterval(asking);
      clearTimeout(waiting);
      post(site.greeting);
      show();
      follow();
    } else if (heard.loaded) {
      follow();
    }
    // It is about to play, so a pause it told of was of an earlier command.
    if (heard.buffering) meanwhile = null;
    // Until it does what it was told, or had the time to, what it says is of
    // before.
    if (heard.playing && told && heard.playing !== told) {
      meanwhile = heard.playing;
    } else if (heard.playing) {
      said = heard.playing;
      if (said === "playing") begun = true;
      told = null;
      tell();
    }
    if (to !== null && heard.time !== undefined && heard.time >= to && wanted === "playing" && !told && !held) {
      command("paused", site.pause);
      report("ended");
    }
  };
  window.addEventListener("message", hear);
  show();

  return {
    element: frame,
    update(states) {
      const next = states.includes("playing") ? "playing" : states.includes("paused") ? "paused" : "idle";
      if (next === wanted) return;
      wanted = next;
      if (wanted === "playing" && !ready && waiting === undefined) {
        waiting = setTimeout(() => {
          // Without a network the still picture says more than the frame.
          late = navigator.onLine;
          show();
        }, ANSWER_WITHIN);
      }
      show();
      // What the person did in the player it does already.
      if (said !== wanted || told) follow();
    },
    pause(on) {
      if (on === held) return;
      held = on;
      follow();
    },
    dispose() {
      clearInterval(asking);
      clearTimeout(waiting);
      clearTimeout(settling);
      window.removeEventListener("message", hear);
      frame.remove();
    },
  };
}
