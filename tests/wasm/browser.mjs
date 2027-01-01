// The browser test of #1390, which scripts/check.sh runs: corpus projects
// opened in headless Chromium through @folio/client's `openWorker`, on the
// compiler built for WebAssembly (`crates/folio-wasm`) in a Web Worker
// (worker.mjs). Every build's output must have the SHA-256 the
// determinism test records for the native build
// (`crates/folio/tests/determinism/digests/<project>.txt`), and the
// acceptance lesson's deck must step through every slide and step, move by label and
// draw a thumbnail. The projects are the lesson and `figures`, whose SVG,
// PDF and raster figures go through the rasteriser's SIMD paths in the
// pictures DOCX keeps as fallbacks (third_party/README.md).
//
// Usage: node browser.mjs <folio-wasm web build dir> <@folio/client dist dir>
// Exits 0 with a note where Playwright is missing, as the preview's browser
// tests skip.
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const [pkg, client] = process.argv.slice(2).map((p) => path.resolve(p));
if (!pkg || !client) {
  console.error('usage: node browser.mjs <folio-wasm web build> <@folio/client dist>');
  process.exit(2);
}

let chromium;
try {
  ({ chromium } = createRequire(path.join(here, 'browser.mjs'))('playwright'));
  if (!fs.existsSync(chromium.executablePath())) throw new Error('no Chromium');
} catch {
  console.log('skipped: Playwright with Chromium is not installed');
  process.exit(0);
}

const corpus = path.join(root, 'tests/corpus');
// The digests of a project's native outputs, by file name
// (`lesson-slides.pdf`).
const digests = (name) => Object.fromEntries(
  fs.readFileSync(path.join(root, `crates/folio/tests/determinism/digests/${name}.txt`), 'utf8')
    .split('\n').filter(Boolean).map((l) => l.split(/\s+/)).map(([d, f]) => [f, d]));

// Each project's files by kind, as paths under /project/<name>/, and the
// digests its builds must have.
const projects = ['lesson', 'figures', 'timers'].map((name) => {
  const dir = path.join(corpus, name);
  const sources = [], files = [], fonts = [];
  (function walk(d) {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const p = path.join(d, e.name);
      const rel = path.relative(dir, p).split(path.sep).join('/');
      if (e.isDirectory()) { if (e.name !== 'out') walk(p); }
      else if (rel === 'folio.toml' || rel === 'folio.lock') continue;
      else if (/\.(fol|fsty)$/.test(rel)) sources.push(rel);
      else if (rel.startsWith('fonts/') && /\.(otf|ttf|otc|ttc)$/i.test(rel)) fonts.push(rel);
      else files.push(rel);
    }
  })(dir);
  return { name, sources, files, fonts, lockfile: fs.existsSync(path.join(dir, 'folio.lock')), expected: digests(name) };
});

// What the page runs: opens the project in the worker, compiles every
// build and steps the deck; `window.result` is `{ lines, failures }`.
const page = `<!DOCTYPE html><script type="module">
import { openWorker } from '/client/index.js';
const lines = [], failures = [];
const fail = (m) => failures.push(m);
const time = async (label, f) => { const t = performance.now(); const r = await f(); lines.push(label + ': ' + (performance.now() - t).toFixed(0) + ' ms'); return r; };
const hex = async (bytes) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map((b) => b.toString(16).padStart(2, '0')).join('');
const bytes = async (r) => new Uint8Array(await r.arrayBuffer());
const worker = new Worker('/worker.mjs', { type: 'module' });
try {
 for (const p of ${JSON.stringify(projects)}) {
  const get = async (f) => fetch('/project/' + p.name + '/' + f.split('/').map(encodeURIComponent).join('/'));
  const init = {
    manifest: await (await get('folio.toml')).text(),
    lockfile: p.lockfile ? await (await get('folio.lock')).text() : null,
    sources: await Promise.all(p.sources.map(async (f) => [f, await (await get(f)).text()])),
    files: await Promise.all(p.files.map(async (f) => [f, await bytes(await get(f))])),
    fonts: await Promise.all(p.fonts.map(async (f) => ({ path: f, bytes: await bytes(await get(f)) }))),
  };
  const project = await time(p.name + ': open in a worker', () => openWorker(worker, init));
  lines.push('compiler ' + await project.compilerVersion());
  const expected = p.expected;
  const builds = await time(p.name + ': compile every build', () => project.compileAll());
  const seen = new Set();
  for (const b of builds) {
    const name = p.name + '-' + b.variant + '.' + b.target;
    seen.add(name);
    if (b.hasErrors) fail(name + ' has errors: ' + b.diagnostics);
    if (!b.output) { fail(name + ' has no output'); continue; }
    const digest = await hex(b.output);
    lines.push(name + ' ' + digest.slice(0, 16));
    if (digest !== expected[name]) fail(name + ': ' + digest + ', natively ' + expected[name]);
  }
  for (const name of Object.keys(expected)) if (!seen.has(name)) fail('no build of ' + name);
  if (p.name !== 'lesson') { project.close(); continue; }

  const deck = await time('open the deck', () => project.deck('slides'));
  if (!deck) throw new Error('the lesson has no deck');
  const slides = await deck.slideCount();
  const outline = await deck.outline();
  let steps = 0, items = 0;
  await time('lay out every step', async () => {
    for (let s = 0; s < slides; s++) {
      const count = outline.slides[s].steps;
      for (let st = 1; st <= count; st++) {
        const step = await deck.step(s, st);
        steps++;
        if (!(step.width > 0) || step.lists.length === 0 || step.lists.some((l) => l.length === 0)) fail('slide ' + s + ' step ' + st + ' is empty');
        items += step.lists.length;
      }
    }
  });
  lines.push(slides + ' slides, ' + steps + ' steps, ' + items + ' pages');
  if (slides !== 20) fail(slides + ' slides, not 20');
  let moves = 0;
  await deck.goTo(0, 1);
  while (await deck.forward()) moves++;
  // Every page of every step: the lesson's slide 16 is longer than its page.
  if (moves !== items - 1) fail('forward moved ' + moves + ' times through ' + items + ' pages');
  if (!(await deck.goToLabel('eq:flight'))) fail('goToLabel did not move');
  const png = await deck.thumbnail(0, 1, 320);
  if (png[0] !== 0x89 || png[1] !== 0x50) fail('the thumbnail is not a PNG');
  deck.release();
  project.close();
 }
 // Spell checking (D-1587-1): the module carries no dictionaries, and the
 // page loads the English one it fetches, on the page's own thread.
 const wasm = await import('/pkg/folio_wasm.js');
 await wasm.default();
 const spelt = new wasm.Project('[project]\\nentry = "main.fol"\\nedition = "2027"\\ncompiler = "0.1.0-alpha.10"\\nlang = "en-GB"\\n', null);
 spelt.setSource('main.fol', 'A wave of recieved energy.\\n');
 if (spelt.spelling('pdf').length !== 0) fail('a word is misspelt before a dictionary is loaded');
 wasm.loadDictionary('en-GB', await bytes(await fetch('/dictionaries/en-GB.aff')), await bytes(await fetch('/dictionaries/en-GB.dic.zz')));
 const found = spelt.spelling('pdf');
 lines.push('spelling: ' + JSON.stringify(found) + ', dictionaries ' + wasm.dictionaries().join(', '));
 if (found.length !== 1 || found[0].word !== 'recieved' || found[0].start !== 10) fail('spelling found ' + JSON.stringify(found));
 if (spelt.suggest('en-GB', 'recieved')[0] !== 'received') fail('no suggestion for recieved');
 spelt.free();
 // An element of a package (D-1641-1): a click on the score of the
 // example package, counted and drawn by the package on the page's thread.
 const quiz = ${JSON.stringify(projects.find((p) => p.name === 'timers'))};
 const read = async (f) => fetch('/project/timers/' + f);
 const timers = new wasm.Project(await (await read('folio.toml')).text(), await (await read('folio.lock')).text());
 for (const f of quiz.sources) timers.setSource(f, await (await read(f)).text());
 for (const f of quiz.files) timers.setFile(f, await bytes(await read(f)));
 const live = timers.deck('slides');
 live.goTo(2, 1);
 const score = () => live.views().elements.find((e) => 'points' in e.values);
 const [x, y, w, h] = score().rect;
 for (let i = 0; i < 3; i++) await time('a click a package answers', () => live.pointer('click', x + w / 2, y + h / 2));
 lines.push('score: ' + JSON.stringify(score().values) + ' ' + score().states);
 if (score().values.points !== 3 || score().states[0] !== 'won') fail('the score did not count');
 if (!live.painted()) fail('the score was not painted');
 live.free();
 timers.free();
} catch (e) { fail('error: ' + (e?.stack ?? e)); }
window.result = { lines, failures };
</script>`;

const types = { '.wasm': 'application/wasm', '.js': 'text/javascript', '.mjs': 'text/javascript' };
const mounts = [['/pkg/', pkg], ['/client/', client], ['/project/', corpus], ['/dictionaries/', path.join(root, 'dictionaries')]];
const server = http.createServer((req, res) => {
  const url = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  let file;
  if (url === '/') { res.writeHead(200, { 'content-type': 'text/html' }); res.end(page); return; }
  if (url === '/worker.mjs') file = path.join(here, 'worker.mjs');
  for (const [prefix, dir] of mounts) {
    if (url.startsWith(prefix)) {
      const f = path.resolve(dir, '.' + url.slice(prefix.length - 1));
      if (f.startsWith(dir + path.sep)) file = f;
    }
  }
  if (!file || !fs.existsSync(file) || !fs.statSync(file).isFile()) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { 'content-type': types[path.extname(file)] ?? 'application/octet-stream' });
  fs.createReadStream(file).pipe(res);
});
server.listen(0, '127.0.0.1', async () => {
  const browser = await chromium.launch();
  let failed = true;
  try {
    const tab = await browser.newPage();
    tab.on('pageerror', (e) => console.error('page error:', e.message));
    tab.on('console', (m) => { if (m.type() === 'error') console.error('console:', m.text()); });
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    await tab.waitForFunction('window.result', null, { timeout: 600000 });
    const { lines, failures } = await tab.evaluate('window.result');
    console.log(lines.join('\n'));
    for (const f of failures) console.error('FAILED: ' + f);
    failed = failures.length > 0;
  } finally {
    await browser.close();
    server.close();
  }
  process.exit(failed ? 1 : 0);
});
