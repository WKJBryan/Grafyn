//! Best-effort redaction for text that leaves the machine (feedback logs).
//!
//! Issues on the feedback repo are public, so anything attached to a report is
//! scrubbed of the vault/data/home paths, note file names under the vault,
//! user names in home paths, e-mail addresses, API keys, bearer tokens,
//! `key=value` secrets, and URL query strings. This is a safety net, not a
//! guarantee: the feedback form always shows the user the exact text before
//! sending.

use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

/// Path-aware redactor. Build once per report with the current paths.
pub struct Redactor {
    /// (needle, replacement), longest needle first.
    literals: Vec<(String, &'static str)>,
}

struct Patterns {
    vault_note: Regex,
    rules: Vec<(Regex, &'static str)>,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let rx = |s: &str| Regex::new(s).expect("static redaction regex");
        Patterns {
            // A file under the vault: keep the extension, drop the name (titles
            // are user content). Stops at quotes or newlines so `{:?}` paths work.
            vault_note: rx(r#"<vault>[/\\]+[^"'\n]*?(\.[A-Za-z0-9]{1,6})\b"#),
            rules: vec![
                (rx(r"\bsk-[A-Za-z0-9_\-]{16,}"), "<api-key>"),
                (rx(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})"), "<token>"),
                (rx(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=\-]{8,}"), "Bearer <token>"),
                (
                    rx(r#"(?i)\b(api[_-]?key|access[_-]?token|token|secret|password|authorization)(["']?\s*[:=]\s*["']?)[^\s"',}]+"#),
                    "$1$2<redacted>",
                ),
                (rx(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}"), "<email>"),
                (rx(r#"(https?://[^\s?#"']+)\?[^\s"']*"#), "$1?<redacted>"),
                (rx(r"/home/[^/\s\x22']+"), "/home/<user>"),
                (rx(r"/Users/[^/\s\x22']+"), "/Users/<user>"),
                (rx(r"(?i)\b([A-Z]:\\{1,2})Users(\\{1,2})[^\\\s\x22']+"), "${1}Users${2}<user>"),
            ],
        }
    })
}

impl Redactor {
    /// Build a redactor for the given vault, data and home paths (any may be
    /// absent). Both the display form and the `{:?}`-escaped form of each path
    /// are replaced, so Windows paths logged with `{:?}` are caught too.
    pub fn new(vault: Option<&Path>, data: Option<&Path>, home: Option<&Path>) -> Self {
        let mut literals: Vec<(String, &'static str)> = Vec::new();
        for (path, label) in [(vault, "<vault>"), (data, "<data>"), (home, "~")] {
            let Some(path) = path else { continue };
            let shown = path.display().to_string();
            let shown = shown.trim_end_matches(['/', '\\']).to_string();
            if shown.len() < 3 {
                continue; // never replace "/" or "C:"
            }
            let escaped = shown.replace('\\', "\\\\");
            if escaped != shown {
                literals.push((escaped, label));
            }
            literals.push((shown, label));
        }
        literals.sort_by_key(|literal| std::cmp::Reverse(literal.0.len()));
        Self { literals }
    }

    /// Redactor with no known paths (patterns only).
    #[cfg(test)]
    pub fn patterns_only() -> Self {
        Self {
            literals: Vec::new(),
        }
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (needle, label) in &self.literals {
            out = out.replace(needle.as_str(), label);
        }
        let p = patterns();
        out = p
            .vault_note
            .replace_all(&out, "<vault>/<note>$1")
            .into_owned();
        for (rx, rep) in &p.rules {
            out = rx.replace_all(&out, *rep).into_owned();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn unix() -> Redactor {
        Redactor::new(
            Some(&PathBuf::from("/home/alice/Documents/Grafyn/vault")),
            Some(&PathBuf::from("/home/alice/Documents/Grafyn/data")),
            Some(&PathBuf::from("/home/alice")),
        )
    }

    #[test]
    fn replaces_known_paths_and_note_names() {
        let r = unix();
        let out = r.redact(
            r#"Vault path: "/home/alice/Documents/Grafyn/vault" saved "/home/alice/Documents/Grafyn/vault/My secret plan.md" index at /home/alice/Documents/Grafyn/data/search_index and /home/alice/.config/x"#,
        );
        assert!(!out.contains("alice"), "{out}");
        assert!(!out.contains("secret plan"), "{out}");
        assert!(out.contains(r#""<vault>""#), "{out}");
        assert!(out.contains("<vault>/<note>.md"), "{out}");
        assert!(out.contains("<data>/search_index"), "{out}");
        assert!(out.contains("~/.config/x"), "{out}");
    }

    #[test]
    fn handles_debug_escaped_windows_paths() {
        let r = Redactor::new(
            Some(&PathBuf::from(r"C:\Users\Bob\Documents\Grafyn\vault")),
            None,
            Some(&PathBuf::from(r"C:\Users\Bob")),
        );
        let out = r.redact(
            r#"Vault path: "C:\\Users\\Bob\\Documents\\Grafyn\\vault" other C:\Users\Carol\file"#,
        );
        assert!(!out.contains("Bob"), "{out}");
        assert!(!out.contains("Carol"), "{out}");
        assert!(out.contains("<vault>"), "{out}");
    }

    #[test]
    fn scrubs_secrets_emails_and_query_strings() {
        let r = Redactor::patterns_only();
        let out = r.redact(
            "key sk-or-v1-abcdef0123456789abcdef token=abc123 Authorization: Bearer eyJhbGciOi.abc \
             mail me@example.com gh ghp_ABCDEFGHIJKLMNOPQRSTUVWX url https://x.dev/cb?code=42&state=s /Users/zed/Library",
        );
        for leaked in [
            "abcdef0123456789",
            "abc123",
            "eyJhbGciOi",
            "me@example.com",
            "ghp_",
            "code=42",
            "zed",
        ] {
            assert!(!out.contains(leaked), "leaked {leaked}: {out}");
        }
        assert!(out.contains("https://x.dev/cb?<redacted>"), "{out}");
    }

    #[test]
    fn leaves_ordinary_log_lines_alone() {
        let r = unix();
        let line = "2026-12-12T10:00:00Z INFO  grafyn::services::search: Indexed 42 notes in 120ms";
        assert_eq!(r.redact(line), line);
    }
}
