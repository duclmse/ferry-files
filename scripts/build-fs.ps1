#Requires -Version 5.1
<#
.SYNOPSIS
Builds fs for Windows (fsd, fs and the rar2zip and sftpd extensions, release mode) and bundles
it in a folder to copy to another PC and install there.

.DESCRIPTION
The build is scripts\fs\build.ps1's, which stops an fsd running from target\release first and
starts it again after (-NoRestart leaves it stopped). The bundle is target\release\bundle\fs:
  fsd.exe, fs.exe
  extensions\rar2zip, extensions\sftpd   each extension with its extension.toml
  install.ps1        scripts\fs\install.ps1, which installs from the folder it's in: to
                     Program Files\fs, with a config indexing every drive inside the PC
                     (-Service also registers the FsDaemon service; needs admin)
  config.example.toml   every setting at its default (scripts\fs\config.default.toml)
  USAGE.md           docs\fs\USAGE.md
  licenses           UnRAR's, which rar2zip is built with
With -Zip, the folder is also zipped as fs-<version>-windows-<arch>.zip beside it.

The extensions need a C++ compiler (MSVC's, with the Rust toolchain's usual setup): the unrar
crate compiles RARLAB's UnRAR source.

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

& (Join-Path $PSScriptRoot "fs\build.ps1") -NoRestart:$NoRestart
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$version = (Select-String -Path (Join-Path $root "crates\fs-server\Cargo.toml") -Pattern '^version = "(.*)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$dir = Join-Path $release "bundle\fs"
Write-Host "==> Bundling fs $version in $dir"
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory $dir | Out-Null
Copy-Item "$release\fsd.exe", "$release\fs.exe" $dir
foreach ($ext in "rar2zip", "sftpd") {
    $to = Join-Path $dir "extensions\$ext"
    New-Item -ItemType Directory $to | Out-Null
    Copy-Item "$release\fs-ext-$ext.exe" $to
    Copy-Item (Join-Path $root "crates\fs-ext-$ext\extension.toml") $to
}
Copy-Item (Join-Path $PSScriptRoot "fs\install.ps1") $dir
Copy-Item (Join-Path $PSScriptRoot "fs\config.default.toml") "$dir\config.example.toml"
Copy-Item (Join-Path $root "docs\fs\USAGE.md") $dir

# UnRAR's license, from the source the unrar crate compiled (its license asks that it go with
# the program).
New-Item -ItemType Directory "$dir\licenses" | Out-Null
Push-Location $root
try {
    $meta = cargo metadata --format-version 1 --locked | ConvertFrom-Json
} finally { Pop-Location }
$unrar = $meta.packages | Where-Object { $_.name -eq "unrar_sys" } | Select-Object -First 1
$license = if ($unrar) { Join-Path (Split-Path $unrar.manifest_path) "vendor\unrar\license.txt" }
if ($license -and (Test-Path $license)) {
    Copy-Item $license "$dir\licenses\UnRAR-license.txt"
} else {
    Write-Warning "UnRAR's license.txt wasn't found in the unrar_sys crate; the bundle goes without it."
}
Write-Host "==> fs ${version}: $dir"

if ($Zip) {
    $arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }
    $zipPath = Join-Path $release "bundle\fs-$version-windows-$arch.zip"
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    Compress-Archive -Path $dir -DestinationPath $zipPath
    Write-Host "==> Zipped: $zipPath"
}
