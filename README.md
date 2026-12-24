<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="src-tauri/icons/source/openidea-wordmark-dark.svg">
    <img src="src-tauri/icons/source/openidea-wordmark.svg" alt="Bashko" height="56">
  </picture>
</p>

Bashko (Albanian: "join", "merge") is a personal desktop app for Git work, conflict resolution and
file editing. It does not run or debug code.

Based on [OpenIDEA](https://github.com/l0ng-ai/openidea), modified by Misen Kashari.
[`UPSTREAM.md`](UPSTREAM.md) records the imported version and how to see every change.

## Build

Needs Node 22, pnpm 11, Rust and the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.

```bash
pnpm install
pnpm tauri dev     # run the app
pnpm tauri build   # build an installer
```

Bashko has no automatic updates. Install a new version by hand.

## License

[Apache 2.0](LICENSE). [`NOTICE`](NOTICE) and [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)
list the work Bashko builds on.

<sub>Not affiliated with OpenIDEA or JetBrains. IntelliJ IDEA is a trademark of JetBrains s.r.o.</sub>
