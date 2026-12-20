pub mod appimage;
pub mod deb;
pub mod deps;
pub mod exe;
pub mod flatpak;
pub mod msi;
pub mod rpm;
pub mod tar;
pub mod winget;
pub mod zip;

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use log::{debug, info};

use crate::database::{Database, InstalledPackage};
use crate::desktop::{integrate_desktop_entry, DesktopPaths};
use crate::installer::appimage::AppImageInstaller;
use crate::installer::deb::DebInstaller;
use crate::installer::exe::ExeInstaller;
use crate::installer::flatpak::FlatpakInstaller;
use crate::installer::msi::MsiInstaller;
use crate::installer::rpm::RpmInstaller;
use crate::installer::tar::TarInstaller;
use crate::installer::winget::WingetInstaller;
use crate::installer::zip::ZipInstaller;
use crate::package::{DesktopEntryInfo, OptionalComponent, PackageFormat, PackageManifest};
use crate::repository::sync::download_file_with_progress;
use crate::repository::RepositoryReader;
use crate::security::{check_file_conflicts, verify_file_sha256};
use crate::utils::{
    confirm_action, current_timestamp_utc, print_done_banner, print_section, print_step_bar,
    Result, UniRepoError,
};

/// Runtime paths and metadata needed by package installers.
#[derive(Debug, Clone)]
pub struct InstallContext {
    pub apps_base_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub desktop_paths: DesktopPaths,
    pub source_repo: String,
}

/// Result returned by a format-specific [`PackageInstaller`].
#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub installed_files: Vec<String>,
    pub dependencies: Vec<String>,
}

/// Trait for format-specific package installers (AppImage, DEB, and future formats like RPM/tar).
pub trait PackageInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome>;
}

/// Resolves, confirms, downloads, verifies, installs, and records the requested packages.
pub fn install_packages(
    packages: &[String],
    repo: &RepositoryReader,
    db: &mut Database,
    ctx: &InstallContext,
    noconfirm: bool,
) -> Result<()> {
    let install_start = std::time::Instant::now();
    print_section("Resolving packages...");
    let mut manifests = Vec::with_capacity(packages.len());
    for name in packages {
        manifests.push(repo.load_manifest(name)?);
    }

    println!();
    println!("  {:<22} {:<16} {:<10} {}", "Package", "Version", "Format", "Target");
    println!("  {}", "─".repeat(66));
    for m in &manifests {
        println!(
            "  {:<22} {:<16} {:<10} {}/{}",
            m.name,
            m.version,
            m.format,
            ctx.apps_base_dir.display(),
            m.name
        );
        if !m.dependencies.is_empty() {
            println!("    └─ depends on: {}", m.dependencies.join(", "));
        }
        if let Some(notes) = &m.install_notes {
            println!("    └─ note: {notes}");
        }
    }
    println!();

    if !confirm_action(":: Proceed with installation?", noconfirm)? {
        return Err(UniRepoError::Cancelled);
    }

    let mut per_manifest_components = Vec::with_capacity(manifests.len());
    for m in &manifests {
        per_manifest_components.push(prompt_optional_components(m, noconfirm)?);
    }

    for m in &manifests {
        let mut sys_deps = m.dependencies.clone();
        if m.format == PackageFormat::Flatpak && !sys_deps.iter().any(|d| d == "flatpak") {
            sys_deps.push("flatpak".into());
        }
        deps::ensure_system_dependencies(&sys_deps, &m.format, noconfirm)?;
    }

    print_section("Retrieving packages...");
    let mut downloaded_paths = Vec::with_capacity(manifests.len());
    for m in &manifests {
        downloaded_paths.push(retrieve_and_verify(m, ctx)?);
    }

    let total_steps: usize = manifests.len()
        + per_manifest_components
            .iter()
            .map(|c| c.len())
            .sum::<usize>();

    print_section("Processing package changes...");
    ensure_sudo_cached_if_needed(&ctx.bin_dir)?;
    let mut step_num = 0usize;
    for ((manifest, download_dest), selected_components) in manifests
        .iter()
        .zip(downloaded_paths.iter())
        .zip(per_manifest_components.iter())
    {
        step_num += 1;
        print_step_bar(step_num, total_steps, "installing", &manifest.name, 0);
        install_base_only(manifest, download_dest, db, ctx)?;
        print_step_bar(step_num, total_steps, "installing", &manifest.name, 100);
        println!();

        if !selected_components.is_empty() {
            let app_dir = ctx.apps_base_dir.join(&manifest.name);
            let main_exec = crate::security::safe_join(&app_dir, Path::new(&manifest.executable))?;
            for comp in selected_components {
                step_num += 1;
                print_step_bar(step_num, total_steps, "installing", &comp.name, 0);
                let comp_files = install_component_wrapper(manifest, &main_exec, comp, ctx, db)?;
                let comp_record = InstalledPackage {
                    name: comp.name.clone(),
                    version: manifest.version.clone(),
                    installed_at: current_timestamp_utc(),
                    source_repo: ctx.source_repo.clone(),
                    downloaded_file: String::new(),
                    sha256: manifest.sha256.clone(),
                    format: manifest.format.clone(),
                };
                db.record_install(&comp_record, &comp_files, std::slice::from_ref(&manifest.name))?;
                print_step_bar(step_num, total_steps, "installing", &comp.name, 100);
                println!();
            }
        }
    }

    ensure_bin_dir_in_path(&ctx.bin_dir, &manifests[0].name);
    print_done_banner("Installed", total_steps, install_start.elapsed());
    Ok(())
}

/// Downloads, verifies, installs, and records a single package manifest, returning tracked files.
pub fn install_single(
    manifest: &PackageManifest,
    db: &mut Database,
    ctx: &InstallContext,
) -> Result<Vec<String>> {
    let download_dest = retrieve_and_verify(manifest, ctx)?;
    let mut all_tracked = install_base_only(manifest, &download_dest, db, ctx)?;
    if !manifest.optional_components.is_empty() {
        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        let main_exec = crate::security::safe_join(&app_dir, Path::new(&manifest.executable))?;
        for comp in &manifest.optional_components {
            let comp_files = install_component_wrapper(manifest, &main_exec, comp, ctx, db)?;
            let comp_record = InstalledPackage {
                name: comp.name.clone(),
                version: manifest.version.clone(),
                installed_at: current_timestamp_utc(),
                source_repo: ctx.source_repo.clone(),
                downloaded_file: String::new(),
                sha256: manifest.sha256.clone(),
                format: manifest.format.clone(),
            };
            db.record_install(&comp_record, &comp_files, std::slice::from_ref(&manifest.name))?;
            all_tracked.extend(comp_files);
        }
    }
    Ok(all_tracked)
}

fn install_base_only(
    manifest: &PackageManifest,
    download_dest: &Path,
    db: &mut Database,
    ctx: &InstallContext,
) -> Result<Vec<String>> {
    let installer: Box<dyn PackageInstaller> = match manifest.format {
        PackageFormat::AppImage => Box::new(AppImageInstaller),
        PackageFormat::Deb => Box::new(DebInstaller),
        PackageFormat::Flatpak => Box::new(FlatpakInstaller),
        PackageFormat::Rpm => Box::new(RpmInstaller),
        PackageFormat::Tar => Box::new(TarInstaller),
        PackageFormat::Zip => Box::new(ZipInstaller),
        PackageFormat::Exe => Box::new(ExeInstaller),
        PackageFormat::Msi => Box::new(MsiInstaller),
        PackageFormat::Winget => Box::new(WingetInstaller),
    };

    let outcome = installer.install(manifest, download_dest, ctx, db)?;
    let base_record = InstalledPackage {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        installed_at: current_timestamp_utc(),
        source_repo: ctx.source_repo.clone(),
        downloaded_file: download_dest.to_string_lossy().into_owned(),
        sha256: manifest.sha256.clone(),
        format: manifest.format.clone(),
    };
    db.record_install(&base_record, &outcome.installed_files, &outcome.dependencies)?;
    Ok(outcome.installed_files)
}

fn retrieve_and_verify(manifest: &PackageManifest, ctx: &InstallContext) -> Result<PathBuf> {
    if manifest.format == PackageFormat::Flatpak {
        let label = format!("{}-{} (flathub)", manifest.name, manifest.version);
        println!("  {label:<34} [########################] 100.0%");
        return Ok(PathBuf::from(&manifest.executable));
    }
    if manifest.format == PackageFormat::Winget {
        let label = format!("{}-{} (winget)", manifest.name, manifest.version);
        println!("  {label:<34} [########################] 100.0%");
        return Ok(PathBuf::from(&manifest.executable));
    }

    let ext = match manifest.format {
        PackageFormat::AppImage => {
            if manifest.download_url.to_ascii_lowercase().ends_with(".zip") {
                "AppImage.zip"
            } else {
                "AppImage"
            }
        }
        PackageFormat::Deb => "deb",
        PackageFormat::Rpm => "rpm",
        PackageFormat::Zip => "zip",
        PackageFormat::Exe => "exe",
        PackageFormat::Msi => "msi",
        PackageFormat::Tar => {
            let lower = manifest.download_url.to_ascii_lowercase();
            if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
                "tar.xz"
            } else if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
                "tar.zst"
            } else if lower.ends_with(".tar") {
                "tar"
            } else {
                "tar.gz"
            }
        }
        PackageFormat::Flatpak | PackageFormat::Winget => unreachable!(),
    };

    let download_dest = ctx
        .downloads_dir
        .join(format!("{}-{}.{}", manifest.name, manifest.version, ext));

    if download_dest.exists() && verify_file_sha256(&download_dest, &manifest.sha256).is_ok() {
        info!("Using cached verified archive '{}'", download_dest.display());
        let label = format!("{}-{} (cached)", manifest.name, manifest.version);
        println!("  {label:<34} [########################] 100.0%");
    } else {
        info!("Downloading '{}' from '{}'", manifest.name, manifest.download_url);
        let label = format!("{}-{}", manifest.name, manifest.version);
        download_file_with_progress(&manifest.download_url, &download_dest, Some(&label))?;
        verify_file_sha256(&download_dest, &manifest.sha256)?;
    }

    Ok(download_dest)
}

fn prompt_optional_components(
    manifest: &PackageManifest,
    noconfirm: bool,
) -> Result<Vec<OptionalComponent>> {
    use std::io::{self, Write};
    if manifest.optional_components.is_empty() {
        return Ok(Vec::new());
    }
    if noconfirm {
        return Ok(manifest.optional_components.clone());
    }

    println!("\n:: Optional components for {}:", manifest.name);
    for (i, comp) in manifest.optional_components.iter().enumerate() {
        println!("  {}) {:<22} - {}", i + 1, comp.name, comp.description);
    }
    println!("  A) All components");
    print!(":: Enter selection (e.g. 1 3 or A) [A]: ");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    parse_component_selection(&input, &manifest.optional_components)
}

fn parse_component_selection(
    input: &str,
    all: &[OptionalComponent],
) -> Result<Vec<OptionalComponent>> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("a") || trimmed.eq_ignore_ascii_case("all")
    {
        return Ok(all.to_vec());
    }

    let mut selected = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for token in trimmed.split(|c: char| c.is_whitespace() || c == ',') {
        if token.is_empty() {
            continue;
        }
        let idx = token.parse::<usize>().map_err(|_| {
            UniRepoError::Cli(format!(
                "Invalid component selection '{token}' (expected 1..{} or A)",
                all.len()
            ))
        })?;
        if idx == 0 || idx > all.len() {
            return Err(UniRepoError::Cli(format!(
                "Component number {idx} out of range (1..{})",
                all.len()
            )));
        }
        if seen.insert(idx) {
            selected.push(all[idx - 1].clone());
        }
    }
    Ok(selected)
}

fn install_component_wrapper(
    parent: &PackageManifest,
    main_exec: &Path,
    comp: &OptionalComponent,
    ctx: &InstallContext,
    db: &Database,
) -> Result<Vec<String>> {
    crate::security::validate_package_name(&comp.name)?;
    let app_dir = ctx.apps_base_dir.join(&parent.name);
    #[cfg(windows)]
    let wrapper_path = app_dir.join(format!("{}.cmd", comp.name));
    #[cfg(not(windows))]
    let wrapper_path = app_dir.join(&comp.name);

    let args_str = comp
        .args
        .iter()
        .map(|a| format!("\"{}\"", a.replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(" ");

    #[cfg(windows)]
    let script = if args_str.is_empty() {
        format!("@echo off\r\n\"{}\" %*\r\n", main_exec.display())
    } else {
        format!("@echo off\r\n\"{}\" {} %*\r\n", main_exec.display(), args_str)
    };
    #[cfg(not(windows))]
    let script = if args_str.is_empty() {
        format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", main_exec.display())
    } else {
        format!(
            "#!/bin/sh\nexec \"{}\" {} \"$@\"\n",
            main_exec.display(),
            args_str
        )
    };
    fs::write(&wrapper_path, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wrapper_path, fs::Permissions::from_mode(0o755))?;
    }

    let mut files = vec![wrapper_path.to_string_lossy().into_owned()];
    let bin_link = link_executable(&comp.name, &wrapper_path, &ctx.bin_dir, db)?;
    files.push(bin_link.to_string_lossy().into_owned());

    let mut comp_manifest = parent.clone();
    comp_manifest.name = comp.name.clone();
    comp_manifest.description = comp.description.clone();
    if comp.icon_url.is_some() {
        comp_manifest.icon_url = comp.icon_url.clone();
    }
    comp_manifest.desktop_entry = Some(DesktopEntryInfo {
        name: Some(comp.label.clone()),
        generic_name: None,
        comment: Some(comp.description.clone()),
        categories: parent
            .desktop_entry
            .as_ref()
            .map(|d| d.categories.clone())
            .unwrap_or_else(|| vec!["Office".into()]),
        terminal: false,
        mime_types: vec![],
        startup_wm_class: None,
    });
    let desktop_files = integrate_desktop_entry(&comp_manifest, &wrapper_path, &ctx.desktop_paths)?;
    for df in desktop_files {
        files.push(df.to_string_lossy().into_owned());
    }
    Ok(files)
}

fn ensure_bin_dir_in_path(bin_dir: &Path, sample_cmd: &str) {
    let Ok(path_var) = std::env::var("PATH") else {
        return;
    };
    if std::env::split_paths(&path_var).any(|p| p == bin_dir) {
        return;
    }

    #[cfg(windows)]
    {
        let bin_str = bin_dir.to_string_lossy();
        let ps_escape = bin_str.replace('\'', "''");
        let script = format!(
            "$cur = [Environment]::GetEnvironmentVariable('Path', 'User'); \
             $parts = if ($cur) {{ $cur -split ';' }} else {{ @() }}; \
             if ($parts -notcontains '{ps_escape}') {{ \
               $next = if ($cur) {{ \"$cur;{ps_escape}\" }} else {{ '{ps_escape}' }}; \
               [Environment]::SetEnvironmentVariable('Path', $next, 'User'); \
               exit 0 \
             }} else {{ exit 2 }}"
        );
        match std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
        {
            Ok(s) if s.code() == Some(0) => {
                println!(
                    ":: Added '{}' to your User PATH. Open a new terminal to run '{}'.",
                    bin_dir.display(),
                    sample_cmd
                );
            }
            Ok(s) if s.code() == Some(2) => {
                println!(
                    ":: '{}' is already in your User PATH. Open a new terminal to run '{}'.",
                    bin_dir.display(),
                    sample_cmd
                );
            }
            _ => {
                println!(
                    "note: add '{}' to your PATH to run '{}' directly from the terminal.",
                    bin_dir.display(),
                    sample_cmd
                );
            }
        }
        return;
    }

    #[cfg(not(windows))]
    {
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        let shell = std::env::var("SHELL").unwrap_or_default();
        let (rc_path, export_line) = shell_rc_and_line(&home, &shell, bin_dir);

        match add_path_line_if_missing(&rc_path, &export_line) {
            Ok(true) => {
                println!(
                    ":: Added '{}' to '{}'. Run 'source {}' or open a new terminal to use '{}'.",
                    bin_dir.display(),
                    rc_path.display(),
                    rc_path.display(),
                    sample_cmd
                );
            }
            Ok(false) => {
                println!(
                    ":: '{}' is already configured in '{}'. Open a new terminal or run 'source {}' to use '{}'.",
                    bin_dir.display(),
                    rc_path.display(),
                    rc_path.display(),
                    sample_cmd
                );
            }
            Err(e) => {
                println!(
                    "note: could not update '{}': {e}. Add '{}' to your PATH to run '{}'.",
                    rc_path.display(),
                    bin_dir.display(),
                    sample_cmd
                );
            }
        }
    }
}

#[cfg(not(windows))]
fn shell_rc_and_line(home: &str, shell: &str, bin_dir: &Path) -> (PathBuf, String) {
    let home_path = Path::new(home);
    let bin_str = bin_dir.to_string_lossy();
    if shell.ends_with("/zsh") {
        (
            home_path.join(".zshrc"),
            format!("export PATH=\"{bin_str}:$PATH\""),
        )
    } else if shell.ends_with("/fish") {
        (
            home_path.join(".config/fish/config.fish"),
            format!("fish_add_path \"{bin_str}\""),
        )
    } else if shell.ends_with("/bash") {
        (
            home_path.join(".bashrc"),
            format!("export PATH=\"{bin_str}:$PATH\""),
        )
    } else {
        (
            home_path.join(".profile"),
            format!("export PATH=\"{bin_str}:$PATH\""),
        )
    }
}

fn add_path_line_if_missing(rc_path: &Path, line: &str) -> Result<bool> {
    use std::io::Write;
    let existing = fs::read_to_string(rc_path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == line) {
        return Ok(false);
    }
    if let Some(parent) = rc_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(rc_path)?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        writeln!(file)?;
    }
    writeln!(file, "# Added by UniRepo")?;
    writeln!(file, "{line}")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn adds_path_line_idempotently() {
        let tmp = TempDir::new().unwrap();
        let rc = tmp.path().join(".bashrc");
        let line = "export PATH=\"/home/test/.local/bin:$PATH\"";

        assert!(add_path_line_if_missing(&rc, line).unwrap());
        assert!(!add_path_line_if_missing(&rc, line).unwrap());

        let content = fs::read_to_string(&rc).unwrap();
        assert_eq!(content.matches(line).count(), 1);
    }

    #[test]
    fn parses_optional_component_selection() {
        let all = vec![
            OptionalComponent {
                name: "lo-writer".into(),
                label: "Writer".into(),
                description: "Word".into(),
                args: vec!["--writer".into()],
                icon_url: None,
            },
            OptionalComponent {
                name: "lo-calc".into(),
                label: "Calc".into(),
                description: "Sheet".into(),
                args: vec!["--calc".into()],
                icon_url: None,
            },
        ];
        assert_eq!(parse_component_selection("A", &all).unwrap().len(), 2);
        assert_eq!(parse_component_selection("", &all).unwrap().len(), 2);
        let one = parse_component_selection("2", &all).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, "lo-calc");
        assert!(parse_component_selection("9", &all).is_err());
    }
}

/// Creates a symlink on Unix or a `.cmd` shim on Windows in `bin_dir` so the app can be invoked from the terminal.
pub fn link_executable(
    package_name: &str,
    exec_path: &Path,
    bin_dir: &Path,
    db: &Database,
) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        fs::create_dir_all(bin_dir)?;
        let shim_path = bin_dir.join(format!("{package_name}.cmd"));
        check_file_conflicts(db, package_name, std::slice::from_ref(&shim_path))?;
        let shim = format!("@echo off\r\n\"{}\" %*\r\n", exec_path.display());
        fs::write(&shim_path, shim)?;
        debug!(
            "Created Windows shim '{}' -> '{}'",
            shim_path.display(),
            exec_path.display()
        );
        return Ok(shim_path);
    }

    #[cfg(not(windows))]
    {
        let link_path = bin_dir.join(package_name);
        check_file_conflicts(db, package_name, std::slice::from_ref(&link_path))?;

        match fs::create_dir_all(bin_dir) {
            Ok(()) => {
                if link_path.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&link_path);
                }
                match symlink(exec_path, &link_path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                        sudo_link(exec_path, &link_path)?;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                sudo_link(exec_path, &link_path)?;
            }
            Err(e) => return Err(e.into()),
        }

        debug!(
            "Linked '{}' -> '{}'",
            link_path.display(),
            exec_path.display()
        );
        Ok(link_path)
    }
}

fn ensure_sudo_cached_if_needed(bin_dir: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let _ = bin_dir;
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let probe = if bin_dir.exists() {
            bin_dir.to_path_buf()
        } else if let Some(p) = bin_dir.parent().filter(|p| p.exists()) {
            p.to_path_buf()
        } else {
            return Ok(());
        };
        let test_file = probe.join(".unirepo-bin-probe");
        if fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&test_file)
            .is_ok()
        {
            let _ = fs::remove_file(&test_file);
            return Ok(());
        }
        // Prompt once cleanly on its own line before progress bars start
        let _ = std::process::Command::new("sudo").arg("-v").status()?;
        Ok(())
    }
}

#[cfg(not(windows))]
fn sudo_link(exec_path: &Path, link_path: &Path) -> Result<()> {
    let status = std::process::Command::new("sudo")
        .args(["ln", "-sf"])
        .arg(exec_path)
        .arg(link_path)
        .status()?;
    if !status.success() {
        return Err(UniRepoError::Permission(link_path.display().to_string()));
    }
    Ok(())
}
