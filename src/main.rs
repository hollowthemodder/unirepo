mod cli;
mod database;
mod desktop;
mod installer;
mod package;
mod remover;
mod repository;
mod security;
mod updater;
mod utils;

use std::path::PathBuf;
use std::process;

use clap::Parser;
use log::{debug, error, info};

use crate::cli::{Cli, Command};
use crate::database::Database;
use crate::desktop::DesktopPaths;
use crate::installer::InstallContext;
use crate::repository::sync::sync_repository;
use crate::repository::RepositoryReader;
use crate::utils::{
    default_apps_dir, default_bin_dir, default_db_path, default_repo_dir, default_repo_url,
    downloads_dir, Result, UniRepoError,
};

fn resolve_repo_dir(cli_repo: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = cli_repo {
        return dir;
    }
    if let Ok(env_dir) = std::env::var("UNIREPO_REPO_DIR") {
        if !env_dir.is_empty() {
            return PathBuf::from(env_dir);
        }
    }
    let cached = default_repo_dir();
    if cached.join("index.json").exists() {
        return cached;
    }
    let local_sample = PathBuf::from("repository");
    if local_sample.join("index.json").exists() {
        return local_sample;
    }
    let bundled = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/repository"));
    if bundled.join("index.json").exists() {
        return bundled;
    }
    cached
}

fn resolve_bin_dir(cli_bin_dir: Option<PathBuf>, user_bin: bool) -> PathBuf {
    if let Some(dir) = cli_bin_dir {
        return dir;
    }
    if user_bin || std::env::var("UNIREPO_USER_BIN").as_deref() == Ok("1") {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".local/bin");
            }
        }
    }
    default_bin_dir()
}

fn resolve_sync_dest_dir(cli_repo: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = cli_repo {
        return dir;
    }
    if let Ok(env_dir) = std::env::var("UNIREPO_REPO_DIR") {
        if !env_dir.is_empty() {
            return PathBuf::from(env_dir);
        }
    }
    default_repo_dir()
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let sync_dir = resolve_sync_dest_dir(cli.repo_dir.clone());
    let repo_dir = resolve_repo_dir(cli.repo_dir.clone());
    let repo_url = cli.repo_url.clone().unwrap_or_else(default_repo_url);
    let db_path = cli.db_path.clone().unwrap_or_else(default_db_path);
    let apps_base_dir = cli.apps_dir.clone().unwrap_or_else(default_apps_dir);
    let bin_dir = resolve_bin_dir(cli.bin_dir.clone(), cli.user_bin);
    let noconfirm = cli.noconfirm;
    let command = cli.into_command()?;

    debug!("Using repository directory: {}", repo_dir.display());
    debug!("Using database path: {}", db_path.display());

    match command {
        Command::SyncSearch { query } => {
            let repo = RepositoryReader::open(&repo_dir)?;
            let db = Database::open(&db_path).ok();
            let matches = if query.is_empty() {
                repo.index().packages.iter().collect()
            } else {
                repo.search(&query)
            };
            if matches.is_empty() {
                println!("No packages matching '{query}' found.");
            } else {
                print_repo_entries(repo.index().name.as_str(), &matches, db.as_ref());
            }
        }
        Command::SyncList => {
            let repo = RepositoryReader::open(&repo_dir)?;
            let db = Database::open(&db_path).ok();
            let mut entries: Vec<_> = repo.index().packages.iter().collect();
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            print_repo_entries(repo.index().name.as_str(), &entries, db.as_ref());
            println!("\n:: {} packages available.", entries.len());
        }
        Command::SyncClean => {
            let dl = downloads_dir();
            if !dl.exists() {
                println!("Cache directory is already empty.");
            } else {
                let mut count = 0usize;
                let mut freed = 0u64;
                for entry in std::fs::read_dir(&dl)? {
                    let entry = entry?;
                    let meta = entry.metadata()?;
                    if meta.is_file() {
                        freed += meta.len();
                        std::fs::remove_file(entry.path())?;
                        count += 1;
                    }
                }
                println!(
                    ":: Cleaned {} cached archive(s) ({:.2} MiB freed).",
                    count,
                    freed as f64 / (1024.0 * 1024.0)
                );
            }
        }
        Command::SyncInfo { packages } => {
            let repo = RepositoryReader::open(&repo_dir)?;
            for pkg_name in packages {
                let manifest = repo.load_manifest(&pkg_name)?;
                print!("{manifest}");
            }
        }
        Command::SyncInstall { refresh, packages } => {
            let active_repo = if refresh {
                let idx = sync_repository(&repo_url, &sync_dir)?;
                println!(
                    "Synchronized '{}' ({} packages).",
                    idx.name,
                    idx.packages.len()
                );
                &sync_dir
            } else {
                &repo_dir
            };
            let repo = RepositoryReader::open(active_repo)?;
            let mut db = Database::open(&db_path)?;
            let ctx = InstallContext {
                apps_base_dir,
                bin_dir: bin_dir.clone(),
                downloads_dir: downloads_dir(),
                desktop_paths: DesktopPaths::resolve(),
                source_repo: repo.index().name.clone(),
            };
            installer::install_packages(&packages, &repo, &mut db, &ctx, noconfirm)?;
        }
        Command::SyncUpgrade { refresh, packages } => {
            let mut db = Database::open(&db_path)?;
            let active_repo = if refresh { &sync_dir } else { &repo_dir };
            let source_repo = if !refresh {
                RepositoryReader::open(active_repo)
                    .map(|r| r.index().name.clone())
                    .unwrap_or_else(|_| "unirepo".to_string())
            } else {
                "unirepo".to_string()
            };
            let ctx = InstallContext {
                apps_base_dir,
                bin_dir,
                downloads_dir: downloads_dir(),
                desktop_paths: DesktopPaths::resolve(),
                source_repo,
            };
            updater::sync_and_upgrade(
                refresh,
                &packages,
                &repo_url,
                active_repo,
                &mut db,
                &ctx,
                noconfirm,
            )?;
        }
        Command::SyncRefresh => {
            let idx = sync_repository(&repo_url, &sync_dir)?;
            println!(
                "Synchronized repository '{}' ({} packages) into '{}'.",
                idx.name,
                idx.packages.len(),
                sync_dir.display()
            );
        }
        Command::Remove {
            packages,
            recursive,
            nosave,
        } => {
            let mut db = Database::open(&db_path)?;
            remover::remove_packages(
                &packages,
                &mut db,
                &apps_base_dir,
                recursive,
                nosave,
                noconfirm,
            )?;
        }
        Command::QueryListInstalled => {
            let db = Database::open(&db_path)?;
            let installed = db.list_packages()?;
            if installed.is_empty() {
                info!("No packages installed.");
            } else {
                for pkg in installed {
                    println!("{} {} [{}]", pkg.name, pkg.version, pkg.format);
                }
            }
        }
        Command::QueryInfo { packages } => {
            let db = Database::open(&db_path)?;
            for pkg_name in packages {
                match db.get_package(&pkg_name)? {
                    Some(pkg) => {
                        let deps = db.get_package_dependencies(&pkg_name)?;
                        println!("Name            : {}", pkg.name);
                        println!("Version         : {}", pkg.version);
                        println!("Format          : {}", pkg.format);
                        println!("Source Repo     : {}", pkg.source_repo);
                        println!("Installed At    : {}", pkg.installed_at);
                        println!("SHA256          : {}", pkg.sha256);
                        println!(
                            "Dependencies    : {}",
                            if deps.is_empty() {
                                "None".to_string()
                            } else {
                                deps.join(", ")
                            }
                        );
                    }
                    None => return Err(UniRepoError::PackageNotFound(pkg_name)),
                }
            }
        }
        Command::QueryFiles { packages } => {
            let db = Database::open(&db_path)?;
            for pkg_name in packages {
                if db.get_package(&pkg_name)?.is_none() {
                    return Err(UniRepoError::PackageNotFound(pkg_name));
                }
                let files = db.get_package_files(&pkg_name)?;
                for file in files {
                    println!("{pkg_name} {file}");
                }
            }
        }
    }

    Ok(())
}

fn print_repo_entries(
    repo_name: &str,
    entries: &[&crate::repository::IndexEntry],
    db: Option<&Database>,
) {
    use std::io::IsTerminal;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    for entry in entries {
        let installed_tag = db
            .and_then(|d| d.get_package(&entry.name).ok().flatten())
            .map(|p| {
                if p.version == entry.version {
                    if color {
                        " \x1b[1;32m[installed]\x1b[0m".to_string()
                    } else {
                        " [installed]".to_string()
                    }
                } else if color {
                    format!(" \x1b[1;33m[installed: {}]\x1b[0m", p.version)
                } else {
                    format!(" [installed: {}]", p.version)
                }
            })
            .unwrap_or_default();
        if color {
            println!(
                "\x1b[1;36m{}/\x1b[1;37m{}\x1b[0m \x1b[1;32m{}\x1b[0m ({} / {}){}\n    {}",
                repo_name,
                entry.name,
                entry.version,
                entry.format,
                entry.architecture,
                installed_tag,
                entry.description
            );
        } else {
            println!(
                "{}/{} {} ({} / {}){}\n    {}",
                repo_name,
                entry.name,
                entry.version,
                entry.format,
                entry.architecture,
                installed_tag,
                entry.description
            );
        }
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    if let Err(err) = run() {
        error!("{err}");
        eprintln!("error: {err}");
        process::exit(1);
    }
}
