use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkingNoteLink {
    pub note_id: String,
    pub managed_revision: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkingNoteMode {
    #[default]
    Update,
    SaveCopy,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkingNoteOptions {
    pub mode: WorkingNoteMode,
    /// Revision returned by get_working_note for optimistic concurrency checks.
    pub expected_revision: Option<String>,
    pub expected_vault: Option<String>,
    /// Reuse on retry to recover a copy whose write succeeded before a later failure.
    pub request_id: Option<String>,
}
