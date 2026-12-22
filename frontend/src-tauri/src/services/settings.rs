//! Settings service for managing user preferences

use crate::models::settings::{default_llm_model, SettingsStatus, SettingsUpdate, UserSettings};
use crate::services::atomic_io::write_atomic;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const KEYRING_SERVICE: &str = "com.grafyn.app";
const OPENROUTER_KEY_ACCOUNT: &str = "openrouter_api_key";

/// Service for managing user settings
#[derive(Debug, Clone)]
pub struct SettingsService {
    config_path: PathBuf,
    settings: UserSettings,
    /// An API key from an old settings file that the OS keychain did not accept yet.
    key_only_in_file: bool,
}

impl SettingsService {
    /// Create a SettingsService with default settings (used as fallback)
    pub fn load_defaults() -> Self {
        let config_dir = dirs::config_dir()
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Grafyn");

        if let Err(e) = std::fs::create_dir_all(&config_dir) {
            log::error!(
                "Failed to create config directory {}: {}",
                config_dir.display(),
                e
            );
        }

        Self {
            config_path: config_dir.join("settings.json"),
            settings: UserSettings::default(),
            key_only_in_file: false,
        }
    }

    /// Load settings from disk or create defaults
    pub fn load() -> Result<Self> {
        let config_dir = dirs::config_dir()
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Grafyn");

        if let Err(e) = std::fs::create_dir_all(&config_dir) {
            log::error!(
                "Failed to create config directory {}: {}",
                config_dir.display(),
                e
            );
        }
        Self::load_from(config_dir.join("settings.json"))
    }

    fn load_from(config_path: PathBuf) -> Result<Self> {
        let mut settings: UserSettings = load_settings_from_file(&config_path)?;

        let mut migrated_legacy_plaintext_key = false;
        let mut key_only_in_file = false;

        // Prefer OS keychain storage for API keys.
        if let Some(stored_key) = load_openrouter_api_key() {
            settings.openrouter_api_key = Some(stored_key);
        } else if let Some(legacy_key) = settings.openrouter_api_key.clone() {
            if !legacy_key.is_empty() {
                match store_openrouter_api_key(&legacy_key) {
                    Ok(()) => migrated_legacy_plaintext_key = true,
                    Err(error) => {
                        log::warn!("Failed to migrate OpenRouter key to OS keychain: {}", error);
                        key_only_in_file = true;
                    }
                }
            }
        }

        let mut service = Self {
            config_path,
            settings,
            key_only_in_file,
        };

        // Re-save after migration so settings.json no longer contains plaintext API keys.
        if migrated_legacy_plaintext_key {
            if let Err(error) = service.save(service.settings.clone()) {
                log::warn!(
                    "Failed to persist settings cleanup after key migration: {}",
                    error
                );
            }
        }

        Ok(service)
    }

    /// Get current settings
    pub fn get(&self) -> &UserSettings {
        &self.settings
    }

    /// Get settings status for frontend
    pub fn status(&self) -> SettingsStatus {
        SettingsStatus::from(&self.settings)
    }

    /// Update settings and persist to disk
    pub fn update(&mut self, update: SettingsUpdate) -> Result<UserSettings> {
        let mut settings = self.settings.clone();

        // The folder and the keychain can fail, so both come before any setting changes.
        if let Some(vault_path) = &update.vault_path {
            // Validate the path exists (or can be created)
            let path = Path::new(vault_path);
            if !path.exists() {
                std::fs::create_dir_all(path).context("Failed to create vault directory")?;
            }
        }

        if let Some(api_key) = update.openrouter_api_key {
            settings.openrouter_api_key = if api_key.is_empty() {
                match clear_openrouter_api_key() {
                    Err(error) if self.settings.has_openrouter_key() && !self.key_only_in_file => {
                        return Err(error)
                    }
                    // The keychain holds no key: clearing and first-run setup must still work.
                    Err(error) => log::warn!("{}", error),
                    Ok(()) => {}
                }
                None
            } else {
                store_openrouter_api_key(&api_key)?;
                Some(api_key)
            };
        }

        if update.vault_path.is_some() {
            settings.vault_path = update.vault_path;
        }

        if let Some(setup_completed) = update.setup_completed {
            settings.setup_completed = setup_completed;
        }

        if let Some(theme) = update.theme {
            settings.theme = theme;
        }

        if let Some(llm_model) = update.llm_model {
            settings.llm_model = if llm_model.is_empty() {
                default_llm_model()
            } else {
                llm_model
            };
        }

        if let Some(twin_llm_provider) = update.twin_llm_provider {
            settings.twin_llm_provider =
                match twin_llm_provider.trim().to_ascii_lowercase().as_str() {
                    "ollama" => "ollama".to_string(),
                    _ => "openrouter".to_string(),
                };
        }

        if let Some(ollama_base_url) = update.ollama_base_url {
            let trimmed = ollama_base_url.trim().trim_end_matches('/').to_string();
            settings.ollama_base_url = if trimmed.is_empty() {
                "http://localhost:11434".to_string()
            } else {
                trimmed
            };
        }

        if let Some(ollama_model) = update.ollama_model {
            settings.ollama_model = ollama_model.trim().to_string();
        }

        if let Some(smart_web_search) = update.smart_web_search {
            settings.smart_web_search = smart_web_search;
        }

        if let Some(enabled) = update.twin_shadow_predictions_enabled {
            settings.twin_shadow_predictions_enabled = enabled;
        }

        if let Some(background_link_discovery_enabled) = update.background_link_discovery_enabled {
            settings.background_link_discovery_enabled = background_link_discovery_enabled;
        }

        if let Some(canvas_model_presets) = update.canvas_model_presets {
            settings.canvas_model_presets = canvas_model_presets;
        }

        if let Some(canvas_compact_token_threshold) = update.canvas_compact_token_threshold {
            settings.canvas_compact_token_threshold =
                crate::models::settings::clamp_canvas_compact_token_threshold(
                    canvas_compact_token_threshold,
                );
        }

        self.save(settings.clone())?;

        Ok(settings)
    }

    /// Writes `settings` to disk and puts them in use only once that worked.
    fn save(&mut self, settings: UserSettings) -> Result<()> {
        let mut json = serde_json::to_value(&settings).context("Failed to serialize settings")?;
        if let (true, Some(key)) = (self.key_only_in_file, &settings.openrouter_api_key) {
            self.key_only_in_file = store_openrouter_api_key(key).is_err();
            if self.key_only_in_file {
                json["openrouter_api_key"] = key.as_str().into();
            }
        }
        let json = serde_json::to_string_pretty(&json).context("Failed to serialize settings")?;
        write_atomic(&self.config_path, json.as_bytes())
            .context("Failed to write settings file")?;
        self.settings = settings;
        log::info!("Settings saved to {:?}", self.config_path);
        Ok(())
    }

    /// Get the effective vault path
    pub fn vault_path(&self) -> PathBuf {
        self.settings.effective_vault_path()
    }

    /// Get the effective data path
    pub fn data_path(&self) -> PathBuf {
        self.settings.effective_data_path()
    }

    /// Get OpenRouter API key (if configured)
    pub fn openrouter_api_key(&self) -> Option<&str> {
        self.settings.openrouter_api_key.as_deref()
    }
}

/// Load settings from `config_path`. If the file doesn't exist, returns defaults. If it
/// exists but fails to parse (truncated write, wrong encoding, etc.), the corrupt
/// file is quarantined — renamed to `settings.json.corrupt-{unix-timestamp}` beside it —
/// so the original bytes are never lost, an error is logged, and defaults are returned.
///
/// This is deliberately different from a bare `unwrap_or_default()`: without
/// quarantining, a corrupt file would (a) silently reset every setting including the
/// vault path, re-triggering first-run setup, and (b) get permanently overwritten by the
/// very next `save()`, destroying any chance of recovering the original content.
///
/// Only parse failures are quarantined. An I/O read error (e.g. permissions) is
/// propagated as before, since the file itself may be perfectly fine.
fn load_settings_from_file(config_path: &Path) -> Result<UserSettings> {
    if !config_path.exists() {
        return Ok(UserSettings::default());
    }

    let content = std::fs::read(config_path).context("Failed to read settings file")?;

    match serde_json::from_slice::<UserSettings>(&content) {
        Ok(mut settings) => {
            // The old default was saved to every settings file; OpenRouter has since removed it.
            if settings.llm_model == "anthropic/claude-3.5-haiku" {
                settings.llm_model = default_llm_model();
            }
            Ok(settings)
        }
        Err(parse_error) => {
            log::error!(
                "Settings file {} is corrupt ({}); quarantining and falling back to defaults",
                config_path.display(),
                parse_error
            );
            quarantine_corrupt_file(config_path);
            Ok(UserSettings::default())
        }
    }
}

/// Rename a corrupt file to `{name}.corrupt-{unix-timestamp}` in the same directory.
/// Best-effort: if the rename itself fails, log and leave the file in place.
fn quarantine_corrupt_file(path: &Path) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("settings.json");
    let quarantine_path = path.with_file_name(format!("{file_name}.corrupt-{timestamp}"));

    match std::fs::rename(path, &quarantine_path) {
        Ok(()) => {
            log::error!(
                "Quarantined corrupt file {} to {}",
                path.display(),
                quarantine_path.display()
            );
        }
        Err(e) => {
            log::error!(
                "Failed to quarantine corrupt file {} to {}: {}",
                path.display(),
                quarantine_path.display(),
                e
            );
        }
    }
}

fn keyring_entry() -> Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, OPENROUTER_KEY_ACCOUNT)
        .context("Failed to initialize OS keychain entry")
}

fn load_openrouter_api_key() -> Option<String> {
    let entry = match keyring_entry() {
        Ok(entry) => entry,
        Err(error) => {
            log::debug!("OpenRouter keychain unavailable: {}", error);
            return None;
        }
    };
    match entry.get_password() {
        Ok(password) if !password.is_empty() => Some(password),
        Ok(_) => None,
        Err(error) => {
            log::debug!("OpenRouter key not available in OS keychain: {}", error);
            None
        }
    }
}

fn store_openrouter_api_key(api_key: &str) -> Result<()> {
    let entry = keyring_entry()?;
    entry
        .set_password(api_key)
        .context("Failed to store OpenRouter API key in OS keychain")
}

fn clear_openrouter_api_key() -> Result<()> {
    match keyring_entry()?.delete_password() {
        Err(keyring::Error::NoEntry) => Ok(()),
        result => result.context("Failed to delete OpenRouter API key from OS keychain"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::settings::CanvasModelPreset;
    use keyring::credential::{Credential, CredentialBuilderApi};
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_default_settings() {
        let settings = UserSettings::default();
        assert!(settings.needs_setup());
        assert!(!settings.has_openrouter_key());
        assert!(settings.canvas_model_presets.is_empty());
    }

    #[test]
    fn test_settings_update() {
        let settings = UserSettings {
            vault_path: Some("/test/vault".to_string()),
            openrouter_api_key: Some("sk-test".to_string()),
            setup_completed: true,
            ..Default::default()
        };

        assert!(!settings.needs_setup());
        assert!(settings.has_openrouter_key());
    }

    #[test]
    fn test_update_persists_canvas_model_presets() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after epoch")
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("grafyn-settings-{unique}"));
        std::fs::create_dir_all(&temp_dir).expect("temp dir should be created");
        let config_path = temp_dir.join("settings.json");

        let mut service = SettingsService {
            config_path: config_path.clone(),
            settings: UserSettings::default(),
            key_only_in_file: false,
        };

        let presets = vec![CanvasModelPreset {
            id: "preset-1".to_string(),
            name: "Fast trio".to_string(),
            model_ids: vec![
                "openai/gpt-4o".to_string(),
                "anthropic/claude-3.5-sonnet".to_string(),
            ],
        }];

        let updated = service
            .update(SettingsUpdate {
                vault_path: None,
                openrouter_api_key: None,
                setup_completed: None,
                theme: None,
                llm_model: None,
                twin_llm_provider: None,
                ollama_base_url: None,
                ollama_model: None,
                smart_web_search: None,
                twin_shadow_predictions_enabled: None,
                background_link_discovery_enabled: None,
                canvas_model_presets: Some(presets.clone()),
                canvas_compact_token_threshold: None,
            })
            .expect("settings update should succeed");

        assert_eq!(updated.canvas_model_presets, presets);

        let persisted = std::fs::read_to_string(config_path).expect("settings file should exist");
        assert!(persisted.contains("\"canvas_model_presets\""));
        assert!(persisted.contains("\"Fast trio\""));

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn settings_writes_are_atomic_with_no_tmp_litter() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");

        let mut service = SettingsService {
            config_path: config_path.clone(),
            settings: UserSettings::default(),
            key_only_in_file: false,
        };

        service
            .update(SettingsUpdate {
                vault_path: None,
                openrouter_api_key: None,
                setup_completed: None,
                theme: Some("dark".to_string()),
                llm_model: None,
                twin_llm_provider: None,
                ollama_base_url: None,
                ollama_model: None,
                smart_web_search: None,
                twin_shadow_predictions_enabled: None,
                background_link_discovery_enabled: None,
                canvas_model_presets: None,
                canvas_compact_token_threshold: None,
            })
            .expect("settings update should succeed");

        let persisted = std::fs::read_to_string(&config_path).expect("settings file should exist");
        assert!(persisted.contains("\"theme\": \"dark\""));
        crate::services::atomic_io::assert_no_tmp_siblings(temp_dir.path());
    }

    #[test]
    fn corrupt_settings_file_is_quarantined_and_defaults_returned() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        let corrupt_bytes = b"{ this is not valid json at all";
        std::fs::write(&config_path, corrupt_bytes).expect("seed corrupt settings file");

        let settings =
            load_settings_from_file(&config_path).expect("should fall back to defaults, not error");

        // Defaults returned, not an error and not a crash.
        assert_eq!(settings.vault_path, UserSettings::default().vault_path);
        assert!(settings.needs_setup());

        // The original file is gone from its normal location...
        assert!(
            !config_path.exists(),
            "corrupt file should be moved out of the way, not left in place"
        );

        // ...but quarantined as a sibling with the original bytes intact.
        let quarantined: Vec<_> = std::fs::read_dir(temp_dir.path())
            .expect("read temp dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("settings.json.corrupt-"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(
            quarantined.len(),
            1,
            "expected exactly one quarantined sibling file"
        );
        let quarantined_content =
            std::fs::read(&quarantined[0]).expect("quarantined file should be readable");
        assert_eq!(quarantined_content, corrupt_bytes);
    }

    #[test]
    fn a_settings_file_that_is_not_utf8_is_quarantined() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(r#"{"vault_path":"/test/vault"}"#.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&config_path, &utf16).expect("seed UTF-16 settings file");

        let settings = load_settings_from_file(&config_path)
            .expect("bad encoding should fall back to defaults, not error");

        assert!(settings.needs_setup());
        let kept: Vec<_> = std::fs::read_dir(temp_dir.path())
            .expect("read temp dir")
            .map(|entry| entry.expect("dir entry").path())
            .collect();
        assert_eq!(kept.len(), 1);
        assert_ne!(kept[0], config_path);
        assert_eq!(std::fs::read(&kept[0]).expect("quarantined file"), utf16);
    }

    thread_local! {
        static KEYCHAIN_ERROR: Cell<Option<fn() -> keyring::Error>> = const { Cell::new(None) };
    }

    /// Stands in for the OS keychain. The builder is process-wide, the answer per test thread.
    struct FakeKeychain;

    impl CredentialBuilderApi for FakeKeychain {
        fn build(&self, _: Option<&str>, _: &str, _: &str) -> keyring::Result<Box<Credential>> {
            let credential = keyring::mock::MockCredential::default();
            if let Some(error) = KEYCHAIN_ERROR.get() {
                credential.set_error(error());
            }
            Ok(Box::new(credential))
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    fn use_fake_keychain(error: Option<fn() -> keyring::Error>) {
        keyring::set_default_credential_builder(Box::new(FakeKeychain));
        KEYCHAIN_ERROR.set(error);
    }

    fn keychain_locked() -> keyring::Error {
        keyring::Error::NoStorageAccess("locked".into())
    }

    fn update_from(value: serde_json::Value) -> SettingsUpdate {
        serde_json::from_value(value).expect("valid settings update")
    }

    #[test]
    fn a_failed_keychain_write_or_delete_is_reported_and_changes_no_setting() {
        use_fake_keychain(Some(keychain_locked));
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        let mut service = SettingsService {
            config_path: config_path.clone(),
            settings: UserSettings {
                openrouter_api_key: Some("old-key".to_string()),
                ..UserSettings::default()
            },
            key_only_in_file: false,
        };
        let before = serde_json::to_value(service.get()).unwrap();

        for key in ["new-key", ""] {
            service
                .update(update_from(serde_json::json!({
                    "openrouter_api_key": key,
                    "vault_path": temp_dir.path().join("other-vault"),
                    "theme": "dark",
                })))
                .expect_err("the keychain failure should be reported");

            assert_eq!(service.openrouter_api_key(), Some("old-key"));
            assert_eq!(serde_json::to_value(service.get()).unwrap(), before);
            assert!(!config_path.exists(), "nothing should be saved");
        }
    }

    #[test]
    fn clearing_the_key_succeeds_when_there_is_nothing_to_delete() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let clear = |key: Option<&str>| {
            let mut service = SettingsService {
                config_path: temp_dir.path().join("settings.json"),
                settings: UserSettings {
                    openrouter_api_key: key.map(str::to_string),
                    ..UserSettings::default()
                },
                key_only_in_file: false,
            };
            service.update(update_from(serde_json::json!({ "openrouter_api_key": "" })))
        };

        // The fake keychain is empty, so the delete answers NoEntry.
        use_fake_keychain(None);
        let cleared = clear(Some("from-old-settings-file")).expect("NoEntry is success");
        assert_eq!(cleared.openrouter_api_key, None);

        // First-run setup without a keychain, after a key was typed and erased.
        use_fake_keychain(Some(keychain_locked));
        clear(None).expect("no key was configured, so nothing failed to be removed");
    }

    #[test]
    fn a_legacy_key_leaves_the_settings_file_only_once_the_keychain_has_it() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        std::fs::write(
            &config_path,
            r#"{"vault_path":"/test/vault","openrouter_api_key":"legacy-key"}"#,
        )
        .expect("seed legacy settings file");
        let load = || {
            let service = SettingsService::load_from(config_path.clone()).expect("settings load");
            assert_eq!(service.openrouter_api_key(), Some("legacy-key"));
            std::fs::read_to_string(&config_path).expect("settings file")
        };

        use_fake_keychain(Some(keychain_locked));
        assert!(load().contains("legacy-key"));

        use_fake_keychain(None);
        assert!(!load().contains("legacy-key"));
    }

    #[test]
    fn valid_settings_file_loads_normally() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");

        let original = UserSettings {
            theme: "dark".to_string(),
            vault_path: Some("/test/vault".to_string()),
            ..UserSettings::default()
        };
        std::fs::write(
            &config_path,
            serde_json::to_string_pretty(&original).expect("serialize settings"),
        )
        .expect("seed valid settings file");

        let loaded = load_settings_from_file(&config_path).expect("valid settings should load");
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.vault_path, Some("/test/vault".to_string()));

        // Nothing should be quarantined for a healthy file.
        let quarantined = std::fs::read_dir(temp_dir.path())
            .expect("read temp dir")
            .filter_map(|entry| entry.ok())
            .any(|entry| {
                entry
                    .path()
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.contains(".corrupt-"))
                    .unwrap_or(false)
            });
        assert!(!quarantined, "valid file should not be quarantined");
    }

    #[test]
    fn retired_default_model_is_replaced_on_load() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        let load = |model: &str| {
            let saved = UserSettings {
                llm_model: model.to_string(),
                ..UserSettings::default()
            };
            std::fs::write(&config_path, serde_json::to_string(&saved).unwrap()).unwrap();
            load_settings_from_file(&config_path).unwrap().llm_model
        };

        assert_eq!(
            load("anthropic/claude-3.5-haiku"),
            "mistralai/mistral-5-flash"
        );
        assert_eq!(
            load("anthropic/claude-haiku-4.5"),
            "anthropic/claude-haiku-4.5"
        );
        assert_eq!(
            UserSettings::default().llm_model,
            "mistralai/mistral-5-flash"
        );
    }

    #[test]
    fn missing_settings_file_returns_defaults_without_quarantine() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");

        let settings = load_settings_from_file(&config_path).expect("missing file is not an error");
        assert!(settings.needs_setup());
    }

    #[test]
    fn a_legacy_key_survives_later_saves_while_the_keychain_is_locked() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        std::fs::write(&config_path, r#"{"openrouter_api_key":"legacy-key"}"#)
            .expect("seed legacy settings file");
        let set_theme = |theme: &str| {
            let mut service = SettingsService::load_from(config_path.clone()).expect("load");
            assert_eq!(service.openrouter_api_key(), Some("legacy-key"));
            service
                .update(update_from(serde_json::json!({ "theme": theme })))
                .expect("update");
            std::fs::read_to_string(&config_path).expect("settings file")
        };

        use_fake_keychain(Some(keychain_locked));
        assert!(set_theme("dark").contains("legacy-key"));
        assert!(set_theme("light").contains("legacy-key"));

        // Unlocked while the app runs: the next save moves the key out of the file.
        let mut service = SettingsService::load_from(config_path.clone()).expect("load");
        use_fake_keychain(None);
        service
            .update(update_from(serde_json::json!({ "theme": "dark" })))
            .expect("save");
        let saved = std::fs::read_to_string(&config_path).expect("settings file");
        assert!(!saved.contains("legacy-key"), "{saved}");
    }

    #[test]
    fn a_key_held_only_by_the_settings_file_can_be_cleared_without_a_keychain() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_path = temp_dir.path().join("settings.json");
        std::fs::write(&config_path, r#"{"openrouter_api_key":"legacy-key"}"#)
            .expect("seed legacy settings file");
        use_fake_keychain(Some(keychain_locked));
        let mut service = SettingsService::load_from(config_path.clone()).expect("load");

        service
            .update(update_from(serde_json::json!({ "openrouter_api_key": "" })))
            .expect("the keychain never had this key");

        assert_eq!(service.openrouter_api_key(), None);
        let saved = std::fs::read_to_string(&config_path).expect("settings file");
        assert!(!saved.contains("legacy-key"), "{saved}");
    }

    #[test]
    fn a_failed_save_changes_no_setting() {
        let temp_dir = tempfile::tempdir().expect("temp dir should be created");
        let config_dir = temp_dir.path().join("config");
        let vault = temp_dir.path().join("vault").to_string_lossy().to_string();
        let mut service =
            SettingsService::load_from(config_dir.join("settings.json")).expect("load");
        let mut save = || {
            let result = service.update(update_from(serde_json::json!({ "vault_path": vault })));
            (result.is_ok(), service.get().vault_path.clone())
        };

        assert_eq!(save(), (false, None));
        std::fs::create_dir(&config_dir).expect("config dir");
        assert_eq!(save(), (true, Some(vault.clone())));
    }
}
