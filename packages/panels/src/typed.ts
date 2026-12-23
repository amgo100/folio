// Text typed in a field outlives a redraw (#1880). A browser that removes a
// field being typed in fires its `change`, which would write half a word;
// and the field made in its place, given the text, fires none when it is
// left, which would lose it. `redrawFields` does without the first and
// `restoreTyped` makes up for the second.

type Field = HTMLInputElement | HTMLTextAreaElement;

/** Runs `redraw`, which makes the fields in `root` again, without the changes their removal fires. */
export function redrawFields(root: HTMLElement, redraw: () => void): void {
  const mute = (e: Event) => e.stopImmediatePropagation();
  root.addEventListener("change", mute, { capture: true });
  try {
    redraw();
  } finally {
    root.removeEventListener("change", mute, { capture: true });
  }
}

/**
 * Gives a field made again the text typed in the one before it, and its
 * `change` once it is left with text that `written` does not have already.
 */
export function restoreTyped(field: Field, value: string, written: () => string | undefined = () => undefined): void {
  field.value = value;
  const left = () => {
    // The window left, and not the field, which it comes back to.
    if ((field.getRootNode() as Document | ShadowRoot).activeElement === field) return;
    field.removeEventListener("blur", left);
    if (field.value !== written()) field.dispatchEvent(new Event("change", { bubbles: true }));
  };
  field.addEventListener("blur", left);
}
