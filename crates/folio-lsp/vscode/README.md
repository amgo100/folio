# Folio development extension for VS Code

A small extension for trying `folio lsp` in VS Code while Folio has no
published editor extension. It is not part of the Rust workspace's build or
of `scripts/check.sh`, and needs Node.js only to install its one dependency.

What it does:

- runs `folio lsp`, which shows diagnostics while you type (SPEC §12.3);
- **Folio: Open Preview** (Command Palette) asks the language server to start
  the browser preview of the project and opens it, in your browser or, with
  `"folio.preview.openIn": "editor"`, in VS Code's Simple Browser;
- moving the cursor in a `.fol` file scrolls the preview to that place and
  marks it (turn off with `"folio.preview.followCursor": false`);
- clicking on a page of the preview selects the source it comes from;
- **Rename Symbol** (F2) on a label, a reference to it (`@fig:ball`) or an
  id selector (`#{fig:ball}`) renames it in every content file and
  stylesheet of the project;
- **completion** while you type, or with Ctrl+Space: element names after
  `#`, an element's fields inside its call, labels after `@`; in a
  stylesheet, element and part names in selectors, property names in a
  rule, and a property's keywords and the project's `$tokens` after its
  `:`;
- **hover** over an element, a field, a property, a token or a label to see
  its documentation: an element's fields, a property's type and initial
  value, a token's values, a label's element and number;
- **Go to Definition** (F12) on an element's call (`#callout`) or an
  element name in a selector (`callout { .. }`) opens its `#element`
  declaration, in the project or a package; on a built-in element, or one
  of a component written in Rust, it opens a page of the element's fields.
  On a reference (`@fig:ball`) or an id selector (`#{fig:ball}`) it goes to
  the label, and on a token (`$accent`, `tok.accent`) to its definition;
- **Folio: Inspect Styles** (Command Palette) opens a panel beside the
  editor that shows which rules style the element at the cursor: each
  property's value and where it comes from, the declaration that sets it
  and, struck through, those it overrides, with local overrides marked.
  Click a declaration to open it; choose another build at the top.

In VS Code Remote (SSH, containers, WSL) and in Codespaces the language
server and the preview run on the remote machine. The extension asks VS
Code for the address it forwards the preview's port to
(`vscode.env.asExternalUri`), tells the preview to accept that address too,
and opens it; every other address stays refused (SPEC §12.2, D-397-1).

The preview shows the files as saved: save, or turn on Auto Save, to see an
edit. In a file with unsaved changes the cursor and clicks may land a little
off.

## Running it

1. Build the binary: `cargo build --release --bin folio`. It is written to
   `target\release\folio.exe` (Windows) or `target/release/folio`.
2. Install the dependency, once: run `npm install` in this folder
   (`crates/folio-lsp/vscode`).
3. Close every VS Code window, so that the new one sees the environment
   variable, then start VS Code with this folder as a development extension
   and a project to open. Use your checkout's absolute paths.

   Windows (PowerShell):

   ```
   $env:FOLIO_LSP_PATH = "C:\path\to\folio\target\release\folio.exe"
   code --extensionDevelopmentPath=C:\path\to\folio\crates\folio-lsp\vscode C:\path\to\folio\tests\corpus\exam
   ```

   macOS and Linux:

   ```
   FOLIO_LSP_PATH=/path/to/folio/target/release/folio code --extensionDevelopmentPath=/path/to/folio/crates/folio-lsp/vscode /path/to/folio/tests/corpus/exam
   ```

   Instead of the variable, `"folio.path"` in the user settings can name the
   binary; VS Code ignores it in a workspace's settings, so that a project
   cannot choose what runs. When both are set, `"folio.path"` wins: clear it to use the
   variable. View → Output → "Folio" says which binary started, from where,
   and its version, so a stale setting shows there. Copying the folder into `~/.vscode/extensions` does not work:
   current VS Code ignores extensions it has not registered. To install it
   for good, package it as a VSIX with `npx @vscode/vsce package` and install
   that.
4. In the window that opens ("[Extension Development Host]"), open
   `main.fol`. View → Output → "Folio" shows the server's log.
