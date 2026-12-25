//! User-facing settings. Layered: defaults → global `settings.toml` →
//! project `.openidea/settings.toml`. Loading/merging lives in `ide-workspace`.

use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::BTreeMap;

pub use crate::editor_settings::*;
pub use crate::inspection_settings::*;
pub(crate) use crate::proxy_settings::ProxySettings;
pub use crate::workflow_settings::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub editor: EditorSettings,
    pub keymap: String,
    pub files: FileSettings,
    /// Per-action keybinding overrides on top of the `keymap` preset: action id →
    /// bindings (`Meta+Shift+O`, chords space-separated). An empty list unbinds.
    pub keymap_overrides: BTreeMap<String, Vec<String>>,
    /// User keymaps (Keymap › Duplicate…): id → name, parent preset and the
    /// keymap's own overrides. `keymap` may name one of these ids.
    pub custom_keymaps: BTreeMap<String, CustomKeymap>,
    pub notifications: NotificationSettings,
    /// System Settings › HTTP Proxy (global only).
    pub proxy: ProxySettings,
    /// Project Structure: source / test / resource / excluded folders (project-relative).
    pub project_structure: ProjectStructureSettings,
    /// Version Control (Git, Commit, Confirmation, Issue Navigation).
    pub vcs: VcsSettings,
    /// Tools › Diff & Merge › External Diff Tools.
    pub external_diff: ExternalDiffSettings,
    /// Per language server, by name (`rust-analyzer`): launch and protocol
    /// options on top of the language definition, or a server defined here.
    pub language_servers: BTreeMap<String, LanguageServerSettings>,
    /// Editor › Inspections profiles.
    pub inspections: InspectionSettings,
    /// Appearance & Behavior › Scopes: named file sets other settings refer to.
    pub scopes: Vec<NamedScope>,
    /// Appearance & Behavior › File Colors.
    pub file_colors: FileColorSettings,
}

/// Transport of an MCP server configured in Settings › Agents › MCP Servers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
    Sse,
}

/// An MCP server passed to coding agents in `session/new`, `session/load` and `session/fork`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentMcpServer {
    #[serde(deserialize_with = "or_default")]
    #[specta(type = McpTransport)]
    pub transport: McpTransport,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Agent provider ids this server is enabled for (e.g. `["claude", "codex"]`);
    /// empty means enabled for all agents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// Canonical MCP registry server identifier (e.g. `microsoft/playwright-mcp`) when installed from a registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub registry_name: Option<String>,
    /// Normalized MCP registry base URL (e.g. `https://api.mcp.github.com`) when installed from a registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub registry_url: Option<String>,
}

impl Default for AgentMcpServer {
    fn default() -> Self {
        Self {
            transport: McpTransport::Stdio,
            enabled: true,
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            agents: Vec::new(),
            registry_name: None,
            registry_url: None,
        }
    }
}

/// A hand-edited value these settings don't know reads as the default, rather than
/// failing the whole settings file.
pub(crate) fn or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

/// The built-in themes that were removed (#2981; the One Dark Pro plugin
/// maintains their look) and the built-in that stands in for each: read by
/// [`theme_id`], and the removal notice looks for them in settings files.
pub(crate) const REMOVED_THEMES: [(&str, &str); 2] = [("one-light", "light"), ("one-dark", "dark")];

/// A theme id, with the built-in themes that were removed read as the Islands theme of their kind.
fn theme_id<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let id = String::deserialize(d)?;
    Ok(match REMOVED_THEMES.iter().find(|(removed, _)| *removed == id.as_str()) {
        Some((_, stand_in)) => (*stand_in).to_owned(),
        None => id,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct LanguageServerSettings {
    /// `false` keeps the server from starting for any language.
    pub enabled: bool,
    /// Executable to launch instead of the definition's; required for a server
    /// defined here (one with `languages`).
    pub command: String,
    /// Replaces the definition's arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub args: Option<Vec<String>>,
    /// Added to the server's environment.
    pub env: BTreeMap<String, String>,
    /// Merged over the definition's `initializationOptions` (sent once at startup).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional, type = Option<specta_typescript::Unknown>)]
    pub initialization_options: Option<serde_json::Value>,
    /// Answers the server's `workspace/configuration` requests; changes are pushed
    /// with `workspace/didChangeConfiguration` without a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional, type = Option<specta_typescript::Unknown>)]
    pub settings: Option<serde_json::Value>,
}

impl Default for LanguageServerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            command: String::new(),
            args: None,
            env: BTreeMap::new(),
            initialization_options: None,
            settings: None,
        }
    }
}

impl Settings {
    /// `files.exclude`, the ignored names and the Project Structure excluded folders as globs.
    pub fn exclude_globs(&self) -> Vec<String> {
        let mut out = self.file_excludes();
        for dir in &self.project_structure.excluded {
            let dir = dir.trim().trim_matches('/');
            if !dir.is_empty() {
                out.push(format!("/{dir}"));
            }
        }
        out
    }

    /// `files.exclude`, `files.ignoredNames` and the Project Structure "Exclude files"
    /// patterns (a bare name matches at any depth).
    pub fn file_excludes(&self) -> Vec<String> {
        let mut out = self.files.exclude.clone();
        out.extend(self.files.ignored_names.iter().filter(|n| !n.trim().is_empty()).cloned());
        out.extend(self.project_structure.exclude_file_patterns().into_iter().filter(|p| !p.contains('/')));
        out
    }

    pub fn ignored_names(&self) -> crate::ignored::IgnoredNames {
        crate::ignored::IgnoredNames::new(&self.files.ignored_names)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            general: GeneralSettings::default(),
            appearance: AppearanceSettings::default(),
            editor: EditorSettings::default(),
            keymap: default_keymap().into(),
            files: FileSettings::default(),
            keymap_overrides: BTreeMap::new(),
            custom_keymaps: BTreeMap::new(),
            notifications: NotificationSettings::default(),
            proxy: ProxySettings::default(),
            project_structure: ProjectStructureSettings::default(),
            vcs: VcsSettings::default(),
            external_diff: ExternalDiffSettings::default(),
            language_servers: BTreeMap::new(),
            inspections: InspectionSettings::default(),
            scopes: Vec::new(),
            file_colors: FileColorSettings::default(),
        }
    }
}

/// IDEA's keymap for the OS (`src/platform/keymaps/`).
fn default_keymap() -> &'static str {
    if cfg!(target_os = "macos") { "intellij-macos" } else { "intellij-windows" }
}

/// A named set of files: `file:src//*.ts && !file:*.test.ts` (project-relative path patterns
/// joined with `||`, `&&`, `!` and parentheses).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct NamedScope {
    pub name: String,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct FileColorSettings {
    pub enabled: bool,
    pub editor_tabs: bool,
    pub project_view: bool,
    /// Scope → colour; the first scope that holds a file gives its colour.
    pub colors: Vec<FileColor>,
}

impl Default for FileColorSettings {
    fn default() -> Self {
        let color = |scope: &str, color: &str| FileColor { scope: scope.into(), color: color.into() };
        Self {
            enabled: true,
            editor_tabs: true,
            project_view: true,
            colors: vec![color("Non-Project Files", "yellow"), color("Tests", "green")],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct FileColor {
    /// A built-in scope (`Tests`, `Production`, `Project Files`, `Non-Project Files`) or a
    /// `scopes` entry, by name.
    pub scope: String,
    /// A palette name (`blue`, `green`, `orange`, `rose`, `violet`, `yellow`, `gray`) or `#rrggbb`.
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomKeymap {
    pub name: String,
    /// Bundled preset the keymap derives from, e.g. `intellij-macos`.
    pub parent: String,
    /// Action id → bindings on top of `parent`; an empty list unbinds.
    pub overrides: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct GeneralSettings {
    pub reopen_last_project: bool,
    pub confirm_exit: bool,
    /// When on, the last window closes instead of showing the Welcome screen.
    pub close_without_welcome: bool,
    /// When on, closing a window drops its saved editor tabs, so they are not restored next time.
    pub close_tabs_with_window: bool,
    /// Where Open… puts a project while one is open: `ask` | `new` | `same` | `attach`.
    pub open_project_in: String,
    /// macOS: Next / Previous Window skip windows on other desktops (Spaces).
    pub cycle_windows_on_current_desktop: bool,
    /// Initial folder of the Open / Clone dialogs; empty = the OS default.
    pub default_project_directory: String,
    /// Save all files after `idle_seconds` without input.
    pub save_on_idle: bool,
    pub idle_seconds: u32,
    /// Hibernate background project tabs that have not been focused for `hibernate_inactive_tabs_minutes`.
    pub hibernate_inactive_tabs: bool,
    pub hibernate_inactive_tabs_minutes: u32,
    pub date_format: DateFormatSettings,
    /// File › Power Save Mode: no automatic popups (completion, parameter info,
    /// quick documentation) or background highlighting (usages, code vision).
    pub power_save_mode: bool,
    /// File › Rename Project… (project layer): the name shown for the project; empty = its folder name.
    pub project_name: String,
    /// Keep at most this many recent projects (grouped ones stay); 0 uses the default of 30.
    pub recent_projects_limit: u32,
    /// The version the app last started with, so the first start after an update is recognisable.
    pub last_run_version: String,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            reopen_last_project: true,
            confirm_exit: true,
            close_without_welcome: false,
            close_tabs_with_window: false,
            open_project_in: "ask".into(),
            cycle_windows_on_current_desktop: false,
            default_project_directory: String::new(),
            save_on_idle: false,
            idle_seconds: 15,
            hibernate_inactive_tabs: false,
            hibernate_inactive_tabs_minutes: 30,
            date_format: DateFormatSettings::default(),
            power_save_mode: false,
            project_name: String::new(),
            recent_projects_limit: 0,
            last_run_version: String::new(),
        }
    }
}

/// System Settings › Date Formats (Git log, Local History, blame).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct DateFormatSettings {
    /// Use `pattern` / `use24_hour` instead of the system locale's format.
    pub override_system: bool,
    /// `dd`, `MM`, `MMM`, `yy`, `yyyy` placeholders.
    pub pattern: String,
    pub use24_hour: bool,
    /// "Today", "Yesterday", "5 min ago".
    pub pretty: bool,
}

impl Default for DateFormatSettings {
    fn default() -> Self {
        Self { override_system: false, pattern: "dd.MM.yyyy".into(), use24_hour: true, pretty: true }
    }
}

/// Notifications page: global switches and the per-group display type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationSettings {
    pub balloons: bool,
    pub sound: bool,
    /// Mirror balloon notifications to the OS when no OpenIDEA window is focused.
    #[serde(default = "default_true")]
    pub system_notifications: bool,
    /// Group id → display; groups not listed use their default.
    pub groups: BTreeMap<String, NotificationGroupSettings>,
    /// Notifications muted via "Don't Show Again" (Settings › Notifications).
    #[serde(default)]
    pub muted: Vec<MutedNotification>,
}

fn default_true() -> bool {
    true
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self { balloons: true, sound: false, system_notifications: true, groups: BTreeMap::new(), muted: Vec::new() }
    }
}

/// A notification muted with "Don't Show Again": matched by `id` (its key, else its title), listed
/// by `title` (a catalog key unless `verbatim`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct MutedNotification {
    pub id: String,
    pub title: String,
    pub verbatim: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationGroupSettings {
    /// `balloon` | `sticky` | `none`
    pub display: String,
    /// Also list it in the Notifications tool window.
    pub log: bool,
}

impl Default for NotificationGroupSettings {
    fn default() -> Self {
        Self { display: "balloon".into(), log: true }
    }
}

/// Where the Navigation Bar (the file path breadcrumbs) is shown. Mirrors
/// IDEA's `View | Appearance | Navigation Bar` (Top / Status Bar / Don't show).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum NavigationBarPosition {
    /// Above the editor, below the main menu / toolbar.
    Top,
    /// In the footer, next to the status bar widgets — the default, matching
    /// where the bar lived before the three-state choice existed.
    #[default]
    StatusBar,
    /// Not shown at all.
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct AppearanceSettings {
    /// A built-in theme id (`light`, `dark`, `dark-hc`, …), `system` (legacy
    /// "Sync with OS"), or a plugin's theme: `plugin:<plugin-id>/<theme-id>`.
    #[serde(deserialize_with = "theme_id")]
    #[specta(type = String)]
    pub theme: String,
    pub accent: String,
    pub ui_font_size: f32,
    pub locale: String,
    /// Follow the OS light/dark mode with the preferred themes below.
    pub sync_with_os: bool,
    #[serde(deserialize_with = "theme_id")]
    #[specta(type = String)]
    pub preferred_light_theme: String,
    #[serde(deserialize_with = "theme_id")]
    #[specta(type = String)]
    pub preferred_dark_theme: String,
    /// A plugin's file icon theme (`<plugin-id>/<theme-id>`); empty = the built-in icons.
    pub file_icon_theme: String,
    pub file_icon_theme_options: BTreeMap<String, FileIconThemeOptions>,
    /// IDE zoom in percent (50–300).
    pub zoom: u32,
    /// Apply `ui_font_family` / `ui_font_size` (otherwise the theme's).
    pub use_custom_font: bool,
    pub ui_font_family: String,
    /// Font tried when `ui_font_family` lacks a glyph; empty = none.
    pub ui_font_fallback: String,
    pub contrast_scrollbars: bool,
    /// Adjust colours for red-green vision deficiency.
    pub red_green_vision: bool,
    /// Turn off animations and transitions (also on when the OS asks for reduced motion).
    pub reduce_motion: bool,
    pub different_tool_window_background: bool,
    pub compact_mode: bool,
    /// IDEA "Use smaller indents in trees": tool window trees indent less per level.
    pub small_tree_indents: bool,
    /// Trees that opt in (the Project view) keep the folders containing the top row pinned while scrolling.
    pub tree_sticky_scroll: bool,
    /// Most folders the sticky stack holds (1-20).
    pub tree_sticky_scroll_max_rows: u8,
    /// Linux: WebKit animates each mouse wheel step
    pub smooth_scrolling: bool,
    pub full_path_in_title: bool,
    /// Project tabs of a window group take the width of their names instead of sharing the row.
    pub project_tabs_fit_names: bool,
    pub project_colors_in_toolbar: bool,
    /// Spread the project colour across the toolbar instead of centring it on the project icon.
    pub project_color_full_width: bool,
    /// Strength of the project colour tint in the window header, in percent (10–70).
    pub project_color_strength: u8,
    pub dnd_with_alt_only: bool,
    pub menu_icons: bool,
    /// `hamburger` | `merged` | `toolbar` (a separate row): main menu presentation in the frameless title bar.
    pub main_menu_style: String,
    /// A lone Alt press focuses or opens the main menu (IDEA `ide.windows.main.menu.focus.on.alt`).
    pub main_menu_alt: bool,
    pub menu_mnemonics: bool,
    /// Settings open in a native window of their own (IDEA parity); off opens them
    /// as a dialog inside the project window, which needs no new webview.
    pub settings_in_separate_window: bool,
    /// `subpixel` | `greyscale` | `none`
    pub ide_antialiasing: String,
    pub editor_antialiasing: String,
    pub show_tool_window_bars: bool,
    pub show_tool_window_names: bool,
    pub show_tool_window_badges: bool,
    pub widescreen_tool_windows: bool,
    /// Each tool window keeps its own size; off, the windows of a side share one.
    pub remember_tool_window_sizes: bool,
    /// Tool window shortcuts hide an open unfocused window right away instead of focusing it first.
    pub toggle_tool_windows_on_shortcut: bool,
    /// Stripe buttons offer "Open In": a tool window's panel can open in another area than its button's.
    pub tool_window_open_in: bool,
    /// View › Appearance › Toolbar; hidden leaves IDEA's compact window header.
    pub show_main_toolbar: bool,
    pub show_status_bar: bool,
    /// The tab bar switching between open project windows; off hides it in every window.
    pub show_project_tabs: bool,
    /// The project window switcher in the left sidebar; opt-in, so it starts off.
    pub show_project_window_rail: bool,
    /// View › Appearance › Navigation Bar: the file path breadcrumbs, shown in
    /// the status bar by default, above the editor, or not at all.
    pub navigation_bar: NavigationBarPosition,
    /// Status bar widgets shown (`true`) or hidden (`false`) by the user
    /// (status bar context menu); widgets not listed use their default.
    pub status_bar_widgets: BTreeMap<String, bool>,
    /// Customize Main Toolbar; `None` = the default toolbar.
    pub main_toolbar: Option<MainToolbarSettings>,
    /// Appearance › Background Image: an image shown through the IDE window.
    pub background_image: BackgroundImageSettings,
    /// Translucent, blurred surfaces over the background image. `None` follows the
    /// selected theme: its `glass` defaults, or off.
    pub glass: Option<GlassSettings>,
    /// Appearance › Presentation Assistant: the name and shortcut of each action run.
    pub presentation_assistant: PresentationAssistantSettings,
}

/// Appearance › Glass: translucent, blurred surfaces that let the background image show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct GlassSettings {
    pub enabled: bool,
    /// Percent, 0–100: how opaque the workbench surfaces stay (100 is opaque).
    pub ui_solidity: u8,
    /// Percent, 0–100: how opaque menus, popups and dialogs stay.
    pub popup_solidity: u8,
    /// Blur radius in pixels, 0–40.
    pub blur: u8,
    /// Percent, 100–300.
    pub saturation: u16,
}

impl Default for GlassSettings {
    fn default() -> Self {
        Self { enabled: false, ui_solidity: 30, popup_solidity: 50, blur: 24, saturation: 180 }
    }
}

/// Appearance › Presentation Assistant: shows the name and shortcut of each action the user runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct PresentationAssistantSettings {
    pub enabled: bool,
    /// `small` | `medium` | `large`.
    pub size: String,
    /// How long each popup stays, in seconds.
    pub duration_seconds: u32,
    /// `top-left`, `top`, `top-right`, `bottom-left`, `bottom` or `bottom-right` of the window.
    pub position: String,
    /// Also show the shortcut of the other platform's keymap (macOS ⇄ Windows/Linux).
    pub alternate_keymap: bool,
}

impl Default for PresentationAssistantSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            size: "medium".into(),
            duration_seconds: 4,
            position: "bottom".into(),
            alternate_keymap: false,
        }
    }
}

/// Appearance › Background Image. An empty `path` shows no image.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct BackgroundImageSettings {
    pub path: String,
    /// Percent, 0–100.
    pub opacity: u8,
    /// `scale` (cover the window) | `plain` (original size) | `tile`.
    pub fill: String,
    /// Where the image is anchored: `center`, `top-left`, `top`, `top-right`, `left`, `right`,
    /// `bottom-left`, `bottom`, `bottom-right`.
    pub anchor: String,
}

impl Default for BackgroundImageSettings {
    fn default() -> Self {
        Self { path: String::new(), opacity: 15, fill: "scale".into(), anchor: "center".into() }
    }
}

/// Main toolbar entries per side, in order: title widget ids (`project`,
/// `vcs.branch`…) or `action:<id>`. Widgets in neither list nor `hidden`
/// (registered later) keep their default place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct FileIconThemeOptions {
    pub groups: BTreeMap<String, bool>,
    pub choices: BTreeMap<String, String>,
    pub hide_files: bool,
    pub hide_folders: bool,
    pub hollow_folders: bool,
    pub hide_ui_icons: bool,
    pub hide_psi_icons: bool,
    pub file_icons_for_code: bool,
    pub monochrome: Option<String>,
    pub saturation: Option<u8>,
    pub opacity: Option<u8>,
    pub icon_size: Option<u8>,
    pub row_height: Option<u8>,
    pub accent: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct MainToolbarSettings {
    pub left: Vec<String>,
    /// Centred in the toolbar (between the other two groups when they leave too little room).
    pub center: Vec<String>,
    pub right: Vec<String>,
    /// Widgets the user removed.
    pub hidden: Vec<String>,
    /// Icons the user chose, by entry: a built-in icon name or the path of an SVG or PNG file.
    pub icons: BTreeMap<String, String>,
}

/// IDEA's antialiasing default: Subpixel (ClearType) on Windows, Greyscale elsewhere.
fn default_antialiasing() -> String {
    if cfg!(target_os = "windows") { "subpixel".into() } else { "greyscale".into() }
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "light".into(),
            accent: "#3871e1".into(),
            ui_font_size: 13.0,
            locale: "en".into(),
            sync_with_os: false,
            preferred_light_theme: "light".into(),
            preferred_dark_theme: "dark".into(),
            file_icon_theme: String::new(),
            file_icon_theme_options: BTreeMap::new(),
            zoom: 100,
            use_custom_font: false,
            ui_font_family: "Inter".into(),
            ui_font_fallback: String::new(),
            contrast_scrollbars: false,
            red_green_vision: false,
            reduce_motion: false,
            different_tool_window_background: false,
            compact_mode: false,
            small_tree_indents: false,
            tree_sticky_scroll: false,
            tree_sticky_scroll_max_rows: 5,
            smooth_scrolling: true,
            full_path_in_title: false,
            project_tabs_fit_names: false,
            project_colors_in_toolbar: true,
            project_color_full_width: false,
            project_color_strength: 22,
            dnd_with_alt_only: false,
            menu_icons: true,
            main_menu_style: "hamburger".into(),
            main_menu_alt: true,
            menu_mnemonics: true,
            settings_in_separate_window: true,
            ide_antialiasing: default_antialiasing(),
            editor_antialiasing: default_antialiasing(),
            show_tool_window_bars: true,
            show_tool_window_names: false,
            show_tool_window_badges: true,
            widescreen_tool_windows: false,
            remember_tool_window_sizes: false,
            toggle_tool_windows_on_shortcut: false,
            tool_window_open_in: false,
            show_main_toolbar: true,
            show_status_bar: true,
            show_project_tabs: true,
            show_project_window_rail: false,
            navigation_bar: NavigationBarPosition::StatusBar,
            status_bar_widgets: BTreeMap::new(),
            main_toolbar: None,
            background_image: BackgroundImageSettings::default(),
            glass: None,
            presentation_assistant: PresentationAssistantSettings::default(),
        }
    }
}

/// Imported editor colour scheme on top of a built-in base.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomColorScheme {
    pub name: String,
    pub parent: String,
    pub attributes: BTreeMap<String, TextAttributesOverride>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct EditorSettings {
    pub font_family: String,
    pub font_size: f32,
    /// Largest document (in MiB) eligible for syntax analysis and language-server features.
    #[serde(deserialize_with = "code_insight_limit_mb")]
    #[specta(type = u8)]
    pub max_code_insight_file_size_mb: u8,
    /// Language servers mark errors and colour names. Off, only the grammars colour the code.
    pub language_servers: bool,
    pub line_height: f32,
    pub tab_size: u32,
    pub insert_spaces: bool,
    pub soft_wrap: bool,
    pub show_whitespace: bool,
    pub inlay_hints: bool,
    pub sticky_scroll: bool,
    pub format_on_save: bool,
    /// Editor colour scheme id; `theme-default` follows the IDE theme.
    pub color_scheme: String,
    /// Imported editor schemes, stored in user settings.
    pub custom_schemes: BTreeMap<String, CustomColorScheme>,
    /// Color Scheme edits: scheme id → attribute id → override.
    pub color_overrides: BTreeMap<String, BTreeMap<String, TextAttributesOverride>>,
    /// Color Scheme › Language Defaults › Semantic highlighting: local variables and
    /// parameters get a colour derived from their name (IDEA's rainbow identifiers).
    pub semantic_highlighting: bool,
    /// Color Scheme › Language Defaults › Dim inactive preprocessor code: grey out the
    /// `#if`/`#ifdef` branches clangd reports as inactive (C and C++).
    pub dim_inactive_code: bool,
    /// Docstring markup format whose tags and keywords the Python editor highlights
    /// (`plain`, `rest`, `epytext`, `google`, `numpy`).
    pub docstring_format: String,
    /// Color Scheme › Language Defaults › Rainbow brackets: `()`, `[]`, `{}` coloured by depth.
    pub rainbow_brackets: bool,
    /// The bracket kinds rainbow brackets colour.
    pub rainbow_bracket_kinds: RainbowBracketKinds,
    /// Colours the rainbow bracket depth cycles through (2–5).
    pub rainbow_bracket_colors: u32,
    pub ligatures: bool,
    /// Editor › Font and Tools › Terminal › Font: the font pickers list only monospaced fonts.
    pub only_monospaced_fonts: bool,
    /// Fallback font for glyphs the main font lacks; empty = none.
    pub fallback_font: String,
    /// Typography Settings › Main font weight (CSS 100–900), as IDEA.
    pub font_weight: u16,
    /// Typography Settings › Bold font weight: wherever the editor renders bold.
    pub bold_font_weight: u16,
    pub general: EditorGeneralSettings,
    pub appearance: EditorAppearanceSettings,
    pub breadcrumbs: BreadcrumbsSettings,
    pub completion: CompletionSettings,
    pub auto_import: AutoImportSettings,
    pub folding: FoldingSettings,
    pub tabs: EditorTabsSettings,
    pub smart_keys: SmartKeysSettings,
    pub code_editing: CodeEditingSettings,
    pub inlay: InlayHintsSettings,
    pub inline_completion: InlineCompletionSettings,
    /// Gutter icon groups turned off (`run`, `breakpoints`, `bookmarks`, `vcs`, `blame`).
    pub gutter_icons_disabled: Vec<String>,
    /// Opt-in gutter icon groups (off by default, `lambda`) turned on.
    pub gutter_icons_enabled: Vec<String>,
    pub show_gutter_icons: bool,
    pub code_style: CodeStyleSettings,
    pub encodings: EncodingSettings,
}

pub(crate) const DEFAULT_CODE_INSIGHT_LIMIT_MB: u8 = 5;
pub(crate) const MAX_CODE_INSIGHT_LIMIT_MB: u8 = 50;

fn code_insight_limit_mb<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    Ok(serde_json::Value::deserialize(d)?
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| (1..=MAX_CODE_INSIGHT_LIMIT_MB).contains(n))
        .unwrap_or(DEFAULT_CODE_INSIGHT_LIMIT_MB))
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            font_family: "JetBrains Mono".into(),
            font_size: 13.0,
            max_code_insight_file_size_mb: DEFAULT_CODE_INSIGHT_LIMIT_MB,
            language_servers: true,
            line_height: 22.0,
            tab_size: 4,
            insert_spaces: true,
            soft_wrap: true,
            show_whitespace: false,
            inlay_hints: true,
            sticky_scroll: true,
            format_on_save: false,
            color_scheme: "theme-default".into(),
            color_overrides: BTreeMap::new(),
            custom_schemes: BTreeMap::new(),
            semantic_highlighting: false,
            dim_inactive_code: true,
            docstring_format: "rest".into(),
            rainbow_brackets: false,
            rainbow_bracket_kinds: RainbowBracketKinds::default(),
            rainbow_bracket_colors: 3,
            ligatures: false,
            only_monospaced_fonts: true,
            fallback_font: String::new(),
            font_weight: 400,
            bold_font_weight: 700,
            general: EditorGeneralSettings::default(),
            appearance: EditorAppearanceSettings::default(),
            breadcrumbs: BreadcrumbsSettings::default(),
            completion: CompletionSettings::default(),
            auto_import: AutoImportSettings::default(),
            folding: FoldingSettings::default(),
            tabs: EditorTabsSettings::default(),
            smart_keys: SmartKeysSettings::default(),
            code_editing: CodeEditingSettings::default(),
            inlay: InlayHintsSettings::default(),
            inline_completion: InlineCompletionSettings::default(),
            gutter_icons_disabled: Vec::new(),
            gutter_icons_enabled: Vec::new(),
            show_gutter_icons: true,
            code_style: CodeStyleSettings::default(),
            encodings: EncodingSettings::default(),
        }
    }
}

/// Color Scheme › Language Defaults › Rainbow brackets: which delimiters are coloured.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct RainbowBracketKinds {
    pub round: bool,
    pub square: bool,
    pub curly: bool,
    /// Type argument / parameter delimiters and markup tags, where the syntax tree marks them.
    pub angle: bool,
}

impl Default for RainbowBracketKinds {
    fn default() -> Self {
        Self { round: true, square: true, curly: true, angle: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct FileSettings {
    /// Save on focus loss / tab switch, like IDEA.
    pub auto_save: bool,
    /// Re-check open files against disk when the IDE window gains focus.
    pub sync_on_focus: bool,
    pub exclude: Vec<String>,
    /// Ignored Files and Folders: name patterns hidden everywhere; see [`crate::ignored`].
    pub ignored_names: Vec<String>,
    pub trim_trailing_whitespace: bool,
    pub ensure_final_newline: bool,
    /// Local History keeps changes from this many working days (days with changes), like IDEA.
    pub local_history_days: u32,
    /// Upper bound for a project's Local History in MB; the oldest revisions go first.
    pub local_history_max_mb: u32,
    /// File Types › Recognized File Types: the user's changes, by language id.
    pub file_types: BTreeMap<String, FileTypeAssociation>,
    /// Override File Type: file (project-relative and `/`-separated, or absolute) → language id.
    pub file_type_overrides: BTreeMap<String, String>,
    /// File Types › Files opened in associated applications: file-name patterns
    /// (`*.xlsx`) opened with the system application instead of an editor.
    pub associated_applications: Vec<String>,
    /// Compose detection choices, keyed by project-relative file path.
    pub compose_file_overrides: BTreeMap<String, ComposeFileOverride>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ComposeFileOverride {
    Kept,
    Excluded,
}

/// One language's file name and hashbang patterns on top of its definition.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct FileTypeAssociation {
    /// Added file name patterns: `*.foo`, `Jenkinsfile`, `Dockerfile.*` (`*` and `?` wildcards).
    pub patterns: Vec<String>,
    /// Patterns of the definition (`*.ext`, file names) the user removed.
    pub removed_patterns: Vec<String>,
    /// Interpreters run by a `#!` first line, e.g. `node` for `#!/usr/bin/env node`.
    pub hashbangs: Vec<String>,
}

impl Default for FileSettings {
    fn default() -> Self {
        Self {
            auto_save: true,
            sync_on_focus: true,
            exclude: vec!["**/.git".into(), "**/node_modules".into(), "**/target".into()],
            ignored_names: crate::ignored::DEFAULT_IGNORED_NAMES.iter().map(|s| (*s).into()).collect(),
            trim_trailing_whitespace: true,
            ensure_final_newline: true,
            local_history_days: 5,
            local_history_max_mb: 512,
            file_types: BTreeMap::new(),
            file_type_overrides: BTreeMap::new(),
            associated_applications: vec![
                "*.xlsx".into(),
                "*.xls".into(),
                "*.docx".into(),
                "*.doc".into(),
                "*.pptx".into(),
                "*.ppt".into(),
                "*.pdf".into(),
            ],
            compose_file_overrides: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectStructureSettings {
    /// Project-relative folders, `/`-separated.
    pub source_roots: Vec<String>,
    pub test_roots: Vec<String>,
    pub resource_roots: Vec<String>,
    pub test_resource_roots: Vec<String>,
    /// Excluded from the project tree, search and indexing.
    pub excluded: Vec<String>,
    /// Auto-detected roots (from `pom.xml`, `build.gradle`, `Cargo.toml`, …) the user unmarked.
    pub unmarked: Vec<String>,
    /// Content roots besides the project folder (absolute paths), shown and searched with it.
    pub content_roots: Vec<String>,
    /// Other projects (absolute paths) this project depends on; indexed and navigable like content roots.
    pub dependencies: Vec<String>,
    /// Per-workspace-member dependencies: member root (IPC path) → the roots it depends on.
    /// A member not listed here (or with an empty list) navigates only into itself.
    pub member_dependencies: BTreeMap<String, Vec<String>>,
    /// "Exclude files": `;`-separated name patterns (`*.log;tmp*`) excluded at any depth.
    pub exclude_files: String,
}

impl ProjectStructureSettings {
    /// The "Exclude files" name patterns.
    pub fn exclude_file_patterns(&self) -> Vec<String> {
        self.exclude_files.split(';').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_one_themes_read_as_islands_themes() {
        let settings: Settings = serde_json::from_str(
            r#"{"appearance":{"theme":"one-dark","preferredLightTheme":"one-light","preferredDarkTheme":"one-dark"}}"#,
        )
        .unwrap();
        let a = settings.appearance;
        assert_eq!((a.theme.as_str(), a.preferred_light_theme.as_str()), ("dark", "light"));
        assert_eq!(a.preferred_dark_theme, "dark");
        let kept: Settings = serde_json::from_str(r#"{"appearance":{"theme":"solarized-dark"}}"#).unwrap();
        assert_eq!(kept.appearance.theme, "solarized-dark");
    }

    #[test]
    fn smooth_scrolling_defaults_on_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"zoom":110}}"#).unwrap();
        assert!(old.appearance.smooth_scrolling);
        let off: Settings = serde_json::from_str(r#"{"appearance":{"smoothScrolling":false}}"#).unwrap();
        assert!(!off.appearance.smooth_scrolling);
        let json = serde_json::to_value(&off).unwrap();
        assert_eq!(json["appearance"]["smoothScrolling"], false);
    }

    #[test]
    fn window_close_settings_default_off_and_round_trip() {
        for old in [r#"{}"#, r#"{"general":{"confirmExit":false}}"#] {
            let settings: Settings = serde_json::from_str(old).unwrap();
            assert!(!settings.general.close_without_welcome);
            assert!(!settings.general.close_tabs_with_window);
        }
        for close_window in [false, true] {
            for close_tabs in [false, true] {
                let mut settings = Settings::default();
                settings.general.close_without_welcome = close_window;
                settings.general.close_tabs_with_window = close_tabs;
                let json = serde_json::to_value(&settings).unwrap();
                assert_eq!(json["general"]["closeWithoutWelcome"], close_window);
                assert_eq!(json["general"]["closeTabsWithWindow"], close_tabs);
                assert_eq!(serde_json::from_value::<Settings>(json).unwrap().general, settings.general);
            }
        }
    }

    #[test]
    fn file_icon_theme_options_default_empty_and_round_trip() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"fileIconTheme":"p/t"}}"#).unwrap();
        assert!(old.appearance.file_icon_theme_options.is_empty());
        let json = serde_json::json!({"appearance":{"fileIconThemeOptions":{"p/t":{
            "groups":{"tests":true},"choices":{"arrows":"plusminus"},"hideFiles":true,"hideFolders":false,"hollowFolders":true,"hideUiIcons":true,"hidePsiIcons":false,"fileIconsForCode":true,
            "monochrome":"#546e7a","saturation":5,"opacity":80,"iconSize":20,"rowHeight":30,"accent":"#009688"}}}});
        let settings: Settings = serde_json::from_value(json.clone()).unwrap();
        let options = &settings.appearance.file_icon_theme_options["p/t"];
        assert!(options.hide_files && options.hollow_folders && !options.hide_folders);
        assert!(options.hide_ui_icons && !options.hide_psi_icons && options.file_icons_for_code);
        assert!(options.groups["tests"]);
        assert_eq!(options.choices["arrows"], "plusminus");
        assert_eq!(
            (options.saturation, options.opacity, options.icon_size, options.row_height),
            (Some(5), Some(80), Some(20), Some(30))
        );
        assert_eq!(options.monochrome.as_deref(), Some("#546e7a"));
        assert_eq!(options.accent.as_deref(), Some("#009688"));
        let value = serde_json::to_value(&settings).unwrap();
        let restored: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(restored, settings);
        let plain = serde_json::to_value(FileIconThemeOptions::default()).unwrap();
        assert_eq!(plain["hideFiles"], false);
        assert_eq!(plain["hideUiIcons"], false);
        assert_eq!(plain["hidePsiIcons"], false);
        assert_eq!(plain["fileIconsForCode"], false);
        assert_eq!(plain["monochrome"], serde_json::Value::Null);
        assert_eq!(plain["groups"], serde_json::json!({}));
    }

    #[test]
    fn ui_font_fallback_defaults_empty_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"useCustomFont":true}}"#).unwrap();
        assert!(old.appearance.ui_font_fallback.is_empty());
        for family in ["", "Songti SC", "Maple Mono NF CN"] {
            let mut settings = Settings::default();
            settings.appearance.ui_font_fallback = family.into();
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["appearance"]["uiFontFallback"], family);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.appearance.ui_font_fallback, family);
        }
    }

    #[test]
    fn rainbow_bracket_options_default_and_round_trip() {
        let old: Settings = serde_json::from_str(r#"{"editor":{"rainbowBrackets":true}}"#).unwrap();
        assert!(old.editor.rainbow_brackets);
        assert_eq!(old.editor.rainbow_bracket_kinds, RainbowBracketKinds::default());
        assert_eq!(old.editor.rainbow_bracket_colors, 3);
        let defaults = Settings::default().editor;
        assert!(!defaults.rainbow_brackets);
        let kinds = defaults.rainbow_bracket_kinds;
        assert!(kinds.round && kinds.square && kinds.curly && !kinds.angle);

        let mut settings = Settings::default();
        settings.editor.rainbow_bracket_kinds =
            RainbowBracketKinds { round: false, square: true, curly: true, angle: true };
        settings.editor.rainbow_bracket_colors = 5;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["editor"]["rainbowBracketKinds"]["angle"], true);
        assert_eq!(json["editor"]["rainbowBracketColors"], 5);
        let restored: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(restored.editor.rainbow_bracket_kinds, settings.editor.rainbow_bracket_kinds);
        assert_eq!(restored.editor.rainbow_bracket_colors, 5);
    }

    #[test]
    fn only_monospaced_fonts_defaults_on_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"editor":{"ligatures":true}}"#).unwrap();
        assert!(old.editor.only_monospaced_fonts);
        let mut settings = Settings::default();
        settings.editor.only_monospaced_fonts = false;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["editor"]["onlyMonospacedFonts"], false);
        let restored: Settings = serde_json::from_value(json).unwrap();
        assert!(!restored.editor.only_monospaced_fonts);
    }

    #[test]
    fn docstring_format_defaults_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"editor":{"semanticHighlighting":true}}"#).unwrap();
        assert_eq!(old.editor.docstring_format, "rest");
        assert_eq!(Settings::default().editor.docstring_format, "rest");
        for format in ["plain", "rest", "epytext", "google", "numpy"] {
            let mut settings = Settings::default();
            settings.editor.docstring_format = format.into();
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["editor"]["docstringFormat"], format);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.editor.docstring_format, format);
        }
    }

    #[test]
    fn dim_inactive_code_defaults_on_and_round_trips() {
        let mut settings = Settings::default();
        assert!(settings.editor.dim_inactive_code);
        settings.editor.dim_inactive_code = false;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["editor"]["dimInactiveCode"], false);
        let restored: Settings = serde_json::from_value(json).unwrap();
        assert!(!restored.editor.dim_inactive_code);
        // Settings written before the option existed keep clangd's inactive-code grey.
        let old: Settings = serde_json::from_str(r#"{"editor":{"semanticHighlighting":true}}"#).unwrap();
        assert!(old.editor.dim_inactive_code);
    }

    #[test]
    fn tool_window_badges_default_on_and_round_trip() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"showToolWindowNames":true}}"#).unwrap();
        assert!(old.appearance.show_tool_window_badges);
        assert!(Settings::default().appearance.show_tool_window_badges);
        for enabled in [false, true] {
            let mut settings = Settings::default();
            settings.appearance.show_tool_window_badges = enabled;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["appearance"]["showToolWindowBadges"], enabled);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.appearance.show_tool_window_badges, enabled);
        }
    }

    #[test]
    fn project_window_switchers_round_trip_with_expected_defaults() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{}}"#).unwrap();
        assert!(old.appearance.show_project_tabs);
        assert!(!old.appearance.show_project_window_rail);
        let defaults = Settings::default().appearance;
        assert!(defaults.show_project_tabs);
        assert!(!defaults.show_project_window_rail);
        for enabled in [false, true] {
            let mut settings = Settings::default();
            settings.appearance.show_project_tabs = enabled;
            settings.appearance.show_project_window_rail = enabled;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["appearance"]["showProjectTabs"], enabled);
            assert_eq!(json["appearance"]["showProjectWindowRail"], enabled);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.appearance.show_project_tabs, enabled);
            assert_eq!(restored.appearance.show_project_window_rail, enabled);
        }
    }

    #[test]
    fn toggle_tool_windows_on_shortcut_defaults_off_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"showToolWindowNames":true}}"#).unwrap();
        assert!(!old.appearance.toggle_tool_windows_on_shortcut);
        assert!(!Settings::default().appearance.toggle_tool_windows_on_shortcut);
        for enabled in [true, false] {
            let mut settings = Settings::default();
            settings.appearance.toggle_tool_windows_on_shortcut = enabled;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["appearance"]["toggleToolWindowsOnShortcut"], enabled);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.appearance.toggle_tool_windows_on_shortcut, enabled);
        }
    }

    #[test]
    fn tool_window_open_in_defaults_off_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"showToolWindowNames":true}}"#).unwrap();
        assert!(!old.appearance.tool_window_open_in);
        assert!(!Settings::default().appearance.tool_window_open_in);
        for enabled in [true, false] {
            let mut settings = Settings::default();
            settings.appearance.tool_window_open_in = enabled;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["appearance"]["toolWindowOpenIn"], enabled);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.appearance.tool_window_open_in, enabled);
        }
    }

    #[test]
    fn antialiasing_defaults_match_os_and_round_trip() {
        let expected = if cfg!(target_os = "windows") { "subpixel" } else { "greyscale" };
        let defaults = AppearanceSettings::default();
        assert_eq!(defaults.ide_antialiasing, expected);
        assert_eq!(defaults.editor_antialiasing, expected);
        let old: Settings = serde_json::from_str(r#"{"appearance":{}}"#).unwrap();
        assert_eq!(old.appearance.ide_antialiasing, expected);
        assert_eq!(old.appearance.editor_antialiasing, expected);
    }

    #[test]
    fn tree_sticky_scroll_defaults_off_and_loads_from_old_settings() {
        let defaults = AppearanceSettings::default();
        assert!(!defaults.tree_sticky_scroll);
        assert_eq!(defaults.tree_sticky_scroll_max_rows, 5);
        let old: Settings = serde_json::from_str(r#"{"appearance":{"smallTreeIndents":true}}"#).unwrap();
        assert!(!old.appearance.tree_sticky_scroll);
        assert_eq!(old.appearance.tree_sticky_scroll_max_rows, 5);
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["appearance"]["treeStickyScroll"], false);
        assert_eq!(json["appearance"]["treeStickyScrollMaxRows"], 5);
    }

    #[test]
    fn double_click_opens_diff_is_unset_by_default_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"vcs":{"commit":{"nonModal":true}}}"#).unwrap();
        assert_eq!(old.vcs.commit.double_click_opens_diff, None);
        // The unset value shows up as `null` in the defaults: `SettingsStore::set` only
        // accepts a key path it finds there.
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["vcs"]["commit"]["doubleClickOpensDiff"], serde_json::Value::Null);
        for on in [true, false] {
            let mut settings = Settings::default();
            settings.vcs.commit.double_click_opens_diff = Some(on);
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["vcs"]["commit"]["doubleClickOpensDiff"], on);
            let restored: Settings = serde_json::from_value(json).unwrap();
            assert_eq!(restored.vcs.commit.double_click_opens_diff, Some(on));
        }
        // Explicit `null` reads back as unset.
        let cleared: Settings = serde_json::from_str(r#"{"vcs":{"commit":{"doubleClickOpensDiff":null}}}"#).unwrap();
        assert_eq!(cleared.vcs.commit.double_click_opens_diff, None);
    }

    #[test]
    fn main_menu_style_defaults_and_round_trips() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"compactMode":true}}"#).unwrap();
        assert_eq!(old.appearance.main_menu_style, "hamburger");
        assert!(old.appearance.main_menu_alt);
        assert!(old.appearance.menu_mnemonics);
        let merged: Settings = serde_json::from_str(r#"{"appearance":{"mainMenuStyle":"merged"}}"#).unwrap();
        assert_eq!(merged.appearance.main_menu_style, "merged");
        assert_eq!(serde_json::to_value(merged).unwrap()["appearance"]["mainMenuStyle"], "merged");
        let off: Settings =
            serde_json::from_str(r#"{"appearance":{"mainMenuAlt":false,"menuMnemonics":false}}"#).unwrap();
        assert!(!off.appearance.main_menu_alt);
        assert!(!off.appearance.menu_mnemonics);
        let stored = serde_json::to_value(off).unwrap();
        assert_eq!(stored["appearance"]["mainMenuAlt"], false);
        assert_eq!(stored["appearance"]["menuMnemonics"], false);
    }

    #[test]
    fn settings_open_in_a_separate_window_unless_turned_off() {
        let old: Settings = serde_json::from_str(r#"{"appearance":{"compactMode":true}}"#).unwrap();
        assert!(old.appearance.settings_in_separate_window);
        let off: Settings = serde_json::from_str(r#"{"appearance":{"settingsInSeparateWindow":false}}"#).unwrap();
        assert!(!off.appearance.settings_in_separate_window);
        assert_eq!(serde_json::to_value(off).unwrap()["appearance"]["settingsInSeparateWindow"], false);
    }

    #[test]
    fn editor_font_weights_default_to_regular_and_bold() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["editor"]["fontWeight"], 400);
        assert_eq!(json["editor"]["boldFontWeight"], 700);
        let s: Settings = serde_json::from_str(r#"{"editor":{"fontWeight":300,"boldFontWeight":600}}"#).unwrap();
        assert_eq!((s.editor.font_weight, s.editor.bold_font_weight), (300, 600));
        assert_eq!(s.editor.font_size, 13.0);
    }

    #[test]
    fn keymap_overrides_are_camel_case_and_default_empty() {
        let s: Settings =
            serde_json::from_str(r#"{"keymapOverrides":{"file.save":["Meta+S","Ctrl+S"],"vcs.commit":[]}}"#).unwrap();
        assert_eq!(s.keymap_overrides["file.save"], vec!["Meta+S", "Ctrl+S"]);
        assert!(s.keymap_overrides["vcs.commit"].is_empty());
        assert_eq!(s.keymap, default_keymap());
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["keymapOverrides"], serde_json::json!({}));
    }

    #[test]
    fn custom_keymaps_round_trip() {
        let s: Settings = serde_json::from_str(
            r#"{"keymap":"custom.mine","customKeymaps":{"custom.mine":{"name":"Mine","parent":"vscode-macos","overrides":{"file.save":[]}}}}"#,
        )
        .unwrap();
        let k = &s.custom_keymaps["custom.mine"];
        assert_eq!((k.name.as_str(), k.parent.as_str()), ("Mine", "vscode-macos"));
        assert!(k.overrides["file.save"].is_empty());
        assert_eq!(serde_json::to_value(Settings::default()).unwrap()["customKeymaps"], serde_json::json!({}));
    }

    #[test]
    fn exclude_files_patterns_join_the_file_excludes() {
        let s: Settings = serde_json::from_str(
            r#"{"files":{"exclude":[],"ignoredNames":[]},"projectStructure":{"excludeFiles":" *.log ; tmp*;;"}}"#,
        )
        .unwrap();
        assert_eq!(s.project_structure.exclude_file_patterns(), vec!["*.log", "tmp*"]);
        assert_eq!(s.file_excludes(), vec!["*.log", "tmp*"]);
        assert!(Settings::default().files.file_types.is_empty());
    }
}
