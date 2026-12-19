# @folio/math-editor

The structural math editor of Folio's editor (SPEC §12.4, "Editing objects":
Math), headless. The core reads a formula as **slots** (the formula itself,
numerators and denominators, scripts, a call's arguments, a quantity's value
and unit) and **caret stops**; this package moves a caret through them and
turns keys into structural operations that write clean native math, with a
toggle to inline source editing.

- `MathEditor` keeps one formula of one buffer open: `open(at)`,
  `insertFormula(at, display)`, `key(key, modifiers)`, `type`, `insert`,
  `wrap`, `attach`, `unwrap`, `lineBreak`, `alignPoint`, `setLabel`,
  `toggleSource` and `editSource`, with `subscribe` for its state.
- Keys: arrows, Home, End, Tab and Shift-Tab move; `/` makes the item before
  the caret a numerator (or inserts a fraction), `^` and `_` scripts, `(` a
  group, `&` an alignment point, Enter a new line of a display. Space is
  typed only in a text slot, since the core spaces items. A slot is tidied as
  the caret leaves it: `x^(2)` becomes `x^2`.
- `next`, `prev`, `nextSlot`, `prevSlot`, `exit`, `up`, `down` and `stopAt`
  are the moves on a formula as data.
- `mathCaretAt` and `mathHit` place the caret on a page from a caret map
  (`Project.caretMap`) and find the offset under the pointer.
- `describeCaret(formula, caret, text)` says the caret in words for a screen
  reader ("In the denominator, after 2"), and `slotName` a slot; the formula
  itself is spoken by the core (`Project.formulaSpeech`, API 0.2.26).
- `addonMathCore(project, editor)` is the core on `folio-node` (API 0.2.13:
  `Editor.mathFormula`, `Editor.mathEdit`); a host whose core is in another
  process forwards the same four calls of `MathCore`.

A LaTeX formula (`$:tex ..$`) opens in source mode, since it has no slots.

`npm run check` type-checks and runs the tests on a scripted core.
`node test/addon.mjs <path to folio.node>` types a formula by keys on the
real addon, compiles it and undoes it.

Not yet: primes (`f'`), which the core reads as a script of the item before
them, are refused when typed; an empty slot draws nothing, so its caret
stands at the nearest glyph; and the pointer finds an offset by the line it
is on, not by height within a fraction.
