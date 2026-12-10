<#
.SYNOPSIS
Builds Ferry (crates/ferry-ui) for Windows and bundles it with what it runs with, in
PowerShell: scripts/build-ferry.sh does the same from Git Bash, and on macOS and Linux.

.DESCRIPTION
The bundle is a Ferry folder in crates/ferry-ui/target/<profile>/bundle, holding:
- Ferry.exe, with the app's icon built in (build.rs).
- ferry-fsd.exe, the search daemon, where fsd_service.rs looks first. It's built from the
  workspace's fs-daemon into libs/fsd, so it speaks the app's protocol version, and built again
  only when it's missing or its crates have changed since. -Fsd C:\path\fsd.exe (or FERRY_FSD)
  bundles that one instead. The build has fs-daemon's ipc feature (the named pipe Ferry asks on)
  and http (fsd's HTTP server, which Ferry's settings for its service turn on); -FsdFeatures
  LIST names the others instead of http (http,grpc adds the gRPC server, none leaves ipc
  alone), and libs/fsd's is built again when it has other features. Ferry's settings turn
  gRPC off: set grpc_enabled = true under [api] in its config.toml
  (%LOCALAPPDATA%\ferry-files\fsd) to use it.
- pdfium.dll, a prebuilt PDFium (bblanchon/pdfium-binaries), and ffmpeg, an LGPL build
  (BtbN/FFmpeg-Builds), fetched into libs/pdfium and libs/ffmpeg by fetch-libs.ps1 when missing.
- licenses, PDFium's, ffmpeg's and UnRAR's.
With -Zip, the folder is also zipped as Ferry-<version>-windows-<arch>.zip beside it.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\build-ferry.ps1 -Debug
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    # A debug build (faster to build; looks for fsd, PDFium and ffmpeg in libs too).
    [switch]$DebugBuild,
    # Build fsd even when libs/fsd's looks up to date.
    [switch]$RebuildFsd,
    # Bundle this fsd.exe instead of building one.
    [string]$Fsd = $env:FERRY_FSD,
    # fs-daemon's features for the fsd built, besides ipc: http, grpc (comma-separated), or none.
    [string]$FsdFeatures = 'http',
    # Zip the bundle too.
    [switch]$Zip,
    # build-ferry.sh's spellings (--debug, --rebuild-fsd, --fsd-features LIST, --zip), read as
    # the parameters above.
    [Parameter(ValueFromRemainingArguments)]
    [string[]]$Rest
)
for ($i = 0; $i -lt $Rest.Count; $i++) {
    $arg = $Rest[$i]
    switch -Regex ($arg) {
        '^--?debug(build)?$' { $DebugBuild = $true }
        '^--?rebuild-?fsd$' { $RebuildFsd = $true }
        '^--?zip$' { $Zip = $true }
        '^--?fsd-?features=(.*)$' { $FsdFeatures = $Matches[1] }
        '^--?fsd-?features$' {
            $i++
            if ($i -ge $Rest.Count) { throw "--fsd-features needs a list, as --fsd-features http,grpc." }
            $FsdFeatures = $Rest[$i]
        }
        default { throw "Unknown option $arg. The options are -Debug, -RebuildFsd, -Fsd C:\path\fsd.exe, -FsdFeatures http,grpc and -Zip." }
    }
}
# ipc always (Ferry asks fsd over it), then the ones asked for, without repeats or spaces.
$fsdFeaturesGiven = $PSBoundParameters.ContainsKey('FsdFeatures') -or
    [bool]($Rest | Where-Object { $_ -match '^--?fsd-?features' })
$FsdFeatures = ((@('ipc') + ($FsdFeatures -split '[,\s]+')) |
    Where-Object { $_ -and $_ -ne 'none' } | Select-Object -Unique) -join ','
# -Debug is PowerShell's own switch (it asks before every step), so it's read as the build's.
if ($PSBoundParameters.ContainsKey('Debug')) { $DebugBuild = $true; $DebugPreference = 'SilentlyContinue' }

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Compress-Archive is many times slower with it.

$root = Split-Path -Parent $PSScriptRoot
$appDir = Join-Path $root 'crates\ferry-ui'
$libs = Join-Path $root 'libs'
$profileName = if ($DebugBuild) { 'debug' } else { 'release' }
$arm = $env:PROCESSOR_ARCHITECTURE -eq 'ARM64'

# Runs a program and stops the script when it fails.
function Invoke-Checked([string]$what, [scriptblock]$run) {
    & $run
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)." }
}

# A folder with something in it (a fetch that failed can leave an empty one).
function Test-Filled([string]$dir) {
    (Test-Path $dir) -and @(Get-ChildItem -Force $dir).Count -gt 0
}

# fsd: the given one, else the workspace's build when it's newer than every file it's built from.
function Test-FsdStale([string]$built) {
    if (-not (Test-Path $built)) { return $true }
    # Built with other features (libs/fsd/features says which; none: ipc alone, as before).
    $stamp = Join-Path $libs 'fsd\features'
    $had = if (Test-Path $stamp) { (Get-Content $stamp -Raw).Trim() } else { 'ipc' }
    if ($had -ne $FsdFeatures) { return $true }
    $at = (Get-Item $built).LastWriteTimeUtc
    $sources = @('crates\fs-daemon', 'crates\fs-common', 'crates\fs-protocol') |
        ForEach-Object { Get-ChildItem -Recurse -File (Join-Path $root $_) }
    $sources += Get-Item (Join-Path $root 'Cargo.lock')
    [bool]($sources | Where-Object { $_.LastWriteTimeUtc -gt $at } | Select-Object -First 1)
}

if ($Fsd) {
    if (-not (Test-Path $Fsd -PathType Leaf)) { throw "The fsd given ($Fsd) isn't a file." }
    Write-Host "fsd: using $Fsd"
    if ($fsdFeaturesGiven) { Write-Warning "fsd: -FsdFeatures is for a build of fsd, not the one given: left out" }
} else {
    $Fsd = Join-Path $libs 'fsd\bin\fsd.exe'
    if ($RebuildFsd -or (Test-FsdStale $Fsd)) {
        Write-Host "fsd: building it into libs/fsd (features $FsdFeatures)..."
        Push-Location $root
        try {
            Invoke-Checked 'Building fsd' {
                cargo install --locked --quiet --force --path crates/fs-daemon --bin fsd `
                    --no-default-features --features $FsdFeatures --root "$libs\fsd" --target-dir target/ferry-fsd
            }
        } finally { Pop-Location }
        Set-Content -Path (Join-Path $libs 'fsd\features') -Value $FsdFeatures
    } else {
        Write-Host "fsd: libs/fsd is up to date (features $FsdFeatures)"
    }
}

$fetch = @('pdfium', 'ffmpeg') | Where-Object { -not (Test-Filled (Join-Path $libs $_)) }
if ($fetch) { & (Join-Path $PSScriptRoot 'fetch-libs.ps1') @fetch }

Write-Host "Ferry: building ($profileName)..."
Push-Location $appDir
try {
    if ($DebugBuild) { Invoke-Checked 'Building Ferry' { cargo build } }
    else { Invoke-Checked 'Building Ferry' { cargo build --release } }
} finally { Pop-Location }

$out = Join-Path $appDir "target\$profileName"
$version = (Select-String -Path (Join-Path $appDir 'Cargo.toml') -Pattern '^version = "(.*)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$dir = Join-Path $out 'bundle\Ferry'

# The bundle is kept between builds. What goes in it is listed first (its path in the bundle,
# and the file it comes from); then a file is copied only when it differs from the one there
# (size or time: a copy keeps its source's time), and a file the bundle no longer gets is
# removed. A build that changed nothing copies nothing, and a Ferry running from the bundle is
# in the way only when its own program changed.
$files = [ordered]@{}
function Add-File([string]$to, [string]$from) { $files[$to] = $from }
function Add-Tree([string]$to, [string]$from) {
    $base = (Resolve-Path $from).Path.TrimEnd('\')
    Get-ChildItem -Recurse -File -Force $base | ForEach-Object {
        Add-File (Join-Path $to $_.FullName.Substring($base.Length + 1)) $_.FullName
    }
}

Add-File 'Ferry.exe' "$out\Ferry.exe"
Add-File 'ferry-fsd.exe' $Fsd
Get-ChildItem (Join-Path $libs 'pdfium') -Recurse -Filter 'pdfium.dll' | Select-Object -First 1 |
    ForEach-Object { Add-File 'pdfium.dll' $_.FullName }
if (Test-Filled (Join-Path $libs 'ffmpeg')) { Add-Tree 'ffmpeg' (Join-Path $libs 'ffmpeg') }
Get-ChildItem (Join-Path $libs 'pdfium') -Filter '*LICENSE*.txt' -ErrorAction SilentlyContinue |
    ForEach-Object { Add-File "licenses\$($_.Name)" $_.FullName }
Get-ChildItem $libs -Filter '*-COPYING.txt' -ErrorAction SilentlyContinue |
    ForEach-Object { Add-File "licenses\$($_.Name)" $_.FullName }
# UnRAR's license, from the source the unrar crate compiled into the app (ferry-ext-archive): its
# license asks that it go with the program.
Push-Location $appDir
try {
    $meta = cargo metadata --format-version 1 --locked | ConvertFrom-Json
} finally { Pop-Location }
$unrar = $meta.packages | Where-Object { $_.name -eq "unrar_sys" } | Select-Object -First 1
$license = if ($unrar) { Join-Path (Split-Path $unrar.manifest_path) "vendor\unrar\license.txt" }
if ($license -and (Test-Path $license)) {
    Add-File 'licenses\UnRAR-license.txt' $license
} else {
    Write-Warning "UnRAR's license.txt wasn't found in the unrar_sys crate; the bundle goes without it."
}

New-Item -ItemType Directory -Force $dir | Out-Null
$copied = 0
foreach ($to in $files.Keys) {
    $from = Get-Item -Force $files[$to]
    $dest = Join-Path $dir $to
    $there = Get-Item -Force $dest -ErrorAction SilentlyContinue
    if ($there -and $there.Length -eq $from.Length -and $there.LastWriteTimeUtc -eq $from.LastWriteTimeUtc) {
        continue
    }
    New-Item -ItemType Directory -Force (Split-Path $dest) | Out-Null
    try { Copy-Item -Force $from.FullName $dest }
    catch {
        throw "Couldn't replace $dest. If Ferry, or Ferry Service (the FsDaemon service), runs from the bundle, quit or stop it and build again. ($_)"
    }
    $copied++
}
# What the bundle no longer gets, and the folders that leaves empty.
$removed = 0
$keep = @{}
foreach ($to in $files.Keys) { $keep[(Join-Path $dir $to).ToLowerInvariant()] = $true }
Get-ChildItem -Recurse -File -Force $dir | Where-Object { -not $keep[$_.FullName.ToLowerInvariant()] } |
    ForEach-Object { Remove-Item -Force $_.FullName; $removed++ }
Get-ChildItem -Recurse -Directory -Force $dir | Sort-Object { $_.FullName.Length } -Descending |
    Where-Object { -not (Get-ChildItem -Force $_.FullName) } | Remove-Item -Force
$unchanged = $files.Count - $copied
Write-Host "Ferry ${version}: $dir ($copied copied, $unchanged unchanged$(if ($removed) { ", $removed removed" }))"

if ($Zip) {
    $archName = if ($arm) { 'arm64' } else { 'x64' }
    $zipPath = Join-Path $out "bundle\Ferry-$version-windows-$archName.zip"
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    Compress-Archive -Path $dir -DestinationPath $zipPath
    Write-Host "Zipped: $zipPath"
}
