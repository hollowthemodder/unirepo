#[cfg(windows)]
use std::path::Path;
#[cfg(not(windows))]
use std::path::Path;
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
use log::debug;

use crate::database::Database;
#[cfg(windows)]
use crate::desktop::integrate_desktop_entry;
#[cfg(windows)]
use crate::installer::link_executable;
use crate::installer::{InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::utils::{Result, UniRepoError};

pub struct MsiInstaller;

impl PackageInstaller for MsiInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        #[cfg(not(windows))]
        {
            let _ = (manifest, downloaded_file, ctx, db);
            return Err(UniRepoError::NotImplemented(
                "'.msi' packages are only supported on Windows".into(),
            ));
        }

        #[cfg(windows)]
        {
            let mut cmd = Command::new("msiexec");
            cmd.arg("/i").arg(downloaded_file);
            if manifest.install_args.is_empty() {
                cmd.args(["/passive", "/norestart"]);
            } else {
                cmd.args(&manifest.install_args);
            }
            let status = cmd.status()?;
            if !status.success() {
                return Err(UniRepoError::Cli(format!(
                    "msiexec failed for '{}' with status {status}",
                    manifest.name
                )));
            }

            let mut installed_files = Vec::new();
            let exec_path = Path::new(&manifest.executable);
            if exec_path.exists() {
                let bin_link = link_executable(&manifest.name, exec_path, &ctx.bin_dir, db)?;
                installed_files.push(bin_link.to_string_lossy().into_owned());
                let desktop_files =
                    integrate_desktop_entry(manifest, exec_path, &ctx.desktop_paths)?;
                for df in desktop_files {
                    installed_files.push(df.to_string_lossy().into_owned());
                }
            }

            debug!("Installed MSI package '{}'", manifest.name);
            Ok(InstallOutcome {
                installed_files,
                dependencies: manifest.dependencies.clone(),
            })
        }
    }
}

pub fn uninstall_msi(msi_path: &str) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = msi_path;
        return Ok(());
    }
    #[cfg(windows)]
    {
        if msi_path.is_empty() || !Path::new(msi_path).exists() {
            return Ok(());
        }
        let status = Command::new("msiexec")
            .arg("/x")
            .arg(msi_path)
            .args(["/passive", "/norestart"])
            .status()?;
        if !status.success() {
            return Err(UniRepoError::Cli(format!(
                "msiexec uninstall failed for '{msi_path}' (exit {status})"
            )));
        }
        Ok(())
    }
}
