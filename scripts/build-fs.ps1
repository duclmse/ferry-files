#Requires -Version 5.1
<#
.SYNOPSIS
Builds fs for Windows (fsd, fs and the sftpd extension, release mode) and bundles
it in a folder to copy to another PC and install there.

.DESCRIPTION
The build is scripts\fs\setup.ps1 build's, which stops an fsd running from target\release first and
starts it again after (-NoRestart leaves it stopped). The bundle is target\release\bundle\fs:
  fsd.exe, fs.exe
  extensions\sftpd  the extension with its extension.toml
  setup.ps1          scripts\fs\setup.ps1, whose install installs from the folder it's in:
                     to Program Files\fs, with a config indexing every drive inside the PC
                     (setup.ps1 install -Service also registers the FsDaemon service;
                     needs admin)
  config.example.toml   every setting at its default (scripts\fs\config.default.toml)
  USAGE.md           docs\fs\USAGE.md
With -Zip, the folder is also zipped as fs-<version>-windows-<arch>.zip beside it.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\build-fs.ps1 -Zip
#>
param(
    [switch]$NoRestart,
    [switch]$Zip
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$release = Join-Path $root "target\release"

# setup.ps1 passes its options on as it got them, and "-NoRestart:$false" would come out as
# -NoRestart and a stray "False": name the switch only when it's set.
$setup = Join-Path $PSScriptRoot "fs\setup.ps1"
if ($NoRestart) { & $setup build -NoRestart } else { & $setup build }
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$version = (Select-String -Path (Join-Path $root "crates\fs-daemon\Cargo.toml") -Pattern '^version = "(.*)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$dir = Join-Path $release "bundle\fs"
Write-Host "==> Bundling fs $version in $dir"
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory $dir | Out-Null
Copy-Item "$release\fsd.exe", "$release\fs.exe" $dir
foreach ($ext in "sftpd") {
    $to = Join-Path $dir "extensions\$ext"
    New-Item -ItemType Directory $to | Out-Null
    Copy-Item "$release\fs-ext-$ext.exe" $to
    Copy-Item (Join-Path $root "crates\fs-ext-$ext\extension.toml") $to
}
Copy-Item (Join-Path $PSScriptRoot "fs\setup.ps1") $dir
Copy-Item (Join-Path $PSScriptRoot "fs\config.default.toml") "$dir\config.example.toml"
Copy-Item (Join-Path $root "docs\fs\USAGE.md") $dir

Write-Host "==> fs ${version}: $dir"

if ($Zip) {
    $arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }
    $zipPath = Join-Path $release "bundle\fs-$version-windows-$arch.zip"
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    Compress-Archive -Path $dir -DestinationPath $zipPath
    Write-Host "==> Zipped: $zipPath"
}
