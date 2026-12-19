use std::path::PathBuf;

use clap::{ArgAction, Args, Parser};

use crate::utils::{Result, UniRepoError};

/// UniRepo - A universal, cross-distribution Linux package manager.
#[derive(Debug, Parser)]
#[command(
    name = "unirepo",
    version,
    about = "A universal, cross-distribution Linux package manager for AppImage and DEB packages.",
    long_about = "UniRepo is an AUR-inspired, community-driven package manager that allows you to \
                  install, update, search, and remove AppImage and DEB applications across virtually \
                  any Linux distribution."
)]
pub struct Cli {
    #[command(flatten)]
    pub operation: OperationFlags,

    /// Search repositories for matching packages (with -S)
    #[arg(short = 's', long = "search", action = ArgAction::SetTrue)]
    pub search: bool,

    /// Display detailed package information (with -S or -Q)
    #[arg(short = 'i', long = "info", action = ArgAction::SetTrue)]
    pub info: bool,

    /// List files owned by an installed package (with -Q), or all repo packages (with -S)
    #[arg(short = 'l', long = "list", action = ArgAction::SetTrue)]
    pub list: bool,

    /// Refresh repository metadata from upstream (with -S)
    #[arg(short = 'y', long = "refresh", action = ArgAction::SetTrue)]
    pub refresh: bool,

    /// Upgrade all installed packages (with -S)
    #[arg(short = 'u', long = "sysupgrade", action = ArgAction::SetTrue)]
    pub sysupgrade: bool,

    /// Clean cached package downloads (with -S)
    #[arg(short = 'c', long = "clean", action = ArgAction::SetTrue)]
    pub clean: bool,

    /// Remove cached downloads and configuration files (with -R)
    #[arg(short = 'n', long = "nosave", action = ArgAction::SetTrue)]
    pub nosave: bool,

    /// Override the local repository directory
    #[arg(long = "repo", value_name = "DIR")]
    pub repo_dir: Option<PathBuf>,

    /// Override the upstream repository base URL (used by -Sy)
    #[arg(long = "repo-url", value_name = "URL")]
    pub repo_url: Option<String>,

    /// Override the local SQLite database path
    #[arg(long = "db", value_name = "FILE")]
    pub db_path: Option<PathBuf>,

    /// Override the application installation base directory (default: /opt/unirepo/apps)
    #[arg(long = "apps-dir", value_name = "DIR")]
    pub apps_dir: Option<PathBuf>,

    /// Override the CLI symlink directory (default: /usr/local/bin)
    #[arg(long = "bin-dir", value_name = "DIR")]
    pub bin_dir: Option<PathBuf>,

    /// Install CLI symlinks into ~/.local/bin instead of /usr/local/bin (avoids sudo)
    #[arg(long = "user-bin", action = ArgAction::SetTrue)]
    pub user_bin: bool,

    /// Skip interactive confirmation prompts
    #[arg(long = "noconfirm", action = ArgAction::SetTrue)]
    pub noconfirm: bool,

    /// Package names or search query terms
    #[arg(value_name = "TARGET")]
    pub targets: Vec<String>,
}

/// Primary mutually exclusive operation flags (`-S`, `-R`, `-Q`).
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct OperationFlags {
    /// Synchronize/install/search repository packages
    #[arg(short = 'S', long = "sync", action = ArgAction::SetTrue)]
    pub sync: bool,

    /// Remove installed packages
    #[arg(short = 'R', long = "remove", action = ArgAction::SetTrue)]
    pub remove: bool,

    /// Query the local installed package database
    #[arg(short = 'Q', long = "query", action = ArgAction::SetTrue)]
    pub query: bool,
}

/// Resolved, validated UniRepo command ready for execution.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `-S <package...>` (optionally with `-y` refresh)
    SyncInstall {
        refresh: bool,
        packages: Vec<String>,
    },
    /// `-Ss [query...]`
    SyncSearch { query: String },
    /// `-Sl`
    SyncList,
    /// `-Sc`
    SyncClean,
    /// `-Si <package...>`
    SyncInfo { packages: Vec<String> },
    /// `-Syu`
    SyncUpgrade {
        refresh: bool,
        packages: Vec<String>,
    },
    /// `-Sy`
    SyncRefresh,
    /// `-R <package...>` (with optional `-n` nosave and `-s` recursive)
    Remove {
        packages: Vec<String>,
        recursive: bool,
        nosave: bool,
    },
    /// `-Q`
    QueryListInstalled,
    /// `-Qi <package...>`
    QueryInfo { packages: Vec<String> },
    /// `-Ql <package...>`
    QueryFiles { packages: Vec<String> },
}

impl Cli {
    /// Validates flag combinations and converts parsed CLI arguments into a [`Command`].
    pub fn into_command(self) -> Result<Command> {
        if self.operation.sync {
            if self.clean {
                return Ok(Command::SyncClean);
            }
            if self.list {
                return Ok(Command::SyncList);
            }
            if self.search {
                return Ok(Command::SyncSearch {
                    query: self.targets.join(" "),
                });
            }
            if self.info {
                if self.targets.is_empty() {
                    return Err(UniRepoError::Cli(
                        "Info (-Si) requires at least one package name".into(),
                    ));
                }
                return Ok(Command::SyncInfo {
                    packages: self.targets,
                });
            }
            if self.sysupgrade {
                return Ok(Command::SyncUpgrade {
                    refresh: self.refresh,
                    packages: self.targets,
                });
            }
            if self.refresh && self.targets.is_empty() {
                return Ok(Command::SyncRefresh);
            }
            if self.targets.is_empty() {
                return Err(UniRepoError::Cli(
                    "Sync (-S) requires a package name or modifier (-Ss, -Si, -Syu)".into(),
                ));
            }
            return Ok(Command::SyncInstall {
                refresh: self.refresh,
                packages: self.targets,
            });
        }

        if self.operation.remove {
            if self.info || self.list || self.refresh || self.sysupgrade || self.clean {
                return Err(UniRepoError::Cli(
                    "Remove (-R) only accepts -n/--nosave and -s/--recursive".into(),
                ));
            }
            if self.targets.is_empty() {
                return Err(UniRepoError::Cli(
                    "Remove (-R) requires at least one package name".into(),
                ));
            }
            return Ok(Command::Remove {
                packages: self.targets,
                recursive: self.search,
                nosave: self.nosave,
            });
        }

        if self.operation.query {
            if self.search || self.refresh || self.sysupgrade {
                return Err(UniRepoError::Cli(
                    "Query (-Q) does not accept -s, -y, or -u".into(),
                ));
            }
            if self.info && self.list {
                return Err(UniRepoError::Cli(
                    "Cannot combine -i/--info and -l/--list with -Q/--query".into(),
                ));
            }
            if self.info {
                if self.targets.is_empty() {
                    return Err(UniRepoError::Cli(
                        "Query info (-Qi) requires at least one package name".into(),
                    ));
                }
                return Ok(Command::QueryInfo {
                    packages: self.targets,
                });
            }
            if self.list {
                if self.targets.is_empty() {
                    return Err(UniRepoError::Cli(
                        "Query files (-Ql) requires at least one package name".into(),
                    ));
                }
                return Ok(Command::QueryFiles {
                    packages: self.targets,
                });
            }
            return Ok(Command::QueryListInstalled);
        }

        Err(UniRepoError::Cli("No operation specified".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command> {
        let cli = Cli::try_parse_from(args).map_err(|e| UniRepoError::Cli(e.to_string()))?;
        cli.into_command()
    }

    #[test]
    fn parse_sync_search_short_and_long() {
        assert_eq!(
            parse(&["unirepo", "-Ss", "stacher"]).unwrap(),
            Command::SyncSearch {
                query: "stacher".into()
            }
        );
        assert_eq!(
            parse(&["unirepo", "--sync", "--search", "stacher"]).unwrap(),
            Command::SyncSearch {
                query: "stacher".into()
            }
        );
    }

    #[test]
    fn parse_sync_info_short_and_long() {
        assert_eq!(
            parse(&["unirepo", "-Si", "stacher"]).unwrap(),
            Command::SyncInfo {
                packages: vec!["stacher".into()]
            }
        );
        assert_eq!(
            parse(&["unirepo", "--sync", "--info", "stacher"]).unwrap(),
            Command::SyncInfo {
                packages: vec!["stacher".into()]
            }
        );
    }

    #[test]
    fn parse_sync_upgrade() {
        assert_eq!(
            parse(&["unirepo", "-Syu"]).unwrap(),
            Command::SyncUpgrade {
                refresh: true,
                packages: vec![]
            }
        );
    }

    #[test]
    fn parse_install_and_remove() {
        assert_eq!(
            parse(&["unirepo", "-S", "spotiflac"]).unwrap(),
            Command::SyncInstall {
                refresh: false,
                packages: vec!["spotiflac".into()]
            }
        );
        assert_eq!(
            parse(&["unirepo", "-Sy", "spotiflac"]).unwrap(),
            Command::SyncInstall {
                refresh: true,
                packages: vec!["spotiflac".into()]
            }
        );
        assert_eq!(
            parse(&["unirepo", "-Sy"]).unwrap(),
            Command::SyncRefresh
        );
        assert_eq!(
            parse(&["unirepo", "-R", "spotiflac"]).unwrap(),
            Command::Remove {
                packages: vec!["spotiflac".into()],
                recursive: false,
                nosave: false,
            }
        );
        assert_eq!(
            parse(&["unirepo", "-Rns", "libreoffice"]).unwrap(),
            Command::Remove {
                packages: vec!["libreoffice".into()],
                recursive: true,
                nosave: true,
            }
        );
    }

    #[test]
    fn parse_query_variants() {
        assert_eq!(
            parse(&["unirepo", "-Q"]).unwrap(),
            Command::QueryListInstalled
        );
        assert_eq!(
            parse(&["unirepo", "-Qi", "stacher"]).unwrap(),
            Command::QueryInfo {
                packages: vec!["stacher".into()]
            }
        );
        assert_eq!(
            parse(&["unirepo", "-Ql", "stacher"]).unwrap(),
            Command::QueryFiles {
                packages: vec!["stacher".into()]
            }
        );
    }

    #[test]
    fn reject_invalid_combinations() {
        assert!(parse(&["unirepo", "-Si"]).is_err());
        assert!(parse(&["unirepo", "-R"]).is_err());
        assert!(parse(&["unirepo", "-Qil", "foo"]).is_err());
    }

    #[test]
    fn parse_sync_list_and_empty_search() {
        assert_eq!(parse(&["unirepo", "-Sl"]).unwrap(), Command::SyncList);
        assert_eq!(
            parse(&["unirepo", "--sync", "--list"]).unwrap(),
            Command::SyncList
        );
        assert_eq!(
            parse(&["unirepo", "-Ss"]).unwrap(),
            Command::SyncSearch {
                query: String::new()
            }
        );
    }
}
