// Stand-ins for the players of YouTube and Vimeo in tests, which have no
// network: `fakePlayers(page)` answers a page's requests to them with a
// player that speaks as much of each site's messages as
// `packages/viewer/src/video.ts` uses. Its clock runs ten times as fast as
// a video's. `player(id)` is the frame that shows a video, whose `state()`
// says what it does and what it was told; a press on its button plays or
// pauses it, as a person's does.

const PLAYER = `<!doctype html>
<style>html, body, button { display: block; margin: 0; width: 100%; height: 100%; background: #282 }</style>
<button>player</button>
<script>
  const vimeo = location.host === "player.vimeo.com";
  const from = Number(vimeo ? /t=(\\d+)s/.exec(location.hash)?.[1] ?? 0
    : new URLSearchParams(location.search).get("start") ?? 0);
  const player = window.player = { playing: false, time: from, told: [], page: null };
  const say = (message) => player.page?.postMessage(JSON.stringify(message), "*");
  const events = new Set();
  const doing = () => {
    if (vimeo) {
      const event = player.playing ? "play" : "pause";
      if (events.has(event)) say({ event, data: { seconds: player.time } });
    } else {
      say({ event: "onStateChange", info: player.playing ? 1 : 2, id: 1, channel: "widget" });
    }
  };
  const set = (playing) => {
    if (playing === player.playing) return;
    player.playing = playing;
    doing();
  };
  const does = {
    play: () => set(true),
    pause: () => set(false),
    seek: (time) => { player.time = time; },
  };
  addEventListener("message", ({ data, source }) => {
    const message = typeof data === "string" ? JSON.parse(data) : data;
    if (vimeo) {
      const { method, value } = message;
      if (method === "ping") { player.page = source; say({ method: "ping" }); }
      else if (method === "addEventListener") events.add(value);
      else player.told.push(method);
      ({ play: does.play, pause: does.pause, setCurrentTime: does.seek })[method]?.(value);
    } else if (message.event === "listening") {
      if (player.page) return;
      player.page = source;
      say({ event: "initialDelivery", info: { playerState: -1, currentTime: player.time } });
      say({ event: "onReady", info: null });
    } else {
      const { func, args } = message;
      if (func !== "addEventListener") player.told.push(func);
      ({ playVideo: does.play, pauseVideo: does.pause, seekTo: does.seek })[func]?.(args[0]);
    }
  });
  setInterval(() => {
    if (!player.playing) return;
    player.time += 0.5;
    if (vimeo && events.has("timeupdate")) say({ event: "timeupdate", data: { seconds: player.time } });
    if (!vimeo) say({ event: "infoDelivery", info: { currentTime: player.time } });
  }, 50);
  document.querySelector("button").onclick = () => set(!player.playing);
</script>`;

const HOSTS = ["www.youtube-nocookie.com", "player.vimeo.com"];

/** For `page`, or for every page of its `context`. */
export async function fakePlayers(page, context = page) {
  // The address each player was asked for, and the page it was told of.
  const asked = [];
  await context.route((url) => HOSTS.includes(url.host), (route) => {
    const request = route.request();
    asked.push({ url: request.url(), referer: request.headers().referer ?? null });
    return route.fulfill({ contentType: "text/html", body: PLAYER });
  });
  const player = (id) => {
    const frame = () => page.frames().find((f) => new URL(f.url() || "about:blank").pathname.endsWith(`/${id}`));
    return {
      get there() { return !!frame(); },
      async state() {
        const { playing, time, told } = await frame().evaluate(() => {
          const { playing, time, told } = window.player;
          return { playing, time, told };
        });
        return { playing, time, told };
      },
      /** Waits until it plays, or rests; first until its frame has its page. */
      async until(playing) {
        for (const deadline = Date.now() + 15_000; !frame(); await new Promise((r) => setTimeout(r, 50))) {
          if (Date.now() > deadline) throw new Error(`no player of ${id}`);
        }
        await frame().waitForFunction((p) => window.player?.playing === p, playing, { timeout: 15000 });
      },
      /** Whether it can be seen. */
      async shown() {
        return (await frame().frameElement()).evaluate((el) => getComputedStyle(el).visibility === "visible");
      },
    };
  };
  return { asked, player };
}
