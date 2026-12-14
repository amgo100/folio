// Runs script.mjs in Node on a corpus project, or in Chromium with
// --browser. Usage: node node.mjs <project dir> [--browser] [--variant=..]
// [--deck=..] [--source=..] [--edit=..] (README.md).
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { run } from './script.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const dir = args.find((a) => !a.startsWith('--'));
// What to build and edit: the acceptance lesson's unless flags say.
const flag = (name, value) => args.find((a) => a.startsWith(`--${name}=`))?.slice(name.length + 3) ?? value;
const opts = {
  variant: flag('variant', 'slides'),
  deck: flag('deck', 'slides'),
  source: flag('source', 'main.fol'),
  edit: flag('edit', 'Projectile motion'),
};
const files = new Map();
(function walk(d) {
  for (const e of fs.readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    if (e.isDirectory()) { if (e.name !== 'out') walk(p); }
    else files.set(path.relative(dir, p).split(path.sep).join('/'), new Uint8Array(fs.readFileSync(p)));
  }
})(dir);

if (!args.includes('--browser')) {
  const { Harness } = createRequire(import.meta.url)(path.join(here, 'pkg/node/folio_wasm_harness.js'));
  console.log(run(Harness, files, () => performance.now(), opts).join('\n'));
} else {
  // Serves the web build, this directory's scripts and the project's files
  // on 127.0.0.1, and runs the script in headless Chromium.
  const { chromium } = createRequire(path.join(here, 'node.mjs'))('playwright');
  const listing = JSON.stringify([...files.keys()]);
  const types = { '.wasm': 'application/wasm', '.js': 'text/javascript', '.mjs': 'text/javascript' };
  const server = http.createServer((req, res) => {
    const url = decodeURIComponent(req.url);
    let body;
    if (url === '/') body = `<!DOCTYPE html><script type="module">
      import init, { Harness } from '/pkg/web/folio_wasm_harness.js';
      import { run } from '/script.mjs';
      try {
        await init();
        const files = new Map();
        for (const p of ${listing}) {
          const url = '/project/' + p.split('/').map(encodeURIComponent).join('/');
          files.set(p, new Uint8Array(await (await fetch(url)).arrayBuffer()));
        }
        window.lines = run(Harness, files, () => performance.now(), ${JSON.stringify(opts)});
      } catch (e) { window.lines = ['error: ' + e]; }
    </script>`;
    else if (url.startsWith('/project/')) body = files.get(url.slice(9));
    else {
      const file = path.resolve(here, '.' + url);
      if (file.startsWith(here + path.sep) && fs.existsSync(file) && fs.statSync(file).isFile()) body = fs.readFileSync(file);
    }
    if (body === undefined) { res.writeHead(404); res.end(); return; }
    res.writeHead(200, { 'content-type': types[path.extname(url)] ?? 'text/html' });
    res.end(body);
  });
  server.listen(0, '127.0.0.1', async () => {
    const browser = await chromium.launch();
    const page = await browser.newPage();
    page.on('pageerror', (e) => console.error('page error:', e.message));
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction('window.lines', null, { timeout: 600000 });
    console.log((await page.evaluate('window.lines')).join('\n'));
    await browser.close();
    server.close();
  });
}
