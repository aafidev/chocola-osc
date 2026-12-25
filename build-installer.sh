#!/usr/bin/env bash
# Build a release Chocola.exe and a Windows .msi installer.
# Usage (from the repo root, git-bash):
#   ./build-installer.sh                 # release: needs the CA signing cert
#   ./build-installer.sh --self-signed   # local test build, trusted on this PC only
#   ./build-installer.sh --dev           # dev-feature build -> Chocola-X.Y.Z-dev-x86_64.msi
# Flags combine. A dev MSI is never minisigned: it must not become a release
# asset (the auto-updater only accepts Chocola-X.Y.Z-x86_64.msi anyway).
set -euo pipefail
cd "$(dirname "$0")"

SIGN_ARGS=()
FEATURES=()
DEV=0
for arg in "$@"; do
  case "$arg" in
    --self-signed) SIGN_ARGS=(-AllowSelfSigned) ;;
    --dev) DEV=1; FEATURES=(--features dev) ;;
    *) echo "unknown flag: $arg" >&2; exit 2 ;;
  esac
done

powershell -Command "Stop-Process -Name Chocola,VRCOSC_TOOLKIT -Force -ErrorAction SilentlyContinue" || true

# Static CRT so the installer does not need a separate VC++ redistributable.
export RUSTFLAGS="-C target-feature=+crt-static"

echo "==> cargo build --release (Chocola.exe)"
cargo build --release --locked "${FEATURES[@]}"

echo "==> Authenticode sign exe"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./sign-release.ps1" \
  -Path "./target/release/Chocola.exe" "${SIGN_ARGS[@]}"

echo "==> cargo wix (MSI installer)"
# --no-build: we already built release with crt-static.
cargo wix --nocapture --no-build

VER=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')
MSI="./target/wix/Chocola-${VER}-x86_64.msi"
if [[ $DEV == 1 ]]; then
  mv -f "$MSI" "./target/wix/Chocola-${VER}-dev-x86_64.msi"
  MSI="./target/wix/Chocola-${VER}-dev-x86_64.msi"
fi

echo "==> Authenticode sign MSI"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./sign-release.ps1" \
  -Path "$MSI" "${SIGN_ARGS[@]}"

if [[ $DEV == 0 ]]; then
  echo "==> minisign MSI (auto-update checks this; upload the .minisig with the MSI)"
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File "./minisign-sign.ps1" -File "$MSI"
fi

echo
echo "Installer:"
ls -la "$MSI"*
