use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use log::{debug, info, warn};

use crate::database::Database;
use crate::desktop::{refresh_desktop_caches, DesktopPaths};
use crate::installer::flatpak::uninstall_flatpak;
use crate::installer::msi::uninstall_msi;
use crate::installer::winget::uninstall_winget;
use crate::package::PackageFormat;
use crate::utils::{
    confirm_action, print_done_banner, print_section, print_step_bar, Result, UniRepoError,
};

/// Removes installed packages by deleting only files explicitly tracked in SQLite.
/// With `recursive` (`-s`), also removes dependent/orphaned UniRepo packages.
/// With `nosave` (`-n`), also deletes cached downloaded archives.
/// Never uses unrestricted recursive deletion.
pub fn remove_packages(
    packages: &[String],
    db: &mut Database,
    apps_base_dir: &Path,
    recursive: bool,
    nosave: bool,
    noconfirm: bool,
) -> Result<()> {
    let remove_start = std::time::Instant::now();
    print_section("Checking packages to remove...");
    let target_names = if recursive {
        expand_recursive_targets(packages, db)?
    } else {
        packages.to_vec()
    };

    let mut plan = Vec::with_capacity(target_names.len());
    for name in &target_names {
        let pkg = db
            .get_package(name)?
            .ok_or_else(|| UniRepoError::PackageNotFound(name.clone()))?;
        let files = db.get_package_files(name)?;
        plan.push((pkg, files));
    }

    println!();
    println!("  {:<22} {:<16} {:<10} {}", "Package", "Version", "Format", "Tracked Files");
    println!("  {}", "─".repeat(66));
    for (pkg, files) in &plan {
        println!(
            "  {:<22} {:<16} {:<10} {}",
            pkg.name,
            pkg.version,
            pkg.format,
            files.len()
        );
    }
    println!();

    if !confirm_action(":: Do you want to remove these packages?", noconfirm)? {
        return Err(UniRepoError::Cancelled);
    }

    print_section("Processing package changes...");
    let total = plan.len();
    for (idx, (pkg, files)) in plan.into_iter().enumerate() {
        print_step_bar(idx + 1, total, "removing", &pkg.name, 0);
        if pkg.format == PackageFormat::Flatpak {
            uninstall_flatpak(&pkg.downloaded_file)?;
        } else if pkg.format == PackageFormat::Winget {
            uninstall_winget(&pkg.downloaded_file)?;
        } else if pkg.format == PackageFormat::Msi {
            uninstall_msi(&pkg.downloaded_file)?;
        }
        remove_single(&pkg.name, &files, db, apps_base_dir)?;
        if nosave && !pkg.downloaded_file.is_empty() {
            let dl_path = Path::new(&pkg.downloaded_file);
            if dl_path.exists() && dl_path.is_file() {
                let _ = fs::remove_file(dl_path);
                debug!("Removed cached download '{}'", dl_path.display());
            }
        }
        print_step_bar(idx + 1, total, "removing", &pkg.name, 100);
        println!();
    }

    refresh_desktop_caches(&DesktopPaths::resolve());
    print_done_banner("Removed", total, remove_start.elapsed());
    Ok(())
}

fn expand_recursive_targets(initial: &[String], db: &Database) -> Result<Vec<String>> {
    let mut to_remove: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for name in initial {
        if db.get_package(name)?.is_none() {
            return Err(UniRepoError::PackageNotFound(name.clone()));
        }
        if seen.insert(name.clone()) {
            to_remove.push(name.clone());
        }
    }

    let all_installed = db.list_packages()?;
    // 1. Add any installed package that depends on a package being removed (e.g. libreoffice-writer -> libreoffice)
    let mut changed = true;
    while changed {
        changed = false;
        for pkg in &all_installed {
            if seen.contains(&pkg.name) {
                continue;
            }
            let deps = db.get_package_dependencies(&pkg.name)?;
            if deps.iter().any(|d| seen.contains(d)) {
                seen.insert(pkg.name.clone());
                // Remove dependents before the base package
                to_remove.insert(0, pkg.name.clone());
                changed = true;
            }
        }
    }

    // 2. Add orphaned UniRepo dependencies of removed packages
    let mut idx = 0;
    while idx < to_remove.len() {
        let cur = to_remove[idx].clone();
        idx += 1;
        for dep in db.get_package_dependencies(&cur)? {
            if seen.contains(&dep) || db.get_package(&dep)?.is_none() {
                continue;
            }
            let needed_by_other = all_installed.iter().any(|other| {
                !seen.contains(&other.name)
                    && db
                        .get_package_dependencies(&other.name)
                        .map(|d| d.contains(&dep))
                        .unwrap_or(false)
            });
            if !needed_by_other {
                seen.insert(dep.clone());
                to_remove.push(dep);
            }
        }
    }

    Ok(to_remove)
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
                    #[cfg(unix)]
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
                    #[cfg(not(unix))]
                    return Err(e.into());
                }
                debug!("Removed tracked file '{}'", path.display());
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                warn!("Tracked file '{}' was already missing", path.display());
            }
            Err(e) => return Err(e.into()),
        }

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

        remove_packages(&["demo".into()], &mut db, &apps_base, false, false, true).unwrap();

        assert!(!tracked_bin.exists());
        assert!(!desktop_file.exists());
        assert!(!bin_dir.exists());
        assert!(untracked_file.exists());
        assert!(db.get_package("demo").unwrap().is_none());
    }

    #[test]
    fn remove_missing_package_returns_not_found() {
        let tmp = TempDir::new().unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let err =
            remove_packages(&["nope".into()], &mut db, tmp.path(), false, false, true).unwrap_err();
        assert!(matches!(err, UniRepoError::PackageNotFound(_)));
    }
}
