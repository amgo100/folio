// The page's elements as the parts of Folio Studio's window reach them
// (`index.html`).

/** The page's element with this id, which must be there. */
export function element<T extends HTMLElement = HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`the page has no #${id}`);
  return found as T;
}

/** The page's editor or panel with this id, given what it shows, or null for nothing. */
export function setModel(id: string, model: unknown): void {
  (element(id) as HTMLElement & { model: unknown }).model = model;
}

/** The text field being typed in, through the shadow roots, where it is not a dialog's or an editor's. */
export function typedField(): HTMLInputElement | HTMLTextAreaElement | null {
  let active = document.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  return active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? active : null;
}
