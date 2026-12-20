# Copyright 2026 UniRepo Contributors
# Distributed under the terms of the MIT License

EAPI=8

inherit git-r3

DESCRIPTION="Universal cross-distribution Linux package manager"
HOMEPAGE="https://github.com/hollowthemodder/unirepo"
EGIT_REPO_URI="https://github.com/hollowthemodder/unirepo.git"

LICENSE="MIT"
SLOT="0"
KEYWORDS="~amd64 ~arm64"

BDEPEND="
	>=dev-lang/rust-1.75.0
	virtual/pkgconfig
"

src_compile() {
	cargo build --release --locked || die "cargo build failed"
}

src_test() {
	cargo test --locked || die "cargo test failed"
}

src_install() {
	dobin target/release/unirepo
	dodoc README.md PACKAGES.md
}
