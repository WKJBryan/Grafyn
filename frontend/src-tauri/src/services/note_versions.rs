//! Earlier versions of a note, kept in the data folder when a canvas save replaces its text.
//! Each note has one folder with a `<UTC time>.md` file per version.
//! shortcut: every version is kept, add a limit if these folders grow large.

use crate::services::atomic_io::write_atomic;
use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use serde::Serialize;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const TIME_FORMAT: &str = "%Y-%m-%dT%H-%M-%S%.3fZ";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteVersion {
    pub version: String,
    /// When the note got this text.
    pub written_at: DateTime<Utc>,
}

/// Returns the path of the new file.
pub fn save(dir: &Path, written_at: DateTime<Utc>, text: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut time = written_at;
    let path = loop {
        let path = dir.join(format!("{}.md", time.format(TIME_FORMAT)));
        if !path.exists() {
            break path;
        }
        time += TimeDelta::milliseconds(1);
    };
    write_atomic(&path, text.as_bytes())
        .with_context(|| format!("Failed to keep the earlier version: {}", path.display()))?;
    Ok(path)
}

/// Newest first.
pub fn list(dir: &Path) -> Result<Vec<NoteVersion>> {
    let entries = match std::fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut versions = Vec::new();
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let Some(version) = name.strip_suffix(".md") else {
            continue;
        };
        if let Ok(time) = NaiveDateTime::parse_from_str(version, TIME_FORMAT) {
            versions.push(NoteVersion {
                version: version.to_string(),
                written_at: time.and_utc(),
            });
        }
    }
    versions.sort_by_key(|version| std::cmp::Reverse(version.written_at));
    Ok(versions)
}

/// The whole file. Only a listed version can be read, so `version` cannot leave `dir`.
pub fn read(dir: &Path, version: &str) -> Result<String> {
    let known = list(dir)?.iter().any(|known| known.version == version);
    anyhow::ensure!(known, "Version not found: {}", version);
    Ok(std::fs::read_to_string(dir.join(format!("{version}.md")))?)
}

pub fn remove(dir: &Path) -> Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error)
            .with_context(|| format!("Failed to delete earlier versions: {}", dir.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_of_the_same_moment_are_both_kept_and_only_listed_ones_can_be_read() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("note");
        std::fs::write(root.path().join("secret.md"), "secret").unwrap();
        let time = "2026-12-22T06:05:09.120Z".parse().unwrap();

        save(&dir, time, "first").unwrap();
        save(&dir, time, "second").unwrap();
        std::fs::write(dir.join("stray.md"), "stray").unwrap();

        let versions = list(&dir).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[1].written_at, time);
        assert_eq!(read(&dir, &versions[0].version).unwrap(), "second");
        assert_eq!(read(&dir, &versions[1].version).unwrap(), "first");
        for bad in ["../secret", "stray", "", "2026-12-22T06-05-09.999Z"] {
            assert!(read(&dir, bad).is_err(), "{bad}");
        }

        remove(&dir).unwrap();
        remove(&dir).unwrap();
        assert!(list(&dir).unwrap().is_empty());
    }
}
