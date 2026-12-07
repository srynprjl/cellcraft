# Build a Windows bundle.
#
#   powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1
#   powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -Installer
#
# The first form produces packaging\windows\dist\CellCraft-<version>-windows-x64.zip;
# -Installer additionally runs Inno Setup (iscc must be on PATH) to build the .exe installer.

param(
    [switch]$Installer
)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Push-Location $root
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

    $dist = Join-Path $PSScriptRoot 'dist'
    $bundle = Join-Path $dist 'CellCraft'
    if (Test-Path $bundle) { Remove-Item -Recurse -Force $bundle }
    New-Item -ItemType Directory -Force -Path $bundle | Out-Null

    Copy-Item (Join-Path $root 'target\release\cellcraft.exe') $bundle
    Copy-Item (Join-Path $root 'LICENSE') $bundle
    Copy-Item (Join-Path $root 'README.md') $bundle

    $zip = Join-Path $dist 'CellCraft-0.1.0-windows-x64.zip'
    Remove-Item -Force $zip -ErrorAction SilentlyContinue
    Compress-Archive -Path $bundle -DestinationPath $zip
    Write-Host "wrote $zip"

    if ($Installer) {
        iscc (Join-Path $PSScriptRoot 'cellcraft.iss')
        if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed" }
    }
}
finally {
    Pop-Location
}
