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
    /// The worker refused the request (4xx), so there is no issue.
    Rejected { status: u16, message: String },
    /// No connection was made, or the worker says that it could not create an issue.
    /// Safe to queue and retry later.
    NotSent(anyhow::Error),
    /// The request went out but its outcome is unknown. Sending the report again
    /// could post a second public issue.
    Unconfirmed(anyhow::Error),
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubmitError::Rejected { status, message } => {
                write!(f, "Feedback proxy refused the report ({status}): {message}")
            }
            SubmitError::NotSent(e) | SubmitError::Unconfirmed(e) => write!(f, "{e:#}"),
        }
    }
}

/// Human-readable message for a refused report.
fn rejection_message(status: u16, detail: &str) -> String {
    if detail.is_empty() {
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
    worker_url: String,
}

impl FeedbackService {
    /// Create a new feedback service. No environment variables needed.
    pub fn new(store_path: PathBuf) -> Self {
        // Create the pending feedback directory
        std::fs::create_dir_all(&store_path).ok();

        Self {
            client: Client::new(),
            store_path,
            worker_url: WORKER_URL.to_string(),
        }
    }

    /// Get the current status of the feedback service
    pub fn get_status(&self) -> FeedbackStatus {
        let pending_count = self.get_pending().unwrap_or_default().len();
        let held_count = self.held_count();

        FeedbackStatus {
            configured: true,
            pending_count,
            held_count,
            message: match (held_count, pending_count) {
                (0, 0) => "Feedback service ready".to_string(),
                (0, _) => format!("{pending_count} feedback item(s) pending submission"),
                (1, _) => "1 report may not have been sent. Check GitHub before sending it again."
                    .to_string(),
                _ => format!(
                    "{held_count} reports may not have been sent. Check GitHub before sending them again."
                ),
            },
        }
    }

    /// Number of `.sending` files; see [`retry_pending`](Self::retry_pending).
    fn held_count(&self) -> usize {
        std::fs::read_dir(&self.store_path).map_or(0, |entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|e| e == "sending"))
                .count()
        })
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

    /// Submit feedback - sends to worker proxy, or queues it if it certainly was not posted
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
            Err(SubmitError::Rejected { status, message }) if status != 429 => {
                log::warn!("Feedback refused by proxy ({}): {}", status, message);
                Ok(FeedbackResponse::error(rejection_message(status, &message)))
            }
            Err(SubmitError::Unconfirmed(e)) => {
                log::warn!("No confirmation for submitted feedback: {:#}", e);
                Ok(FeedbackResponse::error(
                    "The feedback service did not confirm this report, so it may already have been posted. \
                     Check Grafyn's issues on GitHub before you send it again.",
                ))
            }
            Err(e) => {
                log::warn!("Failed to submit feedback, queueing: {}", e);
                self.queue_feedback(feedback)?;
                Ok(FeedbackResponse::queued())
            }
        }
    }

    /// Check if we can reach the worker
    async fn is_online(&self) -> bool {
        self.client
            .get(&self.worker_url)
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
            .post(format!("{}/feedback", self.worker_url))
            .header("X-Feedback-Key", FEEDBACK_KEY)
            .json(&request_body);
        if let Some(install_id) = self.install_id() {
            request = request.header(INSTALL_HEADER, install_id);
        }

        let response = request.send().await.map_err(|e| {
            let not_sent = e.is_connect();
            let e = anyhow::Error::new(e).context("Failed to send request to feedback proxy");
            if not_sent {
                SubmitError::NotSent(e)
            } else {
                SubmitError::Unconfirmed(e)
            }
        })?;

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let reply: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            let detail = reply["error"].as_str().unwrap_or_default();
            if status.is_client_error() {
                return Err(SubmitError::Rejected {
                    status: status.as_u16(),
                    message: detail.to_string(),
                });
            }
            // The two 5xx answers in .cloudflare/worker.js that rule out a new issue.
            let not_posted = match status.as_u16() {
                503 => detail == "Feedback service not configured",
                502 => {
                    detail == "GitHub API error"
                        && reply["status"]
                            .as_u64()
                            .is_some_and(|github| (400..500).contains(&github))
                }
                _ => false,
            };
            let error = anyhow::anyhow!("Feedback proxy error ({}): {}", status, text);
            return Err(if not_posted {
                SubmitError::NotSent(error)
            } else {
                SubmitError::Unconfirmed(error)
            });
        }

        let issue: WorkerFeedbackResponse = response
            .json()
            .await
            .context("Failed to parse feedback proxy response")
            .map_err(SubmitError::Unconfirmed)?;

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
        pending.sort_by_key(|item| item.created_at);

        Ok(pending)
    }

    /// Send the queued reports. Each is claimed by renaming it to `<id>.sending`, so a
    /// second running copy of the app cannot send it too. A `.sending` file left by a
    /// crash or an unknown outcome may already be posted, and one the worker called invalid
    /// would fail again: they stay on disk, never resent, and `get_status` counts them.
    pub async fn retry_pending(&self) -> Result<()> {
        if !self.is_online().await {
            return Ok(());
        }

        for item in self.get_pending()? {
            let queued = self.store_path.join(format!("{}.json", item.id));
            let claimed = queued.with_extension("sending");
            if let Err(e) = std::fs::rename(&queued, &claimed) {
                log::info!("Skipped queued feedback {}: {}", item.id, e);
                continue;
            }
            match self.submit_to_worker(&item.feedback).await {
                Ok(_) => {
                    std::fs::remove_file(&claimed).ok();
                    log::info!("Successfully submitted queued feedback: {}", item.id);
                }
                // Only a 400 is about the report itself, so it will never succeed.
                Err(SubmitError::Rejected {
                    status: 400,
                    message,
                }) => {
                    log::warn!(
                        "Queued feedback {} was refused, kept as {}: {}",
                        item.id,
                        claimed.display(),
                        message
                    );
                }
                // Any other failure hits every report, so keep the rest for the next start.
                Err(SubmitError::Unconfirmed(e)) => {
                    log::warn!(
                        "Queued feedback {} may already have been posted, kept as {}: {:#}",
                        item.id,
                        claimed.display(),
                        e
                    );
                    break;
                }
                Err(e) => {
                    std::fs::rename(&claimed, &queued)
                        .context("Failed to put back queued feedback")?;
                    log::warn!("Stopped sending queued feedback: {}", e);
                    break;
                }
            }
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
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

    /// Reply to a POST that closes the connection without an answer.
    const DROPPED: u16 = 0;
    /// Success without the JSON that names the new issue.
    const UNREADABLE: u16 = 204;

    /// Local worker that answers GET with 200 and every POST with `status`.
    fn stub_worker(status: u16) -> (String, Arc<AtomicUsize>) {
        stub_worker_replying(
            status,
            r#"{"number":7,"html_url":"https://example.test/7"}"#,
        )
    }

    fn stub_worker_replying(status: u16, body: &'static str) -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let posts = Arc::new(AtomicUsize::new(0));
        let counter = posts.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut reader = BufReader::new(stream.unwrap());
                let mut request_line = String::new();
                reader.read_line(&mut request_line).unwrap();
                let mut body_len = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(len) = header.to_lowercase().strip_prefix("content-length:") {
                        body_len = len.trim().parse().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; body_len]).unwrap();
                let code = if request_line.starts_with("POST") {
                    counter.fetch_add(1, Ordering::SeqCst);
                    status
                } else {
                    200
                };
                if code == DROPPED {
                    continue;
                }
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {code} Stub\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (url, posts)
    }

    fn service_for(dir: &std::path::Path, worker_url: &str) -> FeedbackService {
        let mut service = FeedbackService::new(dir.to_path_buf());
        service.worker_url = worker_url.to_string();
        service
    }

    fn held_reports(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter(|entry| entry.as_ref().unwrap().path().extension() == Some("sending".as_ref()))
            .count()
    }

    /// Queue two reports, retry once against `status`; returns (POSTs made, reports still queued).
    async fn retry_two_reports(status: u16) -> (usize, usize) {
        let dir = tempdir().unwrap();
        let (url, posts) = stub_worker(status);
        let service = service_for(dir.path(), &url);
        service.queue_feedback(bug(None)).unwrap();
        service.queue_feedback(bug(None)).unwrap();
        service.retry_pending().await.unwrap();
        (
            posts.load(Ordering::SeqCst),
            service.get_pending().unwrap().len(),
        )
    }

    #[tokio::test]
    async fn retry_keeps_the_queue_and_stops_when_the_worker_refuses_everyone() {
        for status in [401, 403, 408, 429] {
            assert_eq!(retry_two_reports(status).await, (1, 2), "HTTP {status}");
        }
    }

    #[tokio::test]
    async fn retry_sends_queued_reports_and_does_not_stop_at_an_invalid_one() {
        assert_eq!(retry_two_reports(200).await, (2, 0), "sent");
        assert_eq!(retry_two_reports(400).await, (2, 0), "invalid report");
    }

    #[tokio::test]
    async fn a_report_goes_back_to_the_queue_when_the_worker_says_nothing_was_posted() {
        for (status, body) in [
            (503, r#"{"error":"Feedback service not configured"}"#),
            (
                502,
                r#"{"error":"GitHub API error","status":401,"detail":"Bad credentials"}"#,
            ),
            (502, r#"{"error":"GitHub API error","status":403}"#),
        ] {
            let dir = tempdir().unwrap();
            let (url, posts) = stub_worker_replying(status, body);
            let service = service_for(dir.path(), &url);
            let response = service
                .submit(bug(None), &Redactor::patterns_only())
                .await
                .unwrap();
            assert!(response.queued, "{body}: {}", response.message);
            service.queue_feedback(bug(None)).unwrap();
            for _start in 0..3 {
                service.retry_pending().await.unwrap();
            }
            assert_eq!(posts.load(Ordering::SeqCst), 4, "{body}");
            assert_eq!(service.get_pending().unwrap().len(), 2, "{body}");
            assert_eq!(held_reports(dir.path()), 0, "{body}");

            let (url, posts) = stub_worker(200);
            service_for(dir.path(), &url).retry_pending().await.unwrap();
            assert_eq!(posts.load(Ordering::SeqCst), 2, "{body}");
        }
    }

    #[tokio::test]
    async fn a_server_error_that_does_not_rule_out_a_post_is_unconfirmed() {
        for (status, body) in [
            (502, r#"{"error":"GitHub API error","status":500}"#),
            (502, r#"{"error":"GitHub API error"}"#),
            (503, "<html>Service Unavailable</html>"),
            (500, r#"{"error":"Internal server error"}"#),
        ] {
            let dir = tempdir().unwrap();
            let (url, _posts) = stub_worker_replying(status, body);
            let service = service_for(dir.path(), &url);
            assert!(
                matches!(
                    service.submit_to_worker(&bug(None)).await,
                    Err(SubmitError::Unconfirmed(_))
                ),
                "HTTP {status} {body}"
            );
        }
    }

    #[tokio::test]
    async fn the_status_names_reports_that_may_not_have_been_sent() {
        // One lost reply, then an invalid report: neither is in the queue any more.
        for (status, reports, message) in [
            (
                DROPPED,
                1,
                "1 report may not have been sent. Check GitHub before sending it again.",
            ),
            (
                400,
                2,
                "2 reports may not have been sent. Check GitHub before sending them again.",
            ),
        ] {
            let dir = tempdir().unwrap();
            let (url, _posts) = stub_worker(status);
            let service = service_for(dir.path(), &url);
            for _report in 0..reports {
                service.queue_feedback(bug(None)).unwrap();
            }
            assert_eq!(service.get_status().held_count, 0, "HTTP {status}");
            service.retry_pending().await.unwrap();
            let status = service.get_status();
            assert_eq!((status.pending_count, status.held_count), (0, reports));
            assert_eq!(status.message, message);
        }
    }

    #[tokio::test]
    async fn a_new_report_is_queued_only_when_it_was_certainly_not_posted() {
        for (status, queued) in [
            (429, 1),
            (400, 0),
            (401, 0),
            (DROPPED, 0),
            (UNREADABLE, 0),
            (502, 0),
        ] {
            let dir = tempdir().unwrap();
            let (url, posts) = stub_worker(status);
            let service = service_for(dir.path(), &url);
            let response = service
                .submit(bug(None), &Redactor::patterns_only())
                .await
                .unwrap();
            assert_eq!(posts.load(Ordering::SeqCst), 1, "HTTP {status}");
            assert_eq!(
                service.get_pending().unwrap().len(),
                queued,
                "HTTP {status}"
            );
            assert_eq!(response.queued, queued == 1, "HTTP {status}");
            assert_eq!(response.success, queued == 1, "HTTP {status}");
            assert_eq!(
                response.message.contains("may already have been posted"),
                [DROPPED, UNREADABLE, 502].contains(&status),
                "HTTP {status}: {}",
                response.message
            );
        }
    }

    #[tokio::test]
    async fn a_report_is_queued_when_no_connection_could_be_made() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let dir = tempdir().unwrap();
        let service = service_for(dir.path(), &url);
        assert!(matches!(
            service.submit_to_worker(&bug(None)).await,
            Err(SubmitError::NotSent(_))
        ));
        let response = service
            .submit(bug(None), &Redactor::patterns_only())
            .await
            .unwrap();
        assert!(response.queued);
        assert_eq!(service.get_pending().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_queued_report_that_may_have_been_posted_is_kept_but_never_sent_again() {
        for status in [DROPPED, UNREADABLE, 502] {
            let dir = tempdir().unwrap();
            let (url, posts) = stub_worker(status);
            service_for(dir.path(), &url)
                .queue_feedback(bug(None))
                .unwrap();
            for _start in 0..2 {
                service_for(dir.path(), &url).retry_pending().await.unwrap();
            }
            assert_eq!(posts.load(Ordering::SeqCst), 1, "HTTP {status}");
            assert_eq!(held_reports(dir.path()), 1, "HTTP {status}");
        }
        // One bad answer stops the run, so an outage does not use up the queue.
        assert_eq!(retry_two_reports(502).await, (1, 1));
    }

    #[tokio::test]
    async fn two_running_copies_send_a_queued_report_once() {
        let dir = tempdir().unwrap();
        let (url, posts) = stub_worker(200);
        let (first, second) = (service_for(dir.path(), &url), service_for(dir.path(), &url));
        first.queue_feedback(bug(None)).unwrap();
        let (a, b) = tokio::join!(first.retry_pending(), second.retry_pending());
        a.unwrap();
        b.unwrap();
        assert_eq!(posts.load(Ordering::SeqCst), 1);
        assert_eq!(held_reports(dir.path()), 0);
    }
}
