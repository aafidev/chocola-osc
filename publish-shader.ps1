# Signs a Perplexity shader package and publishes it as a GitHub release,
# which Chocola's "Install in Unity" button downloads and verifies.
#
#   1. In Unity: Tools > Aayuri > Export Perplexity Shader Package
#      (file name PerplexityShader-Aayuri-vX.Y.Z.unitypackage, matching version.txt)
#   2. Commit and push the shader repo, then push the tag:  git tag vX.Y.Z; git push origin vX.Y.Z
#   3. .\publish-shader.ps1 -Package <file> [-Notes "what changed"]
#
# The signing key lives DPAPI-encrypted in ~/.minisign/chocola-shaders.key.dpapi
# (readable only by this Windows account). It is decrypted to a private temp
# folder just for signing. If it is ever lost, make a new key pair, replace
# shader-signing.pub and ship a Chocola update.
param(
    [Parameter(Mandatory = $true)][string]$Package,
    [string]$Notes = "",
    [switch]$SignOnly
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Security

$Repo      = "aafidev/PerplexityShader"
$Folder    = "Assets/Aayuri's Shaders/Perplexity Shader - Aayuri"
$PubKey    = Join-Path $PSScriptRoot "shader-signing.pub"
$SecretKey = Join-Path $HOME ".minisign\chocola-shaders.key.dpapi"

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

# --- Sign. The trusted comment is the file name; Chocola checks it.
$sig = "$Package.minisig"
$keyDir = Join-Path ([IO.Path]::GetTempPath()) ("chocola-key-" + [guid]::NewGuid())
New-Item -ItemType Directory $keyDir | Out-Null
try {
    $keyFile = Join-Path $keyDir "k"
    $plain = [Security.Cryptography.ProtectedData]::Unprotect(
        [IO.File]::ReadAllBytes($SecretKey), $null, "CurrentUser")
    [IO.File]::WriteAllBytes($keyFile, $plain)
    [Array]::Clear($plain, 0, $plain.Length)
    minisign -S -s $keyFile -t $name -m $Package -x $sig | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Signing failed." }
} finally {
    Remove-Item -Recurse -Force $keyDir
}
minisign -V -p $PubKey -m $Package -x $sig -q
if ($LASTEXITCODE -ne 0) { throw "The new signature doesn't verify against shader-signing.pub." }
Write-Host "Signed: $sig"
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
