# Install (or upgrade) Chocola via winget from the manifests in this folder.
#
# First time only (one admin prompt): enables local winget manifests on this PC.
# After that, plain users can install/upgrade from this folder.
#
#   powershell -ExecutionPolicy Bypass -File .\winget\install.ps1
$ErrorActionPreference = "Stop"

function Test-LocalManifestsEnabled {
    $out = & winget settings --enable LocalManifestFiles 2>&1 | Out-String
    # Already enabled → success message or "already enabled"; disabled without admin fails.
    return ($LASTEXITCODE -eq 0) -or ($out -match 'already enabled|Enabled')
}

# winget only accepts --manifest when LocalManifestFiles is on (machine policy).
$probe = & winget settings 2>&1 | Out-String
# Try enable; if it needs elevation, relaunch this script elevated once.
$enableOut = & winget settings --enable LocalManifestFiles 2>&1 | Out-String
if ($LASTEXITCODE -ne 0 -and $enableOut -match 'administrators|admin|elevat|disabled') {
    Write-Host "Local winget manifests are off on this PC. Requesting admin once to turn them on…"
    $self = $MyInvocation.MyCommand.Path
    $p = Start-Process -FilePath "powershell.exe" -Verb RunAs -Wait -PassThru -ArgumentList @(
        "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $self
    )
    exit $p.ExitCode
}

$here = $PSScriptRoot
$ver = Get-ChildItem (Join-Path $here "Aayuri.Chocola") -Directory |
    Sort-Object { [version]$_.Name } -Descending |
    Select-Object -First 1
if (-not $ver) { throw "No version folder under winget\Aayuri.Chocola" }

$path = $ver.FullName
Write-Host "Installing Chocola $($ver.Name) via winget from:"
Write-Host "  $path"
& winget install --manifest $path --accept-package-agreements --accept-source-agreements
if ($LASTEXITCODE -ne 0) { throw "winget exited $LASTEXITCODE" }
