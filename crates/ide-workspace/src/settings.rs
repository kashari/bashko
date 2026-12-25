use ide_core::settings::Settings;
use ide_core::{IdeError, IdeResult, project_dir};
use parking_lot::RwLock;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, TableLike};

/// Layered settings: defaults → `<app-config>/settings.toml` → `<project>/.openidea/settings.toml`.
/// Writes go through `toml_edit` so user comments survive.
///
/// TOML keys use the camelCase names of the serde [`Settings`] struct, e.g.
/// `[editor]` / `fontSize = 14`. A layer that fails to parse is logged and
/// ignored as a whole; a value of the wrong type only falls back that key to
/// the default, and is logged with its key path.
const PROJECT_FILE: &str = "settings.toml";

pub struct SettingsStore {
    global_file: PathBuf,
    project_file: Option<PathBuf>,
    effective: RwLock<Settings>,
    warnings: RwLock<Vec<SettingsWarning>>,
    /// The project file's text `effective` was computed from (`None`: no file).
    project_text: RwLock<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SettingsScope {
    Global,
    Project,
}

/// Settings a project's own file can't hold.
const USER_ONLY: &[&[&str]] = &[
    &["editor", "customSchemes"],
    // OS notification centre: machine-local; projects must not enable/disable.
    &["notifications", "systemNotifications"],
    // Icon files on this machine the user picked for the toolbar.
    &["appearance", "mainToolbar", "icons"],
    // Shortcuts are the user's: a project must not decide what a key press runs.
    &["keymap"],
    &["keymapOverrides"],
    &["customKeymaps"],
];

fn check_scope(scope: SettingsScope, key: &str, value: &Json) -> IdeResult<()> {
    if scope == SettingsScope::Global {
        return Ok(());
    }
    let segments: Vec<&str> = key.split('.').collect();
    if let Some(path) = USER_ONLY.iter().find(|path| match path.split_at_checked(segments.len()) {
        Some((head, rest)) => head == segments && rest.iter().try_fold(value, |v, seg| v.get(seg)).is_some(),
        None => segments.starts_with(path),
    }) {
        return Err(IdeError::invalid(format!("{} belongs to user settings", path.join("."))));
    }
    Ok(())
}

/// Drops the user's own settings from a project's layer.
fn restrict_layer(scope: SettingsScope, layer: &mut Json) {
    if scope == SettingsScope::Global {
        return;
    }
    for &path in USER_ONLY {
        let (last, parents) = path.split_last().expect("non-empty path");
        if let Some(table) = parents.iter().try_fold(&mut *layer, |v, seg| v.get_mut(seg)).and_then(Json::as_object_mut)
        {
            table.remove(*last);
        }
    }
}

fn defaults_json() -> Json {
    serde_json::to_value(Settings::default()).expect("settings serialize")
}

fn deep_merge(base: &mut Json, layer: &Json) {
    match (base, layer) {
        (Json::Object(base), Json::Object(layer)) => {
            for (k, v) in layer {
                match base.get_mut(k) {
                    Some(existing) => deep_merge(existing, v),
                    None => {
                        base.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (base, layer) => *base = layer.clone(),
    }
}

fn parse_layer(text: &str) -> Result<Json, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    serde_json::to_value(table).map_err(|e| e.to_string())
}

/// Older settings stored the navigation bar choice as a boolean (`showNavigationBar`,
/// `true` = enabled). Remap it into the three-state `navigationBar` before
/// deserialization, so a plain `navigationBar` field is all specta has to export.
fn normalize_navigation_bar(mut layer: Json) -> Json {
    let Some(appearance) = layer.get_mut("appearance").and_then(Json::as_object_mut) else {
        return layer;
    };
    if appearance.contains_key("navigationBar") {
        // Already migrated; leave invalid values for validation.
        return layer;
    }
    let Some(legacy) = appearance.remove("showNavigationBar") else {
        return layer;
    };
    if let Some(on) = legacy.as_bool() {
        appearance.insert("navigationBar".into(), Json::String(if on { "statusBar" } else { "hidden" }.into()));
    }
    // Not a boolean: leave it out and let the default apply, rather than silently
    // turning the navigation bar back on.
    layer
}

/// Reads one layer; `None` when missing or invalid (logged).
fn read_layer(file: &Path) -> Option<Json> {
    parse_layer_text(file, &read_layer_text(file)?)
}

/// The text of one layer; `None` when missing or unreadable (logged).
fn read_layer_text(file: &Path) -> Option<String> {
    match std::fs::read_to_string(file) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!("cannot read {}: {e}", file.display());
            None
        }
    }
}

/// Parses the `text` of the layer `file`; `None` when invalid (logged).
fn parse_layer_text(file: &Path, text: &str) -> Option<Json> {
    match parse_layer(text) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!("{} is not valid TOML, ignoring it: {e}", file.display());
            None
        }
    }
}

/// Merges `layer` onto `merged` if the result still deserializes, into the returned settings.
fn try_merge(merged: &mut Json, layer: Json) -> Result<Settings, String> {
    let (candidate, settings) = merged_onto(merged, &normalize_navigation_bar(layer))?;
    *merged = candidate;
    Ok(settings)
}

/// `layer` merged onto a copy of `below`, and its settings; an error when they don't deserialize.
fn merged_onto(below: &Json, layer: &Json) -> Result<(Json, Settings), String> {
    let mut candidate = below.clone();
    deep_merge(&mut candidate, layer);
    let settings = serde_json::from_value::<Settings>(candidate.clone()).map_err(|e| e.to_string())?;
    Ok((candidate, settings))
}

/// A value of a settings layer that doesn't deserialize: its key path and serde's message.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct InvalidSetting {
    /// Empty when the entire layer was ignored.
    pub path: Vec<String>,
    pub message: String,
}

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
pub struct SettingsWarning {
    pub file: ide_core::IpcPath,
    pub scope: SettingsScope,
    pub invalid: Vec<InvalidSetting>,
}

/// The layer at `path` holding `value`, so probing a nested value merges onto the defaults like
/// the whole layer would.
fn nested_layer(path: &[String], value: Json) -> Json {
    path.iter().rev().fold(value, |inner, key| {
        let mut map = serde_json::Map::new();
        map.insert(key.clone(), inner);
        Json::Object(map)
    })
}

/// Appends every value in `node` that on its own makes the layer merged onto `below` fail.
/// A subtree that deserializes is skipped; one that doesn't is split until the offending keys.
fn find_invalid_values(below: &Json, node: &Json, path: &mut Vec<String>, out: &mut Vec<InvalidSetting>) {
    let Some(map) = node.as_object() else { return };
    for (key, value) in map {
        path.push(key.clone());
        if let Err(message) = merged_onto(below, &nested_layer(path, value.clone())) {
            // A table supplied for a scalar or array is itself wrong, regardless of its children.
            if value.is_object() && merged_onto(below, &nested_layer(path, Json::Object(Default::default()))).is_ok() {
                find_invalid_values(below, value, path, out);
            } else {
                out.push(InvalidSetting { path: path.clone(), message });
            }
        }
        path.pop();
    }
}

fn remove_nested(node: &mut Json, path: &[String]) {
    let Some((key, rest)) = path.split_first() else { return };
    let Some(map) = node.as_object_mut() else { return };
    if rest.is_empty() {
        map.remove(key);
        return;
    }
    let empty = match map.get_mut(key) {
        Some(child) => {
            remove_nested(child, rest);
            child.as_object().is_some_and(|m| m.is_empty())
        }
        None => false,
    };
    if empty {
        map.remove(key);
    }
}

/// Reuse the successful merge on the normal path. Only probe individual settings on failure.
/// If removing the identifiable bad values isn't sufficient, ignore the entire layer.
fn sanitize_layer(below: &Json, layer: Json) -> (Option<(Json, Settings)>, Vec<InvalidSetting>) {
    let mut layer = normalize_navigation_bar(layer);
    let mut invalid = Vec::new();
    let mut result = merged_onto(below, &layer);
    if result.is_err() {
        find_invalid_values(below, &layer, &mut Vec::new(), &mut invalid);
        if !invalid.is_empty() {
            for setting in &invalid {
                remove_nested(&mut layer, &setting.path);
            }
            result = merged_onto(below, &layer);
        }
    }
    match result {
        Ok(merged) => (Some(merged), invalid),
        Err(message) => {
            invalid.push(InvalidSetting { path: Vec::new(), message });
            (None, invalid)
        }
    }
}

fn warn_invalid(file: &Path, invalid: &[InvalidSetting]) {
    for setting in invalid {
        if setting.path.is_empty() {
            tracing::warn!("{} has invalid settings, ignoring it: {}", file.display(), setting.message);
        } else {
            tracing::warn!("{}: ignoring {}: {}", file.display(), setting.path.join("."), setting.message);
        }
    }
}

fn load_layer(
    file: &Path,
    scope: SettingsScope,
    below: &Json,
    mut layer: Json,
    warnings: &mut Vec<SettingsWarning>,
) -> Option<(Json, Settings)> {
    restrict_layer(scope, &mut layer);
    let (result, invalid) = sanitize_layer(below, layer);
    if !invalid.is_empty() {
        warn_invalid(file, &invalid);
        warnings.push(SettingsWarning { file: file.to_path_buf().into(), scope, invalid });
    }
    result
}

/// The defaults with the user settings file merged: the JSON the project layer merges onto, and
/// its settings when the merge happened (none for defaults alone).
type UserLayer = (Json, Option<Settings>);

fn user_layer(file: &Path, text: Option<&str>, warnings: &mut Vec<SettingsWarning>) -> UserLayer {
    let mut merged = defaults_json();
    let mut settings = None;
    if let Some(layer) = text.and_then(|text| parse_layer_text(file, text)) {
        let result = load_layer(file, SettingsScope::Global, &merged, layer, warnings);
        if let Some((candidate, s)) = result {
            merged = candidate;
            settings = Some(s);
        }
    }
    (merged, settings)
}

/// The effective settings of the project whose settings file is `project_file` (none: the user's
/// alone), merged onto `user`.
fn project_settings(
    user: std::borrow::Cow<'_, UserLayer>,
    project_file: Option<&Path>,
    text: Option<&str>,
    warnings: &mut Vec<SettingsWarning>,
) -> Settings {
    let below = &user.0;
    let layer = project_file.zip(text).and_then(|(file, text)| Some((file, parse_layer_text(file, text)?)));
    let merged = layer.and_then(|(file, layer)| load_layer(file, SettingsScope::Project, below, layer, warnings));
    let mut settings = match (merged, user) {
        (Some((_, settings)), _) => settings,
        (None, std::borrow::Cow::Owned((_, Some(settings)))) => settings,
        (None, std::borrow::Cow::Borrowed((_, Some(settings)))) => settings.clone(),
        (None, std::borrow::Cow::Owned((below, None))) => serde_json::from_value(below).unwrap_or_default(),
        (None, std::borrow::Cow::Borrowed((below, None))) => serde::Deserialize::deserialize(below).unwrap_or_default(),
    };
    if let Some(root) = project_file.and_then(Path::parent).and_then(Path::parent)
        && let Ok(Some(workspace)) = crate::workspace::Workspace::load(root)
        && workspace.is_container(root)
    {
        settings.general.project_name = workspace.name.clone();
        settings.project_structure.content_roots =
            workspace.projects.iter().map(|p| ide_core::ipc_path::to_ipc(p)).collect();
    }
    settings
}

/// Reads the effective settings of several projects under the same user settings, as
/// [`SettingsStore::load`] each would: every read still reads the user file, but merges and
/// validates it again only when its text changed since the previous read.
pub struct ProjectSettingsReader {
    global_file: PathBuf,
    user: Option<(Option<String>, UserLayer)>,
    #[cfg(test)]
    user_merges: usize,
}

impl ProjectSettingsReader {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            global_file: config_dir.join(PROJECT_FILE),
            user: None,
            #[cfg(test)]
            user_merges: 0,
        }
    }

    /// The effective settings of the project at `root`.
    pub fn effective(&mut self, root: &Path) -> Settings {
        let text = read_layer_text(&self.global_file);
        let user = match self.user.take() {
            Some((previous, user)) if previous == text => user,
            _ => {
                #[cfg(test)]
                {
                    self.user_merges += 1;
                }
                user_layer(&self.global_file, text.as_deref(), &mut Vec::new())
            }
        };
        let project_file = project_dir::path(root, PROJECT_FILE);
        let project_text = read_layer_text(&project_file);
        let settings = project_settings(
            std::borrow::Cow::Borrowed(&user),
            Some(&project_file),
            project_text.as_deref(),
            &mut Vec::new(),
        );
        self.user = Some((text, user));
        settings
    }
}

fn json_to_toml(value: &Json) -> IdeResult<toml_edit::Value> {
    Ok(match value {
        Json::Null => return Err(IdeError::invalid("null is not allowed inside a settings value")),
        Json::Bool(b) => (*b).into(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().ok_or_else(|| IdeError::invalid(format!("unsupported number {n}")))?.into(),
        },
        Json::String(s) => s.as_str().into(),
        Json::Array(items) => {
            let mut arr = toml_edit::Array::new();
            for item in items {
                arr.push(json_to_toml(item)?);
            }
            arr.into()
        }
        Json::Object(map) => {
            let mut t = toml_edit::InlineTable::new();
            // TOML has no null: an unset optional field is left out.
            for (k, v) in map.iter().filter(|(_, v)| !v.is_null()) {
                t.insert(k, json_to_toml(v)?);
            }
            t.into()
        }
    })
}

/// Sets (or removes, for `None`) a dotted key in a TOML document. A new
/// `map_entry` object becomes a `[languageServers.ruff]` table rather than an
/// inline table under an explicit `[languageServers]` header.
fn set_in_document(doc: &mut DocumentMut, segments: &[&str], value: Option<toml_edit::Value>, map_entry: bool) {
    let (last, parents) = segments.split_last().expect("non-empty key");
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    let mut in_inline = false;
    for seg in parents {
        if !table.get(seg).is_some_and(Item::is_table_like) {
            if value.is_none() {
                return;
            }
            // Implicit: no `[languageServers]` header above `[languageServers.ruff]`.
            let mut new = Table::new();
            new.set_implicit(true);
            table.insert(seg, Item::Table(new));
        }
        let item = table.get_mut(seg).expect("table just ensured");
        in_inline |= item.is_inline_table();
        table = item.as_table_like_mut().expect("table just ensured");
    }
    match value {
        Some(toml_edit::Value::InlineTable(t))
            if map_entry && !in_inline && !matches!(table.get(last), Some(Item::Value(_))) =>
        {
            table.insert(last, Item::Table(t.into_table()));
        }
        Some(v) => match table.get_mut(last) {
            // Keep the key's decor (comments, spacing) when replacing a value.
            Some(Item::Value(existing)) => {
                let decor = existing.decor().clone();
                *existing = v;
                *existing.decor_mut() = decor;
            }
            _ => {
                table.insert(last, Item::Value(v));
            }
        },
        None => {
            table.remove(last);
        }
    }
}

impl SettingsStore {
    pub fn load(config_dir: &Path, project_root: Option<&Path>) -> Self {
        let store = Self {
            global_file: config_dir.join(PROJECT_FILE),
            project_file: project_root.map(|r| project_dir::path(r, PROJECT_FILE)),
            effective: RwLock::new(Settings::default()),
            warnings: RwLock::default(),
            project_text: RwLock::default(),
        };
        store.reload();
        store
    }

    /// The settings of the project at `root` under the same user settings.
    pub fn for_project(&self, root: &Path) -> Self {
        Self::load(self.global_file.parent().unwrap_or(Path::new("")), Some(root))
    }

    pub fn file(&self, scope: SettingsScope) -> Option<&Path> {
        match scope {
            SettingsScope::Global => Some(&self.global_file),
            SettingsScope::Project => self.project_file.as_deref(),
        }
    }

    fn layers(&self) -> Vec<(SettingsScope, PathBuf)> {
        [SettingsScope::Global, SettingsScope::Project]
            .into_iter()
            .filter_map(|scope| Some((scope, self.file(scope)?.to_path_buf())))
            .collect()
    }

    /// The settings of the user file and the project file's `text`, and the
    /// values they ignore.
    fn compute(&self, text: Option<&str>) -> (Settings, Vec<SettingsWarning>) {
        let mut warnings = Vec::new();
        let user = user_layer(&self.global_file, read_layer_text(&self.global_file).as_deref(), &mut warnings);
        let settings =
            project_settings(std::borrow::Cow::Owned(user), self.project_file.as_deref(), text, &mut warnings);
        (settings, warnings)
    }

    /// Makes `settings`, computed from the project file's `text`, the ones in effect.
    fn install(&self, text: Option<String>, settings: Settings, warnings: Vec<SettingsWarning>) -> Settings {
        *self.warnings.write() = warnings;
        *self.effective.write() = settings.clone();
        *self.project_text.write() = text;
        settings
    }

    /// Values ignored in the most recent load, grouped by the file they came from.
    pub fn warnings(&self) -> Vec<SettingsWarning> {
        self.warnings.read().clone()
    }

    /// Reads the settings of other projects under the same user settings ([`Self::for_project`]).
    pub fn reader(&self) -> ProjectSettingsReader {
        ProjectSettingsReader::new(self.global_file.parent().unwrap_or(Path::new("")))
    }

    /// Effective (merged) settings.
    pub fn effective(&self) -> Settings {
        self.effective.read().clone()
    }

    /// Reads part of the effective settings without copying all of them.
    pub fn read_effective<T>(&self, read: impl FnOnce(&Settings) -> T) -> T {
        read(&self.effective.read())
    }

    /// Settings defined in `scope`'s file alone (without merging the other layer).
    pub fn layer(&self, scope: SettingsScope) -> Settings {
        if let Some(file) = self.file(scope)
            && let Some(mut layer) = read_layer(file)
        {
            let below = defaults_json();
            restrict_layer(scope, &mut layer);
            let (result, invalid) = sanitize_layer(&below, layer);
            warn_invalid(file, &invalid);
            if let Some((_, settings)) = result {
                return settings;
            }
        }
        Settings::default()
    }

    /// Sets one dotted key, e.g. `editor.fontSize`, to a JSON value in `scope`.
    /// `null` removes the key from that layer. Unknown keys and values of the
    /// wrong type are rejected with `InvalidInput`; the file is left untouched.
    pub fn set(&self, scope: SettingsScope, key: &str, value: serde_json::Value) -> IdeResult<Settings> {
        check_scope(scope, key, &value)?;
        self.set_segments(scope, key, &key.split('.').collect::<Vec<_>>(), value)
    }

    /// Sets (`null`: removes) the `entry` of the map setting `map`, e.g. `editor.encodings.mappings`.
    /// Unlike a dotted key of [`set`](Self::set), `entry` may hold dots: a file path.
    pub fn set_map_entry(
        &self,
        scope: SettingsScope,
        map: &str,
        entry: &str,
        value: serde_json::Value,
    ) -> IdeResult<Settings> {
        check_scope(scope, map, &serde_json::json!({ entry: value }))?;
        let segments: Vec<&str> = map.split('.').chain([entry]).collect();
        self.set_segments(scope, &format!("{map}.{entry}"), &segments, value)
    }

    fn set_segments(
        &self,
        scope: SettingsScope,
        key: &str,
        segments: &[&str],
        value: serde_json::Value,
    ) -> IdeResult<Settings> {
        let file = self.file(scope).ok_or_else(|| IdeError::invalid("no project is open"))?.to_path_buf();
        if segments.iter().any(|s| s.is_empty()) {
            return Err(IdeError::invalid(format!("invalid settings key {key:?}")));
        }
        // Each write reads the file, changes one key and writes it back: two at once would drop
        // one of them. Every store of the process shares the global file, so the lock is global.
        static WRITES: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
        let _writing = WRITES.lock();
        let defaults = defaults_json();
        let mut cursor = &defaults;
        let mut map_entry = false;
        for (i, seg) in segments.iter().enumerate() {
            match cursor.get(seg) {
                Some(next) => cursor = next,
                // An entry of a map setting (`languageServers.rust-analyzer`): the merge below validates it.
                None if cursor.as_object().is_some_and(|m| m.is_empty()) => {
                    map_entry = i + 1 == segments.len();
                    break;
                }
                None => return Err(IdeError::invalid(format!("unknown setting {key:?}"))),
            }
        }

        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let mut doc: DocumentMut = text
            .parse()
            .map_err(|e| IdeError::invalid(format!("{} is not valid TOML; fix it first: {e}", file.display())))?;
        let new_value = if value.is_null() { None } else { Some(json_to_toml(&value)?) };
        set_in_document(&mut doc, segments, new_value, map_entry);
        let new_text = doc.to_string();

        // Validate the resulting stack before touching the disk. Values already invalid in a
        // layer are dropped as reads drop them; the key being written must hold.
        let mut merged = defaults;
        for (layer_scope, layer_file) in self.layers() {
            let is_target = layer_scope == scope;
            let mut layer = if is_target {
                parse_layer(&new_text).map_err(|e| IdeError::invalid(format!("invalid value for {key}: {e}")))?
            } else if let Some(layer) = read_layer(&layer_file) {
                layer
            } else {
                continue;
            };
            restrict_layer(layer_scope, &mut layer);
            let (result, invalid) = sanitize_layer(&merged, layer);
            if is_target {
                // Match by segment (map entries may contain dots), including a rejected parent
                // or child of the written value. An empty path means the whole layer failed.
                if let Some(setting) = invalid.iter().find(|s| s.path.iter().zip(segments).all(|(a, b)| a == b)) {
                    return Err(IdeError::invalid(format!("invalid value for {key}: {}", setting.message)));
                }
                break;
            }
            if let Some((candidate, _)) = result {
                merged = candidate;
            }
        }

        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        ide_vfs::write_atomic(&file, new_text.as_bytes())?;
        Ok(self.reload())
    }

    /// Re-reads all layers from disk.
    pub fn reload(&self) -> Settings {
        let text = self.project_file.as_deref().and_then(read_layer_text);
        let (settings, warnings) = self.compute(text.as_deref());
        self.install(text, settings, warnings)
    }

    /// Re-reads the project file after it changed on disk, outside [`set`](Self::set): the
    /// effective settings before and after. `None` when its text is the one they already hold (this store's own write, or
    /// a touch). A value of the wrong type is ignored as on [`load`](Self::load); a file that isn't
    /// valid TOML, or is ignored as a whole, keeps the previous settings in effect and is the error.
    pub fn reload_project_file(&self) -> Result<Option<(Settings, Settings)>, String> {
        let Some(file) = self.project_file.as_deref() else { return Ok(None) };
        let text = read_layer_text(file);
        if *self.project_text.read() == text {
            return Ok(None);
        }
        if let Some(text) = &text {
            parse_layer(text).map_err(|e| format!("{} is not valid TOML, ignoring it: {e}", file.display()))?;
        }
        let (settings, warnings) = self.compute(text.as_deref());
        let ignored = warnings.iter().filter(|w| w.scope == SettingsScope::Project).flat_map(|w| &w.invalid);
        if let Some(whole) = ignored.into_iter().find(|i| i.path.is_empty()) {
            return Err(format!("{} has invalid settings, ignoring it: {}", file.display(), whole.message));
        }
        let before = self.effective();
        Ok(Some((before, self.install(text, settings, warnings))))
    }

    /// File › Manage IDE Settings › Export Settings…: the global layer plus
    /// frontend-held IDE state (`storage`: keymaps' companions such as live
    /// templates, macros) as one JSON file.
    pub fn export_bundle(&self, path: &Path, storage: BTreeMap<String, String>) -> IdeResult<()> {
        let settings = match std::fs::read_to_string(&self.global_file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let bundle = SettingsBundle { format: BUNDLE_FORMAT.into(), version: BUNDLE_VERSION, settings, storage };
        let json = serde_json::to_vec_pretty(&bundle).map_err(|e| IdeError::internal(e.to_string()))?;
        ide_vfs::write_atomic(path, &json)?;
        Ok(())
    }

    /// Import Settings…: replaces the global layer with the bundle's (validated
    /// first) and returns the new effective settings and the bundle's `storage`.
    pub fn import_bundle(&self, path: &Path) -> IdeResult<(Settings, BTreeMap<String, String>)> {
        let bytes = std::fs::read(path)?;
        let bundle: SettingsBundle = serde_json::from_slice(&bytes)
            .map_err(|e| IdeError::invalid(format!("not a Bashko settings file: {e}")))?;
        if bundle.format != BUNDLE_FORMAT || bundle.version > BUNDLE_VERSION {
            return Err(IdeError::invalid("not a Bashko settings file, or one from a newer version"));
        }
        let layer = parse_layer(&bundle.settings).map_err(|e| IdeError::invalid(format!("invalid settings: {e}")))?;
        try_merge(&mut defaults_json(), layer).map_err(|e| IdeError::invalid(format!("invalid settings: {e}")))?;
        if let Some(dir) = self.global_file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        ide_vfs::write_atomic(&self.global_file, bundle.settings.as_bytes())?;
        Ok((self.reload(), bundle.storage))
    }
}

const BUNDLE_FORMAT: &str = "openidea-settings";
const BUNDLE_VERSION: u32 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
struct SettingsBundle {
    format: String,
    version: u32,
    /// The global `settings.toml`, verbatim (comments included).
    settings: String,
    #[serde(default)]
    storage: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compose_file_choices_are_project_settings_and_survive_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(proj.join(".openidea")).unwrap();
        let store = SettingsStore::load(&cfg, Some(&proj));
        let choices = json!({"docker/stack.yml": "kept", "manifest.yml": "excluded"});
        store.set(SettingsScope::Project, "files.composeFileOverrides", choices.clone()).unwrap();
        let loaded = SettingsStore::load(&cfg, Some(&proj)).effective();
        assert_eq!(serde_json::to_value(&loaded.files.compose_file_overrides).unwrap(), choices);
        assert!(SettingsStore::load(&cfg, None).effective().files.compose_file_overrides.is_empty());
        assert!(store.set(SettingsScope::Project, "files.composeFileOverrides", json!({"bad.yml": "yes"})).is_err());
        assert_eq!(serde_json::to_value(&store.effective().files.compose_file_overrides).unwrap(), choices);
    }

    #[test]
    fn custom_color_schemes_are_user_settings_and_survive_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(proj.join(".openidea")).unwrap();
        let store = SettingsStore::load(&cfg, Some(&proj));
        let schemes = json!({"custom-forest": {"name": "Forest", "parent": "dark", "attributes": {
            "keyword": {"foreground": "#99dd77", "bold": true}
        }}});
        store.set(SettingsScope::Global, "editor.customSchemes", schemes.clone()).unwrap();
        store.set(SettingsScope::Global, "editor.colorScheme", json!("custom-forest")).unwrap();
        let loaded = SettingsStore::load(&cfg, Some(&proj)).effective();
        assert_eq!(loaded.editor.color_scheme, "custom-forest");
        assert_eq!(serde_json::to_value(&loaded.editor.custom_schemes).unwrap(), schemes);
        assert!(store.set(SettingsScope::Project, "editor.customSchemes", schemes.clone()).is_err());
        assert!(
            store
                .set(SettingsScope::Project, "editor.customSchemes.custom-other", schemes["custom-forest"].clone())
                .is_err()
        );
        assert!(store.set(SettingsScope::Project, "editor", json!({"customSchemes": schemes})).is_err());
        std::fs::write(
            proj.join(".openidea/settings.toml"),
            "[editor.customSchemes.custom-forest]\nname = \"Project\"\nparent = \"light\"\nattributes = {}\n",
        )
        .unwrap();
        assert_eq!(store.reload().editor.custom_schemes["custom-forest"].name, "Forest");
        store.set(SettingsScope::Global, "editor.customSchemes", json!({})).unwrap();
        assert!(SettingsStore::load(&cfg, Some(&proj)).effective().editor.custom_schemes.is_empty());
    }

    #[test]
    fn an_external_edit_of_the_project_file_applies_unless_unparseable_or_already_in_effect() {
        let tmp = tempfile::tempdir().unwrap();
        let (config, root) = (tmp.path().join("config"), tmp.path().join("project"));
        std::fs::create_dir_all(&root).unwrap();
        let store = SettingsStore::load(&config, Some(&root));
        // The store's own write is already in effect: nothing to apply again.
        store.set(SettingsScope::Project, "editor.tabSize", json!(8)).unwrap();
        assert!(store.reload_project_file().unwrap().is_none());
        let file = project_dir::path(&root, PROJECT_FILE);
        std::fs::write(&file, "[editor]\ntabSize = 2\n").unwrap();
        let (before, after) = store.reload_project_file().unwrap().unwrap();
        assert_eq!((before.editor.tab_size, after.editor.tab_size), (8, 2));
        assert_eq!(store.effective().editor.tab_size, 2);
        assert!(store.reload_project_file().unwrap().is_none());
        // Not TOML: the last good settings stay in effect.
        std::fs::write(&file, "[editor\ntabSize = 3\n").unwrap();
        assert!(store.reload_project_file().unwrap_err().contains("not valid TOML"));
        assert_eq!(store.effective().editor.tab_size, 2);
        // A value of the wrong type is ignored as on load, and warned about.
        std::fs::write(&file, "[editor]\ntabSize = \"wide\"\nfontSize = 15\n").unwrap();
        let after = store.reload_project_file().unwrap().unwrap().1;
        assert_eq!((after.editor.tab_size, after.editor.font_size), (Settings::default().editor.tab_size, 15.0));
        assert!(store.warnings().iter().any(|w| w.invalid.iter().any(|i| i.path == ["editor", "tabSize"])));
        std::fs::write(&file, "[editor]\ntabSize = 3\n").unwrap();
        assert_eq!(store.reload_project_file().unwrap().unwrap().1.editor.tab_size, 3);
        assert!(store.warnings().is_empty());
        std::fs::remove_file(&file).unwrap();
        let removed = store.reload_project_file().unwrap().unwrap().1;
        assert_eq!(removed.editor.tab_size, Settings::default().editor.tab_size);
    }

    #[test]
    fn layering_and_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(proj.join(".openidea")).unwrap();
        std::fs::write(cfg.join("settings.toml"), "keymap = \"vscode\"\n[editor]\nfontSize = 15\ntabSize = 2\n")
            .unwrap();
        std::fs::write(proj.join(".openidea/settings.toml"), "[editor]\ntabSize = 8\n").unwrap();

        let s = SettingsStore::load(&cfg, Some(&proj)).effective();
        assert_eq!(s.keymap, "vscode");
        assert_eq!(s.editor.font_size, 15.0);
        assert_eq!(s.editor.tab_size, 8);
        assert_eq!(s.editor.font_family, "JetBrains Mono");

        // Invalid project layer: ignored, global still applies.
        std::fs::write(proj.join(".openidea/settings.toml"), "[editor]\ntabSize = \"wide\"\n").unwrap();
        let store = SettingsStore::load(&cfg, Some(&proj));
        assert_eq!(store.effective().editor.tab_size, 2);
        // Broken TOML in the global layer: defaults.
        std::fs::write(cfg.join("settings.toml"), "[editor\n").unwrap();
        assert_eq!(store.reload().editor.font_size, 13.0);

        let global_only = SettingsStore::load(&cfg, None);
        assert_eq!(
            global_only.set(SettingsScope::Project, "editor.fontSize", json!(1)).unwrap_err().kind,
            ide_core::error::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn map_entry_named_by_a_path_is_written_under_its_table() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let proj = tmp.path().join("proj");
        let file = proj.join(".openidea/settings.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[editor]\ntabSize = 8 # wide\n").unwrap();
        let store = SettingsStore::load(&cfg, Some(&proj));

        let key = "editor.encodings.mappings";
        let s = store.set_map_entry(SettingsScope::Project, key, "src/a.b/A.java", json!("iso-8859-15")).unwrap();
        assert_eq!(s.editor.encodings.mappings.get("src/a.b/A.java").map(String::as_str), Some("iso-8859-15"));
        assert_eq!(s.editor.tab_size, 8);
        let written =
            "[editor]\ntabSize = 8 # wide\n\n[editor.encodings.mappings]\n\"src/a.b/A.java\" = \"iso-8859-15\"\n";
        assert_eq!(std::fs::read_to_string(&file).unwrap(), written);

        // Setting it again changes nothing; another entry joins the table; `null` removes one.
        store.set_map_entry(SettingsScope::Project, key, "src/a.b/A.java", json!("iso-8859-15")).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
        store.set_map_entry(SettingsScope::Project, key, "web", json!("gbk")).unwrap();
        let s = store.set_map_entry(SettingsScope::Project, key, "src/a.b/A.java", Json::Null).unwrap();
        assert_eq!(s.editor.encodings.mappings.into_iter().collect::<Vec<_>>(), [("web".into(), "gbk".into())]);

        for (map, entry) in [("editor.encodings.nope", "a"), (key, "")] {
            let err = store.set_map_entry(SettingsScope::Project, map, entry, json!("gbk")).unwrap_err();
            assert_eq!(err.kind, ide_core::error::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn an_encoding_mapping_that_is_not_a_label_does_not_drop_the_project_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(proj.join(".openidea")).unwrap();
        std::fs::write(
            proj.join(".openidea/settings.toml"),
            "[editor]\ntabSize = 8\n[editor.encodings.mappings]\nsrc = \"gbk\"\ncount = 5\n",
        )
        .unwrap();
        let s = SettingsStore::load(&tmp.path().join("cfg"), Some(&proj)).effective();
        assert_eq!(s.editor.tab_size, 8);
        assert_eq!(s.editor.encodings.mappings.into_iter().collect::<Vec<_>>(), [("src".into(), "gbk".into())]);
    }

    #[test]
    fn code_insight_limit_validates_both_layers_and_survives_reload() {
        let cfg = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(cfg.path(), Some(project.path()));
        let key = "editor.maxCodeInsightFileSizeMb";
        let limit = |s: Settings| serde_json::to_value(s).unwrap()["editor"]["maxCodeInsightFileSizeMb"].clone();
        assert_eq!(limit(store.effective()), json!(5));
        assert_eq!(limit(store.set(SettingsScope::Global, key, json!(1)).unwrap()), json!(1));
        assert_eq!(limit(store.set(SettingsScope::Project, key, json!(50)).unwrap()), json!(50));
        store.set(SettingsScope::Project, "editor.tabSize", json!(8)).unwrap();
        for bad in [json!(0), json!(51), json!(1.5), json!("10")] {
            let settings = store.set(SettingsScope::Project, key, bad).unwrap();
            assert_eq!(settings.editor.tab_size, 8);
            assert_eq!(limit(settings), json!(5));
        }
        assert_eq!(limit(SettingsStore::load(cfg.path(), Some(project.path())).effective()), json!(5));
    }

    #[test]
    fn unset_settings_keep_their_defaults_json_shape() {
        // `SettingsStore::set` validates a key path against this JSON: a new field that
        // serializes away when unset (`skip_serializing_if`) cannot be written.
        let commit = defaults_json()["vcs"]["commit"].clone();
        assert_eq!(
            commit,
            json!({
                "nonModal": true,
                "clearInitialMessage": false,
                "analyzeCode": false,
                "postponeSlowChecks": true,
                "checkTodo": true,
                "blankLineAfterSubject": true,
                "limitSubject": true,
                "subjectLimit": 72,
                "limitBody": false,
                "bodyLimit": 72,
                "showRightMargin": true,
                "wrapAtMargin": false,
                "disabledPluginChecks": [],
                "doubleClickOpensDiff": null,
                "includeChangesByDefault": true,
                "commitAllWhenNothingStaged": true,
                "agentInstructions": "",
                "agent": "",
                "agentModel": "",
                "agentEffort": "",
                "agentButton": true,
            })
        );
    }

    #[test]
    fn tri_state_commit_setting_writes_and_clears() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let store = SettingsStore::load(&cfg, None);
        assert_eq!(store.effective().vcs.commit.double_click_opens_diff, None);
        // A layer without the key: the unset state.
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("settings.toml"), "[vcs.commit]\nnonModal = false\n").unwrap();
        assert_eq!(store.reload().vcs.commit.double_click_opens_diff, None);

        for on in [true, false] {
            let s = store.set(SettingsScope::Global, "vcs.commit.doubleClickOpensDiff", json!(on)).unwrap();
            assert_eq!(s.vcs.commit.double_click_opens_diff, Some(on));
            assert!(!store.effective().vcs.commit.non_modal);
            assert_eq!(
                std::fs::read_to_string(cfg.join("settings.toml")).unwrap(),
                format!("[vcs.commit]\nnonModal = false\ndoubleClickOpensDiff = {on}\n")
            );
            assert_eq!(SettingsStore::load(&cfg, None).effective().vcs.commit.double_click_opens_diff, Some(on));
        }

        // `null` removes the key from the layer: back to following the interface.
        let s = store.set(SettingsScope::Global, "vcs.commit.doubleClickOpensDiff", json!(null)).unwrap();
        assert_eq!(s.vcs.commit.double_click_opens_diff, None);
        assert_eq!(std::fs::read_to_string(cfg.join("settings.toml")).unwrap(), "[vcs.commit]\nnonModal = false\n");
        // A layer already lacking the table keeps its other keys when the key is set.
        let fresh = tmp.path().join("fresh");
        let store = SettingsStore::load(&fresh, None);
        let s = store.set(SettingsScope::Global, "vcs.commit.doubleClickOpensDiff", json!(true)).unwrap();
        assert_eq!(s.vcs.commit.double_click_opens_diff, Some(true));
        assert!(s.vcs.commit.non_modal);
        assert_eq!(
            std::fs::read_to_string(fresh.join("settings.toml")).unwrap(),
            "[vcs.commit]\ndoubleClickOpensDiff = true\n"
        );
        // Wrong types are still rejected.
        assert_eq!(
            store.set(SettingsScope::Global, "vcs.commit.doubleClickOpensDiff", json!("yes")).unwrap_err().kind,
            ide_core::error::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn commit_inclusion_options_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(tmp.path(), None);
        assert!(store.effective().vcs.commit.include_changes_by_default);
        let settings = store.set(SettingsScope::Global, "vcs.commit.includeChangesByDefault", json!(false)).unwrap();
        assert!(!settings.vcs.commit.include_changes_by_default);
        assert!(settings.vcs.commit.commit_all_when_nothing_staged);
        store.set(SettingsScope::Global, "vcs.commit.commitAllWhenNothingStaged", json!(false)).unwrap();
        let reloaded = SettingsStore::load(tmp.path(), None).effective();
        assert!(!reloaded.vcs.commit.include_changes_by_default);
        assert!(!reloaded.vcs.commit.commit_all_when_nothing_staged);
    }

    #[test]
    fn inspection_profiles_live_in_their_layers() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(&cfg).unwrap();
        let store = SettingsStore::load(&cfg, Some(&proj));
        store.set(SettingsScope::Global, "inspections.default", json!({"lsp:ruff:F401": {"enabled": false}})).unwrap();
        store.set(SettingsScope::Project, "inspections.project", json!({"lsp:ruff": {"severity": "typo"}})).unwrap();
        let s = store.set(SettingsScope::Project, "inspections.profile", json!("project")).unwrap();
        assert_eq!(s.inspections.profile, "project");
        assert_eq!(s.inspections.default["lsp:ruff:F401"].enabled, Some(false));
        assert_eq!(s.inspections.project["lsp:ruff"].severity, Some(ide_core::settings::InspectionLevel::Typo));
        assert!(store.set(SettingsScope::Project, "inspections.project", json!({"x": {"severity": "loud"}})).is_err());
        let global = std::fs::read_to_string(cfg.join("settings.toml")).unwrap();
        assert!(!global.contains("profile"), "{global}");
    }

    #[test]
    fn settings_bundle_round_trips_and_rejects_invalid_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        let source = SettingsStore::load(&a, None);
        source.set(SettingsScope::Global, "editor.fontSize", json!(17)).unwrap();
        source.set(SettingsScope::Global, "general.powerSaveMode", json!(true)).unwrap();
        let file = tmp.path().join("settings.json");
        let storage = BTreeMap::from([("openidea.macros.v1".to_owned(), "[]".to_owned())]);
        source.export_bundle(&file, storage.clone()).unwrap();

        let target = SettingsStore::load(&b, None);
        let (settings, imported) = target.import_bundle(&file).unwrap();
        assert_eq!(settings.editor.font_size, 17.0);
        assert!(settings.general.power_save_mode);
        assert_eq!(imported, storage);
        assert_eq!(target.effective(), source.effective());

        let bad = tmp.path().join("bad.json");
        std::fs::write(&bad, r#"{"format":"openidea-settings","version":1,"settings":"[editor]\nfontSize = \"x\"\n"}"#)
            .unwrap();
        assert!(target.import_bundle(&bad).is_err());
        std::fs::write(&bad, r#"{"format":"other","version":1,"settings":""}"#).unwrap();
        assert!(target.import_bundle(&bad).is_err());
        assert_eq!(target.effective().editor.font_size, 17.0);
    }

    #[test]
    fn main_toolbar_can_be_set_and_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(tmp.path(), None);
        let s = store
            .set(
                SettingsScope::Global,
                "appearance.mainToolbar",
                json!({"left": ["project"], "right": [], "hidden": ["vcs.branch"]}),
            )
            .unwrap();
        let toolbar = s.appearance.main_toolbar.unwrap();
        assert_eq!(toolbar.left, ["project"]);
        assert_eq!(toolbar.hidden, ["vcs.branch"]);
        assert!(toolbar.icons.is_empty());
        let s = store
            .set(
                SettingsScope::Global,
                "appearance.mainToolbar",
                json!({"right": ["action:terminal.newInEditor"], "icons": {"action:terminal.newInEditor": "debug"}}),
            )
            .unwrap();
        assert_eq!(s.appearance.main_toolbar.unwrap().icons["action:terminal.newInEditor"], "debug");
        assert_eq!(store.reload().appearance.main_toolbar.unwrap().icons["action:terminal.newInEditor"], "debug");
        let s = store.set(SettingsScope::Global, "appearance.mainToolbar", Json::Null).unwrap();
        assert_eq!(s.appearance.main_toolbar, None);
    }

    #[test]
    fn main_toolbar_icons_are_user_only() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        let project = tmp.path().join("project");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(project.join(".openidea")).unwrap();
        std::fs::write(
            project.join(".openidea/settings.toml"),
            "[appearance.mainToolbar]\nright = [\"action:x\"]\n[appearance.mainToolbar.icons]\n\"action:x\" = \"/tmp/x.svg\"\n",
        )
        .unwrap();
        let store = SettingsStore::load(&config, Some(&project));
        let toolbar = store.effective().appearance.main_toolbar.unwrap();
        assert_eq!(toolbar.right, ["action:x"]);
        assert!(toolbar.icons.is_empty());
        assert!(
            store.set(SettingsScope::Project, "appearance.mainToolbar.icons", json!({"action:x": "debug"})).is_err()
        );
    }

    #[test]
    fn toolbar_and_status_bar_are_shown_until_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("settings.toml"), "[appearance]\ncompactMode = true\n").unwrap();
        let store = SettingsStore::load(tmp.path(), None);
        let s = store.effective();
        assert!(s.appearance.show_main_toolbar);
        assert!(s.appearance.show_status_bar);
        let s = store.set(SettingsScope::Global, "appearance.showMainToolbar", json!(false)).unwrap();
        assert!(!s.appearance.show_main_toolbar);
        let s = store.set(SettingsScope::Global, "appearance.showStatusBar", json!(false)).unwrap();
        assert!(!s.appearance.show_status_bar);
        assert!(!store.reload().appearance.show_main_toolbar);
    }

    #[test]
    fn legacy_navigation_bar_boolean_migrates_to_the_three_state_key() {
        let tmp = tempfile::tempdir().unwrap();
        // `true` → `statusBar`, where the bar lived before the three-state choice.
        std::fs::write(tmp.path().join("settings.toml"), "[appearance]\nshowNavigationBar = true\n").unwrap();
        assert_eq!(
            SettingsStore::load(tmp.path(), None).effective().appearance.navigation_bar,
            ide_core::settings::NavigationBarPosition::StatusBar
        );
        // `false` → `hidden`.
        std::fs::write(tmp.path().join("settings.toml"), "[appearance]\nshowNavigationBar = false\n").unwrap();
        assert_eq!(
            SettingsStore::load(tmp.path(), None).effective().appearance.navigation_bar,
            ide_core::settings::NavigationBarPosition::Hidden
        );
        // An explicit three-state value wins over the migrated legacy key.
        std::fs::write(
            tmp.path().join("settings.toml"),
            "[appearance]\nshowNavigationBar = true\nnavigationBar = \"top\"\n",
        )
        .unwrap();
        assert_eq!(
            SettingsStore::load(tmp.path(), None).effective().appearance.navigation_bar,
            ide_core::settings::NavigationBarPosition::Top
        );
        // A non-boolean legacy value is dropped and the default (status bar) is used.
        std::fs::write(tmp.path().join("settings.toml"), "[appearance]\nshowNavigationBar = \"everywhere\"\n").unwrap();
        assert_eq!(
            SettingsStore::load(tmp.path(), None).effective().appearance.navigation_bar,
            ide_core::settings::NavigationBarPosition::StatusBar
        );
    }

    #[test]
    fn navigation_bar_layers_migrate_without_rewriting_other_settings() {
        use ide_core::settings::NavigationBarPosition::{Hidden, StatusBar, Top};

        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(project.join(".openidea")).unwrap();
        let global_file = tmp.path().join("settings.toml");
        let project_file = project.join(".openidea/settings.toml");
        let global =
            "# keep this comment\n[editor]\nfontSize = 17 # keep this too\n[appearance]\nnavigationBar = \"top\"\n";
        std::fs::write(&global_file, global).unwrap();
        let store = SettingsStore::load(tmp.path(), Some(&project));
        assert_eq!(store.effective().appearance.navigation_bar, Top);
        assert_eq!(std::fs::read_to_string(&global_file).unwrap(), global);

        for (layer, expected) in [
            ("[appearance]\nshowNavigationBar = false\n", Hidden),
            ("[appearance]\nshowNavigationBar = true\n", StatusBar),
            ("[appearance]\nnavigationBar = \"hidden\"\n", Hidden),
            ("[editor]\nfontSize = 19\n", Top),
        ] {
            std::fs::write(&project_file, layer).unwrap();
            assert_eq!(store.reload().appearance.navigation_bar, expected);
            assert_eq!(std::fs::read_to_string(&project_file).unwrap(), layer);
        }

        std::fs::remove_file(&project_file).unwrap();
        let legacy = global.replace("navigationBar = \"top\"", "showNavigationBar = false");
        std::fs::write(&global_file, &legacy).unwrap();
        assert_eq!(store.reload().appearance.navigation_bar, Hidden);
        let updated = store.set(SettingsScope::Global, "appearance.navigationBar", serde_json::json!("top")).unwrap();
        assert_eq!(updated.appearance.navigation_bar, Top);
        assert_eq!(updated.editor.font_size, 17.0);
        let written = std::fs::read_to_string(&global_file).unwrap();
        assert!(written.starts_with(&legacy));
        assert_eq!(
            store.set(SettingsScope::Global, "appearance.navigationBar", Json::Null).unwrap().appearance.navigation_bar,
            Hidden
        );
        assert_eq!(std::fs::read_to_string(&global_file).unwrap(), legacy);
    }

    #[test]
    fn system_notifications_are_a_user_setting() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        let project = tmp.path().join("project");
        std::fs::create_dir_all(project.join(".openidea")).unwrap();
        std::fs::write(project.join(".openidea/settings.toml"), "[notifications]\nsystemNotifications = false\n")
            .unwrap();
        let settings = SettingsStore::load(&config, Some(&project));
        assert!(settings.effective().notifications.system_notifications);
        assert!(settings.set(SettingsScope::Project, "notifications.systemNotifications", json!(false)).is_err());
        let s = settings.set(SettingsScope::Global, "notifications.systemNotifications", json!(false)).unwrap();
        assert!(!s.notifications.system_notifications);
        std::fs::write(project.join(".openidea/settings.toml"), "[notifications]\nsystemNotifications = true\n")
            .unwrap();
        assert!(!settings.reload().notifications.system_notifications);
    }

    #[test]
    fn concurrent_writes_to_the_same_file_keep_every_key() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = std::sync::Arc::new(SettingsStore::load(tmp.path(), None));
        let other = std::sync::Arc::new(SettingsStore::load(tmp.path(), None));
        let keys = ["editor.fontSize", "editor.tabSize", "editor.lineHeight", "appearance.zoom"];
        let values = [json!(15), json!(3), json!(1.5), json!(110)];
        std::thread::scope(|scope| {
            for round in 0..20 {
                for (i, (key, value)) in keys.iter().zip(&values).enumerate() {
                    let store = if (i + round) % 2 == 0 { settings.clone() } else { other.clone() };
                    let value = value.clone();
                    scope.spawn(move || store.set(SettingsScope::Global, key, value).unwrap());
                }
            }
        });
        let written = settings.reload();
        assert_eq!(
            (written.editor.font_size, written.editor.tab_size, written.appearance.zoom),
            (15.0, 3, 110),
            "{written:?}"
        );
    }

    #[test]
    fn a_bad_value_in_a_project_layer_only_falls_back_that_key() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(cfg.join(".openidea")).unwrap();
        std::fs::create_dir_all(proj.join(".openidea")).unwrap();
        std::fs::write(cfg.join("settings.toml"), "[editor]\ntabSize = 8\n").unwrap();
        std::fs::write(proj.join(".openidea/settings.toml"), "[editor]\ntabSize = \"wide\"\ninsertSpaces = false\n")
            .unwrap();
        let settings = SettingsStore::load(&cfg, Some(&proj)).effective();
        assert_eq!(settings.editor.tab_size, 8);
        assert!(!settings.editor.insert_spaces);
    }

    #[test]
    fn invalid_tables_arrays_and_dotted_map_entries_are_attributed_to_the_setting() {
        let layer = json!({
            "general": {"projectName": {"value": 30}},
            "languageServers": {"dev.local": {"args": ["ok", 1], "command": "test"}},
            "keymapOverrides": {"editor.action.x": [false], "editor.action.y": ["Meta+K"]},
        });
        let (merged, invalid) = sanitize_layer(&defaults_json(), layer);
        let (_, settings) = merged.unwrap();
        assert_eq!(settings.language_servers["dev.local"].command, "test");
        assert_eq!(settings.keymap_overrides["editor.action.y"], ["Meta+K"]);
        let mut paths: Vec<_> = invalid.iter().map(|s| s.path.iter().map(String::as_str).collect::<Vec<_>>()).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                vec!["general", "projectName"],
                vec!["keymapOverrides", "editor.action.x"],
                vec!["languageServers", "dev.local", "args"],
            ]
        );
    }

    #[test]
    fn unrelated_writes_preserve_invalid_lines_and_reject_invalid_replacements() {
        let cfg = tempfile::tempdir().unwrap();
        let file = cfg.path().join("settings.toml");
        let bad = "general.projectName = 30  # keep this\n";
        std::fs::write(&file, bad).unwrap();
        let store = SettingsStore::load(cfg.path(), None);
        store.set(SettingsScope::Global, "editor.fontSize", json!(16)).unwrap();
        let updated = std::fs::read_to_string(&file).unwrap();
        assert!(updated.contains(bad), "{updated}");
        assert!(store.set(SettingsScope::Global, "general.projectName", json!(42)).is_err());
        assert!(store.set_map_entry(SettingsScope::Global, "keymapOverrides", "a.b", json!([1])).is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), updated);
    }

    #[test]
    fn load_warnings_group_invalid_keys_by_file_and_clear_after_correction() {
        let tmp = tempfile::tempdir().unwrap();
        let global = tmp.path().join("settings.toml");
        let project = tmp.path().join(".openidea/settings.toml");
        std::fs::create_dir(project.parent().unwrap()).unwrap();
        std::fs::write(
            &global,
            r#"general.projectName = 30
keymapOverrides."action.id" = [42]
editor.tabSize = 8"#,
        )
        .unwrap();
        std::fs::write(&project, r#"editor.tabSize = "wide""#).unwrap();
        let store = SettingsStore::load(tmp.path(), Some(tmp.path()));
        let warnings = store.warnings();
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0].file.as_ref(), global);
        assert_eq!(warnings[0].scope, SettingsScope::Global);
        assert_eq!(warnings[0].invalid.len(), 2);
        assert!(warnings[0].invalid.iter().any(|s| s.path == ["keymapOverrides", "action.id"]));
        assert!(
            warnings[0]
                .invalid
                .iter()
                .any(|s| s.path == ["general", "projectName"] && s.message.contains("expected a string"))
        );
        assert_eq!(warnings[1].file.as_ref(), project);
        assert_eq!(warnings[1].scope, SettingsScope::Project);
        assert_eq!(warnings[1].invalid[0].path, ["editor", "tabSize"]);
        assert_eq!(store.effective().editor.tab_size, 8);
        std::fs::write(global, "").unwrap();
        std::fs::write(project, "").unwrap();
        store.reload();
        assert!(store.warnings().is_empty());
    }

    #[test]
    fn a_reader_reads_each_project_as_its_own_store_would() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        let workspace = tmp.path().join("workspace");
        let members: Vec<_> = ["a", "b", "c"].iter().map(|n| tmp.path().join(n)).collect();
        for dir in members.iter().chain([&config]) {
            std::fs::create_dir_all(dir).unwrap();
        }
        crate::workspace::Workspace::save(&workspace, "Shop", members.clone(), true).unwrap();
        let project_file = |root: &Path, text: &str| {
            let file = project_dir::path(root, PROJECT_FILE);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        project_file(&members[0], "[editor]\ntabSize = 8\n");
        // A project can't hold user-only settings.
        project_file(&members[1], "[notifications]\nsystemNotifications = false\n");
        project_file(&members[2], "[editor]\ntabSize = \"wide\"\n");
        let global = config.join(PROJECT_FILE);
        let mut reader = ProjectSettingsReader::new(&config);
        let roots: Vec<_> = members.iter().chain([&workspace]).collect();
        let expect_same = |reader: &mut ProjectSettingsReader, state: &str| {
            for root in &roots {
                let read = serde_json::to_value(reader.effective(root)).unwrap();
                let loaded = serde_json::to_value(SettingsStore::load(&config, Some(root)).effective()).unwrap();
                assert_eq!(read, loaded, "{state}: {}", root.display());
            }
        };
        expect_same(&mut reader, "no user settings");
        std::fs::write(&global, "[editor]\nfontSize = 15\n[notifications]\nsystemNotifications = true\n").unwrap();
        expect_same(&mut reader, "user settings written");
        assert_eq!(reader.effective(&members[0]).editor.font_size, 15.0);
        assert!(reader.effective(&members[1]).notifications.system_notifications);
        let invalid = reader.effective(&members[2]);
        assert_eq!((invalid.editor.font_size, invalid.editor.tab_size), (15.0, Settings::default().editor.tab_size));
        std::fs::write(&global, "[editor]\nfontSize = 11\n").unwrap();
        expect_same(&mut reader, "user settings changed");
        std::fs::write(&global, "[editor\nfontSize = 11\n").unwrap();
        expect_same(&mut reader, "user settings not TOML");
        std::fs::write(&global, "[editor]\nfontSize = \"big\"\n").unwrap();
        expect_same(&mut reader, "user settings of the wrong type");
        std::fs::remove_file(&global).unwrap();
        expect_same(&mut reader, "user settings removed");

        // The user settings are merged again only when their text changes.
        let mut reader = ProjectSettingsReader::new(&config);
        let merges = |reader: &mut ProjectSettingsReader, text: &str| {
            std::fs::write(&global, text).unwrap();
            for root in &roots {
                reader.effective(root);
            }
            reader.user_merges
        };
        assert_eq!(merges(&mut reader, "[editor]\nfontSize = 11\n"), 1);
        assert_eq!(merges(&mut reader, "[editor]\nfontSize = 11\n"), 1);
        assert_eq!(merges(&mut reader, "[editor]\nfontSize = 12\n"), 2);
        assert_eq!(merges(&mut reader, "[editor]\nfontSize = 11\n"), 3);
        assert_eq!(reader.effective(&workspace).general.project_name, "Shop");
    }

    #[test]
    fn a_bad_value_falls_back_to_its_default_without_discarding_the_settings_file() {
        let cfg = tempfile::tempdir().unwrap();
        std::fs::write(
            cfg.path().join("settings.toml"),
            "[editor]\nfontSize = 15\n[general]\nlastRunVersion = \"0.1.60\"\nprojectName = 30\n",
        )
        .unwrap();
        let store = SettingsStore::load(cfg.path(), None);
        let settings = store.effective();
        assert_eq!(settings.editor.font_size, 15.0);
        assert_eq!(settings.general.last_run_version, "0.1.60");
        assert_eq!(settings.general.project_name, Settings::default().general.project_name);

        // Writing an unrelated setting must not fail because of a bad value already in the file.
        let updated = store.set(SettingsScope::Global, "general.lastRunVersion", json!("0.1.61")).unwrap();
        assert_eq!(updated.general.last_run_version, "0.1.61");
        assert_eq!(updated.editor.font_size, 15.0);
        assert_eq!(updated.general.project_name, Settings::default().general.project_name);
    }

    #[test]
    fn sanitizing_a_layer_names_each_dropped_key() {
        let below = defaults_json();
        let layer = json!({"general": {"projectName": 30}, "editor": {"fontSize": 15}});
        let (clean, invalid) = sanitize_layer(&below, layer);
        let (_, settings) = clean.unwrap();
        assert_eq!(settings.editor.font_size, 15.0);
        assert_eq!(settings.general.project_name, Settings::default().general.project_name);
        assert_eq!(invalid.len(), 1, "{invalid:?}");
        let path: Vec<&str> = invalid[0].path.iter().map(String::as_str).collect();
        assert_eq!(path, ["general", "projectName"]);
        assert!(invalid[0].message.contains("invalid type: integer `30`"), "{}", invalid[0].message);
    }

    #[test]
    fn a_project_file_cannot_change_the_keymap() {
        let config = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::write(
            config.path().join("settings.toml"),
            "keymap = \"vscode-macos\"\n[keymapOverrides]\n\"file.save\" = [\"Meta+S\"]\n",
        )
        .unwrap();
        std::fs::create_dir_all(project.path().join(".openidea")).unwrap();
        std::fs::write(
            project.path().join(".openidea/settings.toml"),
            "keymap = \"custom.p\"\n[keymapOverrides]\n\"project.trust\" = [\"Escape\"]\n\
             [customKeymaps.\"custom.p\"]\nname = \"P\"\nparent = \"vscode-macos\"\n\
             [customKeymaps.\"custom.p\".overrides]\n\"project.trust\" = [\"E\"]\n[editor]\ntabSize = 3\n",
        )
        .unwrap();
        let store = SettingsStore::load(config.path(), Some(project.path()));
        let settings = store.effective();
        assert_eq!(settings.editor.tab_size, 3, "the project layer is read");
        assert_eq!(settings.keymap, "vscode-macos");
        assert_eq!(settings.keymap_overrides.keys().collect::<Vec<_>>(), ["file.save"]);
        assert!(settings.custom_keymaps.is_empty());
        assert!(store.set_map_entry(SettingsScope::Project, "keymapOverrides", "file.save", json!(["E"])).is_err());
    }

    #[test]
    fn every_bad_value_of_a_layer_is_dropped_on_its_own() {
        let cfg = tempfile::tempdir().unwrap();
        std::fs::write(
            cfg.path().join("settings.toml"),
            "[editor]\nfontSize = \"big\"\ntabSize = 8\n[general]\nprojectName = 30\n[keymapOverrides]\n\"editor.action.x\" = \"Meta+K\"\n",
        )
        .unwrap();
        let settings = SettingsStore::load(cfg.path(), None).effective();
        assert_eq!(settings.editor.font_size, Settings::default().editor.font_size);
        assert_eq!(settings.editor.tab_size, 8);
        assert_eq!(settings.general.project_name, Settings::default().general.project_name);
        assert!(settings.keymap_overrides.is_empty());
    }
}
