use std::path::Path;
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
use log::debug;

use crate::database::Database;
use crate::installer::{InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::utils::{Result, UniRepoError};

pub struct WingetInstaller;

impl PackageInstaller for WingetInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        _downloaded_file: &Path,
        _ctx: &InstallContext,
        _db: &Database,
    ) -> Result<InstallOutcome> {
        #[cfg(not(windows))]
        {
            let _ = manifest;
            return Err(UniRepoError::NotImplemented(
                "'winget' packages are only supported on Windows".into(),
            ));
        }

        #[cfg(windows)]
        {
            let pkg_id = manifest.executable.trim();
            validate_winget_id(pkg_id)?;

            let status = Command::new("winget")
                .args([
                    "install",
                    "--id",
                    pkg_id,
                    "--exact",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                    "--silent",
                ])
                .status()
                .map_err(|e| {
                    UniRepoError::Cli(format!(
                        "Failed to launch 'winget' (is App Installer installed on Windows?): {e}"
                    ))
                })?;

            if !status.success() {
                return Err(UniRepoError::Cli(format!(
                    "winget install failed for '{pkg_id}' (exit {status})"
                )));
            }

            debug!("Installed winget package '{pkg_id}'");
            Ok(InstallOutcome {
                installed_files: Vec::new(),
                dependencies: manifest.dependencies.clone(),
            })
        }
    }
}

pub fn uninstall_winget(pkg_id: &str) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = pkg_id;
        return Ok(());
    }
    #[cfg(windows)]
    {
        validate_winget_id(pkg_id)?;
        let status = Command::new("winget")
            .args(["uninstall", "--id", pkg_id, "--exact", "--silent"])
            .status()?;
        if !status.success() {
            return Err(UniRepoError::Cli(format!(
                "winget uninstall failed for '{pkg_id}' (exit {status})"
            )));
        }
        Ok(())
    }
}

pub fn validate_winget_id(pkg_id: &str) -> Result<()> {
    if pkg_id.is_empty()
        || !pkg_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(UniRepoError::ManifestValidation(format!(
            "Invalid winget package ID: '{pkg_id}'"
        )));
    }
    Ok(())
}
