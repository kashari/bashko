// @vitest-environment node
import { expect, it } from "vitest";
import { unwantedCrates } from "./check-crates.ts";

it("finds removed crates, database drivers and the plugin runtime, and accepts the rest", () => {
  const tree = [
    "openidea v0.1.0 (/p/src-tauri)",
    "ide-vcs v0.1.0 (/p/crates/ide-vcs)",
    "ide-command-macros v0.1.0 (proc-macro)",
    "ide-debug v0.1.0 (/p/crates/ide-debug)",
    "sqlx-core v0.8.0",
    "wasmtime v30.0.0",
    "redistribute v1.0.0",
    "serde v1.0.0 (*)",
    "",
  ].join("\n");
  expect(unwantedCrates(tree)).toEqual(["ide-debug", "sqlx-core", "wasmtime"]);
});
