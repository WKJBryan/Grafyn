use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VaultOptimizerEditMode {
    #[default]
    SidecarFirst,
    Hybrid,
    FullRewrite,
}

#[allow(dead_code)]
impl VaultOptimizerEditMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SidecarFirst => "sidecar_first",
            Self::Hybrid => "hybrid",
            Self::FullRewrite => "full_rewrite",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultOptimizerSettingsUpdate {
    pub background_vault_optimizer_enabled: Option<bool>,
    pub background_vault_optimizer_llm_enabled: Option<bool>,
    pub background_vault_optimizer_budget_monthly: Option<u32>,
    pub background_vault_optimizer_max_daily_writes: Option<u32>,
    pub background_vault_optimizer_edit_mode: Option<String>,
    pub background_vault_optimizer_program_enabled: Option<bool>,
    pub vault_optimizer_program_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultOptimizerDecision {
    pub id: String,
    #[serde(default)]
    pub note_id: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub diff_preview: String,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub change_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultOptimizerInboxEntry {
    pub id: String,
    #[serde(default)]
    pub note_id: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub diff_preview: String,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub change_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultOptimizerStatus {
    pub enabled: bool,
    pub llm_enabled: bool,
    pub edit_mode: String,
    pub queue_size: usize,
    #[serde(default)]
    pub last_run_at: Option<DateTime<Utc>>,
    pub accepted_count: usize,
    pub rejected_count: usize,
    pub rollback_count: usize,
    pub inbox_count: usize,
    #[serde(default)]
    pub recent_auto_edits: Vec<VaultOptimizerDecision>,
    #[serde(default)]
    pub rollback_rate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultOptimizerRollbackResult {
    pub change_id: String,
    #[serde(default)]
    pub rolled_back: bool,
    #[serde(default)]
    pub message: String,
}
