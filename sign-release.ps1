# Sign Chocola.exe / the MSI with a local self-signed Authenticode cert.
# This is free. It is NOT a publicly trusted CA cert: other PCs still show
# "Unknown publisher" / SmartScreen until you buy OV/EV or publish via Store.
# On THIS machine the cert is added to CurrentUser\TrustedPublisher so the
# signature verifies as Valid. Defender's Bearfoos.A!ml heuristic can still
# fire; submit the file at https://www.microsoft.com/wdsi/filesubmission
param(
    [Parameter(Mandatory = $true)]
    [string[]]$Path
)

$ErrorActionPreference = "Stop"
$subject = "CN=Aayuri"
$friendly = "Chocola Code Signing (self-signed)"

$signtool = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe" |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName
if (-not $signtool) { throw "signtool.exe not found (Windows SDK 10)" }

$cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
    Where-Object { $_.Subject -eq $subject -and $_.NotAfter -gt (Get-Date) } |
    Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate `
        -Type CodeSigningCert `
        -Subject $subject `
        -FriendlyName $friendly `
        -KeyAlgorithm RSA `
        -KeyLength 2048 `
        -HashAlgorithm SHA256 `
        -CertStoreLocation Cert:\CurrentUser\My `
        -NotAfter (Get-Date).AddYears(3)
    Write-Host "Created self-signed code signing cert $($cert.Thumbprint)"
}

foreach ($storeName in @("TrustedPublisher", "Root")) {
    $existing = Get-ChildItem "Cert:\CurrentUser\$storeName" -ErrorAction SilentlyContinue |
        Where-Object { $_.Thumbprint -eq $cert.Thumbprint }
    if (-not $existing) {
        $store = New-Object System.Security.Cryptography.X509Certificates.X509Store($storeName, "CurrentUser")
        $store.Open("ReadWrite")
        $store.Add($cert)
        $store.Close()
        Write-Host "Installed cert into CurrentUser\$storeName"
    }
}

foreach ($f in $Path) {
    if (-not (Test-Path $f)) { throw "missing $f" }
    & $signtool sign /fd SHA256 /td SHA256 /tr http://timestamp.digicert.com /sha1 $cert.Thumbprint /d "Chocola - VRChat OSC Toolkit" $f
    if ($LASTEXITCODE -ne 0) { throw "signtool failed on $f" }
    $sig = Get-AuthenticodeSignature $f
    Write-Host ("{0}: {1} signer={2}" -f $f, $sig.Status, $sig.SignerCertificate.Subject)
}
