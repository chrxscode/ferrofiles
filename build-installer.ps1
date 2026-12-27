# Packt target\release\FerroFiles.exe in den Installer dist\FerroFiles-Setup-<version>.exe.
# Vorher build-portable.ps1 ausführen (baut die EXE). Braucht Inno Setup:
#   winget install --id JRSoftware.InnoSetup --scope user

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$built = (Get-Item "target\release\FerroFiles.exe").VersionInfo.ProductVersion
if ($built -ne $version) { throw "target\release\FerroFiles.exe hat Version $built statt $version - erst build-portable.ps1 ausführen." }
$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup fehlt: winget install --id JRSoftware.InnoSetup --scope user" }
& $iscc /Qp "/DVersion=$version" installer.iss
if ($LASTEXITCODE -ne 0) { throw "Installer konnte nicht gebaut werden" }
Write-Host "Fertig: dist\FerroFiles-Setup-$version.exe"
