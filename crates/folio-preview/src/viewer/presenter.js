// The presenter view of `folio present` (SPEC §10.5, §11.4): the current
// step, the next one, the step's speaker notes, the time the
// presentation has taken and a navigator of the slides by deck section.
// It shares one place with the audience view: it moves through the deck
// as that view does (`nav.js`) and tells the server, which tells every
// other window. It draws with the preview's renderer (`render.js`): the
// next step from the layouts it already has, at the current step's scale,
// shrunk to its box, and the current step, where its dynamic elements'
// views change it, as the page painted for them that the audience sees
// (#1458). It tells the server it is a presenter view, which is
// sent the speaker notes, the deck's sections and the clock. The protocol
// is documented in `folio-preview`'s `present` module.
"use strict";

// The revision `painted` reports: how many places were shown.
let revision = 0;

const currentEl = q("current");
const currentArea = q("current-area");
const nextEl = q("next");
const nextBox = q("next-box");
const nextLabel = q("next-label");
const nextStatus = q("next-status");
const notesEl = q("notes");
const navEl = q("navigator");
const placeEl = q("place");
const statusEl = q("status");
const blankedEl = q("blanked");
const blankButton = q("blank");
const clockEl = q("clock");
const clockRun = q("clock-run");

// The current step's page and the next step's, drawn at one zoom.
const shownPage = newPage(currentEl.querySelector("canvas"));
const nextPage = newPage(nextEl.querySelector("canvas"));
pages = [shownPage, nextPage];
visible.add(0);
visible.add(1);
figureGeneration = 0;

// How many steps each slide has.
let steps = [];
// The slides received: { steps: [layout], pages: [count], places: [[step,
// part]], lists: [[list]] } by index.
const slides = new Map();
// Where the deck is, and whether the audience's screen is blank.
let at = { slide: 0, step: 1, part: 0 };
let blank = false;
// Each slide's title and speaker notes, and the deck's sections.
let outline = { slides: [], sections: [] };
// The clock, which starts with the first move: the time it had counted
// when it was last heard of, in
// milliseconds, when that was, by `performance.now()`, and whether it runs.
let clock = { elapsed: 0, since: 0, running: false };
// The views of the slide shown, as the dynamic elements' session last
// told of them: `{ slide, step, part, page, painted, list }` or null, `list`
// the step's page painted for them once it arrives. The current step
// shows it as the audience view does, so that the presenter sees a
// score's points and a slider's value (#1458); the next step keeps its
// layout.
let runtime = null;

// The painted page a place shows, which `listAt` (`nav.js`) prefers to the
// step's layout, or null: only the current step shows one.
function runtimeListAt(place) {
  if (!runtime || !runtime.list || !samePlace(place, at) || !samePlace(runtime, place)) return null;
  return runtime.list;
}

// A `views` message: the page it names follows as a binary message unless
// it is the one the view has.
function runtimeViews(message) {
  const same = runtime && runtime.list && message.page && runtime.painted === message.painted
    && samePlace(runtime, message);
  runtime = {
    slide: message.slide, step: message.step, part: message.part, page: !!message.page,
    painted: message.painted, list: same ? runtime.list : null,
  };
  // Without a painted page, the step's layout shows the elements.
  if (!message.page) show();
}

// A painted page: the slide, `0xFFFFFFFF` and the step, then the list.
function runtimePage(data) {
  const view = new DataView(data);
  const s = view.getUint32(0, true);
  const step = view.getUint32(8, true);
  if (!runtime || !runtime.page || runtime.slide !== s || runtime.step !== step) return;
  let decoded;
  try {
    decoded = decode(new Uint8Array(data, 12));
  } catch (e) {
    return;
  }
  if (decoded.kind !== "list") return;
  runtime.list = decoded.list;
  if (samePlace(runtime, at)) show();
}

// The place after the current one, or null at the end of the deck.
function nextPlace() {
  const next = forward(at);
  return samePlace(next, at) ? null : next;
}

// The scale at which a list fits a box.
function fitIn(box, list) {
  return Math.max(0.02, Math.min(box.clientWidth / list.width, box.clientHeight / list.height));
}

function onScreen(list) {
  return list === shownPage.list || list === nextPage.list;
}

// Shows the current place and the next, drawing at once from the lists
// the view has.
function show() {
  const list = listAt(at);
  const next = nextPlace();
  const nextList = next ? listAt(next) : null;
  if (list) {
    zoom = fitIn(currentArea, list);
    currentEl.style.width = `${list.width * zoom}px`;
    currentEl.style.height = `${list.height * zoom}px`;
    if (shownPage.list !== list) {
      shownPage.list = list;
      shownPage.drawn = 0;
    }
    statusEl.textContent = "";
  } else {
    statusEl.textContent = failure && failure.slide === at.slide
      ? failure.text
      : `Laying out slide ${at.slide + 1}…`;
  }
  currentEl.hidden = !list;
  nextEl.hidden = !nextList;
  if (nextList) {
    // Drawn at the current step's zoom, which a list of the same deck
    // shares, and shrunk to its box.
    const scale = fitIn(nextBox, nextList);
    nextEl.style.width = `${nextList.width * scale}px`;
    nextEl.style.height = `${nextList.height * scale}px`;
    if (nextPage.list !== nextList) {
      nextPage.list = nextList;
      nextPage.drawn = 0;
    }
    nextStatus.textContent = "";
  } else {
    nextPage.list = null;
    nextStatus.textContent = next ? `Laying out slide ${next.slide + 1}…` : "End of the presentation";
  }
  if (!zoom && nextList) zoom = fitIn(nextBox, nextList);
  revision++;
  let exact = true;
  if (shownPage.list) exact = draw(shownPage) && exact;
  if (nextPage.list) exact = draw(nextPage) && exact;
  showPlace(next);
  showNotes();
  showNavigator();
  report(exact);
}

// The slide's number and title, the step, and what comes next.
function showPlace(next) {
  const count = steps.length;
  const title = slideTitle(at.slide);
  const total = stepsOf(at.slide);
  const step = total > 1 ? ` · step ${at.step} of ${total}` : "";
  // A slide longer than its page: which page of it is on screen.
  const pagesNow = (pagesAt(at) || []).length;
  const page = pagesNow > 1 ? ` · page ${settled(at).part + 1} of ${pagesNow}` : "";
  placeEl.textContent = count
    ? `Slide ${at.slide + 1} of ${count}${title ? `: ${title}` : ""}${step}${page}`
    : "Connecting…";
  if (!next) nextLabel.textContent = "Next";
  else if (next.slide === at.slide && next.step === at.step) {
    nextLabel.textContent = `Next: page ${next.part + 1} of ${pagesNow}`;
  } else if (next.slide === at.slide) nextLabel.textContent = `Next: step ${next.step} of ${total}`;
  else {
    const nextTitle = slideTitle(next.slide);
    nextLabel.textContent = `Next: slide ${next.slide + 1}${nextTitle ? `: ${nextTitle}` : ""}`;
  }
  // A black step is the deck's, and the Blank button the presenter's.
  const black = (outline.slides[at.slide]?.black || []).some(
    ([from, to]) => at.step >= from && (to === null || at.step <= to));
  blankedEl.hidden = !blank && !black;
  blankedEl.textContent = blank ? "The audience screen is blank" : "Screen off on this step";
  blankButton.setAttribute("aria-pressed", String(blank));
}

function slideTitle(i) {
  const slide = outline.slides[i];
  return slide && slide.title ? slide.title : "";
}

// The paragraphs of the speaker notes that hold on the current step: those
// of the whole slide and those of its step, in the order written.
function notesAt(place) {
  const slide = outline.slides[place.slide];
  const on = (ranges) => !ranges || ranges.some(
    ([from, to]) => place.step >= from && (to === null || place.step <= to));
  return slide ? slide.notes.filter((n) => on(n.steps)).flatMap((n) => n.paragraphs) : [];
}

// The current step's speaker notes, a paragraph each. Notes that stay the
// same from one step to the next keep their scroll position.
let notesShown = null;
function showNotes() {
  const slide = outline.slides[at.slide];
  const notes = notesAt(at);
  const shown = JSON.stringify([at.slide, notes]);
  if (notesShown === shown) return;
  notesShown = shown;
  notesEl.replaceChildren();
  if (!notes.length) {
    const p = document.createElement("p");
    p.className = "none";
    p.textContent = slide && slide.notes.length
      ? "No speaker notes on this step."
      : "No speaker notes on this slide.";
    notesEl.append(p);
  }
  for (const note of notes) {
    const p = document.createElement("p");
    p.textContent = note;
    notesEl.append(p);
  }
  notesEl.scrollTop = 0;
}

// The navigator: the slides by deck section, each section's heading before
// its first slide, indented by its level. A click moves to a slide's first
// step.
let navButtons = [];
function buildNavigator() {
  navEl.replaceChildren();
  navButtons = [];
  const levels = outline.sections.map((s) => s.level);
  const top = levels.length ? Math.min(...levels) : 1;
  let list = null;
  let indent = 0;
  for (let i = 0; i < steps.length; i++) {
    for (const section of outline.sections) {
      if (section.first !== i) continue;
      indent = Math.max(0, section.level - top);
      const heading = document.createElement("h3");
      heading.textContent = section.title || "Section";
      heading.style.paddingLeft = `${indent * 10}px`;
      heading.addEventListener("click", () => go({ slide: section.first, step: 1, part: 0 }));
      navEl.append(heading);
      list = null;
    }
    if (!list) {
      list = document.createElement("ol");
      list.style.paddingLeft = `${indent * 10}px`;
      navEl.append(list);
    }
    const item = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    const title = slideTitle(i);
    button.textContent = `${i + 1}. ${title || `Slide ${i + 1}`}`;
    button.title = button.textContent;
    button.addEventListener("click", () => go({ slide: i, step: 1, part: 0 }));
    item.append(button);
    list.append(item);
    navButtons.push(button);
  }
  // Sections after the last slide, which hold none.
  for (const section of outline.sections) {
    if (section.first < steps.length) continue;
    const heading = document.createElement("h3");
    heading.textContent = section.title || "Section";
    heading.style.paddingLeft = `${Math.max(0, section.level - top) * 10}px`;
    navEl.append(heading);
  }
  navShown = -1;
  showNavigator();
}

let navShown = -1;
function showNavigator() {
  if (navShown === at.slide) return;
  const old = navButtons[navShown];
  if (old) old.removeAttribute("aria-current");
  navShown = at.slide;
  const button = navButtons[at.slide];
  if (button) {
    button.setAttribute("aria-current", "true");
    button.scrollIntoView({ block: "nearest" });
  }
}

// Tells a test that drives the view (`folioPresenter`) what it shows.
function report(exact) {
  if (typeof window.folioPresenter !== "function") return;
  const next = nextPlace();
  window.folioPresenter({
    slide: at.slide,
    step: at.step,
    part: at.part,
    next,
    nextShown: !!nextPage.list && nextPage.current,
    // The number of the painted page the current step shows, or null
    // where it shows its layout.
    painted: shownPage.list && shownPage.list === runtimeListAt(at) ? runtime.painted : null,
    notes: notesAt(at),
    // Whether the notes and the sections have come.
    outline: outline.slides.length === steps.length && steps.length > 0,
    exact,
  });
}

function onPainted() {
  if (shownPage.list) report(shownPage.drawn > 0 && (!nextPage.list || nextPage.drawn > 0));
}

// ---------------------------------------------------------------------
// The clock.

function showClock() {
  let ms = clock.elapsed;
  if (clock.running) ms += performance.now() - clock.since;
  const s = Math.floor(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const pad = (n) => String(n).padStart(2, "0");
  clockEl.textContent = h ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
  clockEl.classList.toggle("paused", !clock.running);
  clockRun.textContent = clock.running
    ? "Pause timer"
    : clock.elapsed > 0 ? "Resume timer" : "Start timer";
}
setInterval(showClock, 250);

clockRun.addEventListener("click", () => {
  send({ type: "clock", action: clock.running ? "pause" : "resume" });
});
q("clock-reset").addEventListener("click", () => send({ type: "clock", action: "reset" }));

// ---------------------------------------------------------------------
// Moving.

function go(place) {
  const to = settled(place);
  if (samePlace(to, at)) return;
  const moved = to.slide !== at.slide;
  at = to;
  show();
  send({ type: "go", ...to });
  if (moved) warm();
}

function setBlank(on) {
  blank = on;
  show();
  send({ type: "blank", on });
}

blankButton.addEventListener("click", () => setBlank(!blank));
// The runtime's start and pause keys (SPEC §10.5), shown once `folio
// present` runs dynamic elements (#1303).
q("start").addEventListener("click", () => send({ type: "start" }));

// How long the presenter is warned of an update that came late.
const LATE_WARNING = 10000;
// The counts of the last `views` and its slide (`null` before the first:
// what was missed before this view opened is no news), and the timers of
// the warnings that they went up, 0 for one that is not shown.
let counted = null;
const warned = { cut: 0, missed: 0 };

function warnFor(what) {
  clearTimeout(warned[what]);
  warned[what] = setTimeout(() => {
    warned[what] = 0;
    showWarning();
  }, LATE_WARNING);
}

// Takes the counts of late updates and of elements that were stopped
// setting each other off (SPEC §10.5): one that went up is warned of for a
// while, a late update only as long as its slide is shown.
function countLate(views) {
  const now = { slide: views.slide, missed: views.missed || 0, cut: views.cut || 0 };
  const was = counted || now;
  counted = now;
  if (now.slide !== was.slide) {
    clearTimeout(warned.missed);
    warned.missed = 0;
  }
  if (now.missed > was.missed) warnFor("missed");
  if (now.cut > was.cut) warnFor("cut");
}

// What the presenter is warned of in the slide shown, the worst first.
function warningOf(views) {
  // A live region rendered taller than its reserved box, which the
  // overflow check missed: the audience sees it clipped (SPEC §10.6).
  const clipped = (views.regions || []).find((r) => r.overflow != null);
  if (clipped) {
    const cm = (pt) => (pt / 72 * 2.54).toFixed(1);
    return `A live region is clipped: it is ${cm(clipped.overflow)} cm tall, ` +
      `its box ${cm(clipped.rect[3])} cm`;
  }
  // An element whose package could not answer an event shows what it did
  // before it (SPEC §10.5).
  const stuck = (views.elements || []).find((e) => e.problem);
  if (stuck) return stuck.problem;
  // The elements may stand on another slide, where they go on.
  if (warned.cut) return "Elements that set each other off without an end were stopped";
  return warned.missed ? "This slide is slow: what changes on it may come late" : "";
}

let lastViews = {};

function showWarning() {
  const text = warningOf(lastViews);
  const warning = q("overflow");
  // The same words are not set again: a screen reader says them once.
  warning.hidden = !text;
  if (warning.textContent !== text) warning.textContent = text;
}

// Shows the start and pause buttons while the slide shown has dynamic
// elements: Start while some wait for the start key, Pause or Resume as
// the presenter left the slide, while there is something to pause.
function showRuntime(views) {
  const elements = (views.elements || []).length > 0;
  q("start").hidden = !elements;
  q("pause").hidden = !elements;
  q("start").disabled = !views.waiting;
  q("pause").disabled = !views.pausable;
  q("pause").textContent = views.paused ? "Resume" : "Pause";
  lastViews = views;
  countLate(views);
  showWarning();
}
q("pause").addEventListener("click", () => send({ type: "pause" }));

// A button clicked lets go of the focus, so that Space and Enter move the
// deck on rather than press it again.
document.addEventListener("click", (event) => {
  const button = event.target instanceof Element ? event.target.closest("button") : null;
  if (button && event.detail > 0) button.blur();
});

// A slide number typed before Enter.
let typed = "";

window.addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  if (event.target instanceof HTMLButtonElement && (event.key === " " || event.key === "Enter")) {
    return;
  }
  const key = event.key;
  if (/^[0-9]$/.test(key)) {
    typed += key;
    event.preventDefault();
    return;
  }
  const move = keyMove(key, at);
  if (key === "Enter" && typed) {
    go({ slide: Number(typed) - 1, step: 1, part: 0 });
  } else if (move) {
    go(move);
  } else if (key === "b" || key === "B" || key === ".") {
    setBlank(!blank);
  } else {
    return;
  }
  typed = "";
  event.preventDefault();
});

window.addEventListener("resize", () => {
  shownPage.drawn = 0;
  nextPage.drawn = 0;
  show();
  warm();
});

// ---------------------------------------------------------------------
// The websocket.

// What this view makes of the server's messages (`connect` in `nav.js`).
const view = {
  opened() {},
  closed() {
    placeEl.textContent = "Disconnected: is `folio present` still running?";
  },
  deck() {
    // Without a number, so that it is no change of this window's.
    socket.send(JSON.stringify({ type: "presenter" }));
    buildNavigator();
  },
  state(message) {
    at = settled(message);
    blank = message.blank;
    show();
  },
  arrived(slide) {
    const next = nextPlace();
    if (slide === at.slide || (next && slide === next.slide)) show();
  },
  // A step's page painted for its dynamic elements.
  painted: runtimePage,
  // It draws no animations, and asks for none.
  frame() {},
  message(message) {
    if (message.type === "notes") {
      outline = { slides: message.slides || [], sections: message.sections || [] };
      notesShown = null;
      buildNavigator();
      show();
    } else if (message.type === "clock") {
      clock = { elapsed: message.elapsed, since: performance.now(), running: message.running };
      showClock();
    } else if (message.type === "views") {
      // The slide shown has dynamic elements: the start and pause keys
      // reach them, and the current step shows their views.
      showRuntime(message);
      runtimeViews(message);
    }
  },
};

showClock();
// Once `effects.js`, loaded after this one, has run, as in `present.js`.
document.addEventListener("DOMContentLoaded", () => connect(view));
