/**
 * `@tauri-apps/api/core` as the app imports it (a Vite alias points here): the package itself,
 * except that tests can answer commands themselves. `window.__TAURI_INTERNALS__.invoke` is
 * read-only, so this is the one place to hook.
 */
import {
  invoke as invokeRuntime,
  type InvokeArgs,
  type InvokeOptions,
} from "../../node_modules/@tauri-apps/api/core.js";

export * from "../../node_modules/@tauri-apps/api/core.js";

/** Answers `cmd` itself, or returns null to send it to the Tauri runtime. */
type InvokeRoute = (cmd: string, args?: InvokeArgs, options?: InvokeOptions) => Promise<unknown> | null;

let route: InvokeRoute | null = null;

/** Tests: answer commands without the Tauri runtime (null removes the route). */
export function setInvokeRoute(next: InvokeRoute | null): void {
  route = next;
}

/** Whether a test answers commands. */
export function hasInvokeRoute(): boolean {
  return route !== null;
}

export function invoke<T>(cmd: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> {
  return (route?.(cmd, args, options) ?? invokeRuntime<T>(cmd, args, options)) as Promise<T>;
}
