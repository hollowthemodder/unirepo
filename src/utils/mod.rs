pub mod error;

use std::env;
use std::path::PathBuf;

pub use error::{Result, UniRepoError};

/// Returns the default local data directory for UniRepo (`~/.local/share/unirepo`).
pub fn data_dir() -> PathBuf {
    if let Ok(xdg_data) = env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            return PathBuf::from(xdg_data).join("unirepo");
        }
    }
    if let Ok(home) = env::var("HOME") {
        return PathBuf::from(home).join(".local/share/unirepo");
    }
    PathBuf::from("/var/lib/unirepo")
}

/// Returns the default local cache directory for UniRepo (`~/.cache/unirepo`).
pub fn cache_dir() -> PathBuf {
    if let Ok(xdg_cache) = env::var("XDG_CACHE_HOME") {
        if !xdg_cache.is_empty() {
            return PathBuf::from(xdg_cache).join("unirepo");
        }
    }
    if let Ok(home) = env::var("HOME") {
        return PathBuf::from(home).join(".cache/unirepo");
    }
    PathBuf::from("/var/cache/unirepo")
}

/// Returns the default SQLite database path.
pub fn default_db_path() -> PathBuf {
    data_dir().join("unirepo.db")
}

/// Returns the default local repository cache path.
pub fn default_repo_dir() -> PathBuf {
    cache_dir().join("repository")
}

/// Returns the default download cache directory (`~/.cache/unirepo/downloads`).
pub fn downloads_dir() -> PathBuf {
    cache_dir().join("downloads")
}

/// Returns the default application installation base directory.
/// Uses `/opt/unirepo/apps` when writable (e.g., running as root or pre-created with user permissions),
/// and falls back to `~/.local/share/unirepo/apps` for non-privileged users.
pub fn default_apps_dir() -> PathBuf {
    if let Ok(dir) = env::var("UNIREPO_APPS_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let system_dir = PathBuf::from("/opt/unirepo/apps");
    if is_dir_or_parent_writable(&system_dir) {
        return system_dir;
    }
    data_dir().join("apps")
}

/// Returns the default `bin` directory for CLI symlinks (`/usr/local/bin`).
pub fn default_bin_dir() -> PathBuf {
    if let Ok(dir) = env::var("UNIREPO_BIN_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    PathBuf::from("/usr/local/bin")
}

fn is_dir_or_parent_writable(path: &std::path::Path) -> bool {
    let probe = if path.exists() {
        path.to_path_buf()
    } else if let Some(parent) = path.parent().filter(|p| p.exists()) {
        parent.to_path_buf()
    } else {
        PathBuf::from("/opt")
    };
    std::fs::metadata(&probe)
        .map(|m| !m.permissions().readonly())
        .and_then(|_| {
            // Actually test write access by creating and removing a probe dir/file?
            // Simpler: check if effective UID is 0 via `env` or `id`, or probe file:
            let test_file = probe.join(".unirepo-write-test");
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&test_file)
            {
                Ok(_) => {
                    let _ = std::fs::remove_file(&test_file);
                    Ok(true)
                }
                Err(_) => Ok(false),
            }
        })
        .unwrap_or(false)
}

/// Returns the default upstream GitHub raw repository URL.
pub fn default_repo_url() -> String {
    if let Ok(url) = env::var("UNIREPO_REPO_URL") {
        if !url.is_empty() {
            return url;
        }
    }
    "https://raw.githubusercontent.com/hollowthemodder/unirepo-repo/main".to_string()
}

/// Returns the current host CPU architecture in Linux convention (`x86_64`, `aarch64`, etc.).
pub fn host_architecture() -> &'static str {
    std::env::consts::ARCH
}

/// Returns an approximate UTC timestamp string (seconds since UNIX epoch) without extra deps.
pub fn current_timestamp_utc() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix:{secs}")
}

/// Detects the host Linux distribution ID from `/etc/os-release` (e.g., `arch`, `debian`, `ubuntu`, `fedora`).
pub fn detect_distro_id() -> Option<String> {
    let content = std::fs::read_to_string("/etc/os-release").ok()?;
    for line in content.lines() {
        if let Some(val) = line.strip_prefix("ID=") {
            return Some(val.trim_matches('"').to_ascii_lowercase());
        }
    }
    None
}

/// Prompts the user for `[Y/n]` confirmation unless `noconfirm` is true.
pub fn confirm_action(prompt: &str, noconfirm: bool) -> Result<bool> {
    use std::io::{self, Write};
    if noconfirm {
        return Ok(true);
    }
    print!("{prompt} [Y/n] ");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let trimmed = input.trim().to_ascii_lowercase();
    Ok(trimmed.is_empty() || trimmed == "y" || trimmed == "yes")
}

/// Prints a styled `::` section header.
pub fn print_section(msg: &str) {
    use std::io::IsTerminal;
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        println!("\x1b[1;34m::\x1b[0m \x1b[1m{msg}\x1b[0m");
    } else {
        println!(":: {msg}");
    }
}

/// Prints a styled completion banner (`✓ Installed/Removed N package(s) in X.Xs`).
pub fn print_done_banner(verb: &str, count: usize, elapsed: std::time::Duration) {
    use std::io::IsTerminal;
    let secs = elapsed.as_secs_f64();
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        println!("\x1b[1;32m✓\x1b[0m {verb} \x1b[1m{count}\x1b[0m package(s) in {secs:.1}s");
    } else {
        println!("{verb} {count} package(s) in {secs:.1}s");
    }
}

/// Prints a styled step progress bar (`(1/3) installing/removing <name>`).
pub fn print_step_bar(idx: usize, total: usize, verb: &str, name: &str, pct: usize) {
    use std::io::{IsTerminal, Write};
    let width = 24usize;
    let filled = (pct * width) / 100;
    let rem = width.saturating_sub(filled);
    let label = format!("({idx}/{total}) {verb} {name}");
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        let done_bar = "━".repeat(filled);
        let todo_bar = "─".repeat(rem);
        print!("\r\x1b[1m{label:<36}\x1b[0m [\x1b[1;32m{done_bar}\x1b[90m{todo_bar}\x1b[0m] \x1b[1m{pct:3}%\x1b[0m");
    } else {
        let bar: String = "#".repeat(filled) + &"-".repeat(rem);
        print!("\r{label:<36} [{bar}] {pct:3}%");
    }
    let _ = std::io::stdout().flush();
}
