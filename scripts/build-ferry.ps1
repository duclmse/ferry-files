<#
.SYNOPSIS
Builds Ferry (crates/ferry-ui) for Windows and bundles it with what it runs with, in
PowerShell: scripts/build-ferry.sh does the same from Git Bash, and on macOS and Linux.

.DESCRIPTION
The bundle is a Ferry folder in crates/ferry-ui/target/<profile>/bundle, holding:
- Ferry.exe, with the app's icon built in (build.rs).
- ferry-fsd.exe, the search daemon, where fsd_service.rs looks first. It's built from the
  workspace's fs-server into libs/fsd, so it speaks the app's protocol version, and built again
  only when it's missing or its crates have changed since. -Fsd C:\path\fsd.exe (or FERRY_FSD)
  bundles that one instead.
- pdfium.dll, a prebuilt PDFium (bblanchon/pdfium-binaries), fetched into libs/pdfium when
  missing. Its version is fetch-pdfium.sh's, for pdfium-render's pdfium_8125 bindings.
- ffmpeg, an LGPL build (BtbN/FFmpeg-Builds), fetched into libs/ffmpeg when missing.
- licenses, PDFium's, ffmpeg's and UnRAR's.
With -Zip, the folder is also zipped as Ferry-<version>-windows-<arch>.zip beside it.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\build-ferry.ps1 -Debug
#>
[CmdletBinding()]
param(
    # A debug build (faster to build; looks for fsd, PDFium and ffmpeg in libs too).
    [switch]$DebugBuild,
    # Build fsd even when libs/fsd's looks up to date.
    [switch]$RebuildFsd,
    # Bundle this fsd.exe instead of building one.
    [string]$Fsd = $env:FERRY_FSD,
    # Zip the bundle too.
    [switch]$Zip
)
# -Debug is PowerShell's own switch (it asks before every step), so it's read as the build's.
if ($PSBoundParameters.ContainsKey('Debug')) { $DebugBuild = $true; $DebugPreference = 'SilentlyContinue' }

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Invoke-WebRequest is many times slower with it.
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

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

function Get-File([string]$url, [string]$to) {
    for ($try = 1; ; $try++) {
        try { Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $to; return }
        catch { if ($try -ge 3) { throw "Couldn't download ${url}: $_" } ; Start-Sleep -Seconds 2 }
    }
}

# Text with LF line ends and no BOM, as the .sh scripts write it, so they read the stamps alike.
function Write-Lf([string]$path, [string]$text) {
    [IO.File]::WriteAllText($path, $text.Replace("`r`n", "`n") + "`n", (New-Object Text.UTF8Encoding $false))
}

function New-TempDir {
    $d = Join-Path ([IO.Path]::GetTempPath()) ("ferry-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $d | Out-Null
    $d
}

# PDFium: as scripts/fetch-pdfium.sh, whose VERSION.txt it writes the same way.
function Get-Pdfium {
    $version = if ($env:PDFIUM_VERSION) { $env:PDFIUM_VERSION } else { '8125' }
    $asset = if ($arm) { 'pdfium-win-arm64.tgz' } else { 'pdfium-win-x64.tgz' }
    $out = Join-Path $libs 'pdfium'
    $stamp = Join-Path $out 'VERSION.txt'
    if ((Test-Path (Join-Path $out 'pdfium.dll')) -and (Test-Path $stamp) -and
        ((Get-Content $stamp -Raw).Trim() -eq "$version $asset")) {
        Write-Host "PDFium $version already in $out."
        return
    }
    $tmp = New-TempDir
    try {
        Write-Host "PDFium: fetching $version..."
        Get-File "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F$version/$asset" "$tmp\pdfium.tgz"
        New-Item -ItemType Directory "$tmp\x" | Out-Null
        # Windows' own tar (bsdtar): a GNU tar first on the PATH (Git's) reads C: as a host.
        $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
        if (-not (Test-Path $tar)) { $tar = 'tar' }
        Invoke-Checked 'Unpacking PDFium' { & $tar -xzf "$tmp\pdfium.tgz" -C "$tmp\x" }
        if (Test-Path $out) { Remove-Item -Recurse -Force $out }
        New-Item -ItemType Directory $out | Out-Null
        Copy-Item "$tmp\x\bin\pdfium.dll" $out
        Copy-Item "$tmp\x\LICENSE" "$out\PDFium-LICENSE.txt"
        # The third-party licenses PDFium is built with, in one file for the bundle, byte for
        # byte as fetch-pdfium.sh joins them (some aren't UTF-8).
        $all = New-Object IO.MemoryStream
        $utf8 = New-Object Text.UTF8Encoding $false
        $files = @(Get-ChildItem "$tmp\x\licenses" -File -ErrorAction SilentlyContinue | Sort-Object Name)
        foreach ($f in $files) {
            $head = $utf8.GetBytes("==== $($f.Name) ====`n`n")
            $all.Write($head, 0, $head.Length)
            $body = [IO.File]::ReadAllBytes($f.FullName)
            $all.Write($body, 0, $body.Length)
            $all.Write([byte[]](10, 10), 0, 2)
        }
        [IO.File]::WriteAllBytes("$out\PDFium-third-party-LICENSES.txt", $all.ToArray())
        Write-Lf $stamp "$version $asset"
        Write-Host "PDFium $version ready in $out."
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}

# ffmpeg, an LGPL build with shared libraries: as scripts/fetch-ffmpeg.sh.
function Get-Ffmpeg {
    $series = if ($env:FFMPEG_SERIES) { $env:FFMPEG_SERIES } else { '9.1' }
    $arch = if ($arm) { 'winarm64' } else { 'win64' }
    $asset = "ffmpeg-n$series-latest-$arch-lgpl-shared-$series.zip"
    $out = Join-Path $libs 'ffmpeg'
    $stamp = Join-Path $out 'VERSION.txt'
    if ((Test-Path "$out\bin\ffprobe.exe") -and (Test-Path $stamp) -and
        ((Get-Content $stamp -Raw).Trim() -eq $asset)) {
        Write-Host "ffmpeg $series already in $out."
        return
    }
    $tmp = New-TempDir
    try {
        Write-Host "ffmpeg: fetching $series..."
        Get-File "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/$asset" "$tmp\$asset"
        Expand-Archive -Path "$tmp\$asset" -DestinationPath "$tmp\x"
        $top = @(Get-ChildItem "$tmp\x" -Directory)[0].FullName
        if (Test-Path $out) { Remove-Item -Recurse -Force $out }
        New-Item -ItemType Directory "$out\bin" | Out-Null
        # ffmpeg and ffprobe with the DLLs they use; not ffplay, the docs or the headers.
        Get-ChildItem "$top\bin" -File | Where-Object { $_.Name -ne 'ffplay.exe' } |
            Copy-Item -Destination "$out\bin"
        Copy-Item "$top\LICENSE.txt" "$out\FFmpeg-LICENSE.txt"
        Write-Lf $stamp $asset
        Write-Host "ffmpeg $series ready in $out."
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}

# fsd: the given one, else the workspace's build when it's newer than every file it's built from.
function Test-FsdStale([string]$built) {
    if (-not (Test-Path $built)) { return $true }
    $at = (Get-Item $built).LastWriteTimeUtc
    $sources = @('crates\fs-server', 'crates\fs-common', 'crates\fs-protocol') |
        ForEach-Object { Get-ChildItem -Recurse -File (Join-Path $root $_) }
    $sources += Get-Item (Join-Path $root 'Cargo.lock')
    [bool]($sources | Where-Object { $_.LastWriteTimeUtc -gt $at } | Select-Object -First 1)
}

if ($Fsd) {
    if (-not (Test-Path $Fsd -PathType Leaf)) { throw "The fsd given ($Fsd) isn't a file." }
    Write-Host "fsd: using $Fsd"
} else {
    $Fsd = Join-Path $libs 'fsd\bin\fsd.exe'
    if ($RebuildFsd -or (Test-FsdStale $Fsd)) {
        Write-Host 'fsd: building it into libs/fsd...'
        Push-Location $root
        try {
            Invoke-Checked 'Building fsd' {
                cargo install --locked --quiet --force --path crates/fs-server --bin fsd `
                    --no-default-features --features ipc --root "$libs\fsd" --target-dir target/ferry-fsd
            }
        } finally { Pop-Location }
    } else {
        Write-Host 'fsd: libs/fsd is up to date'
    }
}

if (-not (Test-Filled (Join-Path $libs 'pdfium'))) { Get-Pdfium }
if (-not (Test-Filled (Join-Path $libs 'ffmpeg'))) { Get-Ffmpeg }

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
