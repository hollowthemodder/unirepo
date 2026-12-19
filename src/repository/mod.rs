pub mod sync;

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::package::{PackageFormat, PackageManifest};
use crate::security::{safe_join, validate_package_name};
use crate::utils::{Result, UniRepoError};

/// Lightweight summary entry stored in `repository/index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub name: String,
    pub version: String,
    pub description: String,
    pub format: PackageFormat,
    pub architecture: String,
    #[serde(default)]
    pub manifest_path: Option<String>,
}

/// Root repository index (`repository/index.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryIndex {
    pub version: u32,
    pub name: String,
    pub updated_at: String,
    pub packages: Vec<IndexEntry>,
}

/// Reads package metadata and manifests from a local UniRepo repository directory.
#[derive(Debug, Clone)]
pub struct RepositoryReader {
    root_dir: PathBuf,
    index: RepositoryIndex,
}

impl RepositoryReader {
    /// Opens a repository directory and parses `index.json`.
    pub fn open(root_dir: &Path) -> Result<Self> {
        let index_path = root_dir.join("index.json");
        if !index_path.exists() {
            return Err(UniRepoError::Repository(format!(
                "Repository index not found at '{}'",
                index_path.display()
            )));
        }
        let content = fs::read_to_string(&index_path)?;
        let index: RepositoryIndex = serde_json::from_str(&content)?;
        Ok(Self {
            root_dir: root_dir.to_path_buf(),
            index,
        })
    }

    /// Returns the parsed repository index.
    pub fn index(&self) -> &RepositoryIndex {
        &self.index
    }

    /// Searches packages in the index by case-insensitive substring match on name or description.
    pub fn search(&self, query: &str) -> Vec<&IndexEntry> {
        let needle = query.to_ascii_lowercase();
        self.index
            .packages
            .iter()
            .filter(|entry| {
                entry.name.to_ascii_lowercase().contains(&needle)
                    || entry.description.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Loads and validates the full `package.json` manifest for `package_name`.
    pub fn load_manifest(&self, package_name: &str) -> Result<PackageManifest> {
        validate_package_name(package_name)?;

        let entry = self
            .index
            .packages
            .iter()
            .find(|p| p.name == package_name)
            .ok_or_else(|| UniRepoError::PackageNotFound(package_name.to_string()))?;

        let rel_path = match &entry.manifest_path {
            Some(p) => PathBuf::from(p),
            None => PathBuf::from("packages")
                .join(package_name)
                .join("package.json"),
        };

        let manifest_path = safe_join(&self.root_dir, &rel_path)?;
        if !manifest_path.exists() {
            return Err(UniRepoError::Repository(format!(
                "Manifest file missing for '{}': '{}'",
                package_name,
                manifest_path.display()
            )));
        }

        PackageManifest::from_file(&manifest_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_test_repo() -> TempDir {
        let dir = TempDir::new().unwrap();
        let pkg_dir = dir.path().join("packages/example-app");
        fs::create_dir_all(&pkg_dir).unwrap();

        fs::write(
            dir.path().join("index.json"),
            r#"{
                "version": 1,
                "name": "unirepo-official",
                "updated_at": "2026-12-19T00:00:00Z",
                "packages": [
                    {
                        "name": "example-app",
                        "version": "1.2.3",
                        "description": "Cross-distro example application",
                        "format": "appimage",
                        "architecture": "x86_64"
                    }
                ]
            }"#,
        )
        .unwrap();

        fs::write(
            pkg_dir.join("package.json"),
            r#"{
                "name": "example-app",
                "version": "1.2.3",
                "description": "Cross-distro example application",
                "maintainer": "UniRepo <dev@unirepo.org>",
                "architecture": "x86_64",
                "format": "appimage",
                "download_url": "https://example.org/example-app.AppImage",
                "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "dependencies": [],
                "executable": "example-app.AppImage"
            }"#,
        )
        .unwrap();

        dir
    }

    #[test]
    fn open_search_and_load_manifest() {
        let repo_dir = create_test_repo();
        let reader = RepositoryReader::open(repo_dir.path()).unwrap();

        let hits = reader.search("example");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "example-app");

        let manifest = reader.load_manifest("example-app").unwrap();
        assert_eq!(manifest.version, "1.2.3");
        assert!(reader.load_manifest("missing-pkg").is_err());
    }
}
