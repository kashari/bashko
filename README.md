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

## Install

Download the file for your system from the Releases page. The builds have no paid certificate, so
macOS and Windows warn you the first time. `SHA256SUMS.txt` lists the checksums.

- **macOS (Apple silicon)**: open the `.dmg` and drag Bashko to Applications. Open it once and close
  the warning. Then go to System Settings > Privacy & Security, scroll to Security and choose
  **Open Anyway**.
- **Windows (x64)**: there is no installer. Put `Bashko_<version>_x64.exe` where you like and
  open it. If SmartScreen appears, choose **More info**, then **Run anyway**. It needs Microsoft's
  WebView2, which Windows 11 includes.
- **Linux (x64)**: on Debian or Ubuntu 22.04 and later, run
  `sudo apt install ./Bashko_<version>_amd64.deb`. There are also `.rpm` and `.AppImage` files.

Bashko has no automatic updates. Install a new version the same way, over the old one.

## Build

Needs Node 22, pnpm 11, Rust and the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.

```bash
pnpm install
pnpm tauri dev     # run the app
pnpm tauri build   # build an installer
```

## License

[Apache 2.0](LICENSE). [`NOTICE`](NOTICE) and [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)
list the work Bashko builds on.

<sub>Not affiliated with OpenIDEA or JetBrains. IntelliJ IDEA is a trademark of JetBrains s.r.o.</sub>
