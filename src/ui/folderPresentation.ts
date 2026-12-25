/** Shared folder-role, module-glyph, and package-icon resolution for Project and Commit trees. */
import { effectiveRoots, rootFor, rootRole, type FolderRole, type RootFolder } from "@/platform/languageSettings";
import { basename, relativePath } from "@/platform/project";
import type { AttachedProject } from "@/platform/projectRoots";
import { folderIconName, themedFolderIconName, type FolderKind, type IconName } from "./icons";

const ROLE_KIND: Record<FolderRole, FolderKind> = {
  source: "source",
  test: "test",
  resources: "resources",
  testResources: "testResources",
  excluded: "excluded",
};

// `Gradle` / `<module>/Gradle` marks the source sets a Gradle sync reported.
export const JVM_BUILD = /(^|\/)(Gradle|pom\.xml|build\.gradle(\.kts)?|\.classpath)$/;
const JVM_DIR = /(^|\/)(java|kotlin|scala|groovy)$/;

interface ProjectScope {
  ownerRoot: string | null;
  ownerRoots: readonly RootFolder[];
}

/** Resolves the Project Structure scope holding `path` (attached workspace member or main project). */
export function projectScopeForPath(
  path: string,
  root: string | null,
  roots: readonly RootFolder[],
  attached: readonly AttachedProject[] = [],
): ProjectScope {
  const member = attached
    .filter((p) => path === p.root || path.startsWith(`${p.root}/`))
    .sort((a, b) => b.root.length - a.root.length)[0];
  if (member) {
    return {
      ownerRoot: member.root,
      ownerRoots: effectiveRoots(member.detected, member.structure),
    };
  }
  return {
    ownerRoot: root,
    ownerRoots: roots,
  };
}

/**
 * Inside a Java / Kotlin source or test root, where IDEA shows "Package" instead of "Directory".
 */
export function isJvmSourcePackage(rel: string, roots: readonly RootFolder[]): boolean {
  const root = rootFor(roots, rel);
  if (root?.kind !== "source" && root?.kind !== "test") return false;
  if (JVM_BUILD.test(root.detectedFrom ?? "") || JVM_DIR.test(root.path)) return true;
  return false;
}

/**
 * Project Structure marks and roots detected from build files. Like IDEA, only
 * excluded folders get the excluded icon; git-ignored ones keep the plain one.
 */
export function directoryFolderKind(
  path: string,
  roots: readonly RootFolder[],
  root: string | null,
  excluded = false,
): FolderKind {
  const rel = root ? (path === root ? "" : relativePath(root, path)) : null;
  const role = rel === null ? null : rootRole(roots, rel);
  const exact = roots.find((r) => r.path === rel);
  if (role && exact?.detectedFrom === null) return ROLE_KIND[role];
  const containing = rel === null ? null : rootFor(roots, rel);
  if (excluded || containing?.kind === "excluded") return "excluded";
  if (role) return ROLE_KIND[role];
  if (rel !== null && (containing?.kind === "source" || containing?.kind === "test")) {
    if (isJvmSourcePackage(rel, roots)) return "package";
  }
  return basename(path) === ".github" ? "github" : "plain";
}

interface DirectoryIconOptions {
  path: string;
  root: string | null;
  roots: readonly RootFolder[];
  attached?: readonly AttachedProject[];
  excluded?: boolean;
  expanded?: boolean;
  holdsOpen?: boolean;
}

/** Icon name for a working-tree directory row, matching the Project tree. */
export function directoryIconName(opts: DirectoryIconOptions): IconName {
  const { path, root, roots, attached = [] } = opts;
  const { ownerRoot, ownerRoots } = projectScopeForPath(path, root, roots, attached);
  const kind = directoryFolderKind(path, ownerRoots, ownerRoot, !!opts.excluded);
  const named = (role: IconName) =>
    themedFolderIconName(basename(path), !!opts.expanded, !!opts.holdsOpen, path, role) ?? role;
  if (kind !== "plain") return named(folderIconName(kind));
  if (ownerRoot && path === ownerRoot) return "module";
  const themed = themedFolderIconName(basename(path), !!opts.expanded, !!opts.holdsOpen, path);
  if (themed) return themed;
  return opts.expanded ? "folder-open" : "folder";
}
