#!/usr/bin/env bash
# Build a release Chocola.exe and a Windows .msi installer.
# Usage (from the repo root, git-bash):
#   ./build-installer.sh
set -euo pipefail
cd "$(dirname "$0")"

powershell -Command "Stop-Process -Name Chocola,VRCOSC_TOOLKIT -Force -ErrorAction SilentlyContinue" || true

# Static CRT so the installer does not need a separate VC++ redistributable.
export RUSTFLAGS="-C target-feature=+crt-static"

echo "==> cargo build --release (Chocola.exe)"
cargo build --release

echo "==> Authenticode sign exe (CA cert if present, else self-signed)"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./sign-release.ps1" \
  -Path "./target/release/Chocola.exe"

echo "==> cargo wix (MSI installer)"
# --no-build: we already built release with crt-static.
cargo wix --nocapture --no-build

echo "==> Authenticode sign MSI"
VER=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./sign-release.ps1" \
  -Path "./target/wix/Chocola-${VER}-x86_64.msi"

echo
echo "Installer:"
ls -la target/wix/*.msi
