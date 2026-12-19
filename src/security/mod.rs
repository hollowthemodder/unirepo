use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::database::Database;
use crate::utils::{Result, UniRepoError};

/// Validates that a package name contains only safe characters:
/// lowercase ASCII alphanumeric, `-`, `_`, or `.`, and does not start with `.` or `-`.
pub fn validate_package_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 128 {
        return Err(UniRepoError::Security(format!(
            "Invalid package name length: '{name}'"
        )));
    }
    if name.starts_with('.') || name.starts_with('-') {
        return Err(UniRepoError::Security(format!(
            "Package name cannot start with '.' or '-': '{name}'"
        )));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '.')
    {
        return Err(UniRepoError::Security(format!(
            "Package name contains disallowed characters: '{name}'"
        )));
    }
    Ok(())
}

/// Validates that a SHA256 checksum string is exactly 64 hexadecimal characters.
pub fn validate_sha256_hex(checksum: &str) -> Result<()> {
    if checksum.len() != 64 || !checksum.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(UniRepoError::Security(format!(
            "Invalid SHA256 checksum format: '{checksum}'"
        )));
    }
    Ok(())
}

/// Validates that a download or icon URL uses `https://` (or `http://` only if explicitly allowed).
pub fn validate_remote_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") {
        return Err(UniRepoError::Security(format!(
            "Untrusted URL scheme (expected https://): '{url}'"
        )));
    }
    Ok(())
}

/// Safely resolves a relative path inside `base_dir`, rejecting any path traversal (`..`, root, or prefix).
pub fn safe_join(base_dir: &Path, untrusted_rel: &Path) -> Result<PathBuf> {
    let mut resolved = PathBuf::new();
    for component in untrusted_rel.components() {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(UniRepoError::Security(format!(
                    "Path traversal attempt detected in '{}'",
                    untrusted_rel.display()
                )));
            }
        }
    }
    Ok(base_dir.join(resolved))
}

/// Computes the lowercase hexadecimal SHA256 digest of a file using streaming I/O.
pub fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Verifies that the SHA256 digest of `path` matches `expected_hex`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    validate_sha256_hex(expected_hex)?;
    let actual = compute_file_sha256(path)?;
    if !actual.eq_ignore_ascii_case(expected_hex) {
        return Err(UniRepoError::Security(format!(
            "SHA256 mismatch for '{}': expected {}, got {}",
            path.display(),
            expected_hex.to_ascii_lowercase(),
            actual
        )));
    }
    Ok(())
}

/// Detects conflicting files on disk that are not owned by `package_name`.
pub fn check_file_conflicts(
    db: &Database,
    package_name: &str,
    target_paths: &[PathBuf],
) -> Result<()> {
    let owned_by_self: HashSet<String> = db
        .get_package_files(package_name)?
        .into_iter()
        .collect();

    for path in target_paths {
        let path_str = path.to_string_lossy();
        if owned_by_self.contains(path_str.as_ref()) {
            continue;
        }
        if let Some(owner) = db.find_file_owner(&path_str)? {
            return Err(UniRepoError::Conflict(format!(
                "'{}' is already owned by package '{}'",
                path.display(),
                owner
            )));
        }
        if path.exists() {
            return Err(UniRepoError::Conflict(format!(
                "'{}' already exists on the filesystem and is not tracked by UniRepo",
                path.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_package_names() {
        assert!(validate_package_name("stacher").is_ok());
        assert!(validate_package_name("example-app_1.0").is_ok());
    }

    #[test]
    fn invalid_package_names() {
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("../etc/passwd").is_err());
        assert!(validate_package_name(".hidden").is_err());
        assert!(validate_package_name("UpperCase").is_err());
    }

    #[test]
    fn sha256_validation() {
        assert!(validate_sha256_hex(
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        )
        .is_ok());
        assert!(validate_sha256_hex("not-a-sha").is_err());
        assert!(validate_sha256_hex("1234").is_err());
    }

    #[test]
    fn safe_join_blocks_traversal() {
        let base = Path::new("/opt/unirepo/apps/demo");
        assert_eq!(
            safe_join(base, Path::new("bin/demo")).unwrap(),
            Path::new("/opt/unirepo/apps/demo/bin/demo")
        );
        assert!(safe_join(base, Path::new("../../etc/passwd")).is_err());
        assert!(safe_join(base, Path::new("/etc/passwd")).is_err());
    }

    #[test]
    fn verify_sha256_of_file() {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.write_all(b"abc").unwrap();
        // SHA256("abc")
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_file_sha256(tmp.path(), expected).is_ok());
        assert!(verify_file_sha256(
            tmp.path(),
            "0000000000000000000000000000000000000000000000000000000000000000"
        )
        .is_err());
    }
}
