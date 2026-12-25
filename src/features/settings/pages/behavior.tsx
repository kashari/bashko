/**
 * Appearance & Behavior pages, laid out like IntelliJ IDEA / PyCharm:
 * Appearance, System Settings (+ Language and Region, Date Formats, HTTP Proxy) and
 * Notifications. Every option is wired (see `appearanceRuntime`, workbench
 * theme / tool windows / notifications, app title / windows, `platform/dateFormat`).
 */

import { FontPicker } from "../components/FontPicker";
import { useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import clsx from "clsx";
import { useFormFactor } from "@/platform/formFactor";
import { shortcutLabel } from "@/platform/keymap";
import { usePlatform, webkitGtkAtLeast } from "@/platform/platformInfo";
import { call, commands, isTauri } from "@/platform/ipc";
import { ZOOM_LIMITS } from "@/platform/zoom";
import { customSchemes } from "@/platform/colorScheme";
import { Button, Checkbox, IconButton, Input, Popup, type SelectOption, T } from "@/ui";
import { ColorSwatches, FormGroup, NumberInput, Row, SearchLabel, Select, Toggle } from "../components/Form";
import { useLabelMatch, useSetting } from "../components/context";
import {
  PROJECT_COLOR_STRENGTH,
  TREE_STICKY_MAX_ROWS,
  type Antialiasing,
  type BackgroundImageAnchor,
  type BackgroundImageFill,
  type BackgroundImageValid,
  type ConcreteTheme,
  DEFAULT_APPEARANCE_EXTRAS,
  type NavigationBarPosition,
} from "../model/behaviorSchema";
import { readAppIcon } from "../appIcon";
import { appIconChanged, bundledLogo, useCustomAppIcon } from "@/platform/appIcon";
import { ACCENT_PRESETS, LIMITS, type ThemeId } from "../model/schema";
import type { PageSpec } from "./spec";
import { HTTP_PROXY_PAGE } from "./httpProxy";
import styles from "./Behavior.module.css";
import { useT, useTx } from "@/platform/i18n";
import {
  BUILTIN_THEMES,
  useContributedIconThemes,
  useContributedSchemes,
  useContributedThemes,
} from "@/platform/themes";
import {
  currentThemeChoice,
  originDetail,
  prefersLight,
  previewTheme,
  resolveThemeChoice,
  schemeSelectOptions,
  subscribeScheme,
  themeSelectOptions,
  useThemeChoices,
} from "@/workbench/theme";
import { themePreview } from "@/workbench/quickSwitch";
import { selectPage } from "../model/staging";
import { effectiveBackgroundImage, effectiveGlass, type GlassSettingsValid } from "../model/behaviorSchema";

const BUILTIN_THEME_LABELS = BUILTIN_THEMES.map((t) => t.label);

const APPEARANCE_GROUP = "Appearance & Behavior";

/** Checkbox bound to a key, optionally disabled. */
function BoundToggle({ k, label, hint, disabled }: { k: string; label: string; hint?: ReactNode; disabled?: boolean }) {
  const [value, set] = useSetting<boolean>(k);
  return <Toggle label={label} checked={!!value} onChange={set} hint={hint} disabled={disabled} />;
}

function Indented({ children }: { children: ReactNode }) {
  return <FormGroup indented>{children}</FormGroup>;
}

// ---------------------------------------------------------------------------
// Appearance

/** Shows the theme picked in Settings in this window until Apply, or the selected one again. */
const showPicked = (id: ConcreteTheme) => previewTheme(id !== currentThemeChoice() ? id : null);

function ThemeRow() {
  const phone = useFormFactor((s) => s.formFactor === "phone");
  const [theme, setTheme] = useSetting<ThemeId>("appearance.theme");
  const [sync, setSync] = useSetting<boolean>("appearance.syncWithOs");
  const [light, setLight] = useSetting<ConcreteTheme>("appearance.preferredLightTheme");
  const [dark, setDark] = useSetting<ConcreteTheme>("appearance.preferredDarkTheme");
  const [open, setOpen] = useState(false);
  const gear = useRef<HTMLButtonElement>(null);
  const matched = useLabelMatch("Sync with OS");
  const choices = useThemeChoices();
  const shown: ConcreteTheme = theme === "system" ? "light" : theme;
  // The theme under the pointer shows as in Quick Switch; the one picked here shows until Apply or Cancel.
  const picker = useMemo(() => themePreview(), []);
  const previewed = useRef(false);
  useEffect(
    () => () => {
      if (previewed.current) previewTheme(null);
    },
    [],
  );
  // The staged theme can also change without the list, e.g. by Reset.
  useEffect(() => {
    if (previewed.current) showPicked(shown);
  }, [shown]);
  const preview = (id: ConcreteTheme | null) => {
    previewed.current = true;
    if (id !== null) return picker.preview(id);
    // The picker takes back only its own hover preview, not a theme picked here earlier.
    picker.restore();
    showPicked(shown);
  };
  return (
    <Row
      label="Theme"
      hint={
        <button type="button" className={styles.link} onClick={() => selectPage("plugins#themes")}>
          <T>Get more themes</T>
        </button>
      }
    >
      <Select<ConcreteTheme>
        value={shown}
        options={themeSelectOptions(choices, shown)}
        onChange={setTheme}
        onPreview={phone ? undefined : preview}
        aria-label="Theme"
        className={styles.themeSelect}
        disabled={sync}
      />
      <span className={clsx(styles.themeSync, matched && styles.matched)}>
        <Checkbox
          checked={sync}
          onChange={(on) => {
            setSync(on);
            // Legacy "system" theme: make the explicit choice concrete.
            if (!on && theme === "system") setTheme("light");
          }}
          label={<SearchLabel text="Sync with OS" />}
        />
        <IconButton
          ref={gear}
          icon="settings"
          size="small"
          title="Preferred themes for light and dark OS mode"
          aria-label="Preferred themes"
          disabled={!sync}
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        />
      </span>
      <Popup
        open={open}
        onClose={() => setOpen(false)}
        anchor={gear}
        placement="bottom-start"
        offset={4}
        aria-label="Preferred themes"
      >
        <FormGroup className={styles.preferredThemes}>
          <Row label="Preferred theme for light OS mode">
            <Select<ConcreteTheme>
              value={light}
              options={themeSelectOptions(choices, light)}
              onChange={setLight}
              aria-label="Preferred light theme"
            />
          </Row>
          <Row label="Preferred theme for dark OS mode">
            <Select<ConcreteTheme>
              value={dark}
              options={themeSelectOptions(choices, dark)}
              onChange={setDark}
              aria-label="Preferred dark theme"
            />
          </Row>
        </FormGroup>
      </Popup>
    </Row>
  );
}

function ColorSchemeRow() {
  const [scheme, setScheme] = useSetting<string>("editor.colorScheme");
  const [customs] = useSetting<unknown>("editor.customSchemes", "global");
  // Theme plugins contribute schemes too; subscribe so they appear as soon as their plugin loads.
  const contributed = useContributedSchemes((s) => s.schemes);
  const options = schemeSelectOptions(customSchemes(customs), scheme, contributed);
  return (
    <Indented>
      <Row label="Editor color scheme">
        <Select value={scheme} options={options} onChange={setScheme} aria-label="Editor color scheme" />
      </Row>
    </Indented>
  );
}

/** Plugins' file icon themes; the row shows once one is installed (or still selected). */
function FileIconThemeRow() {
  const [value, setValue] = useSetting<string>("appearance.fileIconTheme");
  const themes = useContributedIconThemes((s) => s.themes);
  if (!themes.length && !value) return null;
  const options: SelectOption[] = [
    { value: "", label: "Default" },
    ...[...themes]
      .sort((a, b) => a.label.localeCompare(b.label))
      .map((t) => ({ value: t.id, label: t.label, detail: originDetail(t) })),
  ];
  if (value && !themes.some((t) => t.id === value))
    options.push({ value, label: value.slice(value.indexOf("/") + 1), detail: "Plugin not enabled" });
  return (
    <Indented>
      <Row label="File icon theme">
        <Select value={value ?? ""} options={options} onChange={setValue} aria-label="File icon theme" />
      </Row>
    </Indented>
  );
}

function AccentRow() {
  const [accent, setAccent] = useSetting<string>("appearance.accent");
  return (
    <Indented>
      <Row label="Accent color">
        <ColorSwatches
          value={accent}
          presets={ACCENT_PRESETS}
          onChange={setAccent}
          aria-label="Accent color"
          useColorPicker
        />
      </Row>
    </Indented>
  );
}

function ToolWindowBackgroundRow() {
  return (
    <Indented>
      <BoundToggle
        k="appearance.differentToolWindowBackground"
        label="Different tool window background"
        hint="Use lighter color in the dark theme and darker color in the light theme as a background"
      />
    </Indented>
  );
}

const ZOOMS = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300].filter(
  (z) => z >= ZOOM_LIMITS.min && z <= ZOOM_LIMITS.max,
);

function ZoomRow() {
  const [zoom, setZoom] = useSetting<number>("appearance.zoom");
  const options = (ZOOMS.includes(zoom) ? ZOOMS : [...ZOOMS, zoom].sort((a, b) => a - b)).map((z) => ({
    value: String(z),
    label: `${z}%`,
  }));
  const t = useT();
  const key = (id: string, fallback: string) => shortcutLabel(id) ?? fallback;
  return (
    <Row label="Zoom">
      <Select value={String(zoom)} options={options} onChange={(v) => setZoom(Number(v))} aria-label="Zoom" />
      <span className={styles.note}>
        {t("settings.zoom.hint", {
          zoomIn: key("view.zoomIn", "⌃⌥="),
          zoomOut: key("view.zoomOut", "⌃⌥-"),
          reset: key("view.resetZoom", "⌃⌥0"),
        })}
      </span>
    </Row>
  );
}

function CustomFontRow() {
  const [on, setOn] = useSetting<boolean>("appearance.useCustomFont");
  const [family, setFamily] = useSetting<string>("appearance.uiFontFamily");
  const [fallback, setFallback] = useSetting<string>("appearance.uiFontFallback");
  const [size, setSize] = useSetting<number>("appearance.uiFontSize");
  const id = useId();
  const matched = useLabelMatch("Use custom font");
  return (
    <div className={clsx(styles.customFontRow, matched && styles.matched)}>
      <span className={styles.fontCheck}>
        <Checkbox checked={on} onChange={setOn} label={<SearchLabel text="Use custom font:" />} />
      </span>
      <FontPicker
        label="UI font"
        disabled={!on}
        value={family}
        onChange={setFamily}
        defaultFamily={DEFAULT_APPEARANCE_EXTRAS.uiFontFamily}
      />
      <div className={clsx(styles.fontSize, !on && styles.disabled)}>
        <label htmlFor={`${id}-size`}>
          <SearchLabel text="Size:" />
        </label>
        <NumberInput
          id={`${id}-size`}
          value={size}
          onChange={setSize}
          {...LIMITS.uiFontSize}
          integer
          disabled={!on}
          aria-label="UI font size"
        />
      </div>
      <label className={clsx(styles.fontLabel, !on && styles.disabled)} htmlFor={`${id}-fallback`}>
        <SearchLabel text="Fallback font:" />
      </label>
      <FontPicker
        id={`${id}-fallback`}
        label="UI fallback font"
        disabled={!on}
        value={fallback}
        onChange={setFallback}
        allowEmpty
      />
    </div>
  );
}

/** Two-column checkbox grid (IDEA "UI Options"). */
function Grid({ left, right }: { left: ReactNode; right: ReactNode }) {
  return (
    <div className={styles.grid}>
      <div className={styles.column}>{left}</div>
      <div className={styles.column}>{right}</div>
    </div>
  );
}

function MainMenuStyleRow() {
  const frameless = usePlatform((s) => s.framelessTitleBar);
  const [mainMenuStyle, setMainMenuStyle] = useSetting<"hamburger" | "merged" | "toolbar">("appearance.mainMenuStyle");
  if (!frameless) return null;
  return (
    <Row label="Main menu">
      <Select
        value={mainMenuStyle ?? "hamburger"}
        options={[
          { value: "hamburger", label: "Hamburger button" },
          { value: "merged", label: "Merged with main toolbar" },
          { value: "toolbar", label: "Separate toolbar" },
        ]}
        onChange={setMainMenuStyle}
        aria-label="Main menu"
      />
    </Row>
  );
}

function ProjectColorsOption() {
  const [on, setOn] = useSetting<boolean>("appearance.projectColorsInToolbar");
  const [strength, setStrength] = useSetting<number>("appearance.projectColorStrength");
  const id = useId();
  return (
    <>
      <Toggle
        label="Use project colors in main toolbar"
        hint="Distinguish projects with different colors in the main toolbar"
        checked={on}
        onChange={setOn}
      />
      <Indented>
        <Row label="Project color strength" htmlFor={id} disabled={!on}>
          <input
            id={id}
            type="range"
            className={styles.strengthSlider}
            min={PROJECT_COLOR_STRENGTH.min}
            max={PROJECT_COLOR_STRENGTH.max}
            step={1}
            value={strength}
            disabled={!on}
            onChange={(e) => setStrength(Number(e.target.value))}
          />
          <NumberInput
            value={strength}
            min={PROJECT_COLOR_STRENGTH.min}
            max={PROJECT_COLOR_STRENGTH.max}
            integer
            unit="%"
            disabled={!on}
            aria-label="Project color strength"
            onChange={setStrength}
          />
        </Row>
        <BoundToggle k="appearance.projectColorFullWidth" label="Use full-width project color" disabled={!on} />
      </Indented>
    </>
  );
}

/**
 * The sticky folders switch and the most folders the stack holds.
 */
function TreeStickyOption() {
  const [on, setOn] = useSetting<boolean>("appearance.treeStickyScroll");
  const [maxRows, setMaxRows] = useSetting<number>("appearance.treeStickyScrollMaxRows");
  const id = useId();
  return (
    <>
      <Toggle
        label="Show sticky folders while scrolling"
        hint="Folders that contain the top row stay pinned in the Project view"
        checked={on}
        onChange={setOn}
      />
      <Indented>
        <Row label="Maximum number of folders" htmlFor={id} disabled={!on}>
          <NumberInput
            id={id}
            value={maxRows}
            min={TREE_STICKY_MAX_ROWS.min}
            max={TREE_STICKY_MAX_ROWS.max}
            integer
            disabled={!on}
            aria-label="Maximum number of folders"
            onChange={setMaxRows}
          />
        </Row>
      </Indented>
    </>
  );
}

/** The project window switchers side by side: the top tab row and the left sidebar rail. */
function ProjectWindowToggles() {
  return (
    <Grid
      left={<BoundToggle k="appearance.showProjectTabs" label="Show project window tabs" />}
      right={<BoundToggle k="appearance.showProjectWindowRail" label="Show open project windows in the sidebar" />}
    />
  );
}

function UiOptionsGrid() {
  const supportsMnemonics = usePlatform((s) => s.os === "windows" || s.os === "linux");
  return (
    <Grid
      left={
        <>
          <BoundToggle k="appearance.compactMode" label="Compact mode" hint="UI elements take up less screen space" />
          <BoundToggle k="appearance.fullPathInTitle" label="Always show full path in window header" />
          <BoundToggle
            k="appearance.projectTabsFitNames"
            label="Size project tabs to their names"
            hint="Project tabs of a window group no longer share the row equally"
          />
          <ProjectColorsOption />
        </>
      }
      right={
        <>
          <BoundToggle
            k="appearance.dndWithAltOnly"
            label="Drag-and-drop with Alt pressed only"
            hint="Applies to editor tabs and tool window buttons"
          />
          <BoundToggle
            k="appearance.smallTreeIndents"
            label="Use smaller indents in trees"
            hint="Project, Structure, Commit and other tool window trees indent less per level"
          />
          <TreeStickyOption />
          <BoundToggle k="appearance.menuIcons" label="Display icons in menu items" />
          {supportsMnemonics && <BoundToggle k="appearance.menuMnemonics" label="Enable mnemonics in menu" />}
          <BoundToggle
            k="appearance.mainMenuAlt"
            label="Open main menu with a lone Alt press"
            hint="When off, Alt key combinations still work but pressing Alt alone does not focus the main menu"
          />
        </>
      }
    />
  );
}

/** Smooth scrolling's hint; on Wayland WebKitGTK 2.54+ animates wheel scrolling itself and ignores the setting. */
export function smoothScrollingHint(wayland: boolean, webkitVersion: string | null): string {
  if (wayland && webkitGtkAtLeast(webkitVersion, 2, 54))
    return "Animates each mouse wheel step. On Wayland with WebKitGTK 2.54 and newer, WebKit animates wheel scrolling itself and ignores this setting.";
  return "Animates each mouse wheel step. Turn it off if scrolling stutters";
}

/** Linux (with desktop) only: WebKitGTK's wheel animation */
function SmoothScrollingRow() {
  const linux = usePlatform((s) => s.os === "linux");
  const wayland = usePlatform((s) => s.wayland);
  const webkitVersion = usePlatform((s) => s.webkitVersion);
  if (!isTauri() || !linux) return null;
  return (
    <BoundToggle
      k="appearance.smoothScrolling"
      label="Smooth scrolling"
      hint={smoothScrollingHint(wayland, webkitVersion)}
    />
  );
}

/** Desktop only: the browser build always shows Settings in the page. */
function SettingsWindowRow() {
  if (!isTauri()) return null;
  return (
    <BoundToggle
      k="appearance.settingsInSeparateWindow"
      label="Open Settings in a separate window"
      hint="When off, Settings opens as a dialog in the project window, which is faster"
    />
  );
}

const AA_OPTIONS: SelectOption<Antialiasing>[] = [
  { value: "subpixel", label: "Subpixel" },
  { value: "greyscale", label: "Greyscale" },
  { value: "none", label: "No antialiasing" },
];

const NAV_BAR_OPTIONS: SelectOption<NavigationBarPosition>[] = [
  { value: "top", label: "Top" },
  { value: "statusBar", label: "Status Bar" },
  { value: "hidden", label: "Don't show" },
];

const FILL_OPTIONS: SelectOption<BackgroundImageFill>[] = [
  { value: "scale", label: "Scale" },
  { value: "plain", label: "Original size" },
  { value: "tile", label: "Tile" },
];

const ANCHOR_OPTIONS: SelectOption<BackgroundImageAnchor>[] = [
  { value: "center", label: "Center" },
  { value: "top-left", label: "Top left" },
  { value: "top", label: "Top" },
  { value: "top-right", label: "Top right" },
  { value: "left", label: "Left" },
  { value: "right", label: "Right" },
  { value: "bottom-left", label: "Bottom left" },
  { value: "bottom", label: "Bottom" },
  { value: "bottom-right", label: "Bottom right" },
];

const SCOPE_OPTIONS: readonly { value: BackgroundImageValid["scope"]; label: string }[] = [
  { value: "surfaces", label: "Editor and tool windows" },
  { value: "window", label: "Entire window" },
];

const IMAGE_EXTENSIONS = ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif"];

/** Appearance › Background Image: an image shown through the project window. */
function BackgroundImageRows() {
  const [bg, setBg] = useSetting<BackgroundImageValid>("appearance.backgroundImage");
  const set = (patch: Partial<BackgroundImageValid>) => setBg({ ...bg, ...patch });
  // Without an image of the user's own, the selected theme's shows, with its own opacity, fill and anchor.
  const themeId = useStagedThemeChoice();
  const theme = useContributedThemes((s) => s.themes.find((t) => t.id === themeId));
  const fromTheme = !bg.path && !!theme?.backgroundImage;
  const image = effectiveBackgroundImage(bg, theme?.backgroundImage);
  const id = useId();
  const tr = useTx();
  const [preview, setPreview] = useState<{ path: string; url?: string; error?: string } | null>(null);
  useEffect(() => {
    const path = image.path;
    if (!path || !isTauri()) return;
    let live = true;
    call(commands.fsReadImage(path)).then(
      (url) => live && setPreview({ path, url }),
      (e: unknown) => live && setPreview({ path, error: e instanceof Error ? e.message : String(e) }),
    );
    return () => {
      live = false;
    };
  }, [image.path]);
  const shown = preview?.path === image.path ? preview : null;
  const name = theme?.label ?? "";
  const browse = async () => {
    const { open } = await import("@/platform/dialog");
    const picked = await open({
      multiple: false,
      title: tr("Background Image"),
      defaultPath: bg.path || undefined,
      filters: [{ name: tr("Image files"), extensions: IMAGE_EXTENSIONS }],
    });
    const path = Array.isArray(picked) ? picked[0] : picked;
    if (path) set({ path });
  };
  const off = !image.path;
  const hint = shown?.error
    ? tr`Cannot load the image: ${shown.error}`
    : fromTheme
      ? tr("Choose an image to use your own instead")
      : undefined;
  return (
    <>
      <Row label="Image" htmlFor={id} hint={hint}>
        <Input
          id={id}
          className={styles.pathInput}
          value={bg.path}
          placeholder={fromTheme ? tr`From the theme ${name}` : tr("None")}
          onChange={(e) => set({ path: e.target.value })}
        />
        <IconButton
          icon="folder-open"
          size="small"
          title="Browse…"
          aria-label="Browse"
          disabled={!isTauri()}
          onClick={() => void browse()}
        />
        {shown?.url && <img className={styles.backgroundPreview} src={shown.url} alt="" />}
      </Row>
      <Indented>
        <Row label="Opacity">
          <NumberInput
            value={image.opacity}
            min={0}
            max={100}
            integer
            unit="%"
            disabled={off || fromTheme}
            aria-label="Opacity"
            onChange={(opacity) => set({ opacity })}
          />
        </Row>
        <Row label="Fill">
          <Select
            value={image.fill}
            options={FILL_OPTIONS}
            disabled={off || fromTheme}
            onChange={(fill) => set({ fill })}
            aria-label="Fill"
          />
        </Row>
        <Row label="Anchor">
          <Select
            value={image.anchor}
            options={ANCHOR_OPTIONS}
            disabled={off || fromTheme}
            onChange={(anchor) => set({ anchor })}
            aria-label="Anchor"
          />
        </Row>
        <Row label="Apply to">
          <Select
            value={bg.scope}
            options={SCOPE_OPTIONS}
            disabled={off}
            onChange={(scope) => set({ scope })}
            aria-label="Apply to"
          />
        </Row>
      </Indented>
      <GlassRows disabled={off} />
    </>
  );
}

/** Appearance › App icon: the user's own SVG instead of the installed icon. Applies at once. */
function AppIconRow() {
  const wayland = usePlatform((s) => s.wayland);
  const input = useRef<HTMLInputElement>(null);
  const choose = useRef<HTMLButtonElement>(null);
  const custom = useCustomAppIcon();
  const [error, setError] = useState<string>();
  const tr = useTx();
  const change = async (file: File | null) => {
    try {
      const icon = file && (await readAppIcon(file));
      if (isTauri()) await call(commands.appIconSet(icon && icon.images));
      appIconChanged(icon && icon.preview);
      setError(undefined);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  const hint =
    error ??
    (wayland
      ? "Also changes the launcher's icon, which Wayland desktops show for the window. AppImage and Flatpak installs keep the installed icon"
      : "Shown in the Dock or taskbar instead of the installed icon, also while Bashko is closed");
  return (
    <div className={styles.appIconGroup}>
      <Row label="App icon" hint={hint}>
        <img className={styles.appIconPreview} src={custom ?? bundledLogo} alt="" draggable={false} />
        <Button ref={choose} size="small" onClick={() => input.current?.click()}>
          Choose SVG…
        </Button>
        {custom && (
          <Button
            size="small"
            onClick={() => {
              choose.current?.focus();
              void change(null);
            }}
          >
            Reset
          </Button>
        )}
        <input
          ref={input}
          type="file"
          accept=".svg,image/svg+xml"
          aria-label={tr("App icon")}
          hidden
          onChange={(e) => {
            const file = e.target.files?.[0];
            e.target.value = "";
            if (file) void change(file);
          }}
        />
      </Row>
    </div>
  );
}

/** The theme the staged settings select, as `currentThemeChoice` resolves the applied ones. */
function useStagedThemeChoice() {
  const [theme] = useSetting<string>("appearance.theme");
  const [syncWithOs] = useSetting<boolean>("appearance.syncWithOs");
  const [preferredLightTheme] = useSetting<string>("appearance.preferredLightTheme");
  const [preferredDarkTheme] = useSetting<string>("appearance.preferredDarkTheme");
  const systemLight = useSyncExternalStore(subscribeScheme, prefersLight, () => false);
  return resolveThemeChoice({ theme, syncWithOs, preferredLightTheme, preferredDarkTheme }, systemLight);
}

/** Appearance › Background Image › Glass: translucent, blurred surfaces over the image. */
function GlassRows({ disabled }: { disabled: boolean }) {
  // Unset (`null`), the selected theme's glass applies; the first edit makes it the user's own.
  const [own, setGlass] = useSetting<GlassSettingsValid | null>("appearance.glass");
  const themeId = useStagedThemeChoice();
  const themeGlass = useContributedThemes((s) => s.themes.find((t) => t.id === themeId)?.glass);
  const glass = effectiveGlass(own, themeGlass);
  const set = (patch: Partial<GlassSettingsValid>) => setGlass({ ...glass, ...patch });
  const off = disabled || !glass.enabled;
  const percent = (label: string, value: number, min: number, max: number, apply: (v: number) => void) => (
    <Row label={label}>
      <NumberInput
        value={value}
        min={min}
        max={max}
        integer
        unit="%"
        disabled={off}
        aria-label={label}
        onChange={apply}
      />
    </Row>
  );
  return (
    <>
      <Toggle
        label="Glass surfaces"
        hint={
          disabled && themeGlass?.enabled
            ? "The theme uses glass surfaces: choose an image to show them"
            : "Tool windows, the editor, menus and dialogs let the image show through, blurred"
        }
        checked={glass.enabled}
        disabled={disabled}
        onChange={(enabled) => set({ enabled })}
      />
      <Indented>
        {percent("Surface opacity", glass.uiSolidity, 0, 100, (uiSolidity) => set({ uiSolidity }))}
        {percent("Popup opacity", glass.popupSolidity, 0, 100, (popupSolidity) => set({ popupSolidity }))}
        <Row label="Blur">
          <NumberInput
            value={glass.blur}
            min={0}
            max={40}
            integer
            unit="px"
            disabled={off}
            aria-label="Blur"
            onChange={(blur) => set({ blur })}
          />
        </Row>
        {percent("Saturation", glass.saturation, 100, 300, (saturation) => set({ saturation }))}
        {themeGlass && own && (
          <div>
            <Button
              size="small"
              onClick={(e) => {
                // The button goes away: keep focus in the group, on the Glass surfaces checkbox above it.
                const group = e.currentTarget.parentElement?.parentElement;
                group?.previousElementSibling?.querySelector<HTMLInputElement>("input")?.focus();
                setGlass(null);
              }}
            >
              Use theme defaults
            </Button>
          </div>
        )}
      </Indented>
    </>
  );
}

function ToolWindowsGrid() {
  return (
    <Grid
      left={
        <>
          <BoundToggle k="appearance.showToolWindowBars" label="Show tool window bars" />
          <BoundToggle k="appearance.showToolWindowNames" label="Show tool window names" />
          <BoundToggle
            k="appearance.showToolWindowBadges"
            label="Show tool window badges"
            hint="Counts on the stripe icons, e.g. changed files or agent tasks needing input"
          />
        </>
      }
      right={
        <>
          <BoundToggle
            k="appearance.widescreenToolWindows"
            label="Widescreen tool window layout"
            hint="Side tool windows take the full height; the bottom ones fit between them"
          />
          <BoundToggle
            k="appearance.rememberToolWindowSizes"
            label="Remember size for each tool window"
            hint="Off, the tool windows of one side share its size"
          />
          <BoundToggle
            k="appearance.toggleToolWindowsOnShortcut"
            label="Hide open tool windows on shortcut"
            hint="Off, a shortcut focuses an unfocused tool window before hiding it"
          />
          <BoundToggle
            k="appearance.toolWindowOpenIn"
            label="Choose where tool windows open"
            hint="Adds Open In to a stripe button's menu; off, a tool window opens where its button is"
          />
        </>
      }
    />
  );
}

// ---------------------------------------------------------------------------
// System Settings

// ---------------------------------------------------------------------------
// Date Formats

// ---------------------------------------------------------------------------
// Notifications

// ---------------------------------------------------------------------------

export const BEHAVIOR_PAGES: PageSpec[] = [
  {
    id: "appearance",
    title: "Appearance",
    group: APPEARANCE_GROUP,
    order: 0,
    keywords: ["theme", "colour", "color", "dark", "light", "zoom", "font", "compact"],
    sections: [
      {
        options: [
          {
            kind: "custom",
            label: "Theme",
            keywords: [
              "Sync with OS",
              ...BUILTIN_THEME_LABELS,
              "preferred theme",
              "Get more themes",
              "marketplace",
              "plugins",
            ],
            component: ThemeRow,
          },
          {
            kind: "custom",
            label: "Editor color scheme",
            keywords: ["Theme default", "scheme"],
            component: ColorSchemeRow,
          },
          {
            kind: "custom",
            label: "File icon theme",
            keywords: ["icons", "file icons", "icon theme"],
            component: FileIconThemeRow,
          },
          { kind: "custom", label: "Accent color", keywords: ["accent colour", "highlight"], component: AccentRow },
          { kind: "custom", label: "Different tool window background", component: ToolWindowBackgroundRow },
          {
            kind: "custom",
            label: "Use custom font",
            keywords: ["UI font size", "Size", "font family", "fallback font"],
            component: CustomFontRow,
          },
          {
            kind: "custom",
            label: "App icon",
            keywords: ["logo", "Dock icon", "taskbar icon", "custom icon", "SVG"],
            component: AppIconRow,
          },
        ],
      },
      {
        title: "Background Image",
        options: [
          {
            kind: "custom",
            label: "Image",
            keywords: [
              "Background image",
              "wallpaper",
              "Opacity",
              "Fill",
              "Anchor",
              "Scale",
              "Tile",
              "Glass surfaces",
              "translucent",
              "blur",
              "Saturation",
            ],
            component: BackgroundImageRows,
          },
        ],
      },
      {
        title: "Accessibility",
        options: [
          { kind: "custom", label: "Zoom", keywords: ["scale", "zoom ide"], component: ZoomRow },
          { kind: "toggle", key: "appearance.contrastScrollbars", label: "Use contrast scrollbars" },
          {
            kind: "toggle",
            key: "appearance.redGreenVision",
            label: "Adjust colors for red-green vision deficiency",
            hint: "For protanopia and deuteranopia.",
          },
          {
            kind: "toggle",
            key: "appearance.reduceMotion",
            label: "Reduce motion",
            hint: "Turns off animations and transitions, such as spinners and popup fades. Always on when the system asks for reduced motion.",
          },
        ],
      },
      {
        title: "UI Options",
        options: [
          { kind: "toggle", key: "appearance.showMainToolbar", label: "Show main toolbar" },
          { kind: "toggle", key: "appearance.showStatusBar", label: "Show status bar" },
          {
            kind: "custom",
            label: "Show project window tabs",
            keywords: ["Show open project windows in the sidebar"],
            component: ProjectWindowToggles,
          },
          { kind: "select", key: "appearance.navigationBar", label: "Navigation bar", options: NAV_BAR_OPTIONS },
          {
            kind: "custom",
            label: "Main menu",
            keywords: ["Hamburger button", "Merged with main toolbar"],
            component: MainMenuStyleRow,
          },
          {
            kind: "custom",
            label: "Compact mode",
            keywords: [
              "Always show full path in window header",
              "Use project colors in main toolbar",
              "Project color strength",
              "Use full-width project color",
              "Drag-and-drop with Alt pressed only",
              "Display icons in menu items",
              "Enable mnemonics in menu",
              "Use smaller indents in trees",
              "tree indent",
              "Show sticky folders while scrolling",
              "Maximum number of folders",
            ],
            component: UiOptionsGrid,
          },
          {
            kind: "custom",
            label: "Smooth scrolling",
            keywords: ["mouse wheel", "scroll animation"],
            component: SmoothScrollingRow,
          },
          {
            kind: "custom",
            label: "Open Settings in a separate window",
            keywords: ["settings window", "settings dialog"],
            component: SettingsWindowRow,
          },
        ],
      },
      {
        title: "Antialiasing",
        options: [
          { kind: "select", key: "appearance.ideAntialiasing", label: "IDE", options: AA_OPTIONS },
          { kind: "select", key: "appearance.editorAntialiasing", label: "Editor", options: AA_OPTIONS },
        ],
      },
      {
        title: "Tool Windows",
        options: [
          {
            kind: "custom",
            label: "Show tool window bars",
            keywords: [
              "Show tool window names",
              "Widescreen tool window layout",
              "Remember size for each tool window",
              "Hide open tool windows on shortcut",
              "Choose where tool windows open",
              "stripes",
            ],
            component: ToolWindowsGrid,
          },
        ],
      },
    ],
  },
  HTTP_PROXY_PAGE,
];
