# Upstream

Bashko is based on [OpenIDEA](https://github.com/l0ng-ai/openidea), Apache License 2.0.

- Imported commit: `01631fa305d25d14f898f0daa6913e176f9a4092` (23 December 2026, version 0.1.62)
- The first commit of this repository, `4c9a15b`, is the unmodified import.

## Changed files

Every file that differs from the import was changed by Misen Kashari for Bashko. List them with:

```bash
git diff --name-status 4c9a15b
```

## Fixes copied from OpenIDEA

| Date        | Upstream commit | What it fixes                                                                                |
| ----------- | --------------- | -------------------------------------------------------------------------------------------- |
| 25 Dec 2026 | `01fb7b88`      | A project's settings could rebind a key to trust the project (GHSA-3w57-qrmq-6qm8)           |
| 25 Dec 2026 | `772c9ccb`      | Create Git Repository ran a hook planted in the folder (GHSA-hf3w-gwf3-2pjj)                 |
| 25 Dec 2026 | `6476ec7e`      | Staging or committing selected lines skipped filters such as git-crypt (GHSA-5wj3-vj82-ghvh) |
| 25 Dec 2026 | `36d71c8a`      | A restricted project ran programs inside a trusted workspace (GHSA-5j46-9fgq-35vq)           |
| 25 Dec 2026 | `c1e8255c`      | A folder inside a restricted project was trusted without asking                              |
| 25 Dec 2026 | `4585c97b`      | A restricted project could name folders outside it that were then read                       |

Checked up to 25 December 2026 (OpenIDEA 0.1.63 and the advisories published that day). The other advisories concern
removed parts (plugins, agents, MCP, remote development, web server) or were fixed before the import.
