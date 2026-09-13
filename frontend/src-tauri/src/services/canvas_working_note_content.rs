//! Managed-region editing is independent of storage and the desktop runtime.

/// Stable FNV-1a change token; this is a revision check, not a security signature.
pub fn revision(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}

pub fn managed_region<'a>(
    content: &'a str,
    session_id: &str,
) -> Result<(usize, usize, &'a str), String> {
    let start_marker = format!("<!-- grafyn:canvas:{session_id}:start -->");
    let end_marker = format!("<!-- grafyn:canvas:{session_id}:end -->");
    if content.matches(&start_marker).count() != 1 || content.matches(&end_marker).count() != 1 {
        return Err(
            "working_note_markers_missing_or_ambiguous: Open the note or save a copy.".into(),
        );
    }
    let start = content.find(&start_marker).unwrap() + start_marker.len();
    let end = content.find(&end_marker).unwrap();
    if end < start {
        return Err("working_note_markers_missing_or_ambiguous: Markers are out of order.".into());
    }
    Ok((start, end, &content[start..end]))
}

pub fn wrap_transcript(session_id: &str, transcript: &str) -> String {
    format!("<!-- grafyn:canvas:{session_id}:start -->\n{transcript}\n<!-- grafyn:canvas:{session_id}:end -->")
}

pub fn refresh_transcript(
    content: &str,
    session_id: &str,
    expected: &str,
    transcript: &str,
) -> Result<String, String> {
    let (start, end, region) = managed_region(content, session_id)?;
    if revision(region) != expected {
        return Err("working_note_managed_region_changed: The transcript was edited. Open the note or save a copy.".into());
    }
    Ok(format!(
        "{}\n{transcript}\n{}",
        &content[..start],
        &content[end..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_preserves_authored_prefix_and_suffix_exactly() {
        let managed = wrap_transcript("session", "original\n");
        let original = format!("My conclusions\n\n{managed}\n\nMy next actions ✓");
        let (_, _, region) = managed_region(&original, "session").unwrap();
        let updated =
            refresh_transcript(&original, "session", &revision(region), "new response\n").unwrap();
        assert_eq!(
            updated,
            format!(
                "My conclusions\n\n{}\n\nMy next actions ✓",
                wrap_transcript("session", "new response\n")
            )
        );
    }

    #[test]
    fn managed_edits_are_rejected_even_if_new_transcript_matches_edit() {
        let original = wrap_transcript("session", "original");
        let (_, _, region) = managed_region(&original, "session").unwrap();
        let edited = original.replace("original", "manual edit");
        assert!(
            refresh_transcript(&edited, "session", &revision(region), "manual edit")
                .unwrap_err()
                .contains("managed_region_changed")
        );
    }

    #[test]
    fn missing_duplicate_and_wrong_session_markers_are_rejected() {
        let managed = wrap_transcript("session", "original");
        assert!(managed_region("authored only", "session").is_err());
        assert!(managed_region(&format!("{managed}{managed}"), "session").is_err());
        assert!(managed_region(&managed, "another-session").is_err());
    }

    #[test]
    fn repeated_refresh_is_identical() {
        let original = wrap_transcript("session", "transcript\n");
        let (_, _, region) = managed_region(&original, "session").unwrap();
        assert_eq!(
            refresh_transcript(&original, "session", &revision(region), "transcript\n").unwrap(),
            original
        );
    }

    #[test]
    fn revision_is_stable_and_sensitive_to_unicode_and_whitespace() {
        assert_eq!(revision("hello"), "a430d84680aabd0b");
        assert_ne!(revision("你好"), revision("你好 "));
    }
}
