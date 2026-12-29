# Bashko

A personal desktop app for Git work, conflict resolution and file editing. It is based on
OpenIDEA (Tauri 2, React, CodeMirror 6, Rust) and does not run or debug code.

- `PLAN.md` is the plan. Work on one phase at a time and stop at its Gate.
- `AGENTS.md` describes the inherited code: layout, coding rules, commands and pitfalls. Read it
  before changing code.
- `src/styles/bashko.css` holds the Bashko look: font, colours, shapes and graph colours. Change the
  look there, not in `tokens.css`. Check light, dark and compact mode after a change.
- `UPSTREAM.md` records the imported version and fixes copied from OpenIDEA.
- `RELEASE.md` has the monthly maintenance steps and the release checklist.

## Where Bashko differs from AGENTS.md

These rules win when the two disagree.

- Ignore its sections on issues, pull requests, `needs-decision` labels, PR evidence, nightly
  releases, dogfooding, remote development, mobile and plugins. There is one user and no upstream.
- Interface text is English only. Do not write new translations. If the text catalogue test still
  requires `zh.json` entries, copy the English text until Phase 3 removes the other languages.
- Keep it small. Before adding a button, setting or dependency, ask whether an existing one can do
  the job. New actions go in a menu first.
- Removed features stay removed. Do not repair, extend or re-enable them.
- Keep internal `openidea` names (crates, commands, `.openidea`, asset file names). Change only
  what the user can see.
- Layout and default changes described in `PLAN.md` are already approved.

## Working rules

- Tick a box in `PLAN.md` only after checking the result. Say plainly what you could not test.
- Before deleting something, search for everything that uses it. Delete interface, backend command,
  crate, tests and settings together. Keep the app starting after every commit.
- Anything that rewrites history or discards work previews the effect first and offers Undo.
- Test Git behaviour on temporary repositories, never on this repository.
- Tokens go only to the host they belong to, over HTTPS.
- Small commits on a branch. Do not push, tag or publish a release unless asked.
- Keep `LICENSE`, `NOTICE` and `THIRD_PARTY_LICENSES.md`.

## Commands

- `pnpm install`, then `pnpm tauri dev` to run the app.
- `pnpm typecheck`, `pnpm lint`, `pnpm format:check`
- `pnpm vitest run src/features/vcs` for Git interface unit tests
- `pnpm e2e e2e/mergeEditor.spec.ts` for one interface test file
- `cargo test -p ide-vcs` for the Git backend
- `pnpm gen:bindings` after changing Rust types used by the interface
- `pnpm gen:icons` after changing `src/assets/openidea-logo.svg` (small copy of the picture) or
  `src-tauri/icons/source/openidea-logo.png` (full size)

`src/bashko.ts` lists the panels, settings pages and menus that exist. `src/features/index.ts` lists
the features that load. The user works in Java, Go, TypeScript, SQL, XML, HTML, shell and Rust; do not
add support for other languages.

Language servers do two things here: colour names in code and mark errors. Hover text and going to a
definition come with them. Do not add completion, refactoring, code actions or generation.

The older terminal app, https://github.com/kashari/gitjet, is the reference for Phase 5. Clone it
outside this repository when needed. Do not copy its token lookup (`src/git/hosting/auth.rs`).
