# Veröffentlicht eine neue FerroFiles-Version als GitHub-Release.
# Der eingebaute Update-Dienst findet sie danach automatisch.
#
# Ablauf:
#   1. Version in Cargo.toml erhöhen (z. B. 0.2.0 -> 0.3.0) und committen
#   2. powershell -ExecutionPolicy Bypass -File .\release.ps1 [-Notes "Was ist neu"]
#
# Das Skript baut Release, Portable-ZIP und Installer, pusht den Branch, setzt das Tag
# v<version> und lädt FerroFiles.exe (für den Updater), Installer und ZIP hoch.
# Notizen zweisprachig: oben Englisch, dann eine Zeile <!-- deutsch -->, darunter Deutsch.
# Ohne -Notes erzeugt GitHub die Notizen aus den Commits.

param([string]$Notes = "")

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$tag = "v$version"

if (git status --porcelain) { throw "Es gibt nicht committete Änderungen – erst committen." }
if (git tag -l $tag) { throw "Tag $tag gibt es schon – Version in Cargo.toml erhöhen." }
gh auth status | Out-Null
if ($LASTEXITCODE -ne 0) { throw "GitHub-CLI nicht angemeldet (gh auth login)." }

& "$PSScriptRoot\build-portable.ps1"
& "$PSScriptRoot\build-installer.ps1"

Write-Host "Pushe Branch und Tag $tag ..."
git push origin HEAD
if ($LASTEXITCODE -ne 0) { throw "git push fehlgeschlagen" }
git tag -a $tag -m "FerroFiles $version"
git push origin $tag
if ($LASTEXITCODE -ne 0) { throw "Tag konnte nicht gepusht werden" }

$ghArgs = @($tag, "target\release\FerroFiles.exe", "dist\FerroFiles-Setup-$version.exe", "dist\FerroFiles-portable-$version.zip", "--title", "FerroFiles $version")
if ($Notes) { $ghArgs += @("--notes", $Notes) } else { $ghArgs += "--generate-notes" }
gh release create @ghArgs
if ($LASTEXITCODE -ne 0) { throw "Release konnte nicht erstellt werden" }

Write-Host "Fertig: https://github.com/chrxscode/ferrofiles/releases/tag/$tag"
