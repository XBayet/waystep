# Instructions for contributors and coding agents

These rules apply to every change, whoever (or whatever) makes it.

## Language: English everywhere

- **Commit messages, pull request titles and descriptions, review
  comments**: in English.
- **Code**: identifiers, comments, doc comments, log messages, errors,
  panics, `--help` texts, test labels (`scripts/*.sh`) and test messages
  in English.
- **Documentation**: `README.md` and any other Markdown file in English.
- **User interface**: texts are written in English in the code and pass
  through `waystep_i18n::tr` (compositor, `waystep-prefs`). English is the
  source language: a new text needs a row in the `TABLE` of
  `crates/waystep-i18n/src/lib.rs`, with at least its French
  translation (other languages fall back to English when left empty).
  Dock-apps translate their labels through `dockapps/src/i18n.rs`.

French remains only where it is data: translations, French-locale test
fixtures, or quotes of Window Maker files written by French users.

## Before pushing

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace && scripts/smoke.sh && scripts/features.sh
```

New features come with tests (unit tests, and an end-to-end check in
`scripts/features.sh` when the behaviour is visible on screen). New
source files start with `// SPDX-License-Identifier: GPL-3.0-or-later`
(MIT for the protocol files under `protocols/`).
