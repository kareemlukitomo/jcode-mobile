//! User preferences that outlive a session. Kept separate from the account
//! (which lives in the Keychain on iOS) because none of it is secret.

use crate::{Account, cloud_direct::account_id, startup_sessions::TabHistory};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Cloud directory new sessions start in when none is chosen explicitly.
    /// `None` keeps the server default (the cloud machine's home).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_dir: Option<String>,
    /// Existing choices predate on-demand execution and point to the VM.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default_dir_execution: bool,
    /// Off by default: a newer laptop focus can hand off to this phone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mobile_tab_only: bool,
    /// Sync tabs: follow focus and request idle computer closes. Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_ring: bool,
    /// Off by default: connect a ring and glasses to this phone over Bluetooth.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wearables: bool,
    /// Avoid negotiating a hands-free route on every recording unless requested.
    /// Older builds wrote true for Off, but omitted the key entirely for Auto.
    #[serde(skip_serializing_if = "is_true")]
    pub disable_bluetooth_mic: bool,
    /// Route specs picked on this device, newest first. The model sheet
    /// offers the first four.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_models: Vec<String>,
    /// Last measured context use per session, newest first. The server sends
    /// none on attach, so a restart reads the value it measured itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_samples: Vec<ContextSampleEntry>,
    /// Last effective context budget per model, newest first. A history reply
    /// carries the prompt tokens but no budget, so the phone remembers the
    /// budget it saw for that model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_budgets: Vec<ModelBudget>,
}

/// The context budget one model last reported, such as 1M for Opus 5.6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelBudget {
    pub model: String,
    pub budget: u64,
}

/// Prompt tokens of one measured turn, its budget and how many prompts the
/// session held then. A different newest prompt means the value is stale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSample {
    #[serde(default)]
    pub used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<u64>,
    #[serde(default)]
    pub prompts: usize,
    /// Fingerprint of the newest prompt that the measurement answered. A
    /// history reply can hold fewer prompts than the live session did, so the
    /// newest prompt identifies the conversation better than a count.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub newest_prompt: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSampleEntry {
    pub session: String,
    #[serde(flatten)]
    pub sample: ContextSample,
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            default_dir: None,
            default_dir_execution: false,
            mobile_tab_only: false,
            follow_ring: false,
            wearables: false,
            disable_bluetooth_mic: true,
            recent_models: Vec::new(),
            context_samples: Vec::new(),
            model_budgets: Vec::new(),
        }
    }
}

/// Remembered sessions. A phone keeps a handful, not a history.
const CONTEXT_SAMPLES: usize = 16;
/// Remembered model budgets. One entry per model name.
const MODEL_BUDGETS: usize = 16;

impl Prefs {
    /// Normalized setter: trims, drops a trailing slash (but keeps `/`), and
    /// treats an empty value as "no default".
    pub fn set_default_dir(&mut self, dir: Option<&str>) {
        self.default_dir = dir.and_then(normalize_dir);
        self.default_dir_execution = false;
    }

    /// The context use this device measured last for a session.
    pub fn context_sample(&self, session: &str) -> Option<ContextSample> {
        self.context_samples
            .iter()
            .find(|entry| entry.session == session)
            .map(|entry| entry.sample)
    }

    pub fn remember_context_sample(&mut self, session: &str, sample: ContextSample) {
        self.context_samples.retain(|entry| entry.session != session);
        self.context_samples.insert(0, ContextSampleEntry { session: session.to_string(), sample });
        self.context_samples.truncate(CONTEXT_SAMPLES);
    }

    pub fn forget_context_sample(&mut self, session: &str) {
        self.context_samples.retain(|entry| entry.session != session);
    }

    /// The budget this device last saw for `model`. Names are compared
    /// without case, because the server and the sheet name them differently.
    pub fn model_budget(&self, model: &str) -> Option<u64> {
        let model = model.trim().to_ascii_lowercase();
        if model.is_empty() {
            return None;
        }
        self.model_budgets
            .iter()
            .find(|entry| entry.model == model)
            .map(|entry| entry.budget)
    }

    pub fn remember_model_budget(&mut self, model: &str, budget: u64) {
        let model = model.trim().to_ascii_lowercase();
        if model.is_empty() || budget == 0 {
            return;
        }
        self.model_budgets.retain(|entry| entry.model != model);
        self.model_budgets.insert(0, ModelBudget { model, budget });
        self.model_budgets.truncate(MODEL_BUDGETS);
    }
}

/// Trim and drop a trailing slash. Only absolute paths are accepted: the
/// server uses the path literally, so `~` and relative paths would not resolve.
pub fn normalize_dir(dir: &str) -> Option<String> {
    let dir = dir.trim();
    if !dir.starts_with('/') || dir.contains('\0') {
        return None;
    }
    let trimmed = dir.trim_end_matches('/');
    Some(if trimmed.is_empty() { "/".into() } else { trimmed.into() })
}

/// Tabs of one self-hosted server on this device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalTabs {
    #[serde(default)]
    pub history: TabHistory,
    /// Sessions that were open at last use, newest first. Only these come
    /// back after a restart.
    #[serde(default)]
    pub open: Vec<String>,
}

pub struct PrefsStore {
    path: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Sharing {
    login: u64,
    // A local queue key, not a device identifier. Every opt-in starts fresh.
    reports: Option<u64>,
}

impl PrefsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// `<data dir>/jcode-mobile/prefs.json`, beside `account.json`.
    pub fn default_location() -> Self {
        let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
        Self::new(base.join("jcode-mobile").join("prefs.json"))
    }

    /// Missing or unreadable prefs fall back to defaults, never an error.
    pub fn load(&self) -> Prefs {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<Prefs>(&text).ok())
            .map(|mut p| {
                p.default_dir = p.default_dir.as_deref().and_then(normalize_dir);
                p
            })
            .unwrap_or_default()
    }

    pub fn save(&self, prefs: &Prefs) -> std::io::Result<()> {
        self.save_json(prefs)
    }

    // Keep the account-scoped file separate from device-wide settings. A
    // stale record must not restore a different login's IDs or dismissals.
    fn tabs(&self) -> Self {
        Self::new(self.path.with_file_name("tabs.json"))
    }

    pub fn load_tabs(&self, account: &Account) -> TabHistory {
        std::fs::read(self.tabs().path).ok()
            .and_then(|bytes| serde_json::from_slice::<(u64, TabHistory)>(&bytes).ok())
            .filter(|(owner, _)| *owner == account_id(account))
            .map(|(_, tabs)| tabs)
            .unwrap_or_default()
    }

    pub fn save_tabs(&self, account: &Account, tabs: &TabHistory) -> std::io::Result<()> {
        self.tabs().save_json(&(account_id(account), tabs))
    }

    pub fn clear_tabs(&self) {
        self.tabs().clear();
    }

    // A self-hosted server has no account. Keep its tabs beside the account
    // file, keyed by the server origin so a second server starts empty.
    fn local_tabs(&self) -> Self {
        Self::new(self.path.with_file_name("tabs-local-v2.json"))
    }

    fn all_local_tabs(&self) -> std::collections::BTreeMap<String, LocalTabs> {
        std::fs::read(self.local_tabs().path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn load_local_tabs(&self, origin: &str) -> LocalTabs {
        self.all_local_tabs().remove(origin).unwrap_or_default()
    }

    pub fn save_local_tabs(&self, origin: &str, tabs: &LocalTabs) -> std::io::Result<()> {
        let mut all = self.all_local_tabs();
        if !all.contains_key(origin) && all.len() >= 8 {
            // Keep the record bounded. Serve the oldest server first.
            if let Some(first) = all.keys().next().cloned() {
                all.remove(&first);
            }
        }
        all.insert(origin.to_string(), tabs.clone());
        self.local_tabs().save_json(&all)
    }

    pub fn forget_local_tabs(&self, origin: &str) {
        let mut all = self.all_local_tabs();
        if all.remove(origin).is_some() {
            let _ = self.local_tabs().save_json(&all);
        }
    }

    // Keep the disclosure version and login separate from device-wide preferences.
    fn ai_sharing(&self) -> Self {
        Self::new(self.path.with_file_name("ai-sharing-v1.json"))
    }

    fn sharing(&self, account: &Account) -> Option<Sharing> {
        std::fs::read(self.ai_sharing().path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Sharing>(&bytes).ok())
            .filter(|settings| settings.login == account_id(account))
    }

    pub fn allows_ai_sharing(&self, account: &Account) -> bool {
        self.sharing(account).is_some()
    }

    pub fn allow_ai_sharing(&self, account: &Account) -> std::io::Result<()> {
        self.ai_sharing().save_json(&Sharing {
            login: account_id(account),
            reports: None,
        })
    }

    pub fn report_scope(&self, account: &Account) -> Option<u64> {
        self.sharing(account)?.reports.filter(|id| *id != 0)
    }

    pub fn set_reports(&self, account: &Account, enabled: bool) -> std::io::Result<Option<u64>> {
        let mut sharing = self.sharing(account).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Sign in again")
        })?;
        sharing.reports = enabled.then(|| uuid::Uuid::new_v4().as_u64_pair().0);
        if let Err(error) = self.ai_sharing().save_json(&sharing) {
            if !enabled {
                // Revocation must also work when there is no space for a new
                // settings file. A missing receipt prompts again after restart.
                self.clear_ai_sharing();
            }
            return Err(error);
        }
        Ok(sharing.reports)
    }

    pub fn clear_ai_sharing(&self) {
        self.ai_sharing().clear();
    }

    fn save_json(&self, prefs: &impl Serialize) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(prefs).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, &self.path)
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (PrefsStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("jm-prefs-{}", uuid::Uuid::new_v4()));
        (PrefsStore::new(dir.join("prefs.json")), dir)
    }

    #[test]
    fn missing_file_is_default() {
        let (s, dir) = store();
        assert_eq!(s.load(), Prefs::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dictation_skips_headset_setup_unless_auto_is_saved() {
        let (store, dir) = store();
        assert!(store.load().disable_bluetooth_mic);
        std::fs::create_dir_all(&dir).unwrap();
        for old in [
            r#"{"mobile_tab_only":true}"#,
            r#"{"mobile_tab_only":true,"disable_bluetooth_mic":true}"#,
        ] {
            std::fs::write(&store.path, old).unwrap();
            let mut prefs = store.load();
            assert!(prefs.disable_bluetooth_mic && prefs.mobile_tab_only);
            prefs.disable_bluetooth_mic = false;
            store.save(&prefs).unwrap();
            assert_eq!(store.load(), prefs, "Auto must survive relaunch");
            prefs.disable_bluetooth_mic = true;
            store.save(&prefs).unwrap();
            assert_eq!(store.load(), prefs);
        }
        assert!(!std::fs::read_to_string(&store.path).unwrap().contains("bluetooth"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ai_sharing_requires_the_same_login_and_an_intact_choice() {
        let (s, dir) = store();
        let account = Account {
            api_key: "synthetic-login-key".into(),
            api_base: "https://one.invalid".into(),
            email: Some("demo@example.invalid".into()),
            given_name: None,
            name: None,
        };
        assert!(!s.allows_ai_sharing(&account));
        assert!(s.set_reports(&account, true).is_err());
        s.allow_ai_sharing(&account).unwrap();
        let reopened = PrefsStore::new(s.path.clone());
        assert!(reopened.allows_ai_sharing(&account));
        assert_eq!(reopened.report_scope(&account), None);
        let saved = std::fs::read_to_string(s.ai_sharing().path).unwrap();
        assert!(!saved.contains(&account.api_key));
        assert!(!saved.contains(account.email.as_deref().unwrap()));
        let first = s.set_reports(&account, true).unwrap().unwrap();
        assert_eq!(reopened.report_scope(&account), Some(first));
        assert!(s.set_reports(&account, false).unwrap().is_none());
        assert!(reopened.allows_ai_sharing(&account));
        assert!(reopened.report_scope(&account).is_none());
        assert_ne!(s.set_reports(&account, true).unwrap().unwrap(), first);
        let mut other = account.clone();
        other.api_key = "new-login".into();
        assert!(!s.allows_ai_sharing(&other));
        assert_eq!(s.report_scope(&other), None);
        other = account.clone();
        other.api_base = "https://two.invalid".into();
        assert!(!s.allows_ai_sharing(&other));
        s.clear_ai_sharing();
        assert!(!reopened.allows_ai_sharing(&account));
        assert_eq!(reopened.report_scope(&account), None);
        std::fs::write(s.ai_sharing().path, account_id(&account).to_string()).unwrap();
        assert!(!s.allows_ai_sharing(&account));
        assert!(s.report_scope(&account).is_none());
        s.allow_ai_sharing(&account).unwrap();
        assert!(s.report_scope(&account).is_none());
        s.set_reports(&account, true).unwrap();
        std::fs::create_dir(s.ai_sharing().path.with_extension("tmp")).unwrap();
        assert!(s.set_reports(&account, false).is_err());
        assert!(reopened.report_scope(&account).is_none());
        std::fs::write(s.ai_sharing().path, "true").unwrap();
        assert!(!s.allows_ai_sharing(&account));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tab_history_survives_restart_but_not_account_changes_or_logout() {
        use crate::startup_sessions::{ReviewSession, Tab};
        let (s, dir) = store();
        let account = Account { given_name: None, name: None, api_key: "test-private-key".into(), email: None, api_base: "https://a".into() };
        let mut tabs = s.load_tabs(&account);
        tabs.set_backlog(ReviewSession::Cloud("later".into()), true);
        tabs.record_mobile_prompt(ReviewSession::Cloud("sent".into()), 122);
        tabs.select(Tab::Computer("chosen".into()), 123);
        tabs.last_laptop = Some("desktop".into());
        tabs.dismiss("dismissed".into(), 120);
        s.save_tabs(&account, &tabs).unwrap();
        let reopened = PrefsStore::new(s.path.clone());
        assert_eq!(reopened.load_tabs(&account), tabs);
        assert!(!std::fs::read_to_string(s.tabs().path).unwrap().contains(&account.api_key));
        for other in [Account { api_key: "other".into(), ..account.clone() },
                      Account { api_base: "https://b".into(), ..account.clone() }] {
            assert_eq!(reopened.load_tabs(&other), TabHistory::default());
        }
        s.clear_tabs();
        assert_eq!(reopened.load_tabs(&account), TabHistory::default());
        std::fs::write(s.tabs().path, "broken").unwrap();
        assert_eq!(reopened.load_tabs(&account), TabHistory::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn self_hosted_tabs_survive_restart_per_server_origin() {
        use crate::startup_sessions::Tab;
        let (s, dir) = store();
        let origin = "https://jcode.example.org/";
        let mut tabs = s.load_local_tabs(origin);
        assert_eq!(tabs, LocalTabs::default());
        tabs.history.select(Tab::Cloud("chat-1".into()), 123);
        tabs.history.dismiss("chat-2".into(), 120);
        tabs.open = vec!["chat-1".into(), "chat-3".into()];
        s.save_local_tabs(origin, &tabs).unwrap();
        let reopened = PrefsStore::new(s.path.clone());
        assert_eq!(reopened.load_local_tabs(origin), tabs);
        assert_eq!(reopened.load_local_tabs("https://other.example.org/"), LocalTabs::default());
        assert!(!std::fs::read_to_string(s.local_tabs().path).unwrap().contains("token"));
        reopened.forget_local_tabs(origin);
        assert_eq!(reopened.load_local_tabs(origin), LocalTabs::default());
        std::fs::write(s.local_tabs().path, "broken").unwrap();
        assert_eq!(reopened.load_local_tabs(origin), LocalTabs::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn round_trips_default_dir() {
        let (s, dir) = store();
        let mut p = Prefs::default();
        p.set_default_dir(Some("  /home/jeremy/jcode-mobile/  "));
        assert_eq!(p.default_dir.as_deref(), Some("/home/jeremy/jcode-mobile"));
        s.save(&p).unwrap();
        assert_eq!(s.load(), p);
        p.set_default_dir(Some(""));
        s.save(&p).unwrap();
        assert_eq!(s.load().default_dir, None);
        assert_eq!(std::fs::read_to_string(dir.join("prefs.json")).unwrap().trim(), "{}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn normalization_rejects_relative_and_empty() {
        assert_eq!(normalize_dir("/"), Some("/".into()));
        assert_eq!(normalize_dir("///"), Some("/".into()));
        assert_eq!(normalize_dir("~/src/app/"), None, "server does not expand ~");
        assert_eq!(normalize_dir("src/app"), None);
        assert_eq!(normalize_dir("   "), None);
        assert_eq!(normalize_dir("/a\0b"), None);
    }

    #[test]
    fn context_samples_keep_one_measurement_per_session() {
        let mut prefs = Prefs::default();
        let first = ContextSample { used: 11_761, budget: Some(1_000_000), prompts: 3, newest_prompt: 77 };
        let second = ContextSample { used: 42_000, budget: Some(1_000_000), prompts: 4, newest_prompt: 78 };
        prefs.remember_context_sample("a", first);
        prefs.remember_context_sample("b", second);
        assert_eq!(prefs.context_sample("a"), Some(first));
        prefs.remember_context_sample("a", second);
        assert_eq!(prefs.context_sample("a"), Some(second));
        assert_eq!(prefs.context_samples.len(), 2, "one entry per session");
        assert_eq!(prefs.context_samples[0].session, "a", "newest first");
        prefs.forget_context_sample("a");
        assert_eq!(prefs.context_sample("a"), None);
        assert_eq!(prefs.context_sample("b"), Some(second));
        // The stored shape survives a round trip through the file format.
        let text = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<Prefs>(&text).unwrap(), prefs);
    }

    #[test]
    fn context_model_budgets_stay_one_per_model() {
        let mut prefs = Prefs::default();
        assert_eq!(prefs.model_budget("claude-opus-5-6"), None);
        prefs.remember_model_budget("claude-opus-5-6", 1_000_000);
        prefs.remember_model_budget("gpt-5.6-pro", 400_000);
        assert_eq!(prefs.model_budget("claude-opus-5-6"), Some(1_000_000));
        assert_eq!(prefs.model_budget(" Claude-Opus-5-6 "), Some(1_000_000));
        assert_eq!(prefs.model_budget("gpt-5.6-pro"), Some(400_000));
        // A newer budget replaces the old one and moves to the front.
        prefs.remember_model_budget("claude-opus-5-6", 2_000_000);
        assert_eq!(prefs.model_budget("claude-opus-5-6"), Some(2_000_000));
        assert_eq!(prefs.model_budgets.len(), 2);
        assert_eq!(prefs.model_budgets[0].model, "claude-opus-5-6");
        // An empty name or a zero budget is never stored.
        prefs.remember_model_budget("  ", 100);
        prefs.remember_model_budget("glm-5", 0);
        assert_eq!(prefs.model_budgets.len(), 2);
        let text = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<Prefs>(&text).unwrap(), prefs);
    }

    #[test]
    fn corrupt_or_invalid_file_falls_back() {
        let (s, dir) = store();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("prefs.json"), "not json").unwrap();
        assert_eq!(s.load(), Prefs::default());
        std::fs::write(dir.join("prefs.json"), r#"{"default_dir":"relative/path","future_field":1}"#).unwrap();
        assert_eq!(s.load(), Prefs::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
