#!/usr/bin/env bash
# Build a release Chocola.exe and a Windows .msi installer.
# Usage (from the repo root, git-bash):
#   ./build-installer.sh                 # release: needs the CA signing cert
#   ./build-installer.sh --self-signed   # local test build, trusted on this PC only
set -euo pipefail
cd "$(dirname "$0")"

SIGN_ARGS=()
if [[ "${1:-}" == "--self-signed" ]]; then
  SIGN_ARGS=(-AllowSelfSigned)
fi

powershell -Command "Stop-Process -Name Chocola,VRCOSC_TOOLKIT -Force -ErrorAction SilentlyContinue" || true

# Static CRT so the installer does not need a separate VC++ redistributable.
export RUSTFLAGS="-C target-feature=+crt-static"

echo "==> cargo build --release (Chocola.exe)"
cargo build --release --locked

echo "==> Authenticode sign exe"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./sign-release.ps1" \
  -Path "./target/release/Chocola.exe" "${SIGN_ARGS[@]}"

echo "==> cargo wix (MSI installer)"
# --no-build: we already built release with crt-static.
cargo wix --nocapture --no-build

echo "==> Authenticode sign MSI"
VER=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./sign-release.ps1" \
  -Path "./target/wix/Chocola-${VER}-x86_64.msi" "${SIGN_ARGS[@]}"

echo
echo "Installer:"
ls -la target/wix/*.msi
