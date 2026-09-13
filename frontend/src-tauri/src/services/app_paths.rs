//! Opt-in storage isolation for debug candidate acceptance runs.
use std::path::{Component, Path, PathBuf};

pub const TEST_ROOT_ENV: &str = "GRAFYN_TEST_ROOT";

fn resolve_test_root(
    value: Option<std::ffi::OsString>,
    debug: bool,
) -> Result<Option<PathBuf>, String> {
    if !debug {
        return Ok(None);
    }
    let Some(value) = value else {
        return Ok(None);
    };
    let root = PathBuf::from(value);
    if !root.is_absolute()
        || root.parent().is_none()
        || root.components().any(|part| part == Component::ParentDir)
    {
        return Err(
            "GRAFYN_TEST_ROOT must be an absolute test directory, not a filesystem root".into(),
        );
    }
    Ok(Some(root))
}

pub fn test_root() -> Option<PathBuf> {
    resolve_test_root(std::env::var_os(TEST_ROOT_ENV), cfg!(debug_assertions))
        .expect("Invalid isolated candidate storage configuration")
}

pub fn is_isolated() -> bool {
    test_root().is_some()
}

// Resolve existing ancestors too, so a junction inside a test directory cannot
// redirect an otherwise harmless-looking child path into the real vault.
fn contained_path(root: &Path, candidate: &Path) -> bool {
    if !candidate.starts_with(root)
        || candidate
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return false;
    }
    let Ok(canonical_root) = root.canonicalize() else {
        return true;
    };
    let mut ancestor = candidate;
    while !ancestor.exists() {
        let Some(parent) = ancestor.parent() else {
            return false;
        };
        ancestor = parent;
    }
    ancestor
        .canonicalize()
        .map(|path| path.starts_with(canonical_root))
        .unwrap_or(false)
}

pub fn test_path(child: &str) -> Option<PathBuf> {
    test_root().map(|root| {
        let path = root.join(child);
        assert!(
            contained_path(&root, &path),
            "Isolated storage path escapes GRAFYN_TEST_ROOT"
        );
        path
    })
}

pub fn validate_test_vault(candidate: &Path) -> Result<(), String> {
    if let Some(root) = test_root() {
        if !contained_path(&root, candidate) {
            return Err(
                "This isolated candidate can only open vaults inside GRAFYN_TEST_ROOT".into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_build_ignores_test_override() {
        assert_eq!(
            resolve_test_root(Some("relative".into()), false).unwrap(),
            None
        );
    }

    #[test]
    fn debug_override_requires_an_absolute_non_root_directory() {
        let root = std::env::temp_dir().join("grafyn-isolated-candidate");
        assert_eq!(
            resolve_test_root(Some(root.clone().into_os_string()), true).unwrap(),
            Some(root)
        );
        assert!(resolve_test_root(Some("relative".into()), true).is_err());
        assert!(
            resolve_test_root(Some(std::env::temp_dir().join("..").into_os_string()), true)
                .is_err()
        );
    }

    #[test]
    fn vault_cannot_escape_to_a_sibling_or_parent() {
        let root = tempfile::tempdir().unwrap();
        assert!(contained_path(root.path(), &root.path().join("vault-two")));
        assert!(!contained_path(
            root.path(),
            &root.path().join("..").join("real-vault")
        ));
        assert!(!contained_path(
            root.path(),
            &root.path().with_extension("sibling")
        ));
    }
}
