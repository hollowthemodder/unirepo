use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use log::{debug, info};
use reqwest::blocking::Client;

use crate::package::PackageManifest;
use crate::repository::RepositoryIndex;
use crate::security::{safe_join, validate_package_name};
use crate::utils::{Result, UniRepoError};

/// Synchronizes a UniRepo repository from `repo_url` (either `https://...` or `file://...`)
/// into `dest_dir`, validating `index.json` and every package manifest.
/// Uses a shared HTTP client and parallel worker threads for fast synchronization.
pub fn sync_repository(repo_url: &str, dest_dir: &Path) -> Result<RepositoryIndex> {
    let base = repo_url.trim_end_matches('/');
    info!("Synchronizing repository from '{base}' into '{}'", dest_dir.display());

    let client = http_client()?;
    let index_json = fetch_text_with_client(&client, base, "index.json")?;
    let index: RepositoryIndex = serde_json::from_str(&index_json)?;

    fs::create_dir_all(dest_dir)?;
    fs::write(dest_dir.join("index.json"), &index_json)?;

    let worker_count = index.packages.len().clamp(1, 8);
    let chunk_size = (index.packages.len() + worker_count - 1) / worker_count;

    let errors: Vec<UniRepoError> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for chunk in index.packages.chunks(chunk_size.max(1)) {
            let client_ref = &client;
            handles.push(s.spawn(move || -> Result<()> {
                for entry in chunk {
                    validate_package_name(&entry.name)?;
                    let rel_str = entry
                        .manifest_path
                        .clone()
                        .unwrap_or_else(|| format!("packages/{}/package.json", entry.name));

                    debug!("Fetching manifest '{rel_str}'");
                    let manifest_json = fetch_text_with_client(client_ref, base, &rel_str)?;
                    let _manifest = PackageManifest::from_json_str(&manifest_json)?;

                    let target_path = safe_join(dest_dir, Path::new(&rel_str))?;
                    if let Some(parent) = target_path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&target_path, &manifest_json)?;
                }
                Ok(())
            }));
        }
        handles
            .into_iter()
            .filter_map(|h| h.join().ok().and_then(|r| r.err()))
            .collect()
    });

    if let Some(err) = errors.into_iter().next() {
        return Err(err);
    }

    Ok(index)
}

/// Downloads a binary file from `https://...` (or copies from `file://...`) to `dest_path`.
pub fn download_file(url: &str, dest_path: &Path) -> Result<()> {
    download_file_with_progress(url, dest_path, None)
}

/// Downloads a binary file with an optional pacman-style terminal progress bar.
pub fn download_file_with_progress(
    url: &str,
    dest_path: &Path,
    progress_label: Option<&str>,
) -> Result<()> {
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }

    if let Some(local_path) = url.strip_prefix("file://") {
        fs::copy(local_path, dest_path)?;
        return Ok(());
    }

    if !url.starts_with("https://") {
        return Err(UniRepoError::Security(format!(
            "Refusing to download from untrusted URL '{url}'"
        )));
    }

    let client = http_client()?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|e| UniRepoError::Network(format!("Request to '{url}' failed: {e}")))?;

    if !response.status().is_success() {
        return Err(UniRepoError::Network(format!(
            "HTTP {} while downloading '{url}'",
            response.status()
        )));
    }

    let total_bytes = response.content_length();
    let mut out = BufWriter::with_capacity(128 * 1024, fs::File::create(dest_path)?);
    let mut buf = vec![0u8; 128 * 1024];
    let mut downloaded: u64 = 0;
    let start = Instant::now();
    let mut last_draw = Instant::now();

    loop {
        let n = response
            .read(&mut buf)
            .map_err(|e| UniRepoError::Network(format!("Failed reading '{url}': {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        downloaded += n as u64;

        if let Some(label) = progress_label {
            if last_draw.elapsed() >= Duration::from_millis(80) {
                draw_progress(label, downloaded, total_bytes, start.elapsed());
                last_draw = Instant::now();
            }
        }
    }
    out.flush()?;

    if let Some(label) = progress_label {
        draw_progress(label, downloaded, total_bytes, start.elapsed());
        println!();
    }

    Ok(())
}

fn draw_progress(label: &str, downloaded: u64, total: Option<u64>, elapsed: Duration) {
    use std::io::IsTerminal;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let dl_mib = downloaded as f64 / (1024.0 * 1024.0);
    let secs = elapsed.as_secs_f64().max(0.001);
    let bytes_per_sec = downloaded as f64 / secs;
    let speed_mib = dl_mib / secs;
    let speed_str = if speed_mib >= 1.0 {
        format!("{speed_mib:5.1} MiB/s")
    } else {
        format!("{:5.0} KiB/s", (downloaded as f64 / 1024.0) / secs)
    };

    match total {
        Some(t) if t > 0 => {
            let pct = ((downloaded as f64 / t as f64) * 100.0).min(100.0);
            let total_mib = t as f64 / (1024.0 * 1024.0);
            let eta_secs = if bytes_per_sec > 1.0 && downloaded < t {
                ((t - downloaded) as f64 / bytes_per_sec).round() as u64
            } else {
                0
            };
            let eta_str = format!("{:02}:{:02}", eta_secs / 60, eta_secs % 60);
            let width = 22usize;
            let filled = ((pct / 100.0) * width as f64).round() as usize;
            let rem = width.saturating_sub(filled);
            if color {
                let done_bar = "━".repeat(filled);
                let head = if rem > 0 { "╸" } else { "" };
                let todo_bar = "─".repeat(rem.saturating_sub(1));
                print!(
                    "\r  \x1b[1m{label:<22}\x1b[0m {dl_mib:6.2}/{total_mib:6.2} MiB  \x1b[36m{speed_str}\x1b[0m  {eta_str}  [\x1b[1;32m{done_bar}\x1b[1;33m{head}\x1b[90m{todo_bar}\x1b[0m] \x1b[1m{pct:5.1}%\x1b[0m"
                );
            } else {
                let bar: String = "#".repeat(filled) + &"-".repeat(rem);
                print!("\r  {label:<22} {dl_mib:6.2}/{total_mib:6.2} MiB  {speed_str}  {eta_str}  [{bar}] {pct:5.1}%");
            }
        }
        _ => {
            print!("\r  {label:<22} {dl_mib:6.2} MiB  {speed_str}");
        }
    }
    let _ = std::io::stdout().flush();
}

fn fetch_text_with_client(client: &Client, base: &str, rel_path: &str) -> Result<String> {
    if let Some(local_root) = base.strip_prefix("file://") {
        let full = safe_join(Path::new(local_root), Path::new(rel_path))?;
        return Ok(fs::read_to_string(full)?);
    }

    if !base.starts_with("https://") {
        return Err(UniRepoError::Security(format!(
            "Repository URL must use https:// or file://, got '{base}'"
        )));
    }

    let sep = if base.contains('?') { '&' } else { '?' };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let url = format!("{base}/{}{sep}cb={ts}", rel_path.trim_start_matches('/'));
    let response = client
        .get(&url)
        .header("Cache-Control", "no-cache")
        .send()
        .map_err(|e| UniRepoError::Network(format!("Request to '{url}' failed: {e}")))?;

    if !response.status().is_success() {
        return Err(UniRepoError::Network(format!(
            "HTTP {} while fetching '{url}'",
            response.status()
        )));
    }

    response
        .text()
        .map_err(|e| UniRepoError::Network(format!("Failed reading '{url}': {e}")))
}

fn http_client() -> Result<Client> {
    Client::builder()
        .user_agent(concat!("unirepo/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| UniRepoError::Network(format!("Failed to initialize HTTP client: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn sync_from_local_file_url() {
        let src = TempDir::new().unwrap();
        let pkg_dir = src.path().join("packages/example-app");
        fs::create_dir_all(&pkg_dir).unwrap();

        fs::write(
            src.path().join("index.json"),
            r#"{
                "version": 1,
                "name": "test-repo",
                "updated_at": "2026-12-19T00:00:00Z",
                "packages": [
                    {
                        "name": "example-app",
                        "version": "1.0.0",
                        "description": "Test app",
                        "format": "appimage",
                        "architecture": "x86_64"
                    }
                ]
            }"#,
        )
        .unwrap();

        fs::write(
            pkg_dir.join("package.json"),
            r#"{
                "name": "example-app",
                "version": "1.0.0",
                "description": "Test app",
                "maintainer": "UniRepo <dev@unirepo.org>",
                "architecture": "x86_64",
                "format": "appimage",
                "download_url": "https://example.org/example-app.AppImage",
                "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "dependencies": [],
                "executable": "example-app.AppImage"
            }"#,
        )
        .unwrap();

        let dest = TempDir::new().unwrap();
        let url = format!("file://{}", src.path().display());
        let index = sync_repository(&url, dest.path()).unwrap();
        assert_eq!(index.name, "test-repo");
        assert!(dest.path().join("index.json").exists());
        assert!(dest
            .path()
            .join("packages/example-app/package.json")
            .exists());
    }
}
