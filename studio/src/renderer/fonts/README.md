# Studio's interface fonts

Folio Studio draws its interface in Inter and document text in its panels in
Source Serif 4 (#1567). Both are under the SIL Open Font License 1.1; the
licences are beside the files.

| Files | Family | Version | From |
|---|---|---|---|
| `inter-latin*-wght-normal.woff2` | Inter (variable, weights 100–900) | 4.1, Fontsource `@fontsource-variable/inter` 5.3.2 | https://github.com/rsms/inter |
| `source-serif-4-latin*-wght-*.woff2` | Source Serif 4 (variable, weights 200–900, roman and italic) | 4.005, Fontsource `@fontsource-variable/source-serif-4` 5.3.2 | https://github.com/adobe-fonts/source-serif |

Only the Latin and Latin Extended subsets are kept (Polish, among others,
needs the second); `style.css` declares them with Fontsource's unicode
ranges. The files are unchanged from the packages.
