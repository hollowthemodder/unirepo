use std::fs::{self, File};
use std::io::{ErrorKind, Read};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use log::info;
use zip::ZipArchive;

use crate::database::Database;
use crate::desktop::integrate_desktop_entry;
use crate::installer::{link_executable, InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::security::{check_file_conflicts, safe_join};
use crate::utils::{Result, UniRepoError};

/// Installer for AppImage packages.
/// Places the verified AppImage into `/opt/unirepo/apps/<package>/`, marks it executable,
/// and integrates `.desktop` / icon files without ever executing the AppImage.
pub struct AppImageInstaller;

impl PackageInstaller for AppImageInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        let exec_path = safe_join(&app_dir, Path::new(&manifest.executable))?;

        check_file_conflicts(db, &manifest.name, std::slice::from_ref(&exec_path))?;

        if let Err(e) = fs::create_dir_all(&app_dir) {
            if e.kind() == ErrorKind::PermissionDenied {
                return Err(UniRepoError::Permission(app_dir.display().to_string()));
            }
            return Err(e.into());
        }

        if is_zip_archive(downloaded_file)? {
            extract_appimage_from_zip(downloaded_file, &manifest.executable, &exec_path)?;
        } else if let Err(e) = fs::copy(downloaded_file, &exec_path) {
            if e.kind() == ErrorKind::PermissionDenied {
                return Err(UniRepoError::Permission(exec_path.display().to_string()));
            }
            return Err(e.into());
        }

        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&exec_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&exec_path, perms)?;
        }

        info!("Installed AppImage binary to '{}'", exec_path.display());

        let mut installed_files = vec![exec_path.to_string_lossy().into_owned()];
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

fn is_zip_archive(path: &Path) -> Result<bool> {
    let mut f = File::open(path)?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic)?;
    Ok(n == 4 && magic == [0x50, 0x4b, 0x03, 0x04])
}

fn extract_appimage_from_zip(zip_path: &Path, expected_exec: &str, dest_path: &Path) -> Result<()> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| UniRepoError::Archive(format!("Failed opening zip archive: {e}")))?;

    let mut target_index = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| UniRepoError::Archive(format!("Failed reading zip entry: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name();
        if name == expected_exec || name.ends_with(&format!("/{expected_exec}")) {
            target_index = Some(i);
            break;
        }
        if target_index.is_none() && name.to_ascii_lowercase().ends_with(".appimage") {
            target_index = Some(i);
        }
    }

    let idx = target_index.ok_or_else(|| {
        UniRepoError::Archive(format!(
            "No AppImage executable ('{expected_exec}') found inside '{}'",
            zip_path.display()
        ))
    })?;

    let mut entry = archive
        .by_index(idx)
        .map_err(|e| UniRepoError::Archive(format!("Failed extracting zip entry: {e}")))?;
    let mut out = File::create(dest_path).map_err(|e| {
        if e.kind() == ErrorKind::PermissionDenied {
            UniRepoError::Permission(dest_path.display().to_string())
        } else {
            e.into()
        }
    })?;
    std::io::copy(&mut entry, &mut out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::DesktopPaths;
    use crate::package::PackageFormat;
    use tempfile::TempDir;

    #[test]
    fn installs_appimage_and_sets_executable_bit() {
        let tmp = TempDir::new().unwrap();
        let downloaded = tmp.path().join("demo.AppImage");
        fs::write(&downloaded, b"#!/bin/sh\necho hi\n").unwrap();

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
            description: "Demo AppImage".into(),
            maintainer: "UniRepo <dev@unirepo.org>".into(),
            architecture: "x86_64".into(),
            format: PackageFormat::AppImage,
            download_url: "https://example.org/demo.AppImage".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            dependencies: vec!["fuse3".into()],
            homepage: None,
            license: None,
            executable: "demo.AppImage".into(),
            desktop_entry: None,
            icon_url: None,
            install_notes: None,
            install_args: vec![],
            optional_components: vec![],
        };

        let db = Database::open_in_memory().unwrap();
        let outcome = AppImageInstaller
            .install(&manifest, &downloaded, &ctx, &db)
            .unwrap();

        let installed_bin = ctx.apps_base_dir.join("demo/demo.AppImage");
        assert!(installed_bin.exists());
        let mode = fs::metadata(&installed_bin).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0);
        assert!(ctx.bin_dir.join("demo").exists());
        assert_eq!(outcome.installed_files.len(), 3); // binary + bin symlink + .desktop
    }

    #[test]
    fn extracts_appimage_from_zip_archive() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = TempDir::new().unwrap();
        let zip_path = tmp.path().join("demo.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("Demo-1.0.AppImage", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"#!/bin/sh\necho zip-appimage\n").unwrap();
            zw.finish().unwrap();
        }

        let dest = tmp.path().join("out.AppImage");
        extract_appimage_from_zip(&zip_path, "Demo-1.0.AppImage", &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"#!/bin/sh\necho zip-appimage\n");
    }
}
