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

### Windows (PowerShell)
Requires Rust (`https://rustup.rs/`) if no prebuilt release binary is attached:

```powershell
irm https://raw.githubusercontent.com/hollowthemodder/unirepo/main/install.ps1 | iex
```

Or install directly with Cargo in PowerShell:
```powershell
cargo install --git https://github.com/hollowthemodder/unirepo.git
unirepo -Sy
```

On Windows, UniRepo installs apps into `%LOCALAPPDATA%\unirepo\apps`, creates `.cmd` shims in `%LOCALAPPDATA%\unirepo\bin` (automatically added to User `PATH`), adds Start Menu shortcuts, and syncs from `https://raw.githubusercontent.com/hollowthemodder/unirepo-repo-win/main` (`53` Windows packages supporting `.zip`, `.exe`, `.msi`, `.tar.*`, and `winget`).

### Distro Packages & Linux From Scratch (LFS)

- **Arch Linux**:
  ```bash
  cd packaging/arch && makepkg -si
  ```
- **Debian / Ubuntu / Mint**:
  ```bash
  ./packaging/debian/build-deb.sh
  sudo apt install ./unirepo_1.1.0_*.deb
  ```
- **Fedora / openSUSE**:
  ```bash
  rpmbuild -bb packaging/fedora/unirepo.spec
  ```
- **Gentoo**:
  Use [packaging/gentoo/unirepo-1.1.0.ebuild](packaging/gentoo/unirepo-1.1.0.ebuild) in a local overlay (`emerge sys-apps/unirepo`).
- **Linux From Scratch (LFS)**:
  UniRepo bundles SQLite and uses `rustls`, so it only requires `rustc`, `cargo`, and `gcc`:
  ```bash
  git clone https://github.com/hollowthemodder/unirepo.git
  cd unirepo
  cargo build --release --locked
  install -Dm755 target/release/unirepo /usr/bin/unirepo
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

There are currently **54 packages** available in the default repository — see [PACKAGES.md](PACKAGES.md) for the full list (AppImages, `.deb`, `.tar.*`, and Flatpak).

## Custom Repositories

By default, UniRepo syncs from:
- **Linux**: `https://raw.githubusercontent.com/hollowthemodder/unirepo-repo/main`
- **Windows**: `https://raw.githubusercontent.com/hollowthemodder/unirepo-repo-win/main`

You can point it at any compatible repository using `--repo-url <URL>` or `UNIREPO_REPO_URL`.
