use std::collections::HashSet;
use std::fs;
use std::path::Path;

use log::{debug, info, warn};

use crate::database::Database;
use crate::installer::{install_single, InstallContext};
use crate::repository::sync::sync_repository;
use crate::repository::RepositoryReader;
use crate::utils::{confirm_action, Result, UniRepoError};

/// Synchronizes the repository (when `refresh` is true) and upgrades installed packages
/// that have newer versions available in the repository.
pub fn sync_and_upgrade(
    refresh: bool,
    packages: &[String],
    repo_url: &str,
    repo_dir: &Path,
    db: &mut Database,
    ctx: &InstallContext,
    noconfirm: bool,
) -> Result<()> {
    if refresh {
        let idx = sync_repository(repo_url, repo_dir)?;
        println!(
            "Synchronized '{}' ({} packages).",
            idx.name,
            idx.packages.len()
        );
    }

    let repo = RepositoryReader::open(repo_dir)?;
    let installed = if packages.is_empty() {
        db.list_packages()?
    } else {
        let mut selected = Vec::with_capacity(packages.len());
        for name in packages {
            let pkg = db
                .get_package(name)?
                .ok_or_else(|| UniRepoError::PackageNotFound(name.clone()))?;
            selected.push(pkg);
        }
        selected
    };

    if installed.is_empty() {
        println!("No packages installed. There is nothing to do.");
        return Ok(());
    }

    let mut upgrades = Vec::new();
    for pkg in installed {
        let Some(entry) = repo
            .index()
            .packages
            .iter()
            .find(|e| e.name == pkg.name)
        else {
            debug!("Installed package '{}' not found in repository index", pkg.name);
            continue;
        };

        if is_newer_version(&pkg.version, &entry.version) {
            let manifest = repo.load_manifest(&pkg.name)?;
            upgrades.push((pkg, manifest));
        }
    }

    if upgrades.is_empty() {
        println!("All packages are up to date. There is nothing to do.");
        return Ok(());
    }

    println!("Packages to upgrade ({}):", upgrades.len());
    for (old_pkg, new_manifest) in &upgrades {
        println!(
            "  {}: {} -> {}",
            old_pkg.name, old_pkg.version, new_manifest.version
        );
    }

    if !confirm_action("Proceed with system upgrade?", noconfirm)? {
        return Err(UniRepoError::Cancelled);
    }

    for (old_pkg, new_manifest) in upgrades {
        let old_files = db.get_package_files(&old_pkg.name)?;
        let new_files = install_single(&new_manifest, db, ctx)?;
        cleanup_stale_files(&old_files, &new_files);
        info!(
            "Upgraded '{}' from {} to {}",
            old_pkg.name, old_pkg.version, new_manifest.version
        );
    }

    Ok(())
}

/// Compares dot-separated numeric version components, falling back to inequality if non-numeric.
pub fn is_newer_version(installed: &str, candidate: &str) -> bool {
    if installed == candidate {
        return false;
    }

    let parse_parts = |v: &str| -> Option<Vec<u64>> {
        v.trim_start_matches('v')
            .split('.')
            .map(|p| p.parse::<u64>().ok())
            .collect()
    };

    match (parse_parts(installed), parse_parts(candidate)) {
        (Some(a), Some(b)) => {
            let len = a.len().max(b.len());
            for i in 0..len {
                let av = *a.get(i).unwrap_or(&0);
                let bv = *b.get(i).unwrap_or(&0);
                if bv != av {
                    return bv > av;
                }
            }
            false
        }
        _ => candidate != installed,
    }
}

fn cleanup_stale_files(old_files: &[String], new_files: &[String]) {
    let keep: HashSet<&str> = new_files.iter().map(String::as_str).collect();
    for old in old_files {
        if !keep.contains(old.as_str()) {
            let path = Path::new(old);
            if path.exists() {
                if let Err(e) = fs::remove_file(path) {
                    warn!("Failed to remove stale file '{}': {e}", path.display());
                } else {
                    debug!("Removed stale file '{}'", path.display());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert!(is_newer_version("7.0.14", "7.0.15"));
        assert!(is_newer_version("1.0", "1.0.1"));
        assert!(!is_newer_version("7.0.15", "7.0.14"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
    }
}
