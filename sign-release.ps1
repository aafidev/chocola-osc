# Authenticode-sign Chocola.exe / the MSI.
#
# Prefers a CA-issued code signing cert in CurrentUser\My (e.g. Certum
# SimplySign: start SimplySign Desktop and log in first so the cert shows up).
# Without a CA cert the script FAILS, unless -AllowSelfSigned is passed: then
# it uses a local self-signed "CN=Aayuri" cert (non-exportable key) that only
# verifies on THIS machine (it is added to CurrentUser\TrustedPublisher + Root
# here); other PCs still see "Unknown publisher". Never ship such a build.
param(
    [Parameter(Mandatory = $true)]
    [string[]]$Path,
    [switch]$AllowSelfSigned
)

$ErrorActionPreference = "Stop"
$subject = "CN=Aayuri"
$friendly = "Chocola Code Signing (self-signed)"

$signtool = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe" |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName
if (-not $signtool) { throw "signtool.exe not found (Windows SDK 10)" }

$valid = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
    Where-Object { $_.NotAfter -gt (Get-Date) -and $_.HasPrivateKey }

$cert = $valid | Where-Object { $_.Issuer -ne $_.Subject } |
    Sort-Object NotAfter -Descending | Select-Object -First 1

if ($cert) {
    Write-Host "Signing with CA cert: $($cert.Subject) (issuer $($cert.Issuer))"
} elseif (-not $AllowSelfSigned) {
    throw "No CA-issued code signing cert found. Log in to SimplySign, or pass -AllowSelfSigned for a local-only test build."
} else {
    Write-Warning "LOCAL BUILD: using self-signed $subject (trusted on this PC only). Do not distribute this build."
    $cert = $valid | Where-Object { $_.Subject -eq $subject } | Select-Object -First 1
    if (-not $cert) {
        $cert = New-SelfSignedCertificate `
            -Type CodeSigningCert `
            -Subject $subject `
            -FriendlyName $friendly `
            -KeyAlgorithm RSA `
            -KeyLength 2048 `
            -HashAlgorithm SHA256 `
            -KeyExportPolicy NonExportable `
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
}

foreach ($f in $Path) {
    if (-not (Test-Path $f)) { throw "missing $f" }
    & $signtool sign /fd SHA256 /td SHA256 /tr http://timestamp.digicert.com /sha1 $cert.Thumbprint /d "Chocola - VRChat OSC Toolkit" $f
    if ($LASTEXITCODE -ne 0) { throw "signtool failed on $f" }
    $sig = Get-AuthenticodeSignature $f
    Write-Host ("{0}: {1} signer={2}" -f $f, $sig.Status, $sig.SignerCertificate.Subject)
    if ($sig.Status -ne "Valid") { throw "signature on $f is $($sig.Status)" }
}
