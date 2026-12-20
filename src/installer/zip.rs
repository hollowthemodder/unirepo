use std::fs::{self, File};
use std::io;
use std::path::Path;

use log::debug;
use zip::ZipArchive;

use crate::database::Database;
use crate::desktop::integrate_desktop_entry;
use crate::installer::{link_executable, InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::security::{check_file_conflicts, safe_join};
use crate::utils::{Result, UniRepoError};

pub struct ZipInstaller;

impl PackageInstaller for ZipInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        if app_dir.exists() {
            fs::remove_dir_all(&app_dir)?;
        }
        fs::create_dir_all(&app_dir)?;

        let file = File::open(downloaded_file)?;
        let mut archive = ZipArchive::new(file)
            .map_err(|e| UniRepoError::Archive(format!("Invalid ZIP archive: {e}")))?;

        let mut installed_files = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| {
                UniRepoError::Archive(format!("Failed reading ZIP entry {i}: {e}"))
            })?;
            let Some(enclosed) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let target = safe_join(&app_dir, &enclosed)?;
            if entry.is_dir() {
                fs::create_dir_all(&target)?;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            check_file_conflicts(db, &manifest.name, std::slice::from_ref(&target))?;
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
            }
            installed_files.push(target.to_string_lossy().into_owned());
        }

        let exec_path = safe_join(&app_dir, Path::new(&manifest.executable))?;
        if !exec_path.exists() {
            return Err(UniRepoError::Archive(format!(
                "Declared executable '{}' not found after extracting ZIP archive",
                exec_path.display()
            )));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&exec_path, fs::Permissions::from_mode(0o755));
        }

        let bin_link = link_executable(&manifest.name, &exec_path, &ctx.bin_dir, db)?;
        installed_files.push(bin_link.to_string_lossy().into_owned());

        let desktop_files = integrate_desktop_entry(manifest, &exec_path, &ctx.desktop_paths)?;
        for df in desktop_files {
            installed_files.push(df.to_string_lossy().into_owned());
        }

        debug!(
            "Installed ZIP package '{}' ({} files)",
            manifest.name,
            installed_files.len()
        );
        Ok(InstallOutcome {
            installed_files,
            dependencies: manifest.dependencies.clone(),
        })
    }
}
