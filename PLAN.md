# Bashko: implementation plan

**Bashko** (Albanian: "join", "merge") is a personal desktop app for Git work, conflict resolution and file editing. It has the OpenIDEA interface and does not run or debug code.

This replaces the earlier GitJet Desktop plan. Work through the phases in order and stop at each **Gate**.

## 1. Decisions

| Topic    | Decision                                                                                 |
| -------- | ---------------------------------------------------------------------------------------- |
| Base     | A one-time import of OpenIDEA (Apache-2.0) into a new repository named `bashko`          |
| Fork?    | No GitHub fork and no regular syncing. Pick individual upstream fixes when you need them |
| Users    | One: you. No plugin store, no translations beyond English, no public support             |
| Delivery | Installers, and a plain `.exe` for Windows, on a GitHub Release for each version tag     |
| Size     | Unneeded OpenIDEA code is **deleted**, not hidden (Phase 3)                              |
| Updates  | In-app updater off. Install the next release by hand                                     |
| gitjet   | Frozen. Its algorithms and tests are the reference for Phase 5                           |

**The trade-off:** without syncing, you do not receive upstream security fixes automatically. See Phase 7.

### Done by the setup script

The unmodified import, the logo source file, the slim interface (only Project, Git and an editor), the Geist font, new file and folder icons, this plan, `CLAUDE.md`, and the CI and release workflows. OpenIDEA's own workflows, funding, issue templates and dependency bot settings are removed.

### Already tested, at OpenIDEA commit `01631fa`

- The slim interface builds and type-checks. 110 of 112 Git, diff and merge screen tests pass; the other two test Find Usages and Go to Implementation, which are removed, and are now skipped.
- The logo goes through `scripts/gen-icons.ts` and produces `.icns`, `.ico` and `.png` files.
- Of 16,830 unit tests, 16,629 pass, 70 are skipped and 131 fail. The failures check Chinese text or features that no longer exist; two that pointed at real problems were fixed. CI runs the Git tests, which all pass. Step 3A deletes the outdated ones.
- GitHub sign-in uses a small terminal of its own (`src/workbench/signInTerminal.ts`). It draws and takes input, but has not been tried with a real sign-in.
- **Not tested:** removing backend code, a native build, the release workflow, real repositories, real language servers.

## 2. Rules

1. Follow OpenIDEA's `AGENTS.md`, except translations: update `zh.json` only as far as the existing catalogue test requires, or remove that test.
2. Keep internal names (`openidea` crates, command names, `.openidea` project folder). Renaming them is large, risky and invisible to you.
3. Every operation is an action with a stable id, so it appears in Find Action and can have a shortcut.
4. Every action that changes history or discards work shows what it will do first, and offers Undo afterwards.
5. Merge logic is pure code with unit tests. UI comes second.
6. When a feature is removed, delete its interface, backend command, crate, tests and settings page together.
7. One feature per branch. A feature is done when its tests pass and it has been tried on a real repository.

## Phase 1: Repository, name and icon

- [x] Create `bashko` and import OpenIDEA at one commit as a single "Import" commit. Record the commit in `UPSTREAM.md`.
- [x] Keep `LICENSE`, `NOTICE` and `THIRD_PARTY_LICENSES.md`. Add to the README: "Based on OpenIDEA, modified by <you>." A public release needs these, and Apache-2.0 also asks you to mark the files you change.
- [x] Connect only the project, Git and editor features: `src/features/index.ts` and `src/bashko.ts`.
- [x] In `src-tauri/tauri.conf.json`: `productName` and window title "Bashko", `identifier` such as `io.github.<you>.bashko`, `version` `0.1.0`, `createUpdaterArtifacts` `false`.
- [x] Remove the updater: its endpoint and key, the plugin registration in `src-tauri/src/lib.rs`, and the "Check for Updates" action. **It points at OpenIDEA and would replace Bashko with the full IDE.**
- [x] Run `pnpm gen:icons`. The new logo is already in `src/assets/openidea-logo.svg`; the generated icons are not.
- [ ] Remove `icons/icon.icon` from `tauri.macos.conf.json`. The script does not regenerate it, so macOS would keep the OpenIDEA icon. (Removed, but not tested: needs a macOS build.)
- [x] Replace visible "OpenIDEA" text in About, Welcome, What's New and the wordmark.
- [x] Replace upstream workflows with one CI and one release workflow.
- [x] Fix or remove tests and scripts that expected the deleted `.github` files.
- [x] Also separated from OpenIDEA: keychain entries, the installed program and command (`bashko`), the scheduler name. The Windows "Open with" entries and the macOS Dock plug-in are renamed too, but not tested.

**Gate 1.** Bashko and OpenIDEA install side by side without sharing settings. The Dock or taskbar shows the new icon.

## Phase 2: First GitHub Release

Do this before adding features, so packaging problems appear early.

- [x] Review `.github/workflows/release.yml`. It builds macOS arm64, Windows x64 and Linux x64; delete the systems you do not use.
      _All three systems kept. The v0.1.0 run passed on each._
- [x] For macOS, set `bundle.macOS.signingIdentity` to `"-"` (ad-hoc signing). Apple Silicon refuses unsigned code.
      _Set and built by the release._
- [x] Commit, then tag `v0.1.0` and push the tag.
- [x] Download the installer from the Release page and install it on a real machine.
- [x] Write the first-launch steps in the README. The builds have no paid certificate, so macOS asks you to allow the app in Privacy & Security and Windows may show SmartScreen.

Private repositories have limited free Actions minutes and macOS runners use them fastest. A public repository avoids that.

- [x] Record installer size, startup time and idle memory in `SIZE.md`. This is the baseline for Phase 3.
      _Linux only, on a virtual screen. `SIZE.md` says how._

**Gate 2.** The installed app opens a real repository, commits, pushes and marks an error in one source file. _(You confirmed Gates 1 and 2 on 25 December 2026.)_

## Phase 3: Light as a feather

Bashko does two things: show a project and work with Git. The interface is already cut down to that. The backend is not, and it is nearly all of the app's size.

### Where it stands

| Part                       | OpenIDEA | Now                             | Target       |
| -------------------------- | -------- | ------------------------------- | ------------ |
| Interface files            | 38.5 MB  | **11.9 MB** (4.5 MB compressed) | 10 MB        |
| Features loaded at startup | 63       | **13**                          | 13           |
| Windows `.exe`             | 396 MB   | 329 MB                          | Under 100 MB |
| Windows setup file         | 85 MB    | 76 MB (now removed)             | None         |

The `.exe` and setup targets are estimates. Record the real numbers in `SIZE.md`.

### What exists

Project tree, editor with Vim mode, syntax highlighting, error marks from language servers, find file and find in files, image viewer, everything under Git, GitHub pull requests, settings.

Nothing else: no terminal, no completion or refactoring, no Markdown preview, no problems, structure, bookmarks or notifications panel, no plugins, no languages besides English.

### 3A. Delete the rest of the unused source

Setup already deleted 50 unused feature folders (about 563,000 lines) and 28 packages of syntax grammars. What is left is small but still in the way. **This deletes files permanently, though the import commit keeps a copy.**

- [x] Delete `src/phone/`, `src/connectWindowBoot.ts`, `src/deploymentWindowBoot.ts`, `mobile/`, the unused half of `viewers`, `scripts/theme/import-intellij-theme.ts`, and all locale files except English.
- [x] Delete the files listed under `exclude` in `tsconfig.json` (also in `scripts`, `smoke` and `e2e`) and `vite.config.ts`, then remove those lists.
- [x] Delete unused editor parts: `src/editor/refactor/`, and what is no longer imported in `src/editor/lsp/` and `src/editor/navigation/`.
- [x] Delete the outdated tests: those marked `.skip`, those for removed languages or settings pages, and the `e2e/` files for removed features.
- [x] In `crates/ide-language` and `crates/ide-syntax`, delete the code and tests for removed languages, such as `php_align.rs`, `python_*.rs` and `cfml.rs`. About 158 of their tests fail because the grammars are gone.
- [x] Let CI run every unit test.
- [x] Delete npm packages nothing imports.

### 3B. A small backend

**Do not cut `ide-host` down.** It links nearly all 54 crates and its files depend on each other. Build a small one next to it, then switch over.

- [x] New crate `crates/bashko-host`. It may depend only on `ide-core`, `ide-command`, `ide-vcs`, `ide-github`, `ide-lsp`, `ide-language`, `ide-syntax`, `ide-text`, `ide-vfs`, `ide-search`, `ide-workspace`, and what those need. (`ide-index` is one of those: the file search uses it.)
- [x] Add a check (`pnpm check:crates`) that fails when any other `ide-*` crate, `wasmtime`, `sqlx` or a database driver appears in `cargo tree`.
- [x] Implement commands in this order. Copy the matching code from `ide-host/src/ops/`:
  1. Start, settings, open a project, recent projects
  2. Files, documents, syntax highlighting
  3. Git status, diff, commit
  4. Log, branches, push, pull, credentials
  5. Merge, rebase, stash, shelf, worktrees, local history
  6. File search
  7. Language servers: start, stop, diagnostics, semantic colours, hover, go to definition
  8. GitHub
- [x] Commands that are not implemented return "unavailable". The interface already handles that; remove the buttons that lead to them.
- [x] Slim down `src-tauri` the same way: windows, menus, dialogs and clipboard stay. Remote development, web server, mobile, plugins, updater, profiler and database commands go.
- [x] Switch the app to `bashko-host`. When everything in Gate 3 works, delete `ide-host` and every crate `cargo tree` no longer lists.

### 3C. Languages

Done: grammars for Java, Go, TypeScript, JavaScript, Rust, shell, HTML, XML, CSS, JSON, YAML, TOML and Markdown. SQL needs none; the editor colours it itself. A test program using the grammars shrank from 78 MB to 8 MB.

- [x] Offer language servers only for these languages. Remove the other entries from Settings and from the server list.
- [x] Check which removed languages the editor still colours by itself, such as Kotlin for Gradle files. Keep that; it costs nothing until such a file is opened.

### 3D. Memory and startup

- [x] Start a language server only when a file of its language is opened, never for browsing Git history.
- [x] Stop it a few minutes after the last such file closes.
- [x] Add one setting to turn language servers off. Highlighting from grammars keeps working.
- [x] Check that nothing runs in the background while the app is idle. (One check a few seconds apart remains, for open files outside the project.)

**Gate 3.** Release `v0.2.0`. Clone, commit, push, pull, rebase, resolve a conflict, edit a file and see an error mark, all on a real repository. `SIZE.md` has the new numbers.

## Phase 4: Conflict resolution

### What is wrong today

Seen by opening the current editor with three realistic changes:

1. The Result pane shows **base** text for undecided conflicts, with nothing saying so. It looks finished.
2. Decisions are small unlabelled `»` and `×` icons.
3. "Take both" exists but is hidden: accept one side, then the other.
4. Long lines are cut off in the side panes.
5. The files list is a separate dialog, so you lose your place between files.
6. Nothing explains **why** each side changed.
7. **Apply** looks ready while conflicts remain. It asks only after you click.

### Keep, do not rewrite

The merge model (`mergeModel.ts`, `mergeDiff3.ts`), word-level merge, undo, synchronized scrolling, language diagnostics and hover in the result, blame, and import conflict handling. These already work.

### Target layout

```
+-----------------------------------------------------------------------------+
| Merging feature/vip into main        File 2 of 5      [Abort]   [Continue]  |
+--------------+--------------------------------------------------------------+
| CONFLICTS    |  user.ts      Conflict 1 of 2        < Prev   Next >         |
| ! user.ts  2 |  +--------------------+----------------+------------------+  |
| ! cart.ts  1 |  | YOURS  main        | RESULT         | THEIRS  vip      |  |
| v api.ts     |  | throw NotFound(id) | ! UNDECIDED    | return GUEST     |  |
|   DELETED    |  |                    | (base, faded)  |                  |  |
| ! old.ts     |  +--------------------+----------------+------------------+  |
|              |  [1 Yours] [2 Theirs] [3 Both] [4 Both, theirs first]        |
| AUTO-MERGED  |  [0 Base]  [E Edit]                          [Undo]          |
|   3 changes  |  Yours:  a1b2c3 "Fail on unknown user"   Ana, 2 days ago     |
|              |  Theirs: d4e5f6 "Guest accounts"         Ben, 5 days ago     |
+--------------+--------------------------------------------------------------+
| 2 conflicts left in this file                       [Save and next file]    |
+-----------------------------------------------------------------------------+
```

### 4A. Make every decision obvious

- [x] **Undecided state**: hatched, faded base text with an "Undecided" label in the Result pane.
- [x] **Decision bar** under the active conflict, with words and shortcuts. Number keys work only when the text editor does not have focus; add `Alt+number` for when it does, and keep them out of Vim's way.
- [x] **Take both** in either order as one action.
- [x] **Decided state**: a small label such as "Yours" or "Edited", with a button to reopen.
- [x] Use shape and text as well as colour, for red-green colour blindness.
- [x] Soft-wrap side panes by default when they are narrow.
- [x] Replace **Apply** with **Save and next file**, disabled until every conflict is decided. "Save with undecided changes" moves to a menu.

### 4B. One workspace for the whole merge

- [x] Replace the Conflicts dialog with a tab: file list, progress and editor together.
- [x] Per-file counts and filters for undecided, resolved and auto-merged.
- [x] Dedicated screens for delete/modify, rename, binary and submodule conflicts, saying what happened in plain words. (Submodules are covered by tests on temporary repositories, not tried in the app.)
- [x] After the last file: a **review step** with the final diff, leftover-marker check and language errors, then Continue.
- [x] Save unfinished decisions under `.git/bashko/merge/`. Discard a draft if the conflict's three versions changed.
- [x] During a rebase, name the sides by commit and branch. Git swaps "ours" and "theirs" there, which causes wrong choices.

### 4C. Explain and assist

- [x] **Why panel**: the commits on each side that touched these lines, from the merge base (`git log -L`).
- [x] **Three-way or inline**: a compact single-column view for small windows.
- [x] **Base on demand**: show the original text of one conflict without opening another window.
- [x] **Preview before merging**: list files that would conflict, using `git merge-tree --write-tree`, without touching the work tree. Needs Git 2.38 or later.
- [x] **Remember resolutions** with Git's `rerere`. Mark reused resolutions clearly and require a review before staging them.

### Tests

- Unit tests for each decision, both orders of "both", undo, reopen and draft restore.
- Property test: any sequence of decisions, fully undone, returns the starting text.
- Real repositories for merge, rebase, cherry-pick, stash pop and revert, including CRLF, no final newline and non-UTF-8 files.
- Playwright: resolve five files using only the keyboard.

**Gate 4.** Release `v0.3.0`. Use it for your next real conflicts before starting Phase 5.

## Phase 5: More Git actions

Source searches found no equivalent for the actions below, except where noted. Check again before building each one.

### First: used often

| Action                          | What it does                                                                      | Source             |
| ------------------------------- | --------------------------------------------------------------------------------- | ------------------ |
| Undo Last Git Operation         | Shows the last operation and target commit; warns if commits were pushed          | gitjet `upkeep.rs` |
| Fixup Into the Right Commit     | Suggests, per staged hunk, the unpushed commit that last changed those lines      | New                |
| Clean Up Merged Branches        | Checklist of merged and gone-upstream branches; protected ones locked             | gitjet `upkeep.rs` |
| Update All Branches             | Fetch, then fast-forward only. OpenIDEA has this for selected branches; add "all" | Extend             |
| Cherry-Pick Onto Another Branch | Uses a temporary worktree, so your files stay untouched                           | gitjet `pick.rs`   |

### Second: investigation and recovery

| Action                          | What it does                                                                                 | Source             |
| ------------------------------- | -------------------------------------------------------------------------------------------- | ------------------ |
| Search Code History             | Commits that added or removed matching code (`git log -G`)                                   | gitjet `search.rs` |
| Bisect Assistant                | Good, Bad and Skip buttons, remaining steps, marks in the log. OpenIDEA only knows the state | New                |
| Recover Lost Commits            | Lists unreachable reflog commits; creates a branch from one                                  | New                |
| Compare Before and After Rebase | `git range-diff` between the old and new branch tip                                          | New                |

### Later, only if you miss them

Sparse checkout; stacked branch view on top of the existing `--update-refs` option; pull requests for Bitbucket, Azure DevOps and Gitea from gitjet.

If you port gitjet's hosting code, do not port its token lookup: it can send `GITHUB_TOKEN` to an unrelated host.

### Status

- [x] The five actions of the first table, in the Git menu and, where it fits, the log menu.
- [x] The four actions of the second table, in Git, History Tools. Drop the ones you do not use.
- [ ] Update All Branches against a real remote with a sign-in. Tried with local bare repositories only.

### Pattern for each action

1. Backend function and temporary-repository tests in a new file in `crates/ide-vcs/src/`.
2. Command in `crates/bashko-host/src/ops/vcs/`, then `pnpm gen:bindings`.
3. Action and dialog in `src/features/vcs/`.
4. Entry in the Git menu, and in the log or branch menu where it fits.

**Gate 5.** Release `v0.4.0` after the first table. Drop anything from the second table you have not wanted by then.

## Phase 6: Polish

- [x] Interface font Geist, original colours, rounder shapes, a brighter commit graph, coloured branch labels, new file and folder icons.
- [x] Apply the same look to the conflict screen in Phase 4, using `src/styles/bashko.css`.
- [x] Review each remaining screen in light and dark: Welcome, Settings, Push, Branches, dialogs. List what looks off before changing it.
- [x] Fewer buttons in the Commit, Log and Branches toolbars; the rest moved to menus.
- [x] Do the same for the project tree header, the merge editor and the remaining Settings pages.
- [x] Give the empty editor area a useful start screen: current branch, uncommitted changes, recent commits.
- [x] Default layout: Commit left, Git Log bottom, editor centre.
- [x] Add a test that no menu item or shortcut points to a missing action.
- [x] Fixed after the review: shortcuts in the interface font, rounded selection in Welcome and Settings, "Git" menu letter, "Vim" only shown when on, no "Don't Show Again" links (nothing could undo them). Removed: background image and glass, custom app icon, Inter font, dead settings.
- [ ] Turn on Vim if you want it: **Settings > Editor > Vim**.

## Phase 7: Maintenance

`RELEASE.md` has the steps for the monthly work and for a release.

- [x] Monthly: `cargo audit` and `pnpm audit`, and update dependencies that parse untrusted files or use the network.
      Done for December 2026: no known vulnerabilities are left.
- [x] Watch OpenIDEA's security advisories. Copy relevant fixes by hand and note them in `UPSTREAM.md`. Six copied,
      checked up to 25 December 2026.
- [ ] Release checklist: change the version, run CI, tag, install, open a real repository. v0.2.0 is published and
      its checksums match. Installing it and opening a real repository on each system is still to do.

## Out of scope

Running or debugging code, databases, HTTP client, AI agents, mobile, app stores, paid signing certificates, rewriting the editor.

## How to start

In the repository, run `claude`, then `/phase 1`. Use `/phase 2` and so on after each Gate.
