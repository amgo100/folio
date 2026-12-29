// The audience view of `folio present` (SPEC §10.5, §11.4): the current
// step of the current slide, filling the window, drawn with the preview's
// renderer (`render.js`, loaded before it, with `nav.js`). The server
// sends each slide's step layouts before the presenter reaches it; the
// view moves at once from the lists it has and tells the server, which
// tells every other window, so all show the same place. It draws the
// layouts of the slides it has once, off screen, so that their glyphs and
// images are fetched before they are shown. The protocol is documented in
// `folio-preview`'s `present` module.
"use strict";

// The revision `painted` reports: how many places were shown.
let revision = 0;

const stage = q("stage");
const slideEl = q("slide");
const pointerEl = q("pointer");
const blankEl = q("blank");
const statusEl = q("status");
const hintEl = q("hint");

// The page on screen, as `render.js` draws pages.
const shownPage = newPage(slideEl.querySelector("canvas"));
pages = [shownPage];
visible.add(0);
figureGeneration = 0;

// How many steps each slide has.
let steps = [];
// The slides received: { steps: [layout], pages: [count], places: [[step,
// part]], lists: [[list]] } by index.
const slides = new Map();
// Where the deck is, the blank screen and the pointer.
let at = { slide: 0, step: 1, part: 0 };
let blank = false;
let pointer = null;
let pointing = false;
// When the last move was asked for, for the report to tests.
let movedAt = 0;

// The scale at which a list fills the window.
function fit(list) {
  return Math.max(0.05, Math.min(window.innerWidth / list.width, window.innerHeight / list.height));
}

// Shows the current place, drawing at once from the lists the view has.
function show() {
  let list = listAt(at);
  // With its animations at the frames they have reached (`animate.js`).
  if (list && typeof animatedList === "function") list = animatedList(list, at);
  blankEl.hidden = !blank;
  if (list) {
    zoom = fit(list);
    slideEl.style.width = `${list.width * zoom}px`;
    slideEl.style.height = `${list.height * zoom}px`;
    if (shownPage.list !== list) {
      shownPage.list = list;
      shownPage.drawn = 0;
    }
    revision++;
    const ms = movedAt ? performance.now() - movedAt : null;
    movedAt = 0;
    const drawing = performance.now();
    const exact = draw(shownPage);
    statusEl.textContent = "";
    report(exact, ms);
    if (typeof animationShown === "function") animationShown(drawing, performance.now() - drawing, exact);
  } else if (slides.size) {
    statusEl.textContent = failure && failure.slide === at.slide
      ? failure.text
      : `Laying out slide ${at.slide + 1}…`;
  }
  showPointer();
  if (typeof runtimeShown === "function") runtimeShown();
}

// Tells a test that drives the view (`folioPresented`) what it shows:
// after each move, with how long it took to draw (`ms`), and after each
// later paint, such as when glyphs arrive, without.
function report(exact, ms) {
  if (typeof window.folioPresented !== "function") return;
  window.folioPresented({
    slide: at.slide, step: at.step, part: at.part, holes: shownPage.holes, exact, ms,
  });
}

function onPainted() {
  if (shownPage.list) report(shownPage.drawn > 0, null);
}

function showPointer() {
  const list = shownPage.list;
  if (!pointer || !list || blank) {
    pointerEl.hidden = true;
    return;
  }
  pointerEl.hidden = false;
  pointerEl.style.left = `${pointer[0] * zoom}px`;
  pointerEl.style.top = `${pointer[1] * zoom}px`;
}

// Whether the view shows a list now, which `warm` need not draw.
function onScreen(list) {
  return list === shownPage.list;
}

// ---------------------------------------------------------------------
// Moving.

function go(place) {
  const to = settled(place);
  if (samePlace(to, at)) return;
  const moved = to.slide !== at.slide;
  at = to;
  if (moved) pointer = null;
  show();
  send({ type: "go", ...to });
  if (moved) warm();
}

function setBlank(on) {
  blank = on;
  show();
  send({ type: "blank", on });
}

// A slide number typed before Enter.
let typed = "";

window.addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  // Keys for the dynamic elements (`runtime.js`).
  if (typeof runtimeKey === "function" && runtimeKey(event)) {
    hintEl.hidden = true;
    event.preventDefault();
    return;
  }
  const key = event.key;
  // Typing a slide's number is not a move; Enter after it is.
  if (/^[0-9]$/.test(key)) {
    typed += key;
    event.preventDefault();
    return;
  }
  movedAt = event.timeStamp || performance.now();
  const move = keyMove(key, at);
  if (key === "Enter" && typed) {
    go({ slide: Number(typed) - 1, step: 1, part: 0 });
    typed = "";
  } else if (move) {
    go(move);
  } else if (key === "b" || key === "B" || key === ".") {
    setBlank(!blank);
  } else if (key === "l" || key === "L") {
    pointing = !pointing;
    if (typeof screenEmbeds === "function") screenEmbeds();
    if (!pointing) send({ type: "pointer", at: null });
  } else if (key === "f" || key === "F") {
    if (document.fullscreenElement) document.exitFullscreen();
    else document.documentElement.requestFullscreen().catch(() => {});
  } else {
    movedAt = 0;
    return;
  }
  typed = "";
  hintEl.hidden = true;
  event.preventDefault();
});

// A click on the slide moves on, unless the pointer is shown.
stage.addEventListener("click", () => {
  if (pointing) return;
  if (typeof runtimeTakesClick === "function" && runtimeTakesClick()) return;
  movedAt = performance.now();
  go(forward(at));
});

stage.addEventListener("pointermove", (event) => {
  idle();
  if (!pointing || !shownPage.list || !zoom) return;
  const box = slideEl.getBoundingClientRect();
  const x = (event.clientX - box.left) / zoom;
  const y = (event.clientY - box.top) / zoom;
  pointer = [x, y];
  showPointer();
  send({ type: "pointer", at: pointer });
});

// The mouse cursor hides while it rests.
let idleTimer = 0;
function idle() {
  document.body.classList.remove("idle");
  clearTimeout(idleTimer);
  idleTimer = setTimeout(() => document.body.classList.add("idle"), 2000);
}

window.addEventListener("resize", () => {
  shownPage.drawn = 0;
  show();
  warm();
});

// ---------------------------------------------------------------------
// The websocket.

// What this view makes of the server's messages (`connect` in `nav.js`).
const view = {
  opened() {
    if (typeof runtimeConnected === "function") runtimeConnected();
    if (typeof animationConnected === "function") animationConnected();
    statusEl.textContent = "";
  },
  closed() {
    statusEl.textContent = "Disconnected: is `folio present` still running?";
  },
  deck() {},
  state(message, was) {
    const to = settled(message);
    const moved = !samePlace(to, at);
    at = to;
    blank = message.blank;
    // The pointer this window moved since leads the state's.
    if ((message.ack || 0) >= pointerSeq) pointer = message.pointer;
    if (moved || !shownPage.list || (failure ? failure.text : "") !== was) show();
    else {
      blankEl.hidden = !blank;
      showPointer();
      if (typeof screenEmbeds === "function") screenEmbeds();
    }
  },
  // The current slide is shown once it is all here.
  arrived(slide) {
    if (slide === at.slide) show();
  },
  // A step's page painted for its dynamic elements (`runtime.js`).
  painted(data) {
    if (typeof runtimePage !== "function") return;
    const head = new DataView(data);
    runtimePage(head.getUint32(0, true), head.getUint32(8, true), data);
  },
  // A frame of an animation (`animate.js`).
  frame(data) {
    if (typeof animationFrame === "function") animationFrame(data);
  },
  message(message) {
    if (message.type === "views") {
      if (typeof animationViews === "function") animationViews(message);
      if (typeof runtimeViews === "function") runtimeViews(message);
    } else if (message.type === "animation") {
      if (typeof animationTable === "function") animationTable(message);
    }
  },
};

hintEl.hidden = false;
setTimeout(() => (hintEl.hidden = true), 6000);
idle();
// Once `effects.js`, `runtime.js` and `animate.js`, loaded after this one,
// have run: a connection open before them would never ask for the tables of
// the animations.
document.addEventListener("DOMContentLoaded", () => connect(view));
