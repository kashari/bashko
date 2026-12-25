import { isTauri } from "@/platform/ipc";
import type { DialogFilter, SaveDialogOptions } from "@/platform/dialog";

interface ChoosePathOptions {
  directory: boolean;
  title?: string;
  defaultPath?: string;
  filters?: DialogFilter[];
}

interface SinglePathOptions extends ChoosePathOptions {
  /** The native dialog can select files or directories, but not both at once. */
  allowDirectory?: boolean;
}

export interface HostPathOptions extends SinglePathOptions {
  multiple?: boolean;
  save?: boolean;
  signal?: AbortSignal;
}

type HostChooser = (opts: HostPathOptions) => Promise<string[] | null>;
let hostChooser: HostChooser | null = null;

/**
 * Registers the in-app chooser (the workbench's, in `inputDialogs`), which picks files and folders alike.
 */
export function registerHostPathChooser(chooser: HostChooser): () => void {
  hostChooser = chooser;
  return () => {
    if (hostChooser === chooser) hostChooser = null;
  };
}

/**
 * File / folder chooser for a path: the desktop's dialog, or the in-app chooser when it may
 * pick files and folders alike. Null when cancelled or outside Tauri.
 */
export async function choosePath(opts: SinglePathOptions, signal?: AbortSignal): Promise<string | null> {
  if (!isTauri() || signal?.aborted) return null;
  if (opts.allowDirectory) return (await hostChooser?.({ ...opts, signal }))?.[0] ?? null;
  // Lazy on purpose: loading platform/dialog starts its GTK capability probe at module load.
  const { open } = await import("@/platform/dialog");
  if (signal?.aborted) return null;
  const picked = await open({ ...opts, multiple: false, defaultPath: opts.defaultPath || undefined });
  return (Array.isArray(picked) ? picked[0] : picked) ?? null;
}

/** Pick multiple existing paths on the project host; with `allowDirectory`, files and folders together. */
export async function choosePaths(opts: SinglePathOptions): Promise<string[]> {
  if (!isTauri()) return [];
  if (opts.allowDirectory) return (await hostChooser?.({ ...opts, multiple: true })) ?? [];
  const { open } = await import("@/platform/dialog");
  const picked = await open({ ...opts, multiple: true });
  return typeof picked === "string" ? [picked] : (picked ?? []);
}

/** Choose a destination on the project host and confirm replacement if it exists. */
export async function chooseSavePath(opts: SaveDialogOptions, signal?: AbortSignal): Promise<string | null> {
  if (signal?.aborted) return null;
  const { save } = await import("@/platform/dialog");
  return signal?.aborted ? null : save(opts);
}
