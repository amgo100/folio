// The audience view of `folio present` (SPEC §10.5, §11.4): the current
// step of the current slide, filling the window, drawn with the preview's
// renderer (`render.js`, loaded before it). The server sends each slide's
// step layouts before the presenter reaches it; the view moves at once
// from the lists it has and tells the server, which tells every other
// window, so all show the same place. It draws the layouts of the slides
// it has once, off screen, so that their glyphs and images are fetched
// before they are shown. The protocol is documented in `folio-preview`'s
// `present` module.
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
function newPage(canvas) {
  return {
    list: null, canvas, drawn: 0, images: false,
    shown: null, shownList: null, holes: false, waitingSince: 0,
  };
}
const shownPage = newPage(slideEl.querySelector("canvas"));
pages = [shownPage];
visible.add(0);
figureGeneration = 0;

// How many steps each slide has.
let steps = [];
// The slides received: { steps: [layout], pages: [count], lists: [[list]] }
// by index.
const slides = new Map();
// The slide whose lists are arriving, by index.
let incoming = null;
// Where the deck is, the blank screen and the pointer.
let at = { slide: 0, step: 1 };
let blank = false;
let pointer = null;
let pointing = false;
let socket = null;
// When the last move was asked for, for the report to tests.
let movedAt = 0;

// The list a place shows: the first page of its step's layout.
function listAt(place) {
  // A step whose dynamic elements' views change it (`runtime.js`).
  const painted = typeof runtimeListAt === "function" ? runtimeListAt(place) : null;
  if (painted) return painted;
  const slide = slides.get(place.slide);
  if (!slide) return null;
  const layout = slide.steps[Math.min(place.step, slide.steps.length) - 1];
  const lists = slide.lists[layout];
  return lists && lists[0] ? lists[0] : null;
}

// The scale at which a list fills the window.
function fit(list) {
  return Math.max(0.05, Math.min(window.innerWidth / list.width, window.innerHeight / list.height));
}

// Shows the current place, drawing at once from the lists the view has.
function show() {
  const list = listAt(at);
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
    const exact = draw(shownPage);
    statusEl.textContent = "";
    report(exact, ms);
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
    slide: at.slide, step: at.step, holes: shownPage.holes, exact, ms,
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
        if (!list || list === shownPage.list) continue;
        const page = newPage(document.createElement("canvas"));
        page.list = list;
        draw(page);
      }
    }
  }
}

// ---------------------------------------------------------------------
// Moving.

function stepsOf(slide) {
  return Math.max(1, steps[slide] || 1);
}

function forward(place) {
  if (place.step < stepsOf(place.slide)) return { slide: place.slide, step: place.step + 1 };
  if (place.slide + 1 < steps.length) return { slide: place.slide + 1, step: 1 };
  return place;
}

function back(place) {
  if (place.step > 1) return { slide: place.slide, step: place.step - 1 };
  if (place.slide > 0) return { slide: place.slide - 1, step: stepsOf(place.slide - 1) };
  return place;
}

function go(place) {
  const slide = Math.max(0, Math.min(steps.length - 1, place.slide));
  const step = Math.max(1, Math.min(stepsOf(slide), place.step));
  if (slide === at.slide && step === at.step) return;
  const moved = slide !== at.slide;
  at = { slide, step };
  if (moved) pointer = null;
  show();
  send({ type: "go", slide, step });
  if (moved) warm();
}

function setBlank(on) {
  blank = on;
  show();
  send({ type: "blank", on });
}

// This window's number, and the number of its last message: a state it
// made itself with a lower number has been overtaken by a later message.
let windowId = 0;
let seq = 0;

function send(message) {
  if (socket && socket.readyState === WebSocket.OPEN) {
    seq += 1;
    socket.send(JSON.stringify({ ...message, seq }));
  }
}

// Why a slide could not be laid out, and which: `{ slide, text }` or null.
let failure = null;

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
  if (key === "Enter" && typed) {
    go({ slide: Number(typed) - 1, step: 1 });
    typed = "";
  } else if (["ArrowRight", "ArrowDown", "PageDown", " ", "Enter", "n", "N"].includes(key)) {
    go(forward(at));
  } else if (["ArrowLeft", "ArrowUp", "PageUp", "Backspace", "p", "P"].includes(key)) {
    go(back(at));
  } else if (key === "Home") {
    go({ slide: 0, step: 1 });
  } else if (key === "End") {
    const last = steps.length - 1;
    go({ slide: last, step: stepsOf(last) });
  } else if (key === "b" || key === "B" || key === ".") {
    setBlank(!blank);
  } else if (key === "l" || key === "L") {
    pointing = !pointing;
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

function connect() {
  const ws = new WebSocket(`ws://${location.host}/ws?token=${encodeURIComponent(token)}`);
  ws.binaryType = "arraybuffer";
  socket = ws;
  ws.onmessage = (event) => {
    if (typeof event.data !== "string") {
      received(event.data);
      return;
    }
    const message = JSON.parse(event.data);
    if (message.type === "deck") {
      steps = message.steps || [];
      windowId = message.window || 0;
      seq = 0;
    } else if (message.type === "slide") {
      incoming = {
        steps: message.steps, pages: message.pages,
        lists: message.pages.map((n) => new Array(n).fill(null)),
        left: message.pages.reduce((a, b) => a + b, 0), complete: false,
      };
      slides.set(message.slide, incoming);
      warmed.delete(message.slide);
      if (incoming.left === 0) incoming.complete = true;
    } else if (message.type === "state") {
      if (windowId && message.from === windowId && message.seq < seq) return;
      const was = failure ? failure.text : "";
      failure = message.error
        ? {
          slide: message.slide,
          text: `Cannot lay out slide ${message.slide + 1}: ${message.error}. Moving to it again tries again.`,
        }
        : null;
      const moved = message.slide !== at.slide || message.step !== at.step;
      at = { slide: message.slide, step: message.step };
      blank = message.blank;
      pointer = message.pointer;
      if (moved || !shownPage.list || (failure ? failure.text : "") !== was) show();
      else {
        blankEl.hidden = !blank;
        showPointer();
      }
      warm();
    } else if (message.type === "views") {
      if (typeof runtimeViews === "function") runtimeViews(message);
    }
  };
  ws.onopen = () => {
    statusEl.textContent = "";
  };
  ws.onclose = () => {
    socket = null;
    statusEl.textContent = "Disconnected: is `folio present` still running?";
    setTimeout(connect, 1000);
  };
}

// A page of a slide's layout: the slide, layout and page as four bytes
// each, then the display list.
function received(data) {
  if (data.byteLength < 12) return;
  const view = new DataView(data);
  const [s, l, p] = [0, 4, 8].map((o) => view.getUint32(o, true));
  if (l === 0xffffffff) {
    if (typeof runtimePage === "function") runtimePage(s, p, data);
    return;
  }
  const slide = slides.get(s);
  if (!slide || !slide.lists[l] || p >= slide.lists[l].length) return;
  let decoded;
  try {
    decoded = decode(new Uint8Array(data, 12));
  } catch (e) {
    return;
  }
  if (decoded.kind !== "list") return;
  if (slide.lists[l][p] === null) slide.left--;
  slide.lists[l][p] = decoded.list;
  if (slide.left === 0 && !slide.complete) {
    slide.complete = true;
    if (s === at.slide) show();
    warm();
  }
}

hintEl.hidden = false;
setTimeout(() => (hintEl.hidden = true), 6000);
idle();
connect();
