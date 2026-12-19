use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use log::{debug, info, warn};

use crate::database::Database;
use crate::installer::flatpak::uninstall_flatpak;
use crate::package::PackageFormat;
use crate::utils::{confirm_action, Result, UniRepoError};

/// Removes installed packages by deleting only files explicitly tracked in SQLite.
/// Never uses unrestricted recursive deletion.
pub fn remove_packages(
    packages: &[String],
    db: &mut Database,
    apps_base_dir: &Path,
    noconfirm: bool,
) -> Result<()> {
    let mut plan = Vec::with_capacity(packages.len());
    for name in packages {
        let pkg = db
            .get_package(name)?
            .ok_or_else(|| UniRepoError::PackageNotFound(name.clone()))?;
        let files = db.get_package_files(name)?;
        plan.push((pkg, files));
    }

    let pkg_list: Vec<String> = plan
        .iter()
        .map(|(pkg, _)| format!("{}-{}", pkg.name, pkg.version))
        .collect();
    println!("\nPackages ({}) {}\n", plan.len(), pkg_list.join("  "));

    if !confirm_action(":: Do you want to remove these packages?", noconfirm)? {
        return Err(UniRepoError::Cancelled);
    }

    println!(":: Processing package changes...");
    let total = plan.len();
    for (idx, (pkg, files)) in plan.into_iter().enumerate() {
        use std::io::Write;
        let label = format!("({}/{}) removing {}", idx + 1, total, pkg.name);
        print!("\r{label:<36} [------------------------]   0%");
        let _ = std::io::stdout().flush();
        if pkg.format == PackageFormat::Flatpak {
            uninstall_flatpak(&pkg.downloaded_file)?;
        }
        remove_single(&pkg.name, &files, db, apps_base_dir)?;
        println!("\r{label:<36} [########################] 100%");
    }

    Ok(())
}

/// Removes a single package's tracked files, cleans empty directories inside its app folder,
/// and deletes its database record.
pub fn remove_single(
    package_name: &str,
    tracked_files: &[String],
    db: &mut Database,
    apps_base_dir: &Path,
) -> Result<()> {
    let app_root = apps_base_dir.join(package_name);
    let mut candidate_dirs = BTreeSet::new();

    for file_str in tracked_files {
        let path = PathBuf::from(file_str);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                if let Err(e) = fs::remove_file(&path) {
                    if e.kind() == ErrorKind::PermissionDenied {
                        let needs_prompt = !std::process::Command::new("sudo")
                            .args(["-n", "true"])
                            .output()
                            .map(|o| o.status.success())
                            .unwrap_or(false);
                        if needs_prompt {
                            println!();
                        }
                        let status = std::process::Command::new("sudo")
                            .args(["rm", "-f"])
                            .arg(&path)
                            .status()?;
                        if !status.success() {
                            return Err(UniRepoError::Permission(path.display().to_string()));
                        }
                    } else {
                        return Err(e.into());
                    }
                }
                debug!("Removed tracked file '{}'", path.display());
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                warn!("Tracked file '{}' was already missing", path.display());
            }
            Err(e) => return Err(e.into()),
        }

        // Collect parent directories strictly inside `app_root` for bottom-up empty cleanup.
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir.starts_with(&app_root) {
                candidate_dirs.insert(dir.to_path_buf());
            } else {
                break;
            }
            cur = dir.parent();
        }
    }

    // Remove deepest directories first using `remove_dir` (only succeeds if empty).
    for dir in candidate_dirs.into_iter().rev() {
        match fs::remove_dir(&dir) {
            Ok(()) => debug!("Removed empty directory '{}'", dir.display()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => {
                debug!("Keeping non-empty directory '{}'", dir.display());
            }
            Err(e) => warn!("Could not remove directory '{}': {e}", dir.display()),
        }
    }

    db.remove_package(package_name)?;
    info!("Removed package '{package_name}'");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::InstalledPackage;
    use crate::package::PackageFormat;
    use tempfile::TempDir;

    #[test]
    fn removes_only_tracked_files_and_cleans_empty_app_dirs() {
        let tmp = TempDir::new().unwrap();
        let apps_base = tmp.path().join("apps");
        let app_dir = apps_base.join("demo");
        let bin_dir = app_dir.join("usr/bin");
        fs::create_dir_all(&bin_dir).unwrap();

        let tracked_bin = bin_dir.join("demo");
        let untracked_file = app_dir.join("user-config.json");
        let desktop_file = tmp.path().join("unirepo-demo.desktop");
        fs::write(&tracked_bin, b"binary").unwrap();
        fs::write(&untracked_file, b"{}").unwrap();
        fs::write(&desktop_file, b"[Desktop Entry]").unwrap();

        let mut db = Database::open_in_memory().unwrap();
        let pkg = InstalledPackage {
            name: "demo".into(),
            version: "1.0.0".into(),
            installed_at: "unix:1".into(),
            source_repo: "test".into(),
            downloaded_file: "/tmp/demo.deb".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            format: PackageFormat::Deb,
        };
        let files = vec![
            tracked_bin.to_string_lossy().into_owned(),
            desktop_file.to_string_lossy().into_owned(),
        ];
        db.record_install(&pkg, &files, &[]).unwrap();

        remove_packages(&["demo".into()], &mut db, &apps_base, true).unwrap();

        assert!(!tracked_bin.exists());
        assert!(!desktop_file.exists());
        // Empty usr/bin and usr are cleaned up, but untracked user-config.json & app_dir remain untouched
        assert!(!bin_dir.exists());
        assert!(untracked_file.exists());
        assert!(db.get_package("demo").unwrap().is_none());
    }

    #[test]
    fn remove_missing_package_returns_not_found() {
        let tmp = TempDir::new().unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let err = remove_packages(&["nope".into()], &mut db, tmp.path(), true).unwrap_err();
        assert!(matches!(err, UniRepoError::PackageNotFound(_)));
    }
}
