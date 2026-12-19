# UniRepo

A universal, cross-distribution Linux package manager inspired by `pacman` and `yay`, designed to install, update, search, and remove applications distributed as AppImages and Debian (`.deb`) packages across Arch Linux, Debian, Ubuntu, Fedora, Gentoo, openSUSE, and other distributions.

## Installation

### From source (recommended)
Requires Rust (`rustc` and `cargo`, 2021 edition) and a C compiler (`gcc`/`cc`):

```bash
git clone https://github.com/hollowthemodder/unirepo.git
cd unirepo
./install.sh
```

Or install directly with Cargo:
```bash
cargo install --git https://github.com/hollowthemodder/unirepo.git
unirepo -Sy
```

## Usage

```bash
# Synchronize repository metadata
unirepo -Sy

# Search packages (or omit query to list all)
unirepo -Ss <query>
unirepo -Sl

# Display package details
unirepo -Si <package>

# Install a package (links command to /usr/local/bin; use --user-bin to avoid sudo)
unirepo -S <package>
unirepo -S <package> --user-bin

# Synchronize and upgrade all installed packages
unirepo -Syu

# Query installed packages
unirepo -Q
unirepo -Qi <package>
unirepo -Ql <package>

# Remove a package (only removes UniRepo-tracked files)
unirepo -R <package>
```

## Packages

There are currently **29 packages** available in the default repository — see [PACKAGES.md](PACKAGES.md) for the full list (AppImages, `.deb`, `.tar.*`, and Flatpak).

## Custom Repositories

By default, UniRepo syncs from `https://raw.githubusercontent.com/hollowthemodder/unirepo-repo/main`.
You can point it at any compatible repository using `--repo-url <URL>` or `UNIREPO_REPO_URL`.
