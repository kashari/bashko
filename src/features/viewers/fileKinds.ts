/** Which files open in which viewer, and the editor inputs of the viewers. */
import type { EditorInput } from "@/workbench/contributions";
import type { FileProbe } from "@/platform/ipc";

export const IMAGE_KIND = "image";
export const BINARY_KIND = "binary";

export { isImagePath, isSvgPath } from "@/platform/fileTypes";

export const imageInput = (path: string): EditorInput => ({ kind: IMAGE_KIND, key: `image:${path}`, path });

export interface BinaryInputData {
  size: number;
  /** False for huge text files shown in the hex view (they may still open as text). */
  binary: boolean;
}

export const binaryInput = (path: string, probe: FileProbe): EditorInput => ({
  kind: BINARY_KIND,
  key: `binary:${path}`,
  path,
  data: { size: probe.size, binary: probe.binary } satisfies BinaryInputData,
});

/** Binary content or past the size where the text editor turns read-only → hex view. */
export const wantsHexView = (probe: FileProbe) => probe.binary || probe.tooLarge;

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}
