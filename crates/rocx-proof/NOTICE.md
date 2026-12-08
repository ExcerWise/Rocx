# Third-Party Notices (`rocx-proof`)

The code in `crates/rocx-proof` is licensed under the repository license.

- `spellbook` (`0.4.2`) is distributed under the Mozilla Public License 2.0 (`MPL-2.0`),
  permitted in `deny.toml`.
- Bundled Hunspell spellcheck dictionaries (`crates/rocx-proof/assets/*.{aff,dic}.gz`, with pinned
  upstream URLs and SHA-256 checksums recorded in `crates/rocx-proof/assets/sources.json` and
  license texts in `crates/rocx-proof/licenses/`):
  - `en_US.{aff,dic}.gz` and `en_GB.{aff,dic}.gz`: SCOWL-derived Hunspell dictionaries via
    `wooorm/dictionaries`, distributed under permissive `MIT AND BSD` terms
    (`licenses/LICENSE-SCOWL.txt`).
  - `fr_FR.{aff,dic}.gz`: Dicollecte / Grammalecte French Hunspell dictionary via
    `wooorm/dictionaries`, distributed under `MPL-2.0` (`licenses/LICENSE-MPL-2.0.txt`).
  - `es_ES.{aff,dic}.gz`: RLA-ES Spanish Hunspell dictionary via `wooorm/dictionaries`, used under
    `MPL-1.1` from its `GPL-3.0 OR LGPL-3.0 OR MPL-1.1` tri-license (`licenses/LICENSE-MPL-1.1.txt`).
  - `pt_BR.{aff,dic}.gz`: VERO Brazilian Portuguese Hunspell dictionary via `wooorm/dictionaries`,
    used under `MPL-2.0` from its `LGPL-3.0 OR MPL-2.0` dual license
    (`licenses/LICENSE-VERO-MPL-2.0.txt`).
  - `nl_NL.{aff,dic}.gz`: OpenTaal Dutch Hunspell dictionary via `wooorm/dictionaries`, used under
    `BSD-3-Clause` from its `BSD-3-Clause OR CC-BY-3.0` dual license
    (`licenses/LICENSE-BSD-3-Clause-OpenTaal.txt`).
  - `de_DE.{aff,dic}.gz` and `it_IT.{aff,dic}.gz`: compact, original, clean-room Hunspell-format
    core lexicon datasets authored for hermetic offline proofing in Rocx, distributed under the
    repository license (and compatible with `CC0-1.0` / `MIT` / `Apache-2.0`).
- Bundled MyThes thesauri (`crates/rocx-proof/assets/thesaurus_*.dat.gz`):
  - `thesaurus_en.dat.gz`: derived from `LibreOffice/dictionaries` `en/th_en_US_v2.dat`
    (Princeton WordNet 2.1), distributed under the permissive Princeton WordNet license
    (`licenses/LICENSE-WordNet.txt`).
  - `thesaurus_{de,fr,es}.dat.gz`: compact, original, clean-room MyThes-format core datasets
    authored for hermetic offline proofing in Rocx, distributed under the repository license.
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
