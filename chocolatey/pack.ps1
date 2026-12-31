# Build the Chocolatey package for a published Chocola release.
#
#   powershell -ExecutionPolicy Bypass -File .\chocolatey\pack.ps1 0.4.9
#   choco push .\target\chocolatey\chocola.0.4.9.nupkg --source https://push.chocolatey.org/
#
# The checksum is taken from the MSI on the GitHub release (what choco users
# will download), not from a local build, so the two can never drift.
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$out  = Join-Path $here '..\target\chocolatey'
$url  = "https://github.com/aafidev/chocola-osc/releases/download/v$Version/Chocola-$Version-x86_64.msi"

Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force (Join-Path $out 'tools') | Out-Null

$msi = Join-Path $out "Chocola-$Version-x86_64.msi"
Write-Host "Downloading $url"
Invoke-WebRequest $url -OutFile $msi -UseBasicParsing
$sha = (Get-FileHash $msi -Algorithm SHA256).Hash
Remove-Item $msi
Write-Host "SHA256 $sha"

$nuspec = [IO.File]::ReadAllText((Join-Path $here 'chocola.nuspec')).Replace('@VERSION@', $Version)
[IO.File]::WriteAllText((Join-Path $out 'chocola.nuspec'), $nuspec)
(Get-Content (Join-Path $here 'tools\chocolateyinstall.ps1') -Raw).
  Replace('@VERSION@', $Version).Replace('@SHA256@', $sha) |
  Set-Content (Join-Path $out 'tools\chocolateyinstall.ps1') -NoNewline

& choco pack (Join-Path $out 'chocola.nuspec') --version $Version --out $out
if ($LASTEXITCODE -ne 0) { throw "choco pack exited $LASTEXITCODE" }
