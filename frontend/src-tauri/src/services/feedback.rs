//! Feedback service for submitting bug reports and feature requests via Cloudflare Worker proxy.
//!
//! The worker holds the GitHub token server-side. The desktop app sends feedback
//! to the worker with an anti-abuse key, and the worker creates the GitHub issue.

use crate::models::feedback::{
    FeedbackCreate, FeedbackPreview, FeedbackResponse, FeedbackStatus, FeedbackType,
    PendingFeedback, SystemInfo,
};
use crate::services::atomic_io::write_atomic;
use crate::services::log_buffer;
use crate::services::redact::Redactor;
use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Worker base URL for the Grafyn updater/feedback proxy.
const WORKER_URL: &str = "https://grafyn-updater.grafyn-updater.workers.dev";

/// Anti-abuse key sent via X-Feedback-Key header.
/// This is NOT a secret — it only prevents casual abuse of the feedback endpoint.
/// The worst case if extracted is spam issues on a public repo.
const FEEDBACK_KEY: &str = "gfyn-fb-a7x9k2m4";

/// Random per-install id sent as `X-Grafyn-Install` so the worker can rate-limit
/// per install. It is not tied to the user or the vault, and the worker only
/// stores a hash of it.
const INSTALL_ID_FILE: &str = "install_id";
const INSTALL_HEADER: &str = "X-Grafyn-Install";

/// Most log lines attached to a report.
pub const MAX_REPORT_LOG_LINES: usize = 200;
/// Hard cap on the attached log excerpt, in bytes, so the issue body stays well
/// under GitHub's 65,536-character limit.
pub const MAX_REPORT_LOG_BYTES: usize = 24_000;

/// Why a submission to the worker failed.
#[derive(Debug)]
enum SubmitError {
    /// The worker refused the request (4xx). Retrying will not help, so the
    /// report is not queued.
    Rejected { status: u16, message: String },
    /// Network or server error. Safe to queue and retry later.
    Transient(anyhow::Error),
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubmitError::Rejected { status, message } => {
                write!(f, "Feedback proxy refused the report ({status}): {message}")
            }
            SubmitError::Transient(e) => write!(f, "{e:#}"),
        }
    }
}

/// Human-readable message for a refused report.
fn rejection_message(status: u16, detail: &str) -> String {
    if status == 429 {
        "Too many reports from this device today. Please try again tomorrow.".to_string()
    } else if detail.is_empty() {
        format!("The feedback service refused the report (HTTP {status}).")
    } else {
        format!("The feedback service refused the report: {detail}")
    }
}

/// Labels the app requests for a feedback type. The worker only accepts these
/// and adds its own triage labels.
pub fn labels_for(feedback_type: &FeedbackType) -> Vec<&'static str> {
    match feedback_type {
        FeedbackType::Bug => vec!["bug", "user-feedback"],
        FeedbackType::Feature => vec!["enhancement", "user-feedback"],
        FeedbackType::General => vec!["feedback", "user-feedback"],
    }
}

/// Recent log lines, redacted and trimmed to the report caps (newest kept).
pub fn capture_redacted_logs(redactor: &Redactor) -> Option<String> {
    let lines = log_buffer::recent_lines(MAX_REPORT_LOG_LINES);
    if lines.is_empty() {
        return None;
    }
    Some(clamp_logs(&redactor.redact(&lines.join("\n"))))
}

/// Keep the newest lines that fit in [`MAX_REPORT_LOG_BYTES`].
fn clamp_logs(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut size = 0;
    for line in text.lines().rev().take(MAX_REPORT_LOG_LINES) {
        if size + line.len() + 1 > MAX_REPORT_LOG_BYTES {
            break;
        }
        size += line.len() + 1;
        kept.push(line);
    }
    kept.reverse();
    kept.join("\n")
}

/// Service for handling feedback submission via Cloudflare Worker proxy
#[derive(Debug, Clone)]
pub struct FeedbackService {
    client: Client,
    store_path: PathBuf,
}

impl FeedbackService {
    /// Create a new feedback service. No environment variables needed.
    pub fn new(store_path: PathBuf) -> Self {
        // Create the pending feedback directory
        std::fs::create_dir_all(&store_path).ok();

        Self {
            client: Client::new(),
            store_path,
        }
    }

    /// Get the current status of the feedback service
    pub fn get_status(&self) -> FeedbackStatus {
        let pending = self.get_pending().unwrap_or_default();

        FeedbackStatus {
            configured: true,
            pending_count: pending.len(),
            message: if pending.is_empty() {
                "Feedback service ready".to_string()
            } else {
                format!("{} feedback item(s) pending submission", pending.len())
            },
        }
    }

    /// Get system information for the current platform
    pub fn get_system_info(&self, current_page: Option<String>) -> SystemInfo {
        let platform = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);

        SystemInfo {
            platform,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            runtime: "tauri-desktop".to_string(),
            current_page,
        }
    }

    /// Fill in system info and redacted logs the way a submission would, and
    /// enforce redaction on any logs the caller supplied.
    fn prepare(&self, feedback: &mut FeedbackCreate, redactor: &Redactor) {
        if feedback.include_system_info && feedback.system_info.is_none() {
            feedback.system_info = Some(self.get_system_info(None));
        }
        if !feedback.include_system_info {
            feedback.system_info = None;
        }
        feedback.logs = if feedback.include_logs {
            match feedback.logs.take() {
                Some(supplied) => {
                    Some(clamp_logs(&redactor.redact(&supplied))).filter(|l| !l.trim().is_empty())
                }
                None => capture_redacted_logs(redactor),
            }
        } else {
            None
        };
    }

    /// Exactly what [`submit`](Self::submit) would send, for the user to review.
    pub fn preview(
        &self,
        mut feedback: FeedbackCreate,
        redactor: &Redactor,
    ) -> Result<FeedbackPreview> {
        self.prepare(&mut feedback, redactor);
        Ok(FeedbackPreview {
            title: feedback.title.trim().to_string(),
            body: self.format_issue_body(&feedback),
            labels: labels_for(&feedback.feedback_type)
                .into_iter()
                .map(String::from)
                .collect(),
            logs: feedback.logs,
        })
    }

    /// Submit feedback - sends to worker proxy or queues if offline
    pub async fn submit(
        &self,
        mut feedback: FeedbackCreate,
        redactor: &Redactor,
    ) -> Result<FeedbackResponse> {
        // Validate input
        feedback.validate().map_err(|e| anyhow::anyhow!(e))?;

        self.prepare(&mut feedback, redactor);

        // Check connectivity
        if !self.is_online().await {
            self.queue_feedback(feedback)?;
            return Ok(FeedbackResponse::queued());
        }

        // Submit to worker
        match self.submit_to_worker(&feedback).await {
            Ok(response) => Ok(response),
            Err(SubmitError::Rejected { status, message }) => {
                log::warn!("Feedback refused by proxy ({}): {}", status, message);
                Ok(FeedbackResponse::error(rejection_message(status, &message)))
            }
            Err(e) => {
                // Queue on failure
                log::warn!("Failed to submit feedback, queueing: {}", e);
                self.queue_feedback(feedback)?;
                Ok(FeedbackResponse::queued())
            }
        }
    }

    /// Check if we can reach the worker
    async fn is_online(&self) -> bool {
        self.client
            .get(WORKER_URL)
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }

    /// Submit feedback to the Cloudflare Worker proxy
    async fn submit_to_worker(
        &self,
        feedback: &FeedbackCreate,
    ) -> std::result::Result<FeedbackResponse, SubmitError> {
        let request_body = WorkerFeedbackRequest {
            title: feedback.title.trim().to_string(),
            body: self.format_issue_body(feedback),
            labels: labels_for(&feedback.feedback_type),
        };

        let mut request = self
            .client
            .post(format!("{}/feedback", WORKER_URL))
            .header("X-Feedback-Key", FEEDBACK_KEY)
            .json(&request_body);
        if let Some(install_id) = self.install_id() {
            request = request.header(INSTALL_HEADER, install_id);
        }

        let response = request
            .send()
            .await
            .context("Failed to send request to feedback proxy")
            .map_err(SubmitError::Transient)?;

        let status = response.status();
        if status.is_client_error() {
            let text = response.text().await.unwrap_or_default();
            let detail = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
                .unwrap_or_default();
            return Err(SubmitError::Rejected {
                status: status.as_u16(),
                message: detail,
            });
        }
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(SubmitError::Transient(anyhow::anyhow!(
                "Feedback proxy error ({}): {}",
                status,
                text
            )));
        }

        let issue: WorkerFeedbackResponse = response
            .json()
            .await
            .context("Failed to parse feedback proxy response")
            .map_err(SubmitError::Transient)?;

        Ok(FeedbackResponse::success(issue.number, issue.html_url))
    }

    /// Read or create the random per-install id. `None` if the data folder is
    /// not writable; the worker then falls back to per-IP limits.
    fn install_id(&self) -> Option<String> {
        let path = self.store_path.join(INSTALL_ID_FILE);
        if let Ok(existing) = std::fs::read_to_string(&path) {
            let id = existing.trim();
            if uuid::Uuid::parse_str(id).is_ok() {
                return Some(id.to_string());
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        write_atomic(&path, id.as_bytes()).ok()?;
        Some(id)
    }

    /// Format the GitHub issue body with feedback details
    fn format_issue_body(&self, feedback: &FeedbackCreate) -> String {
        let type_emoji = match feedback.feedback_type {
            FeedbackType::Bug => "🐛",
            FeedbackType::Feature => "💡",
            FeedbackType::General => "💬",
        };

        let type_label = match feedback.feedback_type {
            FeedbackType::Bug => "Bug Report",
            FeedbackType::Feature => "Feature Request",
            FeedbackType::General => "General Feedback",
        };

        let mut body = format!(
            "## {} {}\n\n{}\n\n",
            type_emoji, type_label, feedback.description
        );

        if let Some(ref logs) = feedback.logs {
            // Fences inside logs would break out of the code block.
            let safe = logs.replace("```", "'''");
            let count = safe.lines().count();
            body.push_str("<details>\n");
            body.push_str(&format!(
                "<summary>Recent app logs (redacted, {} line{})</summary>\n\n",
                count,
                if count == 1 { "" } else { "s" }
            ));
            body.push_str("```text\n");
            body.push_str(&safe);
            body.push_str("\n```\n\n</details>\n\n");
        }

        if let Some(ref system_info) = feedback.system_info {
            body.push_str("---\n\n");
            body.push_str("### System Information\n\n");
            body.push_str(&format!("- **Platform:** {}\n", system_info.platform));
            body.push_str(&format!("- **App Version:** {}\n", system_info.app_version));
            body.push_str(&format!("- **Runtime:** {}\n", system_info.runtime));
            if let Some(ref page) = system_info.current_page {
                body.push_str(&format!("- **Current Page:** {}\n", page));
            }
        }

        body.push_str("\n---\n*Submitted via Grafyn Desktop App*\n<!-- grafyn-feedback: v1 -->");

        body
    }

    /// Queue feedback for later submission (offline mode)
    fn queue_feedback(&self, feedback: FeedbackCreate) -> Result<()> {
        let pending = PendingFeedback::new(feedback);
        let file_path = self.store_path.join(format!("{}.json", pending.id));

        let json = serde_json::to_string_pretty(&pending)
            .context("Failed to serialize pending feedback")?;

        write_atomic(&file_path, json.as_bytes())
            .context("Failed to write pending feedback file")?;

        log::info!("Queued feedback: {}", pending.id);
        Ok(())
    }

    /// Get all pending feedback items
    pub fn get_pending(&self) -> Result<Vec<PendingFeedback>> {
        let mut pending = Vec::new();

        if !self.store_path.exists() {
            return Ok(pending);
        }

        for entry in std::fs::read_dir(&self.store_path)? {
            let entry = entry?;
            let path = entry.path();

            if path.extension().map(|e| e == "json").unwrap_or(false) {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(item) = serde_json::from_str::<PendingFeedback>(&content) {
                        pending.push(item);
                    }
                }
            }
        }

        // Sort by creation time, oldest first
        pending.sort_by(|a, b| a.created_at.cmp(&b.created_at));

        Ok(pending)
    }

    /// Retry submitting pending feedback items
    pub async fn retry_pending(&self) -> Result<Vec<FeedbackResponse>> {
        if !self.is_online().await {
            return Ok(vec![]);
        }

        let pending = self.get_pending()?;
        let mut results = Vec::new();

        for mut item in pending {
            match self.submit_to_worker(&item.feedback).await {
                Err(SubmitError::Rejected { status, message }) => {
                    // A refused report will never succeed; drop it from the queue.
                    let file_path = self.store_path.join(format!("{}.json", item.id));
                    std::fs::remove_file(&file_path).ok();
                    log::warn!(
                        "Dropped queued feedback {} ({}): {}",
                        item.id,
                        status,
                        message
                    );
                    results.push(FeedbackResponse::error(rejection_message(status, &message)));
                }
                Ok(response) => {
                    // Remove from queue on success
                    let file_path = self.store_path.join(format!("{}.json", item.id));
                    std::fs::remove_file(&file_path).ok();
                    log::info!("Successfully submitted queued feedback: {}", item.id);
                    results.push(response);
                }
                Err(e) => {
                    // Update retry count
                    item.retry_count += 1;
                    let file_path = self.store_path.join(format!("{}.json", item.id));
                    if let Ok(json) = serde_json::to_string_pretty(&item) {
                        write_atomic(&file_path, json.as_bytes()).ok();
                    }
                    log::warn!(
                        "Failed to retry feedback {} (attempt {}): {}",
                        item.id,
                        item.retry_count,
                        e
                    );
                    results.push(FeedbackResponse::error(format!("Failed to submit: {}", e)));
                }
            }
        }

        Ok(results)
    }

    /// Clear a specific pending feedback item
    pub fn clear_pending(&self, id: &str) -> Result<()> {
        // Validate ID to prevent path traversal
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            anyhow::bail!("Invalid feedback ID: {}", id);
        }
        let file_path = self.store_path.join(format!("{}.json", id));
        if file_path.exists() {
            std::fs::remove_file(&file_path).context("Failed to remove pending feedback file")?;
        }
        Ok(())
    }
}

// Worker proxy request/response types

#[derive(Debug, Serialize)]
struct WorkerFeedbackRequest {
    title: String,
    body: String,
    labels: Vec<&'static str>,
}

#[derive(Debug, Deserialize)]
struct WorkerFeedbackResponse {
    number: u64,
    html_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::feedback::FeedbackType;
    use crate::services::atomic_io::assert_no_tmp_siblings;
    use tempfile::tempdir;

    #[test]
    fn queued_feedback_writes_are_atomic_with_no_tmp_litter() {
        let dir = tempdir().expect("temp dir should be created");
        let service = FeedbackService::new(dir.path().to_path_buf());

        // `submit` (the public entry point) requires network access; `queue_feedback`
        // is the persistence choke point that both offline submission and failed
        // retries funnel through, so we exercise it directly.
        service
            .queue_feedback(FeedbackCreate {
                title: "Atomic feedback adoption".to_string(),
                description: "Ensure queued feedback survives temp+rename.".to_string(),
                feedback_type: FeedbackType::Bug,
                include_system_info: false,
                system_info: None,
                include_logs: false,
                logs: None,
            })
            .expect("feedback should queue");

        let pending = service.get_pending().expect("pending should load");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].feedback.title, "Atomic feedback adoption");
        assert_no_tmp_siblings(dir.path());
    }

    fn bug(logs: Option<&str>) -> FeedbackCreate {
        FeedbackCreate {
            title: "Canvas crashes on send".to_string(),
            description: "Clicking send in the canvas closes the app.".to_string(),
            feedback_type: FeedbackType::Bug,
            include_system_info: true,
            system_info: None,
            include_logs: logs.is_some(),
            logs: logs.map(String::from),
        }
    }

    #[test]
    fn preview_redacts_supplied_logs_and_matches_body() {
        let dir = tempdir().unwrap();
        let service = FeedbackService::new(dir.path().to_path_buf());
        let redactor = Redactor::new(
            Some(std::path::Path::new("/home/alice/vault")),
            None,
            Some(std::path::Path::new("/home/alice")),
        );
        let preview = service
            .preview(
                bug(Some("ERROR grafyn: failed to read /home/alice/vault/Diary.md\nkey sk-or-v1-0123456789abcdefABCD ```")),
                &redactor,
            )
            .unwrap();

        let logs = preview.logs.clone().unwrap();
        assert!(
            !logs.contains("alice")
                && !logs.contains("Diary")
                && !logs.contains("0123456789abcdef")
        );
        assert!(preview.body.contains(&logs.replace("```", "\'\'\'")));
        assert!(preview.body.contains("<details>"));
        assert!(preview.body.contains("App Version:"));
        assert!(preview.body.contains("<!-- grafyn-feedback: v1 -->"));
        // Only the closing/opening fence of the log block itself.
        assert_eq!(preview.body.matches("```").count(), 2);
        assert_eq!(preview.labels, vec!["bug", "user-feedback"]);
    }

    #[test]
    fn preview_omits_logs_and_system_info_when_opted_out() {
        let dir = tempdir().unwrap();
        let service = FeedbackService::new(dir.path().to_path_buf());
        let mut feedback = bug(Some("should not appear"));
        feedback.include_logs = false;
        feedback.include_system_info = false;
        let preview = service
            .preview(feedback, &Redactor::patterns_only())
            .unwrap();
        assert!(preview.logs.is_none());
        assert!(!preview.body.contains("should not appear"));
        assert!(!preview.body.contains("System Information"));
    }

    #[test]
    fn clamp_keeps_newest_lines_within_byte_cap() {
        let text: Vec<String> = (0..1000)
            .map(|i| format!("{i:04} {}", "x".repeat(200)))
            .collect();
        let out = clamp_logs(&text.join("\n"));
        assert!(out.len() <= MAX_REPORT_LOG_BYTES);
        assert!(out.ends_with(&text[999]));
        assert!(out.lines().count() <= MAX_REPORT_LOG_LINES);
    }

    #[test]
    fn install_id_is_stable_uuid() {
        let dir = tempdir().unwrap();
        let service = FeedbackService::new(dir.path().to_path_buf());
        let first = service.install_id().unwrap();
        assert!(uuid::Uuid::parse_str(&first).is_ok());
        assert_eq!(service.install_id().unwrap(), first);
        // The id file must not be mistaken for a queued report.
        assert!(service.get_pending().unwrap().is_empty());
    }
}
