pub mod appimage;
pub mod deb;
pub mod deps;
pub mod flatpak;
pub mod rpm;
pub mod tar;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use log::{debug, info};

use crate::database::{Database, InstalledPackage};
use crate::desktop::DesktopPaths;
use crate::installer::appimage::AppImageInstaller;
use crate::installer::deb::DebInstaller;
use crate::installer::flatpak::FlatpakInstaller;
use crate::installer::rpm::RpmInstaller;
use crate::installer::tar::TarInstaller;
use crate::package::{PackageFormat, PackageManifest};
use crate::repository::sync::download_file_with_progress;
use crate::repository::RepositoryReader;
use crate::security::{check_file_conflicts, verify_file_sha256};
use crate::utils::{confirm_action, current_timestamp_utc, Result, UniRepoError};

/// Runtime paths and metadata needed by package installers.
#[derive(Debug, Clone)]
pub struct InstallContext {
    pub apps_base_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub desktop_paths: DesktopPaths,
    pub source_repo: String,
}

/// Result returned by a format-specific [`PackageInstaller`].
#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub installed_files: Vec<String>,
    pub dependencies: Vec<String>,
}

/// Trait for format-specific package installers (AppImage, DEB, and future formats like RPM/tar).
pub trait PackageInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome>;
}

/// Resolves, confirms, downloads, verifies, installs, and records the requested packages.
pub fn install_packages(
    packages: &[String],
    repo: &RepositoryReader,
    db: &mut Database,
    ctx: &InstallContext,
    noconfirm: bool,
) -> Result<()> {
    println!(":: Resolving packages...");
    let mut manifests = Vec::with_capacity(packages.len());
    for name in packages {
        manifests.push(repo.load_manifest(name)?);
    }

    let pkg_list: Vec<String> = manifests
        .iter()
        .map(|m| format!("{}-{}", m.name, m.version))
        .collect();
    println!("\nPackages ({}) {}", manifests.len(), pkg_list.join("  "));
    for m in &manifests {
        if !m.dependencies.is_empty() {
            println!("  {} depends on: {}", m.name, m.dependencies.join(", "));
        }
        if let Some(notes) = &m.install_notes {
            println!("  {} note: {notes}", m.name);
        }
    }
    println!();

    if !confirm_action(":: Proceed with installation?", noconfirm)? {
        return Err(UniRepoError::Cancelled);
    }

    for m in &manifests {
        let mut sys_deps = m.dependencies.clone();
        if m.format == PackageFormat::Flatpak && !sys_deps.iter().any(|d| d == "flatpak") {
            sys_deps.push("flatpak".into());
        }
        deps::ensure_system_dependencies(&sys_deps, &m.format, noconfirm)?;
    }

    println!(":: Retrieving packages...");
    let total = manifests.len();
    let mut downloaded_paths = Vec::with_capacity(total);
    for m in &manifests {
        downloaded_paths.push(retrieve_and_verify(m, ctx)?);
    }

    println!(":: Processing package changes...");
    for (idx, (manifest, download_dest)) in manifests.iter().zip(downloaded_paths.iter()).enumerate()
    {
        print_step_bar(idx + 1, total, "installing", &manifest.name, 0);
        install_prepared(manifest, download_dest, db, ctx)?;
        print_step_bar(idx + 1, total, "installing", &manifest.name, 100);
        println!();
    }

    ensure_bin_dir_in_path(&ctx.bin_dir, &manifests[0].name);
    Ok(())
}

fn print_step_bar(idx: usize, total: usize, verb: &str, name: &str, pct: usize) {
    use std::io::Write;
    let width = 24usize;
    let filled = (pct * width) / 100;
    let bar: String = "#".repeat(filled) + &"-".repeat(width.saturating_sub(filled));
    let label = format!("({idx}/{total}) {verb} {name}");
    print!("\r{label:<36} [{bar}] {pct:3}%");
    let _ = std::io::stdout().flush();
}

/// Downloads, verifies, installs, and records a single package manifest, returning tracked files.
pub fn install_single(
    manifest: &PackageManifest,
    db: &mut Database,
    ctx: &InstallContext,
) -> Result<Vec<String>> {
    let download_dest = retrieve_and_verify(manifest, ctx)?;
    install_prepared(manifest, &download_dest, db, ctx)
}

fn retrieve_and_verify(manifest: &PackageManifest, ctx: &InstallContext) -> Result<PathBuf> {
    if manifest.format == PackageFormat::Flatpak {
        let label = format!("{}-{} (flathub)", manifest.name, manifest.version);
        println!("  {label:<34} [########################] 100.0%");
        return Ok(PathBuf::from(&manifest.executable));
    }

    let ext = match manifest.format {
        PackageFormat::AppImage => {
            if manifest.download_url.to_ascii_lowercase().ends_with(".zip") {
                "AppImage.zip"
            } else {
                "AppImage"
            }
        }
        PackageFormat::Deb => "deb",
        PackageFormat::Rpm => "rpm",
        PackageFormat::Tar => {
            let lower = manifest.download_url.to_ascii_lowercase();
            if lower.ends_with(".tar.xz") {
                "tar.xz"
            } else if lower.ends_with(".tar.zst") {
                "tar.zst"
            } else if lower.ends_with(".tar") {
                "tar"
            } else {
                "tar.gz"
            }
        }
        PackageFormat::Flatpak => {
            return Err(UniRepoError::NotImplemented(format!(
                "Package format '{}' is not yet supported for HTTP download",
                manifest.format
            )));
        }
    };

    let download_dest = ctx
        .downloads_dir
        .join(format!("{}-{}.{}", manifest.name, manifest.version, ext));

    if download_dest.exists() && verify_file_sha256(&download_dest, &manifest.sha256).is_ok() {
        info!("Using cached verified archive '{}'", download_dest.display());
        let label = format!("{}-{} (cached)", manifest.name, manifest.version);
        println!("  {label:<34} [########################] 100.0%");
    } else {
        info!("Downloading '{}' from '{}'", manifest.name, manifest.download_url);
        let label = format!("{}-{}", manifest.name, manifest.version);
        download_file_with_progress(&manifest.download_url, &download_dest, Some(&label))?;
        verify_file_sha256(&download_dest, &manifest.sha256)?;
    }

    Ok(download_dest)
}

fn install_prepared(
    manifest: &PackageManifest,
    download_dest: &Path,
    db: &mut Database,
    ctx: &InstallContext,
) -> Result<Vec<String>> {
    let installer: Box<dyn PackageInstaller> = match manifest.format {
        PackageFormat::AppImage => Box::new(AppImageInstaller),
        PackageFormat::Deb => Box::new(DebInstaller),
        PackageFormat::Flatpak => Box::new(FlatpakInstaller),
        PackageFormat::Rpm => Box::new(RpmInstaller),
        PackageFormat::Tar => Box::new(TarInstaller),
        _ => unreachable!(),
    };

    let outcome = installer.install(manifest, download_dest, ctx, db)?;

    let record = InstalledPackage {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        installed_at: current_timestamp_utc(),
        source_repo: ctx.source_repo.clone(),
        downloaded_file: download_dest.to_string_lossy().into_owned(),
        sha256: manifest.sha256.clone(),
        format: manifest.format.clone(),
    };

    let installed_files = outcome.installed_files.clone();
    db.record_install(&record, &outcome.installed_files, &outcome.dependencies)?;
    Ok(installed_files)
}

fn ensure_bin_dir_in_path(bin_dir: &Path, sample_cmd: &str) {
    let Ok(path_var) = std::env::var("PATH") else {
        return;
    };
    if std::env::split_paths(&path_var).any(|p| p == bin_dir) {
        return;
    }

    let Ok(home) = std::env::var("HOME") else {
        return;
    };
    let shell = std::env::var("SHELL").unwrap_or_default();
    let (rc_path, export_line) = shell_rc_and_line(&home, &shell, bin_dir);

    match add_path_line_if_missing(&rc_path, &export_line) {
        Ok(true) => {
            println!(
                ":: Added '{}' to '{}'. Run 'source {}' or open a new terminal to use '{}'.",
                bin_dir.display(),
                rc_path.display(),
                rc_path.display(),
                sample_cmd
            );
        }
        Ok(false) => {
            println!(
                ":: '{}' is already configured in '{}'. Open a new terminal or run 'source {}' to use '{}'.",
                bin_dir.display(),
                rc_path.display(),
                rc_path.display(),
                sample_cmd
            );
        }
        Err(e) => {
            println!(
                "note: could not update '{}': {e}. Add '{}' to your PATH to run '{}'.",
                rc_path.display(),
                bin_dir.display(),
                sample_cmd
            );
        }
    }
}

fn shell_rc_and_line(home: &str, shell: &str, bin_dir: &Path) -> (PathBuf, String) {
    let home_path = Path::new(home);
    let bin_str = bin_dir.to_string_lossy();
    if shell.ends_with("/zsh") {
        (
            home_path.join(".zshrc"),
            format!("export PATH=\"{bin_str}:$PATH\""),
        )
    } else if shell.ends_with("/fish") {
        (
            home_path.join(".config/fish/config.fish"),
            format!("fish_add_path \"{bin_str}\""),
        )
    } else if shell.ends_with("/bash") {
        (
            home_path.join(".bashrc"),
            format!("export PATH=\"{bin_str}:$PATH\""),
        )
    } else {
        (
            home_path.join(".profile"),
            format!("export PATH=\"{bin_str}:$PATH\""),
        )
    }
}

fn add_path_line_if_missing(rc_path: &Path, line: &str) -> Result<bool> {
    use std::io::Write;
    let existing = fs::read_to_string(rc_path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == line) {
        return Ok(false);
    }
    if let Some(parent) = rc_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(rc_path)?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        writeln!(file)?;
    }
    writeln!(file, "# Added by UniRepo")?;
    writeln!(file, "{line}")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn adds_path_line_idempotently() {
        let tmp = TempDir::new().unwrap();
        let rc = tmp.path().join(".bashrc");
        let line = "export PATH=\"/home/test/.local/bin:$PATH\"";

        assert!(add_path_line_if_missing(&rc, line).unwrap());
        assert!(!add_path_line_if_missing(&rc, line).unwrap());

        let content = fs::read_to_string(&rc).unwrap();
        assert_eq!(content.matches(line).count(), 1);
    }
}

/// Creates a symlink `<bin_dir>/<package_name> -> <exec_path>` so the app can be invoked from the terminal.
/// Elevates with `sudo` only if `bin_dir` requires root permissions (e.g., `/usr/local/bin`).
pub fn link_executable(
    package_name: &str,
    exec_path: &Path,
    bin_dir: &Path,
    db: &Database,
) -> Result<PathBuf> {
    let link_path = bin_dir.join(package_name);
    check_file_conflicts(db, package_name, std::slice::from_ref(&link_path))?;

    match fs::create_dir_all(bin_dir) {
        Ok(()) => {
            if link_path.symlink_metadata().is_ok() {
                let _ = fs::remove_file(&link_path);
            }
            match symlink(exec_path, &link_path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    sudo_link(exec_path, &link_path)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            sudo_link(exec_path, &link_path)?;
        }
        Err(e) => return Err(e.into()),
    }

    debug!(
        "Linked '{}' -> '{}'",
        link_path.display(),
        exec_path.display()
    );
    Ok(link_path)
}

fn sudo_link(exec_path: &Path, link_path: &Path) -> Result<()> {
    println!();
    let status = std::process::Command::new("sudo")
        .args(["ln", "-sf"])
        .arg(exec_path)
        .arg(link_path)
        .status()?;
    if !status.success() {
        return Err(UniRepoError::Permission(link_path.display().to_string()));
    }
    Ok(())
}
