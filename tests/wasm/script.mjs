// The measurements of #1390, the same in Node and Chromium: `run` takes the
// harness's `Harness` class, the project's files (path → Uint8Array), a
// clock in milliseconds and the variant, deck variant, source and text to
// edit; it returns one line per measurement. src/main.rs makes the same
// calls natively.
export function run(Harness, files, now, opts) {
  const lines = [];
  const time = (label, f, show = true) => {
    const t = now();
    const r = f();
    lines.push(`${label}: ${(now() - t).toFixed(0)} ms${show ? `, ${r}` : ''}`);
    return r;
  };
  const text = (bytes) => new TextDecoder().decode(bytes);
  const h = time('world', () => {
    const h = new Harness(text(files.get('folio.toml')));
    for (const [path, bytes] of files) {
      if (path === 'folio.toml') continue;
      if (path.endsWith('.fol') || path.endsWith('.fsty')) h.set_source(path, text(bytes));
      else h.set_file(path, bytes);
    }
    return h;
  }, false);
  for (const target of ['pdf', 'pptx']) {
    time(`${target} ${opts.variant}, cold`, () => h.compile(target, opts.variant));
  }
  time(`pdf ${opts.variant}, unchanged`, () => h.compile('pdf', opts.variant));
  for (let i = 1; i <= 3; i++) {
    if (!h.replace(opts.source, opts.edit, `${opts.edit} ${i}`)) {
      throw new Error(`no "${opts.edit}" in ${opts.source} to edit`);
    }
    time(`pdf ${opts.variant}, edit ${i}`, () => h.compile('pdf', opts.variant));
  }
  const slides = time(`present ${opts.deck}`, () => h.present(opts.deck));
  let steps = 0, worst = 0;
  const t = now();
  for (let s = 0; s < slides; s++) {
    const before = now();
    steps += h.prepare(s)[0];
    worst = Math.max(worst, now() - before);
  }
  lines.push(`step through ${slides} slides, ${steps} steps: ${(now() - t).toFixed(0)} ms, slowest slide ${worst.toFixed(0)} ms`);
  return lines;
}
