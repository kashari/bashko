/**
 * `pnpm check:crates`: fails when the app depends on a crate that was removed for size, such as a
 * database driver, the plugin runtime or another OpenIDEA crate.
 */
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

/** The OpenIDEA crates the app may use. */
const ALLOWED = new Set(
  [
    "cli",
    "clipboard",
    "command",
    "command-macros",
    "core",
    "drag-out",
    "fonts",
    "github",
    "index",
    "jsonrpc",
    "language",
    "lsp",
    "search",
    "syntax",
    "text",
    "vcs",
    "vfs",
    "workspace",
  ].map((name) => `ide-${name}`),
);

const REMOVED =
  /^(wasmtime|sqlx|rusqlite|libsql|mysql|postgres|tokio-postgres|tiberius|mongodb|redis|duckdb|russh)(-|$)/;

/** The crates in `cargo tree` output that must not be there. */
export function unwantedCrates(tree: string): string[] {
  const names = new Set(tree.split("\n").map((line) => line.split(" ")[0]!));
  return [...names].filter((name) => (name.startsWith("ide-") && !ALLOWED.has(name)) || REMOVED.test(name)).sort();
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = fileURLToPath(new URL("..", import.meta.url));
  const args = ["tree", "--locked", "-p", "openidea", "-e", "normal,build", "--target", "all", "--prefix", "none"];
  const { status, stdout } = spawnSync("cargo", args, {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
  if (status !== 0) process.exit(status ?? 1);
  const unwanted = unwantedCrates(stdout);
  if (unwanted.length) {
    console.error(`These crates must not be part of Bashko: ${unwanted.join(", ")}`);
    process.exit(1);
  }
  console.log("No removed crate is back.");
}
