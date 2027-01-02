// The dynamic elements of `folio present` (SPEC §10.5, §10.6, #1303),
// loaded after `present.js`: packages' elements, sliders and the other controls.
// The server runs them and sends, for the slide shown, a `views` message
// (where each element stands, its states and the accessible mirror) and,
// where their views change the slide, the step's page painted for them,
// which the view draws in place of the step's layout. Pointer input over an
// element, Tab, Escape and keys for the focused element go to the server,
// as do the presenter's start (S) and pause (K) keys. The protocol is
// documented in `folio-preview`'s `present` module.
"use strict";

// The views of the place shown: { slide, step, part, seq, page, elements, mirror,
// list } or null; `list` is the painted page once it arrives.
let runtime = null;

const overlayEl = document.createElement("div");
overlayEl.id = "runtime";
slideEl.appendChild(overlayEl);
const mirrorEl = q("mirror");

// What is more than drawn (SPEC §10.5, "Embeds"), such as a video's player,
// over the slide and its effects, and under the pointer.
const embeds = new FolioViewer.EmbedLayer((id, event) => send({ type: "embed", id, event }));
pointerEl.before(embeds.element);

// The embeds of the slide shown. A step's views come after the view moves
// to it: until then those of the step before go on.
function drawEmbeds() {
  const { list } = shownPage;
  // But on a black step nothing of them shows.
  const black = FolioViewer.isBlack(slides.get(at.slide)?.effects, at.step);
  if (!runtime || runtime.slide !== at.slide || !list) embeds.show(null);
  else if (black || samePlace(runtime, at)) {
    embeds.show({ slide: at.slide, width: list.width, height: list.height, elements: runtime.elements, black });
  }
  screenEmbeds();
}

// The blank screen holds them, and the presenter's pointer passes over them.
function screenEmbeds() {
  embeds.blank(blank);
  embeds.interactive(!pointing);
}

// They wait for the transition to their slide to end.
function effectPlays({ kind, phase }) {
  if (kind === "transition" && phase !== "middle") embeds.hide(phase === "start");
}

// The list a place shows when its elements' views change it.
function runtimeListAt(place) {
  if (!runtime || !runtime.list || !samePlace(runtime, place)) return null;
  return runtime.list;
}

// Whether this window asked for the focus to move, or to go, and the
// number of the message that asked: keys pressed until views acknowledge
// that message follow what it asked, not the views, which the server has
// not answered it in yet.
let focusAsked = null;
let focusSeq = 0;

function askFocus(focused) {
  focusAsked = focused;
  focusSeq = seq;
}

// A new connection numbers its messages from 1 again: nothing it asked
// before is waited for.
function runtimeConnected() {
  focusAsked = null;
  focusSeq = 0;
}

function runtimeViews(message) {
  // The same painted page as the views before: the server does not send
  // it again.
  const same = runtime && runtime.list && message.page && runtime.painted === message.painted
    && samePlace(runtime, message);
  runtime = { ...message, list: same ? runtime.list : null };
  if ((message.ack || 0) >= focusSeq) focusAsked = null;
  drawOverlay();
  drawMirror();
  drawEmbeds();
  // Without a painted page, the step's layout shows the elements.
  if (!message.page) show();
}

// A painted page: the slide, `PAINTED` and the step, then the list.
function runtimePage(s, step, data) {
  if (!runtime || runtime.slide !== s || runtime.step !== step) return;
  let decoded;
  try {
    decoded = decode(new Uint8Array(data, 12));
  } catch (e) {
    return;
  }
  if (decoded.kind !== "list") return;
  runtime.list = decoded.list;
  show();
}

// The elements of the place shown, that its step shows.
function shownElements() {
  if (!runtime || !samePlace(runtime, at)) return [];
  return runtime.elements.filter((e) => !e.hidden);
}

// The boxes over the elements, which tests and styles find them by, with a
// ring round the focused one.
function drawOverlay() {
  overlayEl.replaceChildren();
  if (!zoom) return;
  for (const element of shownElements()) {
    const box = document.createElement("div");
    box.className = "dynamic" + (element.focused ? " focused" : "");
    const [x, y, w, h] = element.rect;
    box.style.left = `${x * zoom}px`;
    box.style.top = `${y * zoom}px`;
    box.style.width = `${w * zoom}px`;
    box.style.height = `${h * zoom}px`;
    box.dataset.id = element.id;
    box.dataset.states = element.states.join(" ");
    overlayEl.appendChild(box);
  }
}

// The accessible mirror (SPEC §10.6): each element of the slide shown with
// its role, name, value and states, which assistive technology reads; the
// updates are announced politely.
function drawMirror() {
  const items = runtime && samePlace(runtime, at) ? runtime.mirror : [];
  const kept = new Map([...mirrorEl.children].map((el) => [el.dataset.id, el]));
  const order = [];
  for (const item of items) {
    let el = kept.get(item.id);
    if (!el) {
      el = document.createElement("div");
      el.dataset.id = item.id;
    }
    el.setAttribute("role", item.role);
    // A status is read when asked, not at each tick of its clock.
    if (item.role === "status") el.setAttribute("aria-live", "off");
    else el.removeAttribute("aria-live");
    if (item.label) el.setAttribute("aria-label", item.label);
    else el.removeAttribute("aria-label");
    const set = (name, value) => {
      if (value === null || value === undefined) el.removeAttribute(name);
      else el.setAttribute(name, String(value));
    };
    set("aria-valuenow", item.now);
    set("aria-valuemin", item.min);
    set("aria-valuemax", item.max);
    set("aria-valuetext", item.text);
    set("aria-checked", item.checked);
    set("aria-disabled", item.states.includes("disabled") ? true : null);
    set("aria-current", item.focused ? true : null);
    el.dataset.states = item.states.join(" ");
    const words = [item.label, item.text].filter(Boolean).join(": ");
    if (el.textContent !== words) el.textContent = words;
    order.push(el);
  }
  mirrorEl.replaceChildren(...order);
}

// Where an event is on the slide, in points.
function slidePoint(event) {
  const box = slideEl.getBoundingClientRect();
  return [(event.clientX - box.left) / zoom, (event.clientY - box.top) / zoom];
}

// The element under a point of the slide, the last placed on top.
function elementAt(point) {
  const elements = shownElements();
  for (let i = elements.length - 1; i >= 0; i--) {
    const [x, y, w, h] = elements[i].rect;
    if (point[0] >= x && point[0] <= x + w && point[1] >= y && point[1] <= y + h) {
      return elements[i];
    }
  }
  return null;
}

// A press that began over an element: the element and whether it moved.
let pressed = null;
// Whether the last click belonged to the elements, so that it does not
// move the deck on.
let tookClick = false;

stage.addEventListener("pointerdown", (event) => {
  tookClick = false;
  if (pointing || !zoom || event.button !== 0) return;
  const point = slidePoint(event);
  const element = elementAt(point);
  if (!element) return;
  pressed = { id: element.id };
  tookClick = true;
  stage.setPointerCapture(event.pointerId);
  // A press focuses the element it is on, wherever it ends.
  if (send({ type: "input", pointer: "down", at: point })) askFocus(true);
  event.preventDefault();
});

stage.addEventListener("pointermove", (event) => {
  if (!pressed) return;
  send({ type: "input", pointer: "move", at: slidePoint(event) });
});

stage.addEventListener("pointerup", (event) => {
  if (!pressed) return;
  const point = slidePoint(event);
  send({ type: "input", pointer: "up", at: point });
  const element = elementAt(point);
  if (element && element.id === pressed.id) send({ type: "input", pointer: "click", at: point });
  pressed = null;
});

stage.addEventListener("pointercancel", () => {
  pressed = null;
});

// Whether a click belongs to the elements: one on an element, or the click
// that takes the focus away from one.
function runtimeTakesClick() {
  if (tookClick) {
    tookClick = false;
    return true;
  }
  const focused = focusAsked !== null ? focusAsked : shownElements().some((e) => e.focused);
  if (focused) {
    if (send({ type: "blur" })) askFocus(false);
    return true;
  }
  return false;
}

// Keys for the elements: Tab and Shift+Tab move the focus through them,
// Escape takes it away, S and K are the presenter's start and pause keys,
// and the arrows, Home, End, Enter, Space and characters reach the focused
// element. PageUp and PageDown, which clickers send, always move the deck.
function runtimeKey(event) {
  if (!runtime) return false;
  const focused = focusAsked !== null ? focusAsked : shownElements().some((e) => e.focused);
  const key = event.key;
  if (key === "Tab") {
    if (!shownElements().length) return false;
    if (send({ type: "tab", back: event.shiftKey })) askFocus(true);
    return true;
  }
  if (key === "Escape" && focused) {
    send({ type: "key", key });
    if (send({ type: "blur" })) askFocus(false);
    return true;
  }
  if (!focused) {
    if (key === "s" || key === "S") {
      send({ type: "start" });
      return true;
    }
    if (key === "k" || key === "K") {
      send({ type: "pause" });
      return true;
    }
    return false;
  }
  if (key === "PageUp" || key === "PageDown") return false;
  if (key.length === 1 || [
    "Enter", "Backspace", "Delete", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown",
    "Home", "End",
  ].includes(key)) {
    send({ type: "key", key });
    return true;
  }
  return false;
}

// After `show()` draws a place: the boxes, the mirror and the embeds for it.
function runtimeShown() {
  drawOverlay();
  drawMirror();
  drawEmbeds();
}
