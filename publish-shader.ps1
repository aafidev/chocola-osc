# Signs a Perplexity shader package and publishes it as a GitHub release,
# which Chocola's "Install in Unity" button downloads and verifies.
#
#   1. In Unity: Tools > Aayuri > Export Perplexity Shader Package
#      (file name PerplexityShader-Aayuri-vX.Y.Z.unitypackage, matching version.txt)
#   2. Commit and push the shader repo, then push the tag:  git tag vX.Y.Z; git push origin vX.Y.Z
#   3. .\publish-shader.ps1 -Package <file> [-Notes "what changed"]
#
# Signing is minisign-sign.ps1 (key handling is described there).
param(
    [Parameter(Mandatory = $true)][string]$Package,
    [string]$Notes = "",
    [switch]$SignOnly
)
$ErrorActionPreference = "Stop"

$Repo      = "aafidev/PerplexityShader"
$Folder    = "Assets/Aayuri's Shaders/Perplexity Shader - Aayuri"

$Package = (Resolve-Path $Package).Path
$name = Split-Path -Leaf $Package
if ($name -notmatch '^PerplexityShader-Aayuri-(v\d+\.\d+\.\d+)\.unitypackage$') {
    throw "Expected a file named PerplexityShader-Aayuri-vX.Y.Z.unitypackage, got '$name'."
}
$tag = $Matches[1]

# --- Content check: only the shader folder may carry code, and the version must match.
$work = Join-Path ([IO.Path]::GetTempPath()) ("chocola-publish-" + [guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
try {
    # Windows' bsdtar; a GNU tar earlier on PATH (Git Bash) can't take C:\ paths.
    & "$env:SystemRoot\System32\tar.exe" -xzf $Package -C $work
    if ($LASTEXITCODE -ne 0) { throw "Couldn't read the package." }
    $entries = Get-ChildItem $work -Directory | ForEach-Object {
        $p = Join-Path $_.FullName "pathname"
        if (Test-Path $p) {
            [pscustomobject]@{ Path = (Get-Content $p -TotalCount 1); Dir = $_.FullName }
        }
    }
    $outside = $entries | Where-Object { -not $_.Path.StartsWith($Folder) }
    foreach ($e in $outside) { Write-Warning "Outside the shader folder: $($e.Path)" }
    $code = $outside | Where-Object { $_.Path -match '\.(cs|dll|asmdef|asmref|so|exe)$' }
    if ($code) { throw "The package contains code outside the shader folder; re-export it." }

    $ver = $entries | Where-Object { $_.Path -eq "$Folder/version.txt" }
    if (-not $ver) { throw "The package has no version.txt." }
    $pkgVersion = (Get-Content (Join-Path $ver.Dir "asset") -TotalCount 1).Trim()
    if ($pkgVersion -ne $tag) { throw "version.txt says $pkgVersion but the file name says $tag." }
    Write-Host "Package OK: $($entries.Count) entries, version $tag."
} finally {
    Remove-Item -Recurse -Force $work
}

# --- Sign with the Chocola release key (trusted comment = file name).
& (Join-Path $PSScriptRoot "minisign-sign.ps1") -File $Package
$sig = "$Package.minisig"
if ($SignOnly) { return }

# --- Publish to GitHub with the gh CLI (it holds the login; no token here).
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    throw "The GitHub CLI isn't installed. Install it and run 'gh auth login'."
}
gh api "repos/$Repo/commits/$tag" *> $null
if ($LASTEXITCODE -ne 0) {
    throw "Tag $tag isn't on GitHub yet. Push it first: git push origin $tag"
}
gh release create $tag --repo $Repo --title "Perplexity $tag" --notes $Notes "$Package" "$sig"
if ($LASTEXITCODE -ne 0) { throw "Publishing the release failed." }
Write-Host "Published https://github.com/$Repo/releases/tag/$tag"
