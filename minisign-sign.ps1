# Signs a file with the Chocola release key (minisign), writing <file>.minisig.
# The trusted comment is the file name; Chocola checks it, so a signed file
# can't be passed off under another name. Used for shader packages
# (publish-shader.ps1) and app installers (build-installer.sh, auto-update).
#
# The key lives DPAPI-encrypted in ~/.minisign/chocola-shaders.key.dpapi
# (readable only by this Windows account) and is decrypted to a private temp
# folder just for signing. If it is ever lost, make a new key pair, replace
# shader-signing.pub and ship a Chocola update.
param([Parameter(Mandatory = $true)][string]$File)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Security

$PubKey    = Join-Path $PSScriptRoot "shader-signing.pub"
$SecretKey = Join-Path $HOME ".minisign\chocola-shaders.key.dpapi"

$File = (Resolve-Path $File).Path
$name = Split-Path -Leaf $File
$sig = "$File.minisig"
$keyDir = Join-Path ([IO.Path]::GetTempPath()) ("chocola-key-" + [guid]::NewGuid())
New-Item -ItemType Directory $keyDir | Out-Null
try {
    $keyFile = Join-Path $keyDir "k"
    $plain = [Security.Cryptography.ProtectedData]::Unprotect(
        [IO.File]::ReadAllBytes($SecretKey), $null, "CurrentUser")
    [IO.File]::WriteAllBytes($keyFile, $plain)
    [Array]::Clear($plain, 0, $plain.Length)
    minisign -S -s $keyFile -t $name -m $File -x $sig | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Signing failed." }
} finally {
    Remove-Item -Recurse -Force $keyDir
}
minisign -V -p $PubKey -m $File -x $sig -q
if ($LASTEXITCODE -ne 0) { throw "The new signature doesn't verify against shader-signing.pub." }
Write-Host "Signed: $sig"
