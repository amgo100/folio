// The browser test of #1390, which scripts/check.sh runs: the acceptance
// lesson opened in headless Chromium through @folio/client's `openWorker`,
// on the compiler built for WebAssembly (`crates/folio-wasm`) in a Web
// Worker (worker.mjs). Every build's output must have the SHA-256 the
// determinism test records for the native build
// (`crates/folio/tests/determinism/digests.txt`), and the deck must step
// through every slide and step, move by label and draw a thumbnail.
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

const project = path.join(root, 'tests/corpus/lesson');
const sources = [], files = [];
(function walk(dir) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    const rel = path.relative(project, p).split(path.sep).join('/');
    if (e.isDirectory()) { if (e.name !== 'out') walk(p); }
    else if (rel === 'folio.toml' || rel === 'folio.lock') continue;
    else if (/\.(fol|fsty)$/.test(rel)) sources.push(rel);
    else files.push(rel);
  }
})(project);
const lockfile = path.join(project, 'folio.lock');

// The digests of the native outputs, by file name (`lesson-slides.pdf`).
const digests = new Map(fs.readFileSync(path.join(root, 'crates/folio/tests/determinism/digests.txt'), 'utf8')
  .split('\n').filter(Boolean).map((l) => l.split(/\s+/)).map(([d, f]) => [f, d]));
const expected = Object.fromEntries([...digests].filter(([f]) => f.startsWith('lesson-')));

// What the page runs: opens the project in the worker, compiles every
// build and steps the deck; `window.result` is `{ lines, failures }`.
const page = `<!DOCTYPE html><script type="module">
import { openWorker } from '/client/index.js';
const lines = [], failures = [];
const fail = (m) => failures.push(m);
const time = async (label, f) => { const t = performance.now(); const r = await f(); lines.push(label + ': ' + (performance.now() - t).toFixed(0) + ' ms'); return r; };
const hex = async (bytes) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map((b) => b.toString(16).padStart(2, '0')).join('');
try {
  const get = async (p) => fetch('/project/' + p.split('/').map(encodeURIComponent).join('/'));
  const init = {
    manifest: await (await get('folio.toml')).text(),
    lockfile: ${fs.existsSync(lockfile)} ? await (await get('folio.lock')).text() : null,
    sources: await Promise.all(${JSON.stringify(sources)}.map(async (p) => [p, await (await get(p)).text()])),
    files: await Promise.all(${JSON.stringify(files)}.map(async (p) => [p, new Uint8Array(await (await get(p)).arrayBuffer())])),
  };
  const worker = new Worker('/worker.mjs', { type: 'module' });
  const project = await time('open in a worker', () => openWorker(worker, init));
  lines.push('compiler ' + await project.compilerVersion());
  const expected = ${JSON.stringify(expected)};
  const builds = await time('compile every build', () => project.compileAll());
  const seen = new Set();
  for (const b of builds) {
    const name = 'lesson-' + b.variant + '.' + b.target;
    seen.add(name);
    if (b.hasErrors) fail(name + ' has errors: ' + b.diagnostics);
    if (!b.output) { fail(name + ' has no output'); continue; }
    const digest = await hex(b.output);
    lines.push(name + ' ' + digest.slice(0, 16));
    if (digest !== expected[name]) fail(name + ': ' + digest + ', natively ' + expected[name]);
  }
  for (const name of Object.keys(expected)) if (!seen.has(name)) fail('no build of ' + name);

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
  if (moves !== steps - 1) fail('forward moved ' + moves + ' times through ' + steps + ' steps');
  if (!(await deck.goToLabel('eq:flight'))) fail('goToLabel did not move');
  const png = await deck.thumbnail(0, 1, 320);
  if (png[0] !== 0x89 || png[1] !== 0x50) fail('the thumbnail is not a PNG');
  deck.release();
  project.close();
} catch (e) { fail('error: ' + (e?.stack ?? e)); }
window.result = { lines, failures };
</script>`;

const types = { '.wasm': 'application/wasm', '.js': 'text/javascript', '.mjs': 'text/javascript' };
const mounts = [['/pkg/', pkg], ['/client/', client], ['/project/', project]];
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
