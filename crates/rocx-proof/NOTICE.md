# Third-Party Notices (`rocx-proof`)

The code in `crates/rocx-proof` is licensed under the repository license.

- `spellbook` (`0.4.2`) is distributed under the Mozilla Public License 2.0 (`MPL-2.0`),
  permitted in `deny.toml`.
- The 24 Hunspell dictionaries and MyThes thesauri from Rocx-dictionaries (including
  US English and European Portuguese) are based on the work of [Wiktionary contributors](https://www.wiktionary.org/)
  via [ReaderDict](https://www.reader-dict.com/) and [Kaikki](https://kaikki.org/).
  The data and adaptations are distributed under
  [Creative Commons Attribution-ShareAlike 4.0 International](https://creativecommons.org/licenses/by-sa/4.0/).
  The [Rocx-dictionaries bundle](https://github.com/ExcerWise/Rocx-dictionaries/tree/main/bundled)
  supplies the ReaderDictToHunspell output and thesaurus data. Rocx compresses these files
  with gzip and normalizes thesaurus entries to at most 32 senses per headword and 64 terms
  per sense. See [sources.json](assets/sources.json) for per-file sources and SHA-256 checksums.
  The 24 included languages are Bulgarian, Croatian, Czech, Danish, Dutch,
  English, Estonian, Finnish, French, German, Greek, Hungarian, Irish, Italian,
  Latvian, Lithuanian, Maltese, Polish, Portuguese, Romanian, Slovak,
  Slovenian, Spanish, and Swedish.
- Two additional regional options bring the total to 26 dictionaries and 26 thesauri.
  - British English uses the SCOWL-derived `en_GB` dictionary from `wooorm/dictionaries`
    ([MIT and BSD terms](licenses/LICENSE-SCOWL.txt)). Its original shared English
    thesaurus, now `thesaurus_en-GB.dat.gz`, is derived from LibreOffice's
    `en/th_en_US_v2.dat` ([Princeton WordNet 2.1](licenses/LICENSE-WordNet.txt)).
  - Brazilian Portuguese uses the VERO `pt_BR` dictionary from `wooorm/dictionaries`
    ([MPL-2.0](licenses/LICENSE-VERO-MPL-2.0.txt)). The bundled `thesaurus_pt-BR.dat.gz`
    is a modified version of LibreOffice's `pt_BR/th_pt_BR.dat`, normalized to Rocx's
    thesaurus limits and gzip-compressed. Copyright 2003 Kevin B. Hendricks and contributors.
    See the [full redistribution terms](licenses/LICENSE-th-pt-BR.txt).
- `crates/rocx-proof/assets/hyph_{en_US,en_GB,de_DE,fr_FR,es_ES,it_IT,pt_BR,nl_NL}.pat`
  are original clean-room datasets authored for hermetic offline proofing in Rocx, distributed
  under the repository license (and compatible with `CC0-1.0` / `MIT` / `Apache-2.0`).
- Optional extended dictionaries and thesauri (including copyleft-licensed upstream packs) are not
  compiled into Rocx binaries; when downloaded on demand by the user via Settings -> Proofing,
  they are stored externally in the user's profile `dictionaries/` directory under their
  respective upstream licenses.
- Optional **Brazilian Indigenous Languages Dictionary Pack** (`ExcerWise/rocx-dictionaries`,
  `packs/br-indigenous-v1.zip`) is an on-demand multi-language bundle compiled from open public
  sources: LibreOffice `gug` (`GFDL-1.2+ / LGPL-3.0+ / MPL-2.0`), Intercontinental Dictionary
  Series (`CC-BY-4.0`), Universal Dependencies open treebanks (`CC-BY-SA-4.0`), and English/Portuguese
  Wiktionary and Wikimedia Incubator (`CC-BY-SA-4.0`). Full per-language provenance and digests are
  recorded in `ExcerWise/rocx-dictionaries` (`sources.json` and `ATTRIBUTION.md`).
- Optional **North American Indigenous Languages Dictionary Pack** (`ExcerWise/rocx-dictionaries`,
  `packs/na-indigenous-v1.zip`) is an on-demand multi-language bundle compiled from open public
  sources: GiellaLT `lang-kal` (`GPL-3.0`) and `lang-lut` (`LGPL-3.0`), Apertium `apertium-yua`
  and `apertium-quc` (`GPL-3.0`), UniMorph `nav` (`CC-BY-SA-3.0`), Intercontinental Dictionary
  Series (`CC-BY-4.0`), Universal Dependencies open treebanks (`CC-BY-SA-4.0`), and English
  Wiktionary (`CC-BY-SA-4.0`). Full per-language provenance and digests are recorded in
  `ExcerWise/rocx-dictionaries` (`sources.json` and `ATTRIBUTION.md`).
