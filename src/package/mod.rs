use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::security::{validate_package_name, validate_remote_url, validate_sha256_hex};
use crate::utils::{Result, UniRepoError};

/// Supported (and planned) package formats in UniRepo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageFormat {
    AppImage,
    Deb,
    Flatpak,
    Rpm,
    Tar,
    Zip,
    Exe,
    Msi,
    Winget,
}

impl fmt::Display for PackageFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackageFormat::AppImage => write!(f, "appimage"),
            PackageFormat::Deb => write!(f, "deb"),
            PackageFormat::Flatpak => write!(f, "flatpak"),
            PackageFormat::Rpm => write!(f, "rpm"),
            PackageFormat::Tar => write!(f, "tar"),
            PackageFormat::Zip => write!(f, "zip"),
            PackageFormat::Exe => write!(f, "exe"),
            PackageFormat::Msi => write!(f, "msi"),
            PackageFormat::Winget => write!(f, "winget"),
        }
    }
}

impl FromStr for PackageFormat {
    type Err = UniRepoError;

    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "appimage" => Ok(PackageFormat::AppImage),
            "deb" => Ok(PackageFormat::Deb),
            "flatpak" => Ok(PackageFormat::Flatpak),
            "rpm" => Ok(PackageFormat::Rpm),
            "tar" | "tar.gz" | "tar.xz" | "tar.zst" => Ok(PackageFormat::Tar),
            "zip" => Ok(PackageFormat::Zip),
            "exe" => Ok(PackageFormat::Exe),
            "msi" => Ok(PackageFormat::Msi),
            "winget" => Ok(PackageFormat::Winget),
            _ => Err(UniRepoError::ManifestValidation(format!(
                "Unsupported package format: '{s}'"
            ))),
        }
    }
}

/// Optional `.desktop` launcher metadata declared in a package manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DesktopEntryInfo {
    pub name: Option<String>,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub mime_types: Vec<String>,
    pub startup_wm_class: Option<String>,
}

/// Optional sub-application component selectable during installation (e.g., LibreOffice Writer/Calc).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionalComponent {
    pub name: String,
    pub label: String,
    pub description: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
}

/// Complete JSON package manifest (`packages/<name>/package.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageManifest {
    pub name: String,
    pub version: String,
    pub description: String,
    pub maintainer: String,
    pub architecture: String,
    pub format: PackageFormat,
    pub download_url: String,
    pub sha256: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub executable: String,
    #[serde(default)]
    pub desktop_entry: Option<DesktopEntryInfo>,
    pub icon_url: Option<String>,
    #[serde(default)]
    pub install_notes: Option<String>,
    #[serde(default)]
    pub install_args: Vec<String>,
    #[serde(default)]
    pub optional_components: Vec<OptionalComponent>,
}

impl PackageManifest {
    /// Parses and validates a package manifest from a JSON string.
    pub fn from_json_str(json: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(json)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Reads, parses, and validates a package manifest from a file on disk.
    pub fn from_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)?;
        Self::from_json_str(&content)
    }

    /// Validates security and structural invariants of the manifest.
    pub fn validate(&self) -> Result<()> {
        validate_package_name(&self.name)?;
        if self.version.trim().is_empty() {
            return Err(UniRepoError::ManifestValidation(
                "Manifest 'version' cannot be empty".into(),
            ));
        }
        if self.description.trim().is_empty() {
            return Err(UniRepoError::ManifestValidation(
                "Manifest 'description' cannot be empty".into(),
            ));
        }
        if self.architecture.trim().is_empty() {
            return Err(UniRepoError::ManifestValidation(
                "Manifest 'architecture' cannot be empty".into(),
            ));
        }
        if self.executable.trim().is_empty() {
            return Err(UniRepoError::ManifestValidation(
                "Manifest 'executable' cannot be empty".into(),
            ));
        }
        validate_remote_url(&self.download_url)?;
        validate_sha256_hex(&self.sha256)?;
        if let Some(icon_url) = &self.icon_url {
            validate_remote_url(icon_url)?;
        }
        Ok(())
    }
}

impl fmt::Display for PackageManifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Name            : {}", self.name)?;
        writeln!(f, "Version         : {}", self.version)?;
        writeln!(f, "Description     : {}", self.description)?;
        writeln!(f, "Architecture    : {}", self.architecture)?;
        writeln!(f, "Format          : {}", self.format)?;
        writeln!(f, "Maintainer      : {}", self.maintainer)?;
        writeln!(
            f,
            "Homepage        : {}",
            self.homepage.as_deref().unwrap_or("None")
        )?;
        writeln!(
            f,
            "License         : {}",
            self.license.as_deref().unwrap_or("Unknown")
        )?;
        writeln!(
            f,
            "Dependencies    : {}",
            if self.dependencies.is_empty() {
                "None".to_string()
            } else {
                self.dependencies.join(", ")
            }
        )?;
        writeln!(f, "Executable      : {}", self.executable)?;
        writeln!(f, "Download URL    : {}", self.download_url)?;
        writeln!(f, "SHA256          : {}", self.sha256)?;
        if let Some(notes) = &self.install_notes {
            writeln!(f, "Install Notes   : {}", notes)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest_json() -> &'static str {
        r#"{
            "name": "stacher",
            "version": "7.0.14",
            "description": "Modern YouTube/media downloader powered by yt-dlp",
            "maintainer": "UniRepo Community <maintainers@unirepo.org>",
            "architecture": "x86_64",
            "format": "appimage",
            "download_url": "https://example.org/downloads/Stacher-7.0.14.AppImage",
            "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "dependencies": ["fuse3"],
            "homepage": "https://stacher.io",
            "license": "Proprietary",
            "executable": "Stacher-7.0.14.AppImage",
            "desktop_entry": {
                "name": "Stacher",
                "comment": "Download media with yt-dlp",
                "categories": ["AudioVideo", "Network"]
            },
            "icon_url": "https://example.org/icons/stacher.png"
        }"#
    }

    #[test]
    fn parse_valid_manifest() {
        let manifest = PackageManifest::from_json_str(sample_manifest_json()).unwrap();
        assert_eq!(manifest.name, "stacher");
        assert_eq!(manifest.format, PackageFormat::AppImage);
        assert_eq!(manifest.dependencies, vec!["fuse3"]);
    }

    #[test]
    fn reject_insecure_url_in_manifest() {
        let bad = sample_manifest_json().replace("https://example.org", "http://example.org");
        assert!(PackageManifest::from_json_str(&bad).is_err());
    }

    #[test]
    fn reject_invalid_sha256_in_manifest() {
        let bad = sample_manifest_json().replace(
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "invalid",
        );
        assert!(PackageManifest::from_json_str(&bad).is_err());
    }
}
