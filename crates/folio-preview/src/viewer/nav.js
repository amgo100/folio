// What both views of `folio present` share (SPEC §10.5, §11.4): the
// moves through a deck, the slides' display lists as they arrive, and
// drawing the slides around the current one off screen. It is loaded
// after `render.js` and before the view's own script, which declares the
// deck's state that these functions read: `steps`, how many steps each
// slide has; `slides`, the slides received by index; and `at`, the place
// shown; and `onScreen(list)`, whether the view shows a list now.
"use strict";

// The page of a canvas, as `render.js` draws pages.
function newPage(canvas) {
  return {
    list: null, canvas, drawn: 0, images: false,
    // Its `FolioViewer.PageView` (`draw`), what that last showed, and
    // whether its next frame keeps no frame (`forgotten`) or waits afresh
    // (`rewait`).
    view: null, current: false, holes: false, forgotten: false, rewait: false,
  };
}

function stepsOf(slide) {
  return Math.max(1, steps[slide] || 1);
}

// The next step: the slide's next, or the first of the next slide; the
// place itself at the deck's end.
function forward(place) {
  if (place.step < stepsOf(place.slide)) return { slide: place.slide, step: place.step + 1 };
  if (place.slide + 1 < steps.length) return { slide: place.slide + 1, step: 1 };
  return place;
}

// The step before: the slide's, or the last of the slide before.
function back(place) {
  if (place.step > 1) return { slide: place.slide, step: place.step - 1 };
  if (place.slide > 0) return { slide: place.slide - 1, step: stepsOf(place.slide - 1) };
  return place;
}

// The place a navigation key moves to from `place`, or null for a key
// that is no move: those of a presentation program and of a clicker.
function keyMove(key, place) {
  if (["ArrowRight", "ArrowDown", "PageDown", " ", "Enter", "n", "N"].includes(key)) {
    return forward(place);
  }
  if (["ArrowLeft", "ArrowUp", "PageUp", "Backspace", "p", "P"].includes(key)) {
    return back(place);
  }
  if (key === "Home") return { slide: 0, step: 1 };
  if (key === "End") {
    const last = steps.length - 1;
    return { slide: last, step: stepsOf(last) };
  }
  return null;
}

// Whether a message to the server moves the place shown: a `state` that
// does not acknowledge the window's last such message answers a place the
// window has left since (see "Sequence numbers" in the `present` module).
// A `pointer` message moves the pointer alone.
function movesPlace(message) {
  return message.type === "go" || message.type === "blank";
}

// The list a place shows: the first page of its step's layout.
function listAt(place) {
  // A step whose dynamic elements' views change it (`runtime.js` in the
  // audience view, `presenter.js` for its current step).
  const painted = typeof runtimeListAt === "function" ? runtimeListAt(place) : null;
  if (painted) return painted;
  const slide = slides.get(place.slide);
  if (!slide) return null;
  const layout = slide.steps[Math.min(place.step, slide.steps.length) - 1];
  const lists = slide.lists[layout];
  return lists && lists[0] ? lists[0] : null;
}

// A page of a slide's layout: the slide, layout and page as four bytes
// each, then the display list. Returns the slide's index when the page
// was the last it lacked, else -1.
function receivePage(data) {
  if (data.byteLength < 12) return -1;
  const view = new DataView(data);
  const [s, l, p] = [0, 4, 8].map((o) => view.getUint32(o, true));
  const slide = slides.get(s);
  if (!slide || !slide.lists[l] || p >= slide.lists[l].length) return -1;
  let decoded;
  try {
    decoded = decode(new Uint8Array(data, 12));
  } catch (e) {
    return -1;
  }
  if (decoded.kind !== "list") return -1;
  if (slide.lists[l][p] === null) slide.left--;
  slide.lists[l][p] = decoded.list;
  if (slide.left === 0 && !slide.complete) {
    slide.complete = true;
    return s;
  }
  return -1;
}

// Draws the layouts of the slides around the current one off screen, so
// that their glyphs and images are here before they are shown.
const warmed = new Map();
function warm() {
  for (const i of [at.slide - 1, at.slide, at.slide + 1]) {
    const slide = slides.get(i);
    if (!slide || !slide.complete) continue;
    const key = `${i}@${zoom}@${window.devicePixelRatio || 1}`;
    if (warmed.get(i) === key) continue;
    warmed.set(i, key);
    for (const lists of slide.lists) {
      for (const list of lists) {
        if (!list || onScreen(list)) continue;
        const page = newPage(document.createElement("canvas"));
        page.list = list;
        draw(page);
      }
    }
  }
}
