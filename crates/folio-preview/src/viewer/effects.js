// The effects of step changes and slide transitions in both views of
// `folio present` (SPEC §10.2, §11.4, #1302), played by @folio/viewer's
// `EffectPlayer`, as `<folio-slide>` of @folio/present plays them (#2119).
// It is loaded after the view's own script and wraps its `show()` and
// `onPainted()`: a move forward one step on a slide plays what the step
// changes, and a move forward from a slide's last step to the next slide
// plays that slide's `transition`. Going back, and any other move, shows
// the place at once, as a presentation program does. So does the next page
// of a slide longer than its page (SPEC §11.4, D-2044-1); a step that shows
// another page than the one before it plays what changes on the page it
// shows.
//
// The view draws the new place as it always does (`render.js`), and the
// player draws over it, on a canvas laid over the slide's.
//
// It reads what the view declares: `shownPage`, `at`, `slides`, `show` and
// `onPainted`; what `nav.js` declares: `forward`, `samePlace`, `pagesAt`
// and `layoutAt`; and what `render.js` declares: `zoom`, `glyphs` and
// `imageCache`.
"use strict";

const effectCanvas = document.createElement("canvas");
effectCanvas.className = "effects";
effectCanvas.setAttribute("aria-hidden", "true");
shownPage.canvas.after(effectCanvas);

const effectPlayer = new FolioViewer.EffectPlayer(effectCanvas, {
  resources: () => ({ glyphs, images: imageCache }),
  scale: () => zoom * (window.devicePixelRatio || 1),
  // Tells a test that drives the view (`folioEffects`) what plays.
  report: (report) => {
    if (typeof window.folioEffects !== "function") return;
    window.folioEffects({ ...report, slide: at.slide, step: at.step, part: at.part, probe: probe() });
  },
});

// A digest of the effects' canvas, for a test to see that frames differ.
function probe() {
  const { width, height } = effectCanvas;
  if (!width || !height) return null;
  const data = effectCanvas.getContext("2d").getImageData(0, 0, width, height).data;
  let sum = 0;
  for (let i = 0; i < data.length; i += 7) sum = (sum * 31 + data[i]) % 1000000007;
  return sum;
}

// The place last shown.
let lastShown = null;

const plainShow = show;
const plainPainted = onPainted;

// eslint-disable-next-line no-global-assign
show = function showWithEffects() {
  const before = lastShown;
  const place = { ...at };
  const list = shownPage.list;
  plainShow();
  lastShown = layoutAt(place) ? place : null;
  if (lastShown) effectPlayer.showing(shownPage.list);
  if (before && samePlace(before, place)) {
    // The same place drawn again (a resize, a status): the effects go on.
    effectPlayer.refresh();
  } else if (!lastShown || !before || !playMove(before, place, list)) {
    effectPlayer.stop();
  }
};

// Plays the effects of the move from `before`, whose list was `list`, to
// `place`, which the view has just drawn; whether any play.
function playMove(before, place, list) {
  const { effects } = slides.get(place.slide) || {};
  if (!effects || !samePlace(forward(before), place)) return false;
  if (before.slide !== place.slide) return !!list && effectPlayer.playTransition(effects, list, shownPage.list);
  if (before.step === place.step) return false;
  // What a step changes is told by the same page on the step before, as the
  // server laid it out (`layoutAt`), whose items the slide's holders name;
  // it is drawn as painted for its dynamic elements (`runtime.js`).
  const to = layoutAt(place);
  const from = pagesAt(before)[place.part] || { ...to, items: [] };
  const shown = before.part === place.part ? list : null;
  return effectPlayer.playStep(effects, place.part,
    { step: before.step, list: from, shown }, { step: place.step, list: to, shown: shownPage.list });
}

// eslint-disable-next-line no-global-assign
onPainted = function onPaintedWithEffects() {
  // Glyphs or images arrived, which the effects' pictures may lack.
  effectPlayer.refresh();
  plainPainted();
};
