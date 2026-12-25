# Size record

Measure on the same computer each time. Wait a minute after startup before reading memory, with one
project open and no code files.

| Version                   | Installer                                              | Installed     | Startup | Idle memory | Notes                          |
| ------------------------- | ------------------------------------------------------ | ------------- | ------- | ----------- | ------------------------------ |
| OpenIDEA 0.1.62           | 85 MB Windows, 106 MB macOS arm64, 121 MB Linux `.deb` | 396 MB `.exe` |         |             | From its release files         |
| v0.1.0                    | 111 MB Linux `.deb` and `.rpm`                         | 317 MB Linux  | 0.6 s   | 480 MB      | Baseline, before removing code |
| v0.2.0 (not released yet) | 25 MB Linux `.deb`                                     | 73 MB Linux   | 0.6 s   | 328 MB      | After Phase 7                  |

How v0.1.0 was measured (24 December 2026, local optimised build, Ubuntu 26.04):

- The program from the `.deb` ran on a virtual screen without graphics acceleration, with a two-commit test repository
  open. A real screen will give somewhat different numbers, so measure v0.2.0 the same way.
- Startup is from starting the program to the main window being drawn, in three launches after an earlier one.
- Memory is Bashko plus its two WebKit processes 75 seconds after starting, with shared memory divided between the
  programs using it (PSS). Bashko itself used about 226 MB of it.
- The published Windows program is 329 MB (76 MB as a setup file). Its startup and memory were not measured, nor were
  macOS and the AppImage.

How v0.2.0 was measured (25 December 2026): a local optimised build, the same way and on the same computer. Startup was
timed again for v0.1.0 with the same script and came out equal: the window shows after 0.6 s, the filled workbench after
1.9 s in both. Windows and macOS were not measured.
