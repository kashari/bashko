/** File icons as the Project tree, tabs, search results and Git lists show them. */
import { useMemo } from "react";
import { fileIconName, useFileIconRevision, type IconName } from "./icons";
import { basename } from "@/platform/project";

export function useFilePresentation(path: string): { icon: IconName } {
  useFileIconRevision();
  return { icon: fileIconName(basename(path), path) };
}

/** Icons of several files, by path. */
export function useFilePresentations(paths: readonly string[]): ReadonlyMap<string, { icon: IconName }> {
  const key = JSON.stringify(paths);
  const revision = useFileIconRevision();
  return useMemo(
    () => new Map((JSON.parse(key) as string[]).map((path) => [path, { icon: fileIconName(basename(path), path) }])),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- revision: the file icon theme changed
    [key, revision],
  );
}
