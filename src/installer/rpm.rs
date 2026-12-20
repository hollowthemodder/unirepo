use std::fs::{self, File};
use std::io::{Cursor, ErrorKind, Read};
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use log::{debug, info};
use xz2::read::XzDecoder;
use zstd::stream::read::Decoder as ZstdDecoder;

use crate::database::Database;
use crate::desktop::integrate_desktop_entry;
use crate::installer::{link_executable, InstallContext, InstallOutcome, PackageInstaller};
use crate::package::PackageManifest;
use crate::security::{check_file_conflicts, safe_join};
use crate::utils::{Result, UniRepoError};

const RPM_LEAD_LEN: usize = 96;
const RPM_HEADER_MAGIC: [u8; 4] = [0x8e, 0xad, 0xe8, 0x01];

/// Pure-Rust installer for `.rpm` packages (no `rpm` or `rpm2cpio` required).
/// Parses the RPM lead/headers, decompresses the CPIO payload (gzip/xz/zstd),
/// and extracts files safely into `/opt/unirepo/apps/<package>/`.
pub struct RpmInstaller;

impl PackageInstaller for RpmInstaller {
    fn install(
        &self,
        manifest: &PackageManifest,
        downloaded_file: &Path,
        ctx: &InstallContext,
        db: &Database,
    ) -> Result<InstallOutcome> {
        let app_dir = ctx.apps_base_dir.join(&manifest.name);
        let rpm_bytes = fs::read(downloaded_file)?;
        let payload_offset = find_rpm_payload_offset(&rpm_bytes)?;
        let cpio_bytes = decompress_payload(&rpm_bytes[payload_offset..])?;
        let entries = parse_cpio_newc(&cpio_bytes)?;

        let mut planned_paths = Vec::new();
        for entry in &entries {
            if !entry.is_dir {
                planned_paths.push(safe_join(&app_dir, Path::new(&entry.rel_path))?);
            }
        }
        check_file_conflicts(db, &manifest.name, &planned_paths)?;

        if let Err(e) = fs::create_dir_all(&app_dir) {
            if e.kind() == ErrorKind::PermissionDenied {
                return Err(UniRepoError::Permission(app_dir.display().to_string()));
            }
            return Err(e.into());
        }

        let mut extracted_files = Vec::new();
        for entry in entries {
            let target = safe_join(&app_dir, Path::new(&entry.rel_path))?;
            if entry.is_dir {
                fs::create_dir_all(&target)?;
            } else if entry.is_symlink {
                let link_target = String::from_utf8_lossy(&entry.data).into_owned();
                let link_path = Path::new(&link_target);
                if link_path.is_absolute() {
                    return Err(UniRepoError::Security(format!(
                        "Refusing absolute symlink target '{link_target}' inside .rpm"
                    )));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                #[cfg(unix)]
                {
                    if target.symlink_metadata().is_ok() {
                        let _ = fs::remove_file(&target);
                    }
                    symlink(link_path, &target)?;
                    extracted_files.push(target);
                }
            } else {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&target, &entry.data)?;
                #[cfg(unix)]
                let _ = fs::set_permissions(&target, fs::Permissions::from_mode(entry.mode & 0o7777));
                extracted_files.push(target);
            }
        }

        info!(
            "Extracted {} files from RPM '{}' into '{}'",
            extracted_files.len(),
            downloaded_file.display(),
            app_dir.display()
        );

        let exec_path = safe_join(&app_dir, Path::new(&manifest.executable))?;
        if exec_path.exists() {
            let mut perms = fs::metadata(&exec_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&exec_path, perms)?;
        }

        let mut installed_files: Vec<String> = extracted_files
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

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

struct CpioEntry {
    rel_path: String,
    mode: u32,
    is_dir: bool,
    is_symlink: bool,
    data: Vec<u8>,
}

fn find_rpm_payload_offset(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < RPM_LEAD_LEN || bytes[0..4] != [0xed, 0xab, 0xee, 0xdb] {
        return Err(UniRepoError::Archive("Invalid RPM lead magic".into()));
    }
    let sig_end = skip_rpm_header(bytes, RPM_LEAD_LEN, true)?;
    let main_end = skip_rpm_header(bytes, sig_end, false)?;
    Ok(main_end)
}

fn skip_rpm_header(bytes: &[u8], offset: usize, pad_to_8: bool) -> Result<usize> {
    if offset + 16 > bytes.len() || bytes[offset..offset + 4] != RPM_HEADER_MAGIC {
        return Err(UniRepoError::Archive(format!(
            "Invalid RPM header magic at offset {offset}"
        )));
    }
    let nindex = u32::from_be_bytes(bytes[offset + 8..offset + 12].try_into().unwrap()) as usize;
    let hsize = u32::from_be_bytes(bytes[offset + 12..offset + 16].try_into().unwrap()) as usize;
    let mut end = offset + 16 + nindex * 16 + hsize;
    if pad_to_8 {
        let rem = end % 8;
        if rem != 0 {
            end += 8 - rem;
        }
    }
    if end > bytes.len() {
        return Err(UniRepoError::Archive("Truncated RPM header".into()));
    }
    Ok(end)
}

fn decompress_payload(payload: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let cursor = Cursor::new(payload);
    if payload.starts_with(&[0x1f, 0x8b]) {
        GzDecoder::new(cursor).read_to_end(&mut out)?;
    } else if payload.starts_with(&[0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00]) {
        XzDecoder::new(cursor).read_to_end(&mut out)?;
    } else if payload.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        let mut dec = ZstdDecoder::new(cursor)
            .map_err(|e| UniRepoError::Archive(format!("RPM zstd init failed: {e}")))?;
        dec.read_to_end(&mut out)?;
    } else if payload.starts_with(b"07070") {
        out.extend_from_slice(payload);
    } else {
        return Err(UniRepoError::Archive(
            "Unsupported RPM payload compression format".into(),
        ));
    }
    Ok(out)
}

fn parse_cpio_newc(bytes: &[u8]) -> Result<Vec<CpioEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;

    while pos + 110 <= bytes.len() {
        let hdr = &bytes[pos..pos + 110];
        let magic = &hdr[0..6];
        if magic != b"070701" && magic != b"070702" {
            return Err(UniRepoError::Archive(format!(
                "Invalid CPIO magic at offset {pos}"
            )));
        }

        let mode = parse_hex_u32(&hdr[14..22])?;
        let filesize = parse_hex_u32(&hdr[54..62])? as usize;
        let namesize = parse_hex_u32(&hdr[94..102])? as usize;

        let name_start = pos + 110;
        let name_end = name_start + namesize;
        if name_end > bytes.len() {
            return Err(UniRepoError::Archive("Truncated CPIO entry name".into()));
        }

        let raw_name = std::str::from_utf8(&bytes[name_start..name_end])
            .map_err(|e| UniRepoError::Archive(format!("Invalid UTF-8 in CPIO name: {e}")))?
            .trim_end_matches('\0');

        let data_start = align4(name_end);
        let data_end = data_start + filesize;
        if data_end > bytes.len() {
            return Err(UniRepoError::Archive("Truncated CPIO entry data".into()));
        }

        if raw_name == "TRAILER!!!" {
            break;
        }

        let clean = raw_name.trim_start_matches("./").trim_start_matches('/');
        if !clean.is_empty() && clean != "." {
            let file_type = mode & 0o170000;
            let is_dir = file_type == 0o040000;
            let is_symlink = file_type == 0o120000;
            let is_reg = file_type == 0o100000 || file_type == 0;
            if is_dir || is_symlink || is_reg {
                entries.push(CpioEntry {
                    rel_path: clean.to_string(),
                    mode,
                    is_dir,
                    is_symlink,
                    data: bytes[data_start..data_end].to_vec(),
                });
            } else {
                debug!("Skipping special CPIO entry '{clean}'");
            }
        }

        pos = align4(data_end);
    }

    Ok(entries)
}

fn parse_hex_u32(slice: &[u8]) -> Result<u32> {
    let s = std::str::from_utf8(slice)
        .map_err(|_| UniRepoError::Archive("Non-UTF8 CPIO header field".into()))?;
    u32::from_str_radix(s, 16)
        .map_err(|_| UniRepoError::Archive(format!("Invalid hex in CPIO header: '{s}'")))
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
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

    fn build_minimal_rpm(rpm_path: &Path) {
        // Build a minimal newc CPIO payload with `usr/bin/demo` + TRAILER!!!
        let mut cpio = Vec::new();
        let append_cpio = |buf: &mut Vec<u8>, name: &str, mode: u32, data: &[u8]| {
            let name_bytes = format!("{name}\0");
            let hdr = format!(
                "070701{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}",
                1, mode, 0, 0, 1, 0, data.len(), 0, 0, 0, 0, name_bytes.len(), 0
            );
            buf.extend_from_slice(hdr.as_bytes());
            buf.extend_from_slice(name_bytes.as_bytes());
            while buf.len() % 4 != 0 {
                buf.push(0);
            }
            buf.extend_from_slice(data);
            while buf.len() % 4 != 0 {
                buf.push(0);
            }
        };
        append_cpio(&mut cpio, "usr/bin/demo", 0o100755, b"#!/bin/sh\necho rpm\n");
        append_cpio(&mut cpio, "TRAILER!!!", 0, b"");

        let mut gz_payload = Vec::new();
        {
            let mut gz = GzEncoder::new(&mut gz_payload, Compression::default());
            gz.write_all(&cpio).unwrap();
            gz.finish().unwrap();
        }

        let mut rpm = Vec::new();
        // 96-byte lead
        rpm.extend_from_slice(&[0xed, 0xab, 0xee, 0xdb]);
        rpm.resize(96, 0);
        // Signature header (0 entries, 0 data -> 16 bytes, already 8-byte aligned)
        rpm.extend_from_slice(&RPM_HEADER_MAGIC);
        rpm.extend_from_slice(&[0u8; 12]);
        // Main header (0 entries, 0 data -> 16 bytes)
        rpm.extend_from_slice(&RPM_HEADER_MAGIC);
        rpm.extend_from_slice(&[0u8; 12]);
        rpm.extend_from_slice(&gz_payload);

        fs::write(rpm_path, rpm).unwrap();
    }

    #[test]
    fn installs_rpm_without_rpm_binary() {
        let tmp = TempDir::new().unwrap();
        let rpm_path = tmp.path().join("demo.rpm");
        build_minimal_rpm(&rpm_path);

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
            name: "demo-rpm".into(),
            version: "1.0.0".into(),
            description: "Demo RPM".into(),
            maintainer: "UniRepo <dev@unirepo.org>".into(),
            architecture: "x86_64".into(),
            format: PackageFormat::Rpm,
            download_url: "https://example.org/demo.rpm".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            dependencies: vec![],
            homepage: None,
            license: None,
            executable: "usr/bin/demo".into(),
            desktop_entry: None,
            icon_url: None,
            install_notes: None,
            install_args: vec![],
            optional_components: vec![],
        };

        let db = Database::open_in_memory().unwrap();
        let outcome = RpmInstaller.install(&manifest, &rpm_path, &ctx, &db).unwrap();
        assert!(ctx.apps_base_dir.join("demo-rpm/usr/bin/demo").exists());
        assert!(ctx.bin_dir.join("demo-rpm").exists());
        assert_eq!(outcome.installed_files.len(), 3);
    }
}
