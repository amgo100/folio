// A development extension for Folio: it runs `folio lsp` (SPEC §12.3) and
// opens the browser preview that the language server runs (SPEC §12.2),
// keeping the two in step: the cursor scrolls the preview (`folio/reveal`),
// and a click on a page selects its source (`window/showDocument`, which
// the language client handles). Folio: Inspect Styles shows, in a panel
// beside the editor, which rules style the element at the cursor
// (`folio/styles`). Go to Definition on an element that no file declares
// opens its schema page (`folio-schema:`, from `folio/schema`).
const vscode = require('vscode');
const { LanguageClient, TransportKind } = require('vscode-languageclient/node');

let client;
let previewRunning = false;
let timer;
let stylesPanel;
let stylesTimer;
let stylesBuild = {};
let lastEditor;

exports.activate = (context) => {
  // The channel exists from the start, so a quiet server still shows in
  // View → Output.
  const output = vscode.window.createOutputChannel('Folio');
  context.subscriptions.push(output);
  const config = vscode.workspace.getConfiguration('folio');
  // `folio.path` wins over $FOLIO_LSP_PATH: say which was used, and what
  // version it is, so that a stale setting is seen.
  const setting = config.get('path');
  const command = setting || process.env.FOLIO_LSP_PATH || 'folio';
  const from = setting
    ? 'the folio.path setting'
    : process.env.FOLIO_LSP_PATH ? 'FOLIO_LSP_PATH' : 'the PATH';
  output.appendLine(`Starting ${command} lsp (from ${from}).`);
  // Started in the extension's own folder: Windows looks for a program
  // named without a path in the folder it starts in before the PATH, and
  // a project may hold a `folio.exe`.
  const options = { cwd: context.extensionPath };
  require('child_process').execFile(command, ['--version'], options, (error, stdout) => {
    output.appendLine(error
      ? `Could not ask ${command} for its version: ${error.message}`
      : `Version: ${stdout.trim()}`);
  });
  client = new LanguageClient('folio', 'Folio',
    { command, args: ['lsp'], transport: TransportKind.stdio, options },
    {
      outputChannel: output,
      // Sources, and the project files, whose saves the server reads.
      documentSelector: [
        { scheme: 'file', language: 'folio' },
        { scheme: 'file', pattern: '**/folio.{toml,lock}' },
      ],
      // Changes made outside the editor too.
      synchronize: { fileEvents: vscode.workspace.createFileSystemWatcher('**/*') },
    });

  context.subscriptions.push(vscode.commands.registerCommand('folio.openPreview', async () => {
    try {
      const result = await client.sendRequest('workspace/executeCommand', {
        command: 'folio.preview',
        arguments: [],
      });
      // Where the editor runs on another machine than the language server
      // (VS Code Remote, Codespaces), the preview's port is forwarded and
      // reached through another address, which the preview must be told
      // to accept (D-397-1). Locally the address is the same.
      const local = vscode.Uri.parse(result.url);
      const external = await vscode.env.asExternalUri(local);
      if (external.scheme !== local.scheme || external.authority !== local.authority) {
        await client.sendRequest('workspace/executeCommand', {
          command: 'folio.preview',
          arguments: [{ externalUri: external.toString(true) }],
        });
      }
      if (vscode.workspace.getConfiguration('folio').get('preview.openIn') === 'editor') {
        await vscode.commands.executeCommand('simpleBrowser.show', external.toString(true));
      } else {
        // The local address: VS Code forwards it itself, as asExternalUri
        // did, and would forward the external one a second time.
        await vscode.env.openExternal(local);
      }
      previewRunning = true;
      const editor = vscode.window.activeTextEditor;
      if (editor) reveal(editor);
    } catch (e) {
      vscode.window.showErrorMessage(`Folio: cannot open the preview: ${e.message || e}`);
    }
  }));

  // The schema pages of elements no file declares, as Markdown.
  context.subscriptions.push(vscode.workspace.registerTextDocumentContentProvider('folio-schema', {
    provideTextDocumentContent: async (uri) => {
      try {
        const answer = await client.sendRequest('folio/schema', { uri: uri.toString() });
        return answer.text;
      } catch (e) {
        return `The schema of this element is not available: ${e.message || e}`;
      }
    },
  }));
  context.subscriptions.push(vscode.workspace.onDidOpenTextDocument((document) => {
    if (document.uri.scheme === 'folio-schema' && document.languageId !== 'markdown') {
      vscode.languages.setTextDocumentLanguage(document, 'markdown');
    }
  }));

  context.subscriptions.push(vscode.commands.registerCommand('folio.inspectStyles', () => {
    if (stylesPanel) {
      stylesPanel.reveal(vscode.ViewColumn.Beside, true);
    } else {
      stylesPanel = vscode.window.createWebviewPanel('folioStyles', 'Folio Styles',
        { viewColumn: vscode.ViewColumn.Beside, preserveFocus: true },
        { enableScripts: true });
      stylesPanel.onDidDispose(() => { stylesPanel = undefined; stylesBuild = {}; });
      stylesPanel.webview.onDidReceiveMessage(onStylesMessage);
      stylesPanel.webview.html = stylesHtml();
    }
    const editor = vscode.window.activeTextEditor;
    if (editor) inspect(editor);
  }));

  context.subscriptions.push(vscode.window.onDidChangeTextEditorSelection((event) => {
    if (!stylesPanel || !isContent(event.textEditor)) return;
    clearTimeout(stylesTimer);
    stylesTimer = setTimeout(() => inspect(event.textEditor), 200);
  }));

  context.subscriptions.push(vscode.window.onDidChangeTextEditorSelection((event) => {
    if (!previewRunning || event.textEditor.document.languageId !== 'folio') return;
    if (!vscode.workspace.getConfiguration('folio').get('preview.followCursor')) return;
    clearTimeout(timer);
    timer = setTimeout(() => reveal(event.textEditor), 100);
  }));

  return client.start();
};

function reveal(editor) {
  if (!client || editor.document.languageId !== 'folio') return;
  const position = editor.selection.active;
  client.sendNotification('folio/reveal', {
    textDocument: { uri: client.code2ProtocolConverter.asUri(editor.document.uri) },
    position: { line: position.line, character: position.character },
  });
}

// Whether an editor shows a content file: stylesheets hold no elements, and
// the panel keeps its answer while one is shown, such as a declaration
// opened from it.
function isContent(editor) {
  return editor.document.languageId === 'folio' && editor.document.uri.path.endsWith('.fol');
}

// Asks the server which rules style the element at the cursor, and shows
// the answer in the panel.
async function inspect(editor) {
  if (!client || !stylesPanel || !isContent(editor)) return;
  lastEditor = editor;
  const position = editor.selection.active;
  try {
    const answer = await client.sendRequest('folio/styles', {
      textDocument: { uri: client.code2ProtocolConverter.asUri(editor.document.uri) },
      position: { line: position.line, character: position.character },
      ...stylesBuild,
    });
    if (stylesPanel) stylesPanel.webview.postMessage({ answer });
  } catch (e) {
    // A build chosen before the manifest changed: back to the default.
    if (Object.keys(stylesBuild).length > 0) {
      stylesBuild = {};
      return inspect(editor);
    }
    if (stylesPanel) stylesPanel.webview.postMessage({ error: e.message || String(e) });
  }
}

// Messages from the panel: open a declaration, or choose the build.
async function onStylesMessage(message) {
  if (message.ready) {
    // The panel's script has loaded: what was posted before it is lost.
    const editor = lastEditor || vscode.window.activeTextEditor;
    if (editor && isContent(editor)) inspect(editor);
  } else if (message.open) {
    const uri = vscode.Uri.parse(message.open.uri);
    const r = message.open.range;
    const range = new vscode.Range(r.start.line, r.start.character, r.end.line, r.end.character);
    await vscode.window.showTextDocument(uri, { selection: range, viewColumn: vscode.ViewColumn.One });
  } else if (message.build) {
    stylesBuild = message.build;
    if (lastEditor) inspect(lastEditor);
  }
}

// The panel: the element, a choice of build, and a table of its computed
// properties, each with the declaration that sets it and those it
// overrides, struck through.
function stylesHtml() {
  const nonce = require('crypto').randomBytes(16).toString('base64');
  return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}';">
<style nonce="${nonce}">
body { font-family: var(--vscode-font-family); font-size: var(--vscode-font-size); color: var(--vscode-foreground); }
table { border-collapse: collapse; width: 100%; }
td { vertical-align: top; padding: 2px 6px; border-bottom: 1px solid var(--vscode-panel-border); }
.name { font-family: var(--vscode-editor-font-family); white-space: nowrap; }
.value { font-family: var(--vscode-editor-font-family); }
.decl { font-family: var(--vscode-editor-font-family); }
.overridden { text-decoration: line-through; opacity: 0.6; }
.badge { font-size: 0.85em; padding: 0 4px; border-radius: 3px; background: var(--vscode-badge-background); color: var(--vscode-badge-foreground); }
.override { background: var(--vscode-inputValidation-warningBackground); }
.source { opacity: 0.7; }
a { color: var(--vscode-textLink-foreground); cursor: pointer; }
</style></head><body>
<p id="head">Move the cursor onto an element.</p>
<p><label>Build <select id="build"></select></label>
<label><input type="checkbox" id="all"> all properties</label></p>
<table id="table"></table>
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
let answer = null;
const esc = (t) => String(t ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
function decl(d, overridden) {
  const where = d.uri ? '<a data-open="' + esc(JSON.stringify({ uri: d.uri, range: d.range })) + '">' + esc(d.uri.split('/').pop()) + ':' + (d.range.start.line + 1) + '</a>' : '';
  const spec = d.specificity ? ' (' + d.specificity.join(',') + ')' : '';
  return '<div class="decl' + (overridden ? ' overridden' : '') + '">'
    + '<span class="badge' + (d.override ? ' override' : '') + '">' + esc(d.origin) + (d.override ? ' · override' : '') + '</span> '
    + esc(d.selector ?? 'own') + esc(spec) + ' — ' + esc(d.text ?? '') + (d.fits ? '' : ' (value does not fit)') + ' ' + where + '</div>';
}
function render() {
  const table = document.getElementById('table');
  if (!answer) { table.innerHTML = ''; return; }
  const all = document.getElementById('all').checked;
  const e = answer.element;
  document.getElementById('head').innerHTML = '<b>' + esc(e.name) + '</b>' + (e.label ? ' &lt;' + esc(e.label) + '&gt;' : '');
  const select = document.getElementById('build');
  const current = JSON.stringify(answer.build);
  select.innerHTML = answer.builds.map((b) => {
    const value = JSON.stringify(b);
    return '<option value="' + esc(value) + '"' + (value === current ? ' selected' : '') + '>' + esc((b.variant ?? '') + ' ' + b.target) + '</option>';
  }).join('');
  table.innerHTML = answer.properties
    .filter((p) => all || p.declaration || p.overridden.length)
    .map((p) => '<tr><td class="name">' + esc(p.name) + '</td><td class="value">' + esc(p.value)
      + ' <span class="source">' + esc(p.source) + '</span></td><td>'
      + (p.declaration ? decl(p.declaration, false) : '') + p.overridden.map((d) => decl(d, true)).join('')
      + '</td></tr>').join('');
}
window.addEventListener('message', (event) => {
  if (event.data.error) {
    document.getElementById('head').textContent = event.data.error;
    answer = null;
  } else if (event.data.answer === null) {
    document.getElementById('head').textContent = 'No element here.';
    answer = null;
  } else {
    answer = event.data.answer;
  }
  render();
});
document.getElementById('all').addEventListener('change', render);
document.getElementById('build').addEventListener('change', (event) => {
  vscode.postMessage({ build: JSON.parse(event.target.value) });
});
vscode.postMessage({ ready: true });
document.addEventListener('click', (event) => {
  const open = event.target.getAttribute && event.target.getAttribute('data-open');
  if (open) vscode.postMessage({ open: JSON.parse(open) });
});
</script></body></html>`;
}

exports.deactivate = () => client && client.stop();
