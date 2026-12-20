use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use log::info;

use crate::database::Database;
use crate::installer::{InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::security::check_file_conflicts;
use crate::utils::{Result, UniRepoError};

const FLATHUB_REPO_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

/// Installer for Flatpak applications via Flathub (`--user` installation, no root required).
/// `manifest.executable` is treated as the Flatpak Application ID (e.g., `org.vinegarhq.Sober`).
pub struct FlatpakInstaller;

impl PackageInstaller for FlatpakInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        _downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        let app_id = manifest.executable.trim();
        validate_flatpak_app_id(app_id)?;

        // Ensure `flathub` remote exists for `--user`
        let remote_status = Command::new("flatpak")
            .args([
                "remote-add",
                "--user",
                "--if-not-exists",
                "flathub",
                FLATHUB_REPO_URL,
            ])
            .status()?;
        if !remote_status.success() {
            return Err(UniRepoError::Cli(format!(
                "Failed adding flathub remote (exit {remote_status})"
            )));
        }

        info!("Installing Flatpak '{app_id}' from flathub...");
        println!();
        let install_status = Command::new("flatpak")
            .args(["install", "--user", "-y", "flathub", app_id])
            .status()?;
        if !install_status.success() {
            return Err(UniRepoError::Cli(format!(
                "flatpak install failed for '{app_id}' (exit {install_status})"
            )));
        }

        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        fs::create_dir_all(&app_dir)?;
        let wrapper_path = app_dir.join(&manifest.name);
        let wrapper_script = format!("#!/bin/sh\nexec flatpak run {app_id} \"$@\"\n");
        fs::write(&wrapper_path, wrapper_script)?;
        #[cfg(unix)]
        fs::set_permissions(&wrapper_path, fs::Permissions::from_mode(0o755))?;

        let bin_link = write_bin_wrapper(&manifest.name, &wrapper_path, &ctx.bin_dir, db)?;

        Ok(InstallOutcome {
            installed_files: vec![
                wrapper_path.to_string_lossy().into_owned(),
                bin_link.to_string_lossy().into_owned(),
            ],
            dependencies: manifest.dependencies.clone(),
        })
    }
}

/// Uninstalls a Flatpak application by its Application ID (stored in `downloaded_file` or `app_id`).
pub fn uninstall_flatpak(app_id: &str) -> Result<()> {
    validate_flatpak_app_id(app_id)?;
    println!();
    let status = Command::new("flatpak")
        .args(["uninstall", "--user", "-y", app_id])
        .status()?;
    if !status.success() {
        return Err(UniRepoError::Cli(format!(
            "flatpak uninstall failed for '{app_id}' (exit {status})"
        )));
    }
    Ok(())
}

/// Validates a reverse-DNS Flatpak Application ID (e.g., `org.vinegarhq.Sober`).
pub fn validate_flatpak_app_id(app_id: &str) -> Result<()> {
    if app_id.is_empty()
        || !app_id.contains('.')
        || !app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
    {
        return Err(UniRepoError::Security(format!(
            "Invalid Flatpak application ID: '{app_id}'"
        )));
    }
    Ok(())
}

fn write_bin_wrapper(
    package_name: &str,
    wrapper_path: &Path,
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
            #[cfg(unix)]
            match std::os::unix::fs::symlink(wrapper_path, &link_path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    println!();
                    let status = Command::new("sudo")
                        .args(["ln", "-sf"])
                        .arg(wrapper_path)
                        .arg(&link_path)
                        .status()?;
                    if !status.success() {
                        return Err(UniRepoError::Permission(link_path.display().to_string()));
                    }
                }
                Err(e) => return Err(e.into()),
            }
            #[cfg(not(unix))]
            {
                let _ = wrapper_path;
                return Err(UniRepoError::NotImplemented(
                    "Flatpak is only supported on Linux/Unix".into(),
                ));
            }
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            println!();
            let status = Command::new("sudo")
                .args(["ln", "-sf"])
                .arg(wrapper_path)
                .arg(&link_path)
                .status()?;
            if !status.success() {
                return Err(UniRepoError::Permission(link_path.display().to_string()));
            }
        }
        Err(e) => return Err(e.into()),
    }

    Ok(link_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_flatpak_ids() {
        assert!(validate_flatpak_app_id("org.vinegarhq.Sober").is_ok());
        assert!(validate_flatpak_app_id("org.vinegarhq.Vinegar").is_ok());
        assert!(validate_flatpak_app_id("bad id; rm -rf").is_err());
        assert!(validate_flatpak_app_id("nodot").is_err());
    }
}
