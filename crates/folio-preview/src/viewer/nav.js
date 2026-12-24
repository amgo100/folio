// What both views of `folio present` share (SPEC §10.5, §11.4): the
// moves through a deck, the slides' display lists as they arrive, and
// drawing the slides around the current one off screen. It is loaded
// after `render.js` and before the view's own script, which declares the
// deck's state that these functions read: `steps`, how many steps each
// slide has; `slides`, the slides received by index; `at`, the place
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

// A place is a slide, a step of it and `part`, the page of the step, from
// 0: a slide longer than its page is shown page by page (SPEC §11.4,
// D-2044-1), at the places its `slide` message lists. This part, past
// every page, names a step's last place on a slide not yet received.
const LAST_PART = 0xffffffff;

function samePlace(a, b) {
  return a.slide === b.slide && a.step === b.step && a.part === b.part;
}

// The places of a slide received, each [step, part], or null.
function placesOf(slide) {
  const received = slides.get(slide);
  return received && received.places && received.places.length ? received.places : null;
}

// The place of the deck that `place` gives: where its slide does not stop
// at that page on that step, the step's last place before it, or else its
// first, as `LiveSlide::settled` does. The page is kept as asked for while
// the slide has not arrived.
function settled(place) {
  const slide = Math.max(0, Math.min(steps.length - 1, place.slide));
  const step = Math.max(1, Math.min(stepsOf(slide), place.step));
  const part = place.part || 0;
  const places = placesOf(slide);
  if (!places) return { slide, step, part };
  const on = places.filter((p) => p[0] === step);
  const before = on.filter((p) => p[1] <= part);
  const exact = on.find((p) => p[1] === part);
  const found = exact || before[before.length - 1] || on[0];
  return { slide, step, part: found ? found[1] : 0 };
}

// The place `by` places after `place` on its slide, or null past its ends.
function beside(place, by) {
  const places = placesOf(place.slide);
  if (!places) {
    const step = place.step + by;
    return step >= 1 && step <= stepsOf(place.slide)
      ? { slide: place.slide, step, part: by < 0 ? LAST_PART : 0 }
      : null;
  }
  const at = settled(place);
  const found = places[places.findIndex((p) => p[0] === at.step && p[1] === at.part) + by];
  return found ? { slide: place.slide, step: found[0], part: found[1] } : null;
}

// The next place: the slide's next, or the first of the next slide; the
// place itself at the deck's end.
function forward(place) {
  const next = beside(place, 1);
  if (next) return next;
  if (place.slide + 1 < steps.length) return settled({ slide: place.slide + 1, step: 1, part: 0 });
  return place;
}

// The place before: the slide's, or the last of the slide before.
function back(place) {
  const before = beside(place, -1);
  if (before) return before;
  if (place.slide > 0) return lastOf(place.slide - 1);
  return place;
}

// The last place of a slide.
function lastOf(slide) {
  return settled({ slide, step: stepsOf(slide), part: LAST_PART });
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
  if (key === "Home") return settled({ slide: 0, step: 1, part: 0 });
  if (key === "End") return lastOf(steps.length - 1);
  return null;
}

// Whether a message to the server moves the place shown: a `state` that
// does not acknowledge the window's last such message answers a place the
// window has left since (see "Sequence numbers" in the `present` module).
// A `pointer` message moves the pointer alone.
function movesPlace(message) {
  return message.type === "go" || message.type === "blank";
}

// The pages of a step's layout, as lists, or null where the slide has not
// arrived.
function pagesAt(place) {
  const slide = slides.get(place.slide);
  if (!slide) return null;
  return slide.lists[slide.steps[Math.min(place.step, slide.steps.length) - 1]] || null;
}

// The list of a place as the server laid it out.
function layoutAt(place) {
  const lists = pagesAt(place);
  return (lists && lists[settled(place).part]) || null;
}

// The list a place shows.
function listAt(place) {
  // A step whose dynamic elements' views change it (`runtime.js` in the
  // audience view, `presenter.js` for its current step).
  const painted = typeof runtimeListAt === "function" ? runtimeListAt(place) : null;
  if (painted) return painted;
  return layoutAt(place);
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
