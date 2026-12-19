use std::process::Command;

use log::{debug, info};

use crate::package::PackageFormat;
use crate::utils::{confirm_action, detect_distro_id, Result, UniRepoError};

/// Checks if declared dependencies for `format` are missing on the host system,
/// and (with user confirmation) installs them using the host's native package manager.
///
/// For `.deb` packages on non-Debian distros, native installation is skipped to avoid
/// blindly passing Debian package names to `pacman`/`dnf`/`zypper`.
pub fn ensure_system_dependencies(
    deps: &[String],
    format: &PackageFormat,
    noconfirm: bool,
) -> Result<()> {
    if deps.is_empty() {
        return Ok(());
    }

    let Some(distro) = detect_distro_id() else {
        debug!("Could not detect host distribution; skipping system dependency check");
        return Ok(());
    };

    let is_debian_like = matches!(
        distro.as_str(),
        "debian" | "ubuntu" | "linuxmint" | "pop" | "elementary" | "zorin"
    );

    if *format == PackageFormat::Deb && !is_debian_like {
        debug!("Skipping automatic system dependency install for .deb on non-Debian distro '{distro}'");
        return Ok(());
    }

    let missing: Vec<String> = deps
        .iter()
        .filter(|dep| !is_package_installed(&distro, dep))
        .cloned()
        .collect();

    if missing.is_empty() {
        debug!("All declared dependencies are already satisfied on '{distro}'");
        return Ok(());
    }

    let Some((pm_name, install_args)) = native_install_command(&distro, &missing) else {
        println!(
            "warning: missing dependencies [{}] on '{distro}' (auto-install not configured for this distro).",
            missing.join(", ")
        );
        return Ok(());
    };

    println!(
        ":: Missing system dependencies: {}",
        missing.join("  ")
    );
    if !confirm_action(
        &format!(":: Install missing dependencies using {pm_name}?"),
        noconfirm,
    )? {
        return Err(UniRepoError::Cancelled);
    }

    info!("Installing system dependencies via {pm_name}: {:?}", missing);
    let status = Command::new("sudo")
        .arg(pm_name)
        .args(&install_args)
        .status()
        .map_err(|e| UniRepoError::Io(e))?;

    if !status.success() {
        return Err(UniRepoError::Cli(format!(
            "System package manager '{pm_name}' exited with status {status}"
        )));
    }

    Ok(())
}

fn is_package_installed(distro: &str, pkg: &str) -> bool {
    match distro {
        "arch" | "endeavouros" | "manjaro" | "cachyos" | "garuda" => Command::new("pacman")
            .args(["-Q", pkg])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false),
        "debian" | "ubuntu" | "linuxmint" | "pop" | "elementary" | "zorin" => Command::new("dpkg")
            .args(["-s", pkg])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false),
        "fedora" | "rhel" | "centos" | "rocky" | "almalinux" | "opensuse-tumbleweed"
        | "opensuse-leap" => Command::new("rpm")
            .args(["-q", pkg])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false),
        _ => true,
    }
}

fn native_install_command<'a>(distro: &str, missing: &[String]) -> Option<(&'a str, Vec<String>)> {
    let mut args = Vec::new();
    match distro {
        "arch" | "endeavouros" | "manjaro" | "cachyos" | "garuda" => {
            args.push("-S".into());
            args.push("--needed".into());
            args.extend(missing.iter().cloned());
            Some(("pacman", args))
        }
        "debian" | "ubuntu" | "linuxmint" | "pop" | "elementary" | "zorin" => {
            args.push("install".into());
            args.push("-y".into());
            args.extend(missing.iter().cloned());
            Some(("apt-get", args))
        }
        "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => {
            args.push("install".into());
            args.push("-y".into());
            args.extend(missing.iter().cloned());
            Some(("dnf", args))
        }
        "opensuse-tumbleweed" | "opensuse-leap" => {
            args.push("install".into());
            args.push("-y".into());
            args.extend(missing.iter().cloned());
            Some(("zypper", args))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_arch_pacman_command() {
        let (pm, args) = native_install_command("arch", &["fuse3".into()]).unwrap();
        assert_eq!(pm, "pacman");
        assert_eq!(args, vec!["-S", "--needed", "fuse3"]);
    }
}
