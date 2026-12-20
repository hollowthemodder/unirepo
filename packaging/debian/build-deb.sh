#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="1.1.0"
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

cd "$ROOT_DIR"
cargo build --release --locked

mkdir -p "$STAGE/DEBIAN" "$STAGE/usr/bin" "$STAGE/usr/share/doc/unirepo"
install -Dm755 "target/release/unirepo" "$STAGE/usr/bin/unirepo"
install -Dm644 "README.md" "$STAGE/usr/share/doc/unirepo/README.md"
install -Dm644 "PACKAGES.md" "$STAGE/usr/share/doc/unirepo/PACKAGES.md"

cat > "$STAGE/DEBIAN/control" <<EOF
Package: unirepo
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: hollowthemodder
Description: Universal cross-distribution Linux package manager
 AUR-inspired package manager for AppImage, DEB, RPM, Tar, and Flatpak.
EOF

OUT="unirepo_${VERSION}_${ARCH}.deb"
dpkg-deb --build "$STAGE" "$OUT"
echo "Built $OUT (install with: sudo apt install ./$OUT)"
