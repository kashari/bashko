/**
 * Appearance & Behavior settings beyond the basics in `schema.ts`: extra
 * Appearance / System Settings fields and the Notifications page. Mirrors the
 * `ide-core::settings` defaults; validation never throws.
 */

import { isThemeChoiceId, type ThemeChoiceId } from "@/platform/themes";
import type { FileIconThemeOptions } from "@/bindings";
import { usePlatform } from "@/platform/platformInfo";
import { ZOOM_LIMITS } from "@/platform/zoom";
import { validateIconThemeOptionsMap } from "@/platform/iconThemeOptions";

export type Antialiasing = "subpixel" | "greyscale" | "none";

/** IDEA's antialiasing default: Subpixel (ClearType) on Windows, Greyscale elsewhere. */
function defaultAntialiasing(): Antialiasing {
  return usePlatform.getState().os === "windows" ? "subpixel" : "greyscale";
}
type OpenProjectIn = "ask" | "new" | "same" | "tab";
export type NotificationDisplay = "balloon" | "sticky" | "none";
export type NavigationBarPosition = "top" | "statusBar" | "hidden";
type PresentationAssistantSize = "small" | "medium" | "large";
const PRESENTATION_ASSISTANT_POSITIONS = [
  "top-left",
  "top",
  "top-right",
  "bottom-left",
  "bottom",
  "bottom-right",
] as const;
type PresentationAssistantPosition = (typeof PRESENTATION_ASSISTANT_POSITIONS)[number];
const PRESENTATION_ASSISTANT_DURATION = { min: 1, max: 60 } as const;

/** Appearance › Presentation Assistant: the name and shortcut of each action the user runs. */
interface PresentationAssistantValid {
  enabled: boolean;
  size: PresentationAssistantSize;
  durationSeconds: number;
  position: PresentationAssistantPosition;
  /** Also show the other platform's shortcut (macOS ⇄ Windows/Linux). */
  alternateKeymap: boolean;
}
/** Themes selectable as "preferred" when syncing with the OS. */
export type ConcreteTheme = ThemeChoiceId;

export interface AppearanceExtras {
  syncWithOs: boolean;
  preferredLightTheme: ConcreteTheme;
  preferredDarkTheme: ConcreteTheme;
  /** A plugin's file icon theme (`<pluginId>/<themeId>`); empty for the built-in icons. */
  fileIconTheme: string;
  fileIconThemeOptions: Record<string, FileIconThemeOptions>;
  zoom: number;
  useCustomFont: boolean;
  uiFontFamily: string;
  uiFontFallback: string;
  contrastScrollbars: boolean;
  redGreenVision: boolean;
  reduceMotion: boolean;
  differentToolWindowBackground: boolean;
  compactMode: boolean;
  /** IDEA "Use smaller indents in trees": tool window trees indent less per level. */
  smallTreeIndents: boolean;
  /**
   * Trees that opt in (the Project view) keep the folders containing the top row pinned while scrolling.
   */
  treeStickyScroll: boolean;
  /**
   * Most folders the sticky stack holds, within `TREE_STICKY_MAX_ROWS`.
   */
  treeStickyScrollMaxRows: number;
  /** IDEA "Smooth scrolling" (Linux: WebKitGTK animates each mouse wheel step). */
  smoothScrolling: boolean;
  fullPathInTitle: boolean;
  /** Project tabs of a window group take the width of their names instead of sharing the row. */
  projectTabsFitNames: boolean;
  projectColorsInToolbar: boolean;
  projectColorFullWidth: boolean;
  projectColorStrength: number;
  dndWithAltOnly: boolean;
  menuIcons: boolean;
  mainMenuStyle: "hamburger" | "merged" | "toolbar";
  /** A lone Alt press focuses or opens the main menu (IDEA `ide.windows.main.menu.focus.on.alt`). */
  mainMenuAlt: boolean;
  menuMnemonics: boolean;
  /** Settings open in a native window of their own; off opens the in-page dialog (#3797). */
  settingsInSeparateWindow: boolean;
  ideAntialiasing: Antialiasing;
  editorAntialiasing: Antialiasing;
  showToolWindowBars: boolean;
  showToolWindowNames: boolean;
  showToolWindowBadges: boolean;
  widescreenToolWindows: boolean;
  rememberToolWindowSizes: boolean;
  toggleToolWindowsOnShortcut: boolean;
  toolWindowOpenIn: boolean;
  /** View › Appearance › Toolbar; hidden leaves IDEA's compact window header. */
  showMainToolbar: boolean;
  showStatusBar: boolean;
  /** The tab bar switching between open project windows. */
  showProjectTabs: boolean;
  /** The project window switcher in the left sidebar; opt-in, off by default. */
  showProjectWindowRail: boolean;
  /** View › Appearance › Navigation Bar: the file path breadcrumbs, shown above
   * the editor, in the status bar, or not at all. */
  navigationBar: NavigationBarPosition;
  presentationAssistant: PresentationAssistantValid;
}

interface DateFormatValid {
  overrideSystem: boolean;
  pattern: string;
  use24Hour: boolean;
  pretty: boolean;
}

export interface GeneralExtras {
  openProjectIn: OpenProjectIn;
  /** macOS: Next / Previous Window skip windows on other desktops (Spaces). */
  cycleWindowsOnCurrentDesktop: boolean;
  /** Version the app last started with; empty on the first run. */
  lastRunVersion: string;
  defaultProjectDirectory: string;
  saveOnIdle: boolean;
  idleSeconds: number;
  /** General › Project: keep at most this many recent projects; 0 uses the default cap of 30. */
  recentProjectsLimit: number;
  /** Hibernate background project tabs after `hibernateInactiveTabsMinutes` without focus. */
  hibernateInactiveTabs: boolean;
  hibernateInactiveTabsMinutes: number;
  dateFormat: DateFormatValid;
}

interface NotificationGroupValid {
  display: NotificationDisplay;
  log: boolean;
}

export interface NotificationsValid {
  balloons: boolean;
  sound: boolean;
  /** Mirror balloon notifications to the OS when no OpenIDEA window is focused. */
  systemNotifications: boolean;
  groups: Record<string, NotificationGroupValid>;
}

const IDLE_LIMITS = { min: 1, max: 3600 } as const;
const RECENT_PROJECTS_LIMIT = { min: 0, max: 200 } as const;
const HIBERNATE_TAB_MINUTES_LIMITS = { min: 1, max: 1440 } as const;
export const PROJECT_COLOR_STRENGTH = { min: 10, max: 70 } as const;
/**
 * Range of the "Maximum number of folders" setting for sticky folders in trees.
 */
export const TREE_STICKY_MAX_ROWS = { min: 1, max: 20 } as const;

export const DEFAULT_APPEARANCE_EXTRAS: AppearanceExtras = {
  syncWithOs: false,
  preferredLightTheme: "light",
  preferredDarkTheme: "dark",
  fileIconTheme: "",
  fileIconThemeOptions: {},
  zoom: 100,
  useCustomFont: false,
  uiFontFamily: "Geist",
  uiFontFallback: "",
  contrastScrollbars: false,
  redGreenVision: false,
  reduceMotion: false,
  differentToolWindowBackground: false,
  compactMode: false,
  smallTreeIndents: false,
  treeStickyScroll: false,
  treeStickyScrollMaxRows: 5,
  smoothScrolling: true,
  fullPathInTitle: false,
  projectTabsFitNames: false,
  projectColorsInToolbar: true,
  projectColorFullWidth: false,
  projectColorStrength: 22,
  dndWithAltOnly: false,
  menuIcons: true,
  mainMenuStyle: "hamburger",
  mainMenuAlt: true,
  menuMnemonics: true,
  settingsInSeparateWindow: true,
  ideAntialiasing: defaultAntialiasing(),
  editorAntialiasing: defaultAntialiasing(),
  showToolWindowBars: true,
  showToolWindowNames: false,
  showToolWindowBadges: true,
  widescreenToolWindows: false,
  rememberToolWindowSizes: false,
  toggleToolWindowsOnShortcut: false,
  toolWindowOpenIn: false,
  showMainToolbar: true,
  showStatusBar: true,
  showProjectTabs: true,
  showProjectWindowRail: false,
  navigationBar: "statusBar",
  presentationAssistant: {
    enabled: false,
    size: "medium",
    durationSeconds: 4,
    position: "bottom",
    alternateKeymap: false,
  },
};

const NAV_BAR_POSITIONS: readonly NavigationBarPosition[] = ["top", "statusBar", "hidden"];

export const DEFAULT_GENERAL_EXTRAS: GeneralExtras = {
  openProjectIn: "ask",
  cycleWindowsOnCurrentDesktop: false,
  lastRunVersion: "",
  defaultProjectDirectory: "",
  saveOnIdle: false,
  idleSeconds: 15,
  recentProjectsLimit: 0,
  hibernateInactiveTabs: false,
  hibernateInactiveTabsMinutes: 30,
  dateFormat: { overrideSystem: false, pattern: "dd.MM.yyyy", use24Hour: true, pretty: true },
};

export const DEFAULT_NOTIFICATIONS: NotificationsValid = {
  balloons: true,
  sound: false,
  systemNotifications: true,
  groups: {},
};

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === "object" && !Array.isArray(v) ? (v as Obj) : {});
const bool = (v: unknown, d: boolean) => (typeof v === "boolean" ? v : d);
const oneOf = <T extends string>(v: unknown, allowed: readonly T[], d: T): T =>
  typeof v === "string" && (allowed as readonly string[]).includes(v) ? (v as T) : d;
const int = (v: unknown, d: number, { min, max }: { min: number; max: number }) =>
  typeof v === "number" && Number.isFinite(v) ? Math.round(Math.min(max, Math.max(min, v))) : d;

const AA: readonly Antialiasing[] = ["subpixel", "greyscale", "none"];
const concrete = (v: unknown, d: ConcreteTheme): ConcreteTheme => (isThemeChoiceId(v) ? v : d);
const DISPLAYS: readonly NotificationDisplay[] = ["balloon", "sticky", "none"];

export function validateAppearanceExtras(raw: unknown): AppearanceExtras {
  const a = obj(raw);
  const d = DEFAULT_APPEARANCE_EXTRAS;
  const b = (k: keyof AppearanceExtras) => bool(a[k], d[k] as boolean);
  return {
    // A legacy `theme = "system"` means syncing too.
    syncWithOs: bool(a.syncWithOs, d.syncWithOs) || a.theme === "system",
    preferredLightTheme: concrete(a.preferredLightTheme, d.preferredLightTheme),
    preferredDarkTheme: concrete(a.preferredDarkTheme, d.preferredDarkTheme),
    fileIconTheme:
      typeof a.fileIconTheme === "string" && /^[^/\s]+\/[^/\s]+$/.test(a.fileIconTheme) ? a.fileIconTheme : "",
    fileIconThemeOptions: validateIconThemeOptionsMap(a.fileIconThemeOptions),
    zoom: int(a.zoom, d.zoom, ZOOM_LIMITS),
    useCustomFont: b("useCustomFont"),
    uiFontFamily: typeof a.uiFontFamily === "string" && a.uiFontFamily.trim() ? a.uiFontFamily.trim() : d.uiFontFamily,
    uiFontFallback: typeof a.uiFontFallback === "string" ? a.uiFontFallback.trim() : d.uiFontFallback,
    contrastScrollbars: b("contrastScrollbars"),
    redGreenVision: b("redGreenVision"),
    reduceMotion: b("reduceMotion"),
    differentToolWindowBackground: b("differentToolWindowBackground"),
    compactMode: b("compactMode"),
    smallTreeIndents: b("smallTreeIndents"),
    treeStickyScroll: b("treeStickyScroll"),
    treeStickyScrollMaxRows: int(a.treeStickyScrollMaxRows, d.treeStickyScrollMaxRows, TREE_STICKY_MAX_ROWS),
    smoothScrolling: b("smoothScrolling"),
    fullPathInTitle: b("fullPathInTitle"),
    projectTabsFitNames: b("projectTabsFitNames"),
    projectColorsInToolbar: b("projectColorsInToolbar"),
    projectColorFullWidth: b("projectColorFullWidth"),
    projectColorStrength: int(a.projectColorStrength, d.projectColorStrength, PROJECT_COLOR_STRENGTH),
    dndWithAltOnly: b("dndWithAltOnly"),
    menuIcons: b("menuIcons"),
    mainMenuStyle: oneOf(a.mainMenuStyle, ["hamburger", "merged", "toolbar"], d.mainMenuStyle),
    mainMenuAlt: b("mainMenuAlt"),
    menuMnemonics: b("menuMnemonics"),
    settingsInSeparateWindow: b("settingsInSeparateWindow"),
    ideAntialiasing: oneOf(a.ideAntialiasing, AA, defaultAntialiasing()),
    editorAntialiasing: oneOf(a.editorAntialiasing, AA, defaultAntialiasing()),
    showToolWindowBars: b("showToolWindowBars"),
    showToolWindowNames: b("showToolWindowNames"),
    showToolWindowBadges: b("showToolWindowBadges"),
    widescreenToolWindows: b("widescreenToolWindows"),
    rememberToolWindowSizes: b("rememberToolWindowSizes"),
    toggleToolWindowsOnShortcut: b("toggleToolWindowsOnShortcut"),
    toolWindowOpenIn: b("toolWindowOpenIn"),
    showMainToolbar: b("showMainToolbar"),
    showStatusBar: b("showStatusBar"),
    showProjectTabs: b("showProjectTabs"),
    showProjectWindowRail: b("showProjectWindowRail"),
    // Legacy settings stored this as `showNavigationBar: bool` (`true` = shown,
    // which was the status bar); `navigationBar` is the three-state key.
    navigationBar: (() => {
      const legacy = a.showNavigationBar;
      if (!("navigationBar" in a) && typeof legacy === "boolean") return legacy ? "statusBar" : "hidden";
      return oneOf(a.navigationBar, NAV_BAR_POSITIONS, d.navigationBar);
    })(),
    presentationAssistant: validatePresentationAssistant(a.presentationAssistant),
  };
}

function validatePresentationAssistant(raw: unknown): PresentationAssistantValid {
  const p = obj(raw);
  const d = DEFAULT_APPEARANCE_EXTRAS.presentationAssistant;
  return {
    enabled: bool(p.enabled, d.enabled),
    size: oneOf(p.size, ["small", "medium", "large"], d.size),
    durationSeconds: int(p.durationSeconds, d.durationSeconds, PRESENTATION_ASSISTANT_DURATION),
    position: oneOf(p.position, PRESENTATION_ASSISTANT_POSITIONS, d.position),
    alternateKeymap: bool(p.alternateKeymap, d.alternateKeymap),
  };
}

export function validateGeneralExtras(raw: unknown): GeneralExtras {
  const g = obj(raw);
  const d = DEFAULT_GENERAL_EXTRAS;
  const df = obj(g.dateFormat);
  return {
    openProjectIn: oneOf(g.openProjectIn, ["ask", "new", "same", "tab"] as const, d.openProjectIn),
    cycleWindowsOnCurrentDesktop: bool(g.cycleWindowsOnCurrentDesktop, d.cycleWindowsOnCurrentDesktop),
    lastRunVersion: typeof g.lastRunVersion === "string" ? g.lastRunVersion : d.lastRunVersion,
    defaultProjectDirectory: typeof g.defaultProjectDirectory === "string" ? g.defaultProjectDirectory : "",
    saveOnIdle: bool(g.saveOnIdle, d.saveOnIdle),
    idleSeconds: int(g.idleSeconds, d.idleSeconds, IDLE_LIMITS),
    recentProjectsLimit: int(g.recentProjectsLimit, d.recentProjectsLimit, RECENT_PROJECTS_LIMIT),
    hibernateInactiveTabs: bool(g.hibernateInactiveTabs, d.hibernateInactiveTabs),
    hibernateInactiveTabsMinutes: int(
      g.hibernateInactiveTabsMinutes,
      d.hibernateInactiveTabsMinutes,
      HIBERNATE_TAB_MINUTES_LIMITS,
    ),
    dateFormat: {
      overrideSystem: bool(df.overrideSystem, d.dateFormat.overrideSystem),
      pattern: typeof df.pattern === "string" && df.pattern.trim() ? df.pattern : d.dateFormat.pattern,
      use24Hour: bool(df.use24Hour, d.dateFormat.use24Hour),
      pretty: bool(df.pretty, d.dateFormat.pretty),
    },
  };
}

export function validateNotifications(raw: unknown): NotificationsValid {
  const n = obj(raw);
  const groups: Record<string, NotificationGroupValid> = {};
  for (const [id, v] of Object.entries(obj(n.groups))) {
    const g = obj(v);
    groups[id] = { display: oneOf(g.display, DISPLAYS, "balloon"), log: bool(g.log, true) };
  }
  return {
    balloons: bool(n.balloons, DEFAULT_NOTIFICATIONS.balloons),
    sound: bool(n.sound, DEFAULT_NOTIFICATIONS.sound),
    systemNotifications: bool(n.systemNotifications, DEFAULT_NOTIFICATIONS.systemNotifications),
    groups,
  };
}
