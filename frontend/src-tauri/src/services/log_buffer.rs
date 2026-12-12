//! In-memory ring buffer of recent log lines, so feedback reports can carry
//! the last few hundred lines of context without writing a log file to disk.
//!
//! [`init`] installs a logger that forwards to `env_logger` (stderr, honouring
//! `RUST_LOG`) and also keeps recent records in memory. The buffer always
//! captures warnings and errors from every crate, plus `info` from Grafyn's own
//! modules, regardless of the stderr filter. Lines are stored raw; callers must
//! run them through [`crate::services::redact::Redactor`] before they leave the
//! machine.

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

/// Most lines kept in memory.
pub const MAX_LINES: usize = 400;
/// Longest single line kept; longer messages are cut with an ellipsis.
pub const MAX_LINE_CHARS: usize = 600;

static BUFFER: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn buffer() -> &'static Mutex<VecDeque<String>> {
    BUFFER.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_LINES)))
}

struct BufferedLogger {
    inner: env_logger::Logger,
}

/// Whether a record belongs in the feedback buffer.
fn captures(metadata: &Metadata) -> bool {
    metadata.level() <= Level::Warn
        || (metadata.level() <= Level::Info && metadata.target().starts_with("grafyn"))
}

impl Log for BufferedLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.inner.enabled(metadata) || captures(metadata)
    }

    fn log(&self, record: &Record) {
        if self.inner.enabled(record.metadata()) {
            self.inner.log(record);
        }
        if captures(record.metadata()) {
            push_line(format!(
                "{} {:<5} {}: {}",
                chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
                record.level(),
                record.target(),
                record.args()
            ));
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// Install the buffered logger. Replaces `env_logger::init()`.
pub fn init() {
    let inner = env_logger::Builder::from_default_env().build();
    let stderr_max = inner.filter();
    if log::set_boxed_logger(Box::new(BufferedLogger { inner })).is_ok() {
        log::set_max_level(stderr_max.max(LevelFilter::Info));
    }
}

/// Append a line, evicting the oldest when full. Public for tests.
pub fn push_line(mut line: String) {
    if line.chars().count() > MAX_LINE_CHARS {
        line = line.chars().take(MAX_LINE_CHARS).collect::<String>() + "…";
    }
    let Ok(mut buf) = buffer().lock() else {
        return;
    };
    if buf.len() >= MAX_LINES {
        buf.pop_front();
    }
    buf.push_back(line);
}

/// The most recent `limit` lines, oldest first. Unredacted.
pub fn recent_lines(limit: usize) -> Vec<String> {
    let Ok(buf) = buffer().lock() else {
        return Vec::new();
    };
    let skip = buf.len().saturating_sub(limit);
    buf.iter().skip(skip).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_newest_lines_and_truncates_long_ones() {
        for i in 0..(MAX_LINES + 5) {
            push_line(format!("log-buffer-test line {i}"));
        }
        push_line("x".repeat(MAX_LINE_CHARS + 50));

        let all = recent_lines(MAX_LINES + 100);
        assert!(all.len() <= MAX_LINES);
        let last = all.last().unwrap();
        assert!(last.ends_with('…'));
        assert_eq!(last.chars().count(), MAX_LINE_CHARS + 1);

        let tail = recent_lines(2);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0], format!("log-buffer-test line {}", MAX_LINES + 4));
    }
}
