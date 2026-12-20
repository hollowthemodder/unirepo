use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use log::info;

use crate::database::Database;
use crate::desktop::integrate_desktop_entry;
use crate::installer::deb::{collect_tar_targets, extract_data_tar};
use crate::installer::{link_executable, InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::security::{check_file_conflicts, safe_join};
use crate::utils::{Result, UniRepoError};

/// Installer for tar archives (`.tar.gz`, `.tar.xz`, `.tar.zst`, `.tar`).
/// Safely extracts files into `/opt/unirepo/apps/<package>/` (or `~/.local/share/unirepo/apps/<package>/`)
/// without executing any bundled install scripts.
pub struct TarInstaller;

impl PackageInstaller for TarInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        let archive_name = downloaded_file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive.tar.gz");
        let bytes = fs::read(downloaded_file)?;

        let planned = collect_tar_targets(archive_name, &bytes, &app_dir)?;
        check_file_conflicts(db, &manifest.name, &planned)?;

        if let Err(e) = fs::create_dir_all(&app_dir) {
            if e.kind() == ErrorKind::PermissionDenied {
                return Err(UniRepoError::Permission(app_dir.display().to_string()));
            }
            return Err(e.into());
        }

        let extracted = extract_data_tar(archive_name, &bytes, &app_dir)?;
        info!(
            "Extracted {} files from '{}' into '{}'",
            extracted.len(),
            downloaded_file.display(),
            app_dir.display()
        );

        let exec_path = safe_join(&app_dir, Path::new(&manifest.executable))?;
        #[cfg(unix)]
        if exec_path.exists() {
            let mut perms = fs::metadata(&exec_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&exec_path, perms)?;
        }

        let mut installed_files: Vec<String> = extracted
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        let bin_link = link_executable(&manifest.name, &exec_path, &ctx.bin_dir, db)?;
        installed_files.push(bin_link.to_string_lossy().into_owned());

        let desktop_files = integrate_desktop_entry(manifest, &exec_path, &ctx.desktop_paths)?;
        for df in desktop_files {
            installed_files.push(df.to_string_lossy().into_owned());
        }

        Ok(InstallOutcome {
            installed_files,
            dependencies: manifest.dependencies.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::DesktopPaths;
    use crate::package::PackageFormat;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tempfile::TempDir;

    #[test]
    fn installs_tar_gz_into_isolated_app_dir() {
        let tmp = TempDir::new().unwrap();
        let tar_path = tmp.path().join("demo.tar.gz");
        {
            let f = fs::File::create(&tar_path).unwrap();
            let gz = GzEncoder::new(f, Compression::default());
            let mut tar = tar::Builder::new(gz);
            let bin = b"#!/bin/sh\necho hello\n";
            let mut header = tar::Header::new_gnu();
            header.set_path("DemoApp").unwrap();
            header.set_size(bin.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append(&header, &bin[..]).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }

        let ctx = InstallContext {
            apps_base_dir: tmp.path().join("apps"),
            bin_dir: tmp.path().join("bin"),
            downloads_dir: tmp.path().join("downloads"),
            desktop_paths: DesktopPaths {
                applications_dir: tmp.path().join("applications"),
                icons_dir: tmp.path().join("icons"),
            },
            source_repo: "test-repo".into(),
        };

        let manifest = PackageManifest {
            name: "demo".into(),
            version: "1.0.0".into(),
            description: "Demo tar.gz".into(),
            maintainer: "UniRepo <dev@unirepo.org>".into(),
            architecture: "x86_64".into(),
            format: PackageFormat::Tar,
            download_url: "https://example.org/demo.tar.gz".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            dependencies: vec![],
            homepage: None,
            license: None,
            executable: "DemoApp".into(),
            desktop_entry: None,
            icon_url: None,
            install_notes: None,
            install_args: vec![],
            optional_components: vec![],
        };

        let db = Database::open_in_memory().unwrap();
        let outcome = TarInstaller.install(&manifest, &tar_path, &ctx, &db).unwrap();

        assert!(ctx.apps_base_dir.join("demo/DemoApp").exists());
        assert!(ctx.bin_dir.join("demo").exists());
        assert_eq!(outcome.installed_files.len(), 3);
    }
}
