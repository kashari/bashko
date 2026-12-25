---
name: verify
description: Start the real Bashko app and drive it with scripts to check a change at runtime.
---

# Check a change in the running app

- Build once with the interface inside and the script bridge on:
  `pnpm tauri build --debug --no-bundle --config src-tauri/tauri.dev.conf.json`. For work on the interface,
  `pnpm tauri dev` reloads by itself.
- Start it with a throwaway `HOME`, so your own settings and projects stay untouched, on a repository in a temporary
  folder with a bare repository next to it as `origin`. Never use this repository.
- Debug builds listen on `ws://127.0.0.1:9223` (or the next free port, printed at the start). Send
  `{"id":"1","command":"execute_js","args":{"script":"return document.title","windowLabel":"main"}}`. Cloning and Settings
  are windows of their own: `clone-main`, `settings-main`. A script may take about five seconds.
- Click with full pointer and mouse events and `detail: 1`. Change editor text through
  `document.querySelector(".cm-content").cmTile.view.dispatch(…)`.
- Take a screenshot and look at it in light, dark and compact mode when the look changed. Never commit screenshots.
- Stop only what you started.

Worth driving: clone, edit with an error mark, commit, push while the remote moved on, rebase with a conflict, merge
editor, log with a diff, Settings.
