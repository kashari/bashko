import { rootOf } from "./model";
import { commitRepo } from "./multiRoot";
import { provideVcsScope } from "@/workbench/contributions";
import { focusRepo, useVcs } from "./store";

/** The roots `arg` names: paths, commits of a repository, or a `{ path | repo | root }` target. */
function rootsOf(arg: unknown, roots: readonly string[]): (string | null)[] {
  if (Array.isArray(arg)) return arg.flatMap((item) => rootsOf(item, roots));
  if (typeof arg === "string") return arg.startsWith("/") || /^[A-Za-z]:[\\/]/.test(arg) ? [rootOf(arg, roots)] : [];
  if (!arg || typeof arg !== "object") return [];
  const o = arg as Record<string, unknown>;
  if ("summary" in o && "id" in o) {
    const repo = commitRepo(o as never);
    return repo ? [repo] : [];
  }
  for (const key of ["repo", "root", "path"] as const) {
    if (typeof o[key] === "string") return [rootOf(o[key], roots)];
  }
  if ("commit" in o) return rootsOf(o.commit, roots);
  if ("commits" in o) return rootsOf(o.commits, roots);
  return [];
}

export function installVcsArgContext(): () => void {
  return provideVcsScope(scopeOf);
}

/**
 * A repository-wide row of a file's menu (Push…, Branches…, Cleanup) acts on the file's
 * repository: it is selected first, when the project has several and another is selected.
 */
function scopeOf(paths: readonly string[]): (() => Promise<void>) | undefined {
  const { roots, repo } = useVcs.getState();
  // Files of several repositories: no one repository to act on.
  const found = new Set(rootsOf([...paths], roots));
  const [root] = found;
  if (roots.length < 2 || found.size !== 1 || !root || root === repo) return undefined;
  return () => focusRepo(root);
}
