#[cfg(windows)]
use std::fs;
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
#[cfg(windows)]
use crate::security::{check_file_conflicts, safe_join};
use crate::utils::{Result, UniRepoError};

pub struct ExeInstaller;

impl PackageInstaller for ExeInstaller {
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
                "'.exe' packages are only supported on Windows".into(),
            ));
        }

        #[cfg(windows)]
        {
            let app_dir = ctx.apps_base_dir.join(&manifest.name);
            fs::create_dir_all(&app_dir)?;
            let mut installed_files = Vec::new();

            if !manifest.install_args.is_empty() {
                let status = Command::new(downloaded_file)
                    .args(&manifest.install_args)
                    .status()?;
                if !status.success() {
                    return Err(UniRepoError::Cli(format!(
                        "Installer '{}' exited with status {status}",
                        downloaded_file.display()
                    )));
                }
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
                debug!("Ran Windows installer for '{}'", manifest.name);
                return Ok(InstallOutcome {
                    installed_files,
                    dependencies: manifest.dependencies.clone(),
                });
            }

            let exec_path = safe_join(&app_dir, Path::new(&manifest.executable))?;
            if let Some(parent) = exec_path.parent() {
                fs::create_dir_all(parent)?;
            }
            check_file_conflicts(db, &manifest.name, std::slice::from_ref(&exec_path))?;
            fs::copy(downloaded_file, &exec_path)?;
            installed_files.push(exec_path.to_string_lossy().into_owned());

            let bin_link = link_executable(&manifest.name, &exec_path, &ctx.bin_dir, db)?;
            installed_files.push(bin_link.to_string_lossy().into_owned());

            let desktop_files = integrate_desktop_entry(manifest, &exec_path, &ctx.desktop_paths)?;
            for df in desktop_files {
                installed_files.push(df.to_string_lossy().into_owned());
            }

            debug!("Installed portable EXE '{}'", exec_path.display());
            Ok(InstallOutcome {
                installed_files,
                dependencies: manifest.dependencies.clone(),
            })
        }
    }
}
