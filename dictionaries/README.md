# Dictionaries

The Hunspell dictionaries for spell checking in the editor (SPEC §12.4,
D-1587-1). No binary compiles them in: a host ships those it wants and
loads each into the checker by language (`loadDictionary(name, aff, dic)`
in `folio-node` and `folio-wasm`, `folio_spell::Checker::load` in Rust).
`scripts/addon` puts this folder in the `@folio/node` package, and Folio
Studio's core loads every dictionary it finds there. The word lists
(`.dic`) are stored compressed with zlib (`.dic.zz`), which the checker
reads as it reads plain ones, and each is read the first time a document
asks for its language. Each keeps its licence beside it, and `NOTICE`
lists them.

| Dictionary | Files | Version | Licence | Source |
| --- | --- | --- | --- | --- |
| British English (`en-GB`, SCOWL's `en_GB-ise`) | `en-GB.aff`, `en-GB.dic.zz` | SCOWL 2020.12.07 | SCOWL's permissive licence and its sources' notices (`LICENSE-en-GB.txt`) | `dictionaries/en-GB/index.{aff,dic}` of `wooorm/dictionaries` |
| American English (`en-US`) | `en-US.aff`, `en-US.dic.zz` | SCOWL 2020.12.07 | as above (`LICENSE-en-US.txt`) | `dictionaries/en/index.{aff,dic}` of `wooorm/dictionaries` |
| Polish (`pl`) | `pl.aff`, `pl.dic.zz` | sjp.pl, 2017-05-14 | Apache 2.0, one of the licences it is offered under (`LICENSE-pl.txt`) | `pl_PL/pl_PL.{aff,dic}` of `LibreOffice/dictionaries` |

SHA-256 of the files as fetched, before compression or conversion:

- `wooorm/dictionaries` `en-GB/index.aff` and `en/index.aff` (identical):
  `8ae1f19d4840d957728ad90555d5a8dff6cc5c046279c95ff0c00fc0a0136c7b`
- `en-GB/index.dic`: `869fe17ba4ee4b5401c60a666ee2d6a3dcc237f460b7294435df1cc6a799aa57`
- `en/index.dic`: `f0b1a234bd178bdd01875b2a392a9647f888b8fe879f79c52aae62c2759b3647`
- `LibreOffice/dictionaries` `pl_PL/pl_PL.aff`:
  `82973651651aa930335c865b339b98db376ca3dbf3a661b70b9eeb71fdf41dca`
- `pl_PL/pl_PL.dic`: `c0848440599eb88e5aca500418d5f389e562ec2c157b63dbe39d354658ffba49`

The Polish files are converted from ISO 8859-2 to UTF-8 (`iconv`), with the
affix file's `SET ISO8859-2` made `SET UTF-8`, since spellbook reads UTF-8
only: after conversion `pl.aff` is
`73504f75d7cb729a85dc06bcc0f31db68bbf348b98adcfc4048ee51cc27797f7` and the
word list `e85533bd3f4dc4d34f59aa34fb7279e29f1d74a73b65b430fb594883bfd8c0af`.
The word lists are compressed with zlib at level 9 (Python's `zlib.compress`).

The English licence files are the README of the SCOWL Hunspell
dictionaries, which holds the copyright notices. The Polish one is the
README of LibreOffice's Polish pack, whose first section is the spelling
dictionary's licence; its other sections are for a thesaurus and
hyphenation patterns that Folio does not bundle.

A new version of a dictionary changes which words are marked, not any
output: it may change with any compiler version.
