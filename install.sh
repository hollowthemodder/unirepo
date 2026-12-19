#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: Rust/Cargo is required to build UniRepo."
  echo "Install it via your distro package manager or https://rustup.rs"
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo ":: Building and installing UniRepo..."
cargo install --path .

if [[ ":${PATH}:" != *":${HOME}/.cargo/bin:"* ]]; then
  echo "note: add ~/.cargo/bin to your PATH to run 'unirepo' from anywhere:"
  echo "  export PATH=\"\$HOME/.cargo/bin:\$PATH\""
fi

echo ":: Synchronizing package repository..."
"${HOME}/.cargo/bin/unirepo" -Sy
echo ":: Done! Run 'unirepo --help' to get started."
