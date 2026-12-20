Name:           unirepo
Version:        1.1.0
Release:        1%{?dist}
Summary:        Universal cross-distribution Linux package manager

License:        MIT
URL:            https://github.com/hollowthemodder/unirepo
Source0:        %{url}/archive/refs/heads/main.tar.gz

BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  rustc

%description
UniRepo is an AUR-inspired, cross-distribution Linux package manager
supporting AppImage, DEB, RPM, Tar, and Flatpak packages across Arch,
Debian, Ubuntu, Fedora, Gentoo, openSUSE, and LFS.

%prep
%autosetup -n unirepo-main

%build
cargo build --release --locked

%check
cargo test --locked

%install
install -Dm755 target/release/unirepo %{buildroot}%{_bindir}/unirepo
install -Dm644 README.md %{buildroot}%{_docdir}/%{name}/README.md
install -Dm644 PACKAGES.md %{buildroot}%{_docdir}/%{name}/PACKAGES.md

%files
%doc README.md PACKAGES.md
%{_bindir}/unirepo
