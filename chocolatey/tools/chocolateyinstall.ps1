$ErrorActionPreference = 'Stop'

# @VERSION@ / @SHA256@ are filled in by ..\pack.ps1 from the GitHub release.
# Uninstall needs no script: Chocolatey's auto-uninstaller removes the MSI.
Install-ChocolateyPackage -PackageName $env:ChocolateyPackageName `
  -FileType 'msi' `
  -Url64bit 'https://github.com/aafidev/chocola-osc/releases/download/v@VERSION@/Chocola-@VERSION@-x86_64.msi' `
  -Checksum64 '@SHA256@' `
  -ChecksumType64 'sha256' `
  -SilentArgs "/qn /norestart /l*v `"$env:TEMP\chocola.$env:ChocolateyPackageVersion.MsiInstall.log`"" `
  -ValidExitCodes @(0, 3010, 1641)
