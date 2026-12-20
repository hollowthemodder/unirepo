use std::fs::{self, File};
use std::io::{Cursor, ErrorKind, Read};
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

use ar::Archive;
use flate2::read::GzDecoder;
use log::{debug, info, warn};
use tar::{Archive as TarArchive, EntryType};
use xz2::read::XzDecoder;
use zstd::stream::read::Decoder as ZstdDecoder;

use crate::database::Database;
use crate::desktop::integrate_desktop_entry;
use crate::installer::{link_executable, InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::security::{check_file_conflicts, safe_join};
use crate::utils::{detect_distro_id, Result, UniRepoError};

/// Installer for Debian (`.deb`) packages without invoking `dpkg`.
/// Extracts application files into an isolated `/opt/unirepo/apps/<package>/` directory,
/// inspects `control` metadata, never executes maintainer scripts, and tracks every file.
pub struct DebInstaller;

#[derive(Debug, Default)]
struct DebControlMeta {
    depends: Vec<String>,
    architecture: Option<String>,
}

impl PackageInstaller for DebInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        let (control_entry, data_entry) = read_deb_members(downloaded_file)?;

        let control_meta = if let Some((name, bytes)) = control_entry {
            parse_control_tar(&name, &bytes)?
        } else {
            DebControlMeta::default()
        };

        if let Some(arch) = &control_meta.architecture {
            debug!("DEB control Architecture: {arch}");
        }
        warn_non_debian_deps(&manifest.name, &control_meta.depends);

        let (data_name, data_bytes) = data_entry.ok_or_else(|| {
            UniRepoError::Archive("Invalid .deb archive: missing data.tar.* member".into())
        })?;

        let planned_files = collect_tar_targets(&data_name, &data_bytes, &app_dir)?;
        check_file_conflicts(db, &manifest.name, &planned_files)?;

        if let Err(e) = fs::create_dir_all(&app_dir) {
            if e.kind() == ErrorKind::PermissionDenied {
                return Err(UniRepoError::Permission(app_dir.display().to_string()));
            }
            return Err(e.into());
        }

        let extracted = extract_data_tar(&data_name, &data_bytes, &app_dir)?;
        info!(
            "Extracted {} files from '{}' into '{}'",
            extracted.len(),
            downloaded_file.display(),
            app_dir.display()
        );

        let exec_path = safe_join(&app_dir, Path::new(&manifest.executable))?;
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

        let mut deps = manifest.dependencies.clone();
        for d in control_meta.depends {
            if !deps.contains(&d) {
                deps.push(d);
            }
        }

        Ok(InstallOutcome {
            installed_files,
            dependencies: deps,
        })
    }
}

type DebMember = (String, Vec<u8>);

fn read_deb_members(deb_path: &Path) -> Result<(Option<DebMember>, Option<DebMember>)> {
    let file = File::open(deb_path)?;
    let mut archive = Archive::new(file);
    let mut control = None;
    let mut data = None;

    while let Some(entry_res) = archive.next_entry() {
        let mut entry =
            entry_res.map_err(|e| UniRepoError::Archive(format!("Failed reading .deb ar: {e}")))?;
        let name = String::from_utf8_lossy(entry.header().identifier()).into_owned();
        if name.starts_with("control.tar") {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf)?;
            control = Some((name, buf));
        } else if name.starts_with("data.tar") {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf)?;
            data = Some((name, buf));
        }
    }

    Ok((control, data))
}

pub(crate) fn open_tar_decoder<'a>(name: &str, bytes: &'a [u8]) -> Result<Box<dyn Read + 'a>> {
    let cursor = Cursor::new(bytes);
    if name.ends_with(".gz") {
        Ok(Box::new(GzDecoder::new(cursor)))
    } else if name.ends_with(".xz") {
        Ok(Box::new(XzDecoder::new(cursor)))
    } else if name.ends_with(".zst") {
        let dec = ZstdDecoder::new(cursor)
            .map_err(|e| UniRepoError::Archive(format!("Failed initializing zstd decoder: {e}")))?;
        Ok(Box::new(dec))
    } else if name.ends_with(".tar") {
        Ok(Box::new(cursor))
    } else {
        Err(UniRepoError::Archive(format!(
            "Unsupported tar compression in .deb member '{name}'"
        )))
    }
}

fn parse_control_tar(name: &str, bytes: &[u8]) -> Result<DebControlMeta> {
    let reader = open_tar_decoder(name, bytes)?;
    let mut tar = TarArchive::new(reader);
    let mut meta = DebControlMeta::default();

    for entry_res in tar.entries()? {
        let mut entry = entry_res?;
        let path = entry.path()?;
        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if file_name == "control" {
            let mut text = String::new();
            entry.read_to_string(&mut text)?;
            for line in text.lines() {
                if let Some(deps) = line.strip_prefix("Depends:") {
                    meta.depends = deps
                        .split(',')
                        .map(|d| d.trim().to_string())
                        .filter(|d| !d.is_empty())
                        .collect();
                } else if let Some(arch) = line.strip_prefix("Architecture:") {
                    meta.architecture = Some(arch.trim().to_string());
                }
            }
            break;
        }
    }

    Ok(meta)
}

pub(crate) fn collect_tar_targets(name: &str, bytes: &[u8], app_dir: &Path) -> Result<Vec<PathBuf>> {
    let reader = open_tar_decoder(name, bytes)?;
    let mut tar = TarArchive::new(reader);
    let mut paths = Vec::new();

    for entry_res in tar.entries()? {
        let entry = entry_res?;
        let rel = entry.path()?.into_owned();
        let target = safe_join(app_dir, &rel)?;
        if entry.header().entry_type() != EntryType::Directory {
            paths.push(target);
        }
    }

    Ok(paths)
}

pub(crate) fn extract_data_tar(name: &str, bytes: &[u8], app_dir: &Path) -> Result<Vec<PathBuf>> {
    let reader = open_tar_decoder(name, bytes)?;
    let mut tar = TarArchive::new(reader);
    let mut extracted = Vec::new();

    for entry_res in tar.entries()? {
        let mut entry = entry_res?;
        let rel = entry.path()?.into_owned();
        let target = safe_join(app_dir, &rel)?;
        let entry_type = entry.header().entry_type();

        match entry_type {
            EntryType::Directory => {
                fs::create_dir_all(&target)?;
            }
            EntryType::Regular | EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out = File::create(&target)?;
                std::io::copy(&mut entry, &mut out)?;
                #[cfg(unix)]
                if let Ok(mode) = entry.header().mode() {
                    let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
                }
                extracted.push(target);
            }
            EntryType::Symlink => {
                let link_target = entry.link_name()?.ok_or_else(|| {
                    UniRepoError::Archive("Symlink entry missing link target".into())
                })?;
                if link_target.is_absolute() {
                    return Err(UniRepoError::Security(format!(
                        "Refusing absolute symlink target '{}' inside .deb",
                        link_target.display()
                    )));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                    // Verify relative symlink does not escape app_dir
                    let joined = parent.join(&link_target);
                    let _ = safe_join(app_dir, joined.strip_prefix(app_dir).unwrap_or(&link_target))?;
                }
                #[cfg(unix)]
                {
                    if target.exists() || target.symlink_metadata().is_ok() {
                        let _ = fs::remove_file(&target);
                    }
                    symlink(&link_target, &target)?;
                    extracted.push(target);
                }
            }
            _ => {
                debug!("Skipping unsupported tar entry '{}' ({:?})", rel.display(), entry_type);
            }
        }
    }

    Ok(extracted)
}

fn warn_non_debian_deps(pkg_name: &str, deps: &[String]) {
    if deps.is_empty() {
        return;
    }
    if let Some(distro) = detect_distro_id() {
        if distro != "debian" && distro != "ubuntu" && distro != "linuxmint" && distro != "pop" {
            warn!(
                "Package '{pkg_name}' declares Debian dependencies [{}] on non-Debian distro '{distro}'. \
                 UniRepo isolates extracted files and will not modify system libraries.",
                deps.join(", ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::DesktopPaths;
    use crate::package::PackageFormat;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;
    use tempfile::TempDir;

    fn build_test_deb(deb_path: &Path) {
        let mut control_tar_gz = Vec::new();
        {
            let gz = GzEncoder::new(&mut control_tar_gz, Compression::default());
            let mut tar = tar::Builder::new(gz);
            let control_bytes = b"Package: spotiflac\nVersion: 1.0.0\nArchitecture: amd64\nDepends: libssl3\n";
            let mut header = tar::Header::new_gnu();
            header.set_path("control").unwrap();
            header.set_size(control_bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, &control_bytes[..]).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }

        let mut data_tar_gz = Vec::new();
        {
            let gz = GzEncoder::new(&mut data_tar_gz, Compression::default());
            let mut tar = tar::Builder::new(gz);
            let bin_bytes = b"#!/bin/sh\necho spotiflac\n";
            let mut header = tar::Header::new_gnu();
            header.set_path("usr/bin/spotiflac").unwrap();
            header.set_size(bin_bytes.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append(&header, &bin_bytes[..]).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }

        let mut out = File::create(deb_path).unwrap();
        let mut builder = ar::Builder::new(&mut out);

        let debian_binary = b"2.0\n";
        let mut h_db = ar::Header::new(b"debian-binary".to_vec(), debian_binary.len() as u64);
        h_db.set_mode(0o644);
        builder.append(&h_db, &debian_binary[..]).unwrap();

        let mut h_ctrl = ar::Header::new(b"control.tar.gz".to_vec(), control_tar_gz.len() as u64);
        h_ctrl.set_mode(0o644);
        builder.append(&h_ctrl, &control_tar_gz[..]).unwrap();

        let mut h_data = ar::Header::new(b"data.tar.gz".to_vec(), data_tar_gz.len() as u64);
        h_data.set_mode(0o644);
        builder.append(&h_data, &data_tar_gz[..]).unwrap();
        out.flush().unwrap();
    }

    #[test]
    fn extracts_deb_into_isolated_app_dir() {
        let tmp = TempDir::new().unwrap();
        let deb_path = tmp.path().join("spotiflac.deb");
        build_test_deb(&deb_path);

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
            name: "spotiflac".into(),
            version: "1.0.0".into(),
            description: "SpotiFLAC test".into(),
            maintainer: "UniRepo <dev@unirepo.org>".into(),
            architecture: "x86_64".into(),
            format: PackageFormat::Deb,
            download_url: "https://example.org/spotiflac.deb".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            dependencies: vec![],
            homepage: None,
            license: None,
            executable: "usr/bin/spotiflac".into(),
            desktop_entry: None,
            icon_url: None,
            install_notes: None,
            install_args: vec![],
            optional_components: vec![],
        };

        let db = Database::open_in_memory().unwrap();
        let outcome = DebInstaller.install(&manifest, &deb_path, &ctx, &db).unwrap();

        let extracted_bin = ctx.apps_base_dir.join("spotiflac/usr/bin/spotiflac");
        assert!(extracted_bin.exists());
        assert!(ctx.bin_dir.join("spotiflac").exists());
        assert!(outcome.dependencies.contains(&"libssl3".to_string()));
        assert_eq!(outcome.installed_files.len(), 3); // binary + bin symlink + .desktop
    }
}
