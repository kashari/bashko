import { create } from "zustand";
import { commands, isTauri, type WindowButtonLayout } from "@/platform/ipc";
import { guessOs } from "./osInfo";

interface PlatformInfo {
  /** `macos` | `windows` | `linux`. */
  os: string;
  version: string | null;
  windowsBuildNumber: number | null;
  /** Native traffic lights overlay the title bar (Tauri, macOS, Overlay style). */
  overlayTitleBar: boolean;
  /** Frameless window: the title bar draws the main menu and caption buttons (Tauri, Windows and Linux). */
  framelessTitleBar: boolean;
  /** Linux on a Wayland display: GTK draws the frameless windows' shadow and resize edges. */
  wayland: boolean;
  /** Linux: the WebKitGTK release (`major.minor.micro`) the app runs against. */
  webkitVersion: string | null;
  /** Caption buttons per side of the frameless title bar, left to right (the desktop's layout on Linux). */
  windowButtons: WindowButtonLayout;
}

const DEFAULT_WINDOW_BUTTONS: WindowButtonLayout = { left: [], right: ["minimize", "maximize", "close"] };

export { guessOs } from "./osInfo";

/** Whether WebKitGTK `version` (`major.minor[.micro]`) is `major.minor` or newer. */
export function webkitGtkAtLeast(version: string | null, major: number, minor: number): boolean {
  if (!version) return false;
  const [maj, min] = version.split(".").map(Number);
  return Number.isFinite(maj) && Number.isFinite(min) && (maj! > major || (maj === major && min! >= minor));
}

export const usePlatform = create<PlatformInfo>(() => {
  const os = guessOs();
  const desktop = isTauri();
  return {
    os,
    version: null,
    windowsBuildNumber: null,
    overlayTitleBar: desktop && os === "macos",
    framelessTitleBar: desktop && (os === "windows" || os === "linux"),
    wayland: false,
    webkitVersion: null,
    windowButtons: DEFAULT_WINDOW_BUTTONS,
  };
});

export async function loadPlatformInfo() {
  if (!isTauri()) return;
  try {
    const info = await commands.appInfo();
    usePlatform.setState({
      os: info.platform,
      version: info.version,
      windowsBuildNumber: info.windowsBuildNumber,
      overlayTitleBar: info.platform === "macos",
      framelessTitleBar: info.platform === "windows" || info.platform === "linux",
      wayland: info.wayland,
      webkitVersion: info.webkitVersion ?? null,
      windowButtons: info.windowButtons ?? DEFAULT_WINDOW_BUTTONS,
    });
  } catch {
    /* keep the user-agent guess */
  }
}
