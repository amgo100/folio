# Components as JSON

`folio components --json` prints the components a project can use as one JSON document on standard output (SPEC §12.1): the first-party components that come with Folio, any other component the project declares that the compiler hosts, and the packages it declares by path (SPEC §3.4, §3.6). Without `--json`, `folio components` prints the same list as text, one component a line.

The document is the whole of standard output. Some failures end before it is written, with a plain message on standard error and no document: a project that cannot be found or read, and a `folio.toml` or `folio.lock` with errors (status 1). The warnings of reading the project's files and the problems found hosting its components (a declared component the compiler cannot host, a package with errors, a namespace two components share) are in the document's `diagnostics` and not on standard error. The exit status is 0 when none of them is an error, and 1 when one is; a component that cannot be hosted is then not listed.

## Version 2

Version 2 replaced `disabled` with `declared` when first-party components became opt-in (D-1557-1).

```json
{
  "version": 2,
  "diagnostics": [],
  "components": [
    {
      "name": "exam",
      "namespace": "exam",
      "kind": "first-party",
      "version": "0.0.0",
      "interface": 1,
      "targets": ["pdf", "docx", "pptx"],
      "declared": true,
      "formatting": "strict",
      "path": null,
      "locked": null,
      "elements": 6,
      "properties": 0,
      "faces": 0
    },
    {
      "name": "@school/house",
      "namespace": "house",
      "kind": "package",
      "version": "1.0.0",
      "interface": 1,
      "targets": ["pdf", "docx", "pptx", "live"],
      "declared": true,
      "formatting": "local",
      "path": "house-style",
      "locked": {
        "version": "1.0.0",
        "hash": "sha256:f101019626f63d11f1636175fae41d015344f6ffab0cbc9fed40aaaa0f83c116",
        "current": true
      },
      "elements": 2,
      "properties": 1,
      "faces": 0
    }
  ]
}
```

### The document

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | The version of this shape: `2`. A later version may add fields; one that changes or removes a field raises it. |
| `diagnostics` | array | The warnings of reading the project's files and the problems found hosting its components, each as `docs/diagnostics-json.md` describes a diagnostic, with its location in the file on disk. Diagnostics about package pins (`package-pin`) are not among them: `locked` says whether a package is locked and whether the lock is current. |
| `components` | array | The components, in the order they are hosted: first-party and other hosted components in registration order, then the packages in the order `[components]` declares them. |

### A component

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | Its name: `exam`, `@school/house`. |
| `namespace` | string | The namespace of its elements and properties: the name, or the part after the scope (`house`). |
| `kind` | string | `"first-party"` for a component that comes with Folio, `"package"` for one declared by path, `"native"` for another component the project declares that the compiler hosts. |
| `version` | string | Its own version: the compiler's for a first-party component, the manifest's for a package. |
| `interface` | number | The interface version it targets (SPEC §3.5). |
| `targets` | array of strings | The targets it maps its elements to (SPEC §3.2), from `"pdf"`, `"docx"`, `"pptx"` and `"live"` in that order: those of its manifest and those its elements' mappings name. On another target its elements take the fallback chain of SPEC §3.5. |
| `declared` | boolean | Whether `[components]` declares it. A first-party component the project does not declare is listed, but the project does not use it (SPEC §3.6). |
| `formatting` | string | `"strict"` or `"local"`: whether it relies on local overrides (SPEC §5.5). |
| `path` | string or `null` | For a package, the path `[components]` gives, as written there. |
| `locked` | object or `null` | The `version` and `hash` (`sha256:` and 64 hex digits) `folio.lock` locks it at, and `current`: whether the package still has that version and the hash of its files, so that a build accepts it; `null` when `folio.lock` does not lock it (SPEC §4.1). |
| `elements` | number | How many elements it declares. |
| `properties` | number | How many stylesheet properties it declares. |
| `faces` | number | How many faces it declares, the drawings of dynamic elements a stylesheet picks (SPEC §3.2). |
