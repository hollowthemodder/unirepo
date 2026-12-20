use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(not(windows))]
use log::debug;
#[cfg(windows)]
use log::{debug, warn};

use crate::package::PackageManifest;
#[cfg(not(windows))]
use crate::repository::sync::download_file;
use crate::utils::Result;

/// Target directories for `.desktop` launchers and application icons.
#[derive(Debug, Clone)]
pub struct DesktopPaths {
    pub applications_dir: PathBuf,
    pub icons_dir: PathBuf,
}

impl DesktopPaths {
    /// Resolves XDG user/system directories on Unix, or Start Menu / LocalAppData on Windows.
    pub fn resolve() -> Self {
        #[cfg(windows)]
        {
            let start_menu = env::var("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|_| crate::utils::data_dir())
                .join("Microsoft\\Windows\\Start Menu\\Programs\\UniRepo");
            return Self {
                applications_dir: start_menu,
                icons_dir: crate::utils::data_dir().join("icons"),
            };
        }
        #[cfg(not(windows))]
        {
            let data_root = if let Ok(xdg_data) = env::var("XDG_DATA_HOME") {
                if !xdg_data.is_empty() {
                    PathBuf::from(xdg_data)
                } else {
                    Self::default_data_root()
                }
            } else {
                Self::default_data_root()
            };

            Self {
                applications_dir: data_root.join("applications"),
                icons_dir: data_root.join("icons/hicolor/256x256/apps"),
            }
        }
    }

    #[cfg(not(windows))]
    fn default_data_root() -> PathBuf {
        if let Ok(home) = env::var("HOME") {
            if !home.is_empty() && home != "/root" {
                return PathBuf::from(home).join(".local/share");
            }
        }
        PathBuf::from("/usr/share")
    }
}

/// Generates a `.desktop` launcher on Unix or a Start Menu `.lnk` shortcut on Windows
/// for `manifest` with executable at `exec_path`.
/// Returns all created file paths so they can be tracked in SQLite.
pub fn integrate_desktop_entry(
    manifest: &PackageManifest,
    exec_path: &Path,
    paths: &DesktopPaths,
) -> Result<Vec<PathBuf>> {
    #[cfg(windows)]
    {
        return integrate_windows_shortcut(manifest, exec_path, paths);
    }
    #[cfg(not(windows))]
    {
        integrate_unix_desktop_entry(manifest, exec_path, paths)
    }
}

#[cfg(windows)]
fn integrate_windows_shortcut(
    manifest: &PackageManifest,
    exec_path: &Path,
    paths: &DesktopPaths,
) -> Result<Vec<PathBuf>> {
    let desktop_meta = manifest.desktop_entry.clone().unwrap_or_default();
    if desktop_meta.terminal {
        // Console CLI tools don't need Start Menu shortcuts
        return Ok(Vec::new());
    }
    let display_name = desktop_meta
        .name
        .unwrap_or_else(|| manifest.name.clone())
        .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
    let comment = desktop_meta
        .comment
        .unwrap_or_else(|| manifest.description.clone());

    fs::create_dir_all(&paths.applications_dir)?;
    let lnk_path = paths.applications_dir.join(format!("{display_name}.lnk"));

    let ps_escape = |s: &str| s.replace('\'', "''");
    let work_dir = exec_path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{}'); \
         $s.TargetPath = '{}'; \
         $s.WorkingDirectory = '{}'; \
         $s.Description = '{}'; \
         $s.IconLocation = '{},0'; \
         $s.Save()",
        ps_escape(&lnk_path.to_string_lossy()),
        ps_escape(&exec_path.to_string_lossy()),
        ps_escape(&work_dir),
        ps_escape(&comment),
        ps_escape(&exec_path.to_string_lossy()),
    );

    match std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
    {
        Ok(out) if out.status.success() => {
            debug!("Created Start Menu shortcut '{}'", lnk_path.display());
            Ok(vec![lnk_path])
        }
        Ok(out) => {
            warn!(
                "Could not create Start Menu shortcut for '{}': {}",
                manifest.name,
                String::from_utf8_lossy(&out.stderr).trim()
            );
            Ok(Vec::new())
        }
        Err(e) => {
            warn!("Could not run powershell to create shortcut: {e}");
            Ok(Vec::new())
        }
    }
}

#[cfg(not(windows))]
fn integrate_unix_desktop_entry(
    manifest: &PackageManifest,
    exec_path: &Path,
    paths: &DesktopPaths,
) -> Result<Vec<PathBuf>> {
    let mut created_files = Vec::new();
    let icon_base_name = format!("unirepo-{}", manifest.name);
    let mut icon_value: Option<String> = None;

    if let Some(icon_url) = &manifest.icon_url {
        let tmp_icon = paths.icons_dir.join(format!("{icon_base_name}.tmp"));
        match download_file(icon_url, &tmp_icon) {
            Ok(()) => {
                let ext = detect_image_extension(&tmp_icon, icon_url);
                let final_icon = if ext == "svg" {
                    paths
                        .icons_dir
                        .parent()
                        .and_then(|p| p.parent())
                        .map(|hicolor| hicolor.join("scalable/apps"))
                        .unwrap_or_else(|| paths.icons_dir.clone())
                        .join(format!("{icon_base_name}.svg"))
                } else {
                    paths.icons_dir.join(format!("{icon_base_name}.{ext}"))
                };
                if let Some(parent) = final_icon.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&tmp_icon, &final_icon)?;
                if ext == "svg" {
                    normalize_svg_dimensions(&final_icon);
                }
                debug!("Installed icon to '{}'", final_icon.display());
                icon_value = Some(final_icon.to_string_lossy().into_owned());
                created_files.push(final_icon);
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp_icon);
                debug!("Could not download icon from '{icon_url}': {e}");
            }
        }
    }

    if icon_value.is_none() {
        if let Some(app_dir) = exec_path.parent() {
            for candidate in ["icon.png", "icon.svg", ".DirIcon"] {
                let p = app_dir.join(candidate);
                if p.exists() {
                    icon_value = Some(p.to_string_lossy().into_owned());
                    break;
                }
            }
        }
    }

    let desktop_meta = manifest.desktop_entry.clone().unwrap_or_default();
    let fallback_icon = if desktop_meta.terminal {
        "utilities-terminal"
    } else {
        "application-x-executable"
    };
    let icon_field = icon_value.as_deref().unwrap_or(fallback_icon);
    let display_name = desktop_meta
        .name
        .unwrap_or_else(|| manifest.name.clone());
    let comment = desktop_meta
        .comment
        .unwrap_or_else(|| manifest.description.clone());
    let categories = if desktop_meta.categories.is_empty() {
        "Utility;".to_string()
    } else {
        format!("{};", desktop_meta.categories.join(";"))
    };

    let mut content = String::new();
    content.push_str("[Desktop Entry]\n");
    content.push_str("Type=Application\n");
    content.push_str(&format!("Name={display_name}\n"));
    if let Some(generic) = desktop_meta.generic_name {
        content.push_str(&format!("GenericName={generic}\n"));
    }
    content.push_str(&format!("Comment={comment}\n"));
    content.push_str(&format!("Exec=\"{}\"\n", exec_path.display()));
    content.push_str(&format!("Icon={icon_field}\n"));
    content.push_str(&format!("Terminal={}\n", desktop_meta.terminal));
    content.push_str(&format!("Categories={categories}\n"));
    if !desktop_meta.mime_types.is_empty() {
        content.push_str(&format!("MimeType={};\n", desktop_meta.mime_types.join(";")));
    }
    if let Some(wm_class) = desktop_meta.startup_wm_class {
        content.push_str(&format!("StartupWMClass={wm_class}\n"));
    }

    fs::create_dir_all(&paths.applications_dir)?;
    let desktop_path = paths
        .applications_dir
        .join(format!("unirepo-{}.desktop", manifest.name));
    fs::write(&desktop_path, content)?;
    debug!("Created desktop entry '{}'", desktop_path.display());
    created_files.push(desktop_path);
    refresh_desktop_caches(paths);

    Ok(created_files)
}

/// Triggers desktop environment icon and `.desktop` cache refreshes when available.
pub fn refresh_desktop_caches(paths: &DesktopPaths) {
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("update-desktop-database")
            .arg(&paths.applications_dir)
            .output();
        if let Some(hicolor) = paths.icons_dir.parent().and_then(|p| p.parent()) {
            let _ = std::process::Command::new("gtk-update-icon-cache")
                .args(["-f", "-t"])
                .arg(hicolor)
                .output();
        }
    }
    #[cfg(windows)]
    {
        let _ = paths;
    }
}

#[cfg(not(windows))]
fn normalize_svg_dimensions(svg_path: &Path) {
    let Ok(text) = fs::read_to_string(svg_path) else {
        return;
    };
    if text.contains("<svg") && !text.contains("width=") {
        let updated = text.replacen("<svg ", "<svg width=\"256\" height=\"256\" ", 1);
        let _ = fs::write(svg_path, updated);
    }
}

#[cfg(not(windows))]
fn detect_image_extension(file_path: &Path, url: &str) -> &'static str {
    if let Ok(bytes) = fs::read(file_path) {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            return "png";
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return "jpg";
        }
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_ascii_lowercase();
        if head.contains("<svg") || head.contains("<?xml") {
            return "svg";
        }
    }
    let lower = url.to_ascii_lowercase();
    if lower.ends_with(".svg") {
        "svg"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "jpg"
    } else {
        "png"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{DesktopEntryInfo, PackageFormat};
    use tempfile::TempDir;

    #[test]
    fn generates_desktop_entry_without_icon() {
        let tmp = TempDir::new().unwrap();
        let paths = DesktopPaths {
            applications_dir: tmp.path().join("applications"),
            icons_dir: tmp.path().join("icons"),
        };

        let manifest = PackageManifest {
            name: "demo-app".into(),
            version: "1.0.0".into(),
            description: "Demo application".into(),
            maintainer: "UniRepo <dev@unirepo.org>".into(),
            architecture: "x86_64".into(),
            format: PackageFormat::AppImage,
            download_url: "https://example.org/demo.AppImage".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            dependencies: vec![],
            homepage: None,
            license: None,
            executable: "demo.AppImage".into(),
            desktop_entry: Some(DesktopEntryInfo {
                name: Some("Demo App".into()),
                generic_name: None,
                comment: Some("Runs demo".into()),
                categories: vec!["Utility".into()],
                terminal: false,
                mime_types: vec![],
                startup_wm_class: None,
            }),
            icon_url: None,
            install_notes: None,
            install_args: vec![],
            optional_components: vec![],
        };

        let exec_path = Path::new("/opt/unirepo/apps/demo-app/demo.AppImage");
        let files = integrate_desktop_entry(&manifest, exec_path, &paths).unwrap();
        assert_eq!(files.len(), 1);
        let text = fs::read_to_string(&files[0]).unwrap();
        assert!(text.contains("Name=Demo App"));
        assert!(text.contains("Exec=\"/opt/unirepo/apps/demo-app/demo.AppImage\""));
        assert!(text.contains("Icon=application-x-executable"));
    }
}
