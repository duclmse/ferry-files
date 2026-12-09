<#
.SYNOPSIS
Puts the libraries the app loads at runtime in libs\, on Windows: scripts/fetch-libs.sh does the
same on macOS and Linux (and runs this from Git Bash).

.DESCRIPTION
What's there already at the version wanted is left as it is. scripts\build-ferry.ps1 runs this for
what's missing and puts it in the app's bundle; a debug build run from the source tree finds it in
libs too.
- PDFium (libs\pdfium): bblanchon/pdfium-binaries' pdfium.dll, for the PDF preview to render pages
  with. Its version matches pdfium-render's pdfium_8125 bindings. PDFium is BSD-3-Clause (with
  Apache and other third-party licenses): they go in the bundle too.
- ffmpeg (libs\ffmpeg): BtbN/FFmpeg-Builds' LGPL build of ffmpeg 9.1, the ffmpeg and ffprobe
  programs with the DLLs they use, for the preview to play videos and sounds. Without it, the app
  uses an ffmpeg on the PATH, if there is one. LGPL, not GPL: it has no x264 or x265.
The VERSION.txt stamps are written as fetch-libs.sh writes them, and its versions are these:
change both scripts together.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\fetch-libs.ps1
powershell -ExecutionPolicy Bypass -File scripts\fetch-libs.ps1 pdfium
#>
[CmdletBinding()]
param(
    # What to fetch: pdfium, ffmpeg, or both when none is named.
    [Parameter(Position = 0, ValueFromRemainingArguments = $true)]
    [ValidateSet('pdfium', 'ffmpeg')]
    [string[]]$What = @('pdfium', 'ffmpeg')
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Invoke-WebRequest is many times slower with it.
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = Split-Path -Parent $PSScriptRoot
$libs = Join-Path $root 'libs'
$arm = $env:PROCESSOR_ARCHITECTURE -eq 'ARM64'

function Get-File([string]$url, [string]$to) {
    for ($try = 1; ; $try++) {
        try { Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $to; return }
        catch { if ($try -ge 3) { throw "Couldn't download ${url}: $_" } ; Start-Sleep -Seconds 2 }
    }
}

# Text with LF line ends and no BOM, as fetch-libs.sh writes it, so both read the stamps alike.
function Write-Lf([string]$path, [string]$text) {
    [IO.File]::WriteAllText($path, $text.Replace("`r`n", "`n") + "`n", (New-Object Text.UTF8Encoding $false))
}

function Test-Stamp([string]$stamp, [string]$want) {
    (Test-Path $stamp) -and ((Get-Content $stamp -Raw).Trim() -eq $want)
}

function New-TempDir {
    $d = Join-Path ([IO.Path]::GetTempPath()) ("ferry-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $d | Out-Null
    $d
}

function Get-Pdfium {
    $version = if ($env:PDFIUM_VERSION) { $env:PDFIUM_VERSION } else { '8125' }
    $asset = if ($arm) { 'pdfium-win-arm64.tgz' } else { 'pdfium-win-x64.tgz' }
    $out = Join-Path $libs 'pdfium'
    $stamp = Join-Path $out 'VERSION.txt'
    if ((Test-Path (Join-Path $out 'pdfium.dll')) -and (Test-Stamp $stamp "$version $asset")) {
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
        & $tar -xzf "$tmp\pdfium.tgz" -C "$tmp\x"
        if ($LASTEXITCODE -ne 0) { throw "Unpacking PDFium failed (exit code $LASTEXITCODE)." }
        if (Test-Path $out) { Remove-Item -Recurse -Force $out }
        New-Item -ItemType Directory $out | Out-Null
        Copy-Item "$tmp\x\bin\pdfium.dll" $out
        Copy-Item "$tmp\x\LICENSE" "$out\PDFium-LICENSE.txt"
        # The third-party licenses PDFium is built with, in one file for the bundle, byte for
        # byte as fetch-libs.sh joins them (some aren't UTF-8).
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

function Get-Ffmpeg {
    $series = if ($env:FFMPEG_SERIES) { $env:FFMPEG_SERIES } else { '9.1' }
    $arch = if ($arm) { 'winarm64' } else { 'win64' }
    $asset = "ffmpeg-n$series-latest-$arch-lgpl-shared-$series.zip"
    $out = Join-Path $libs 'ffmpeg'
    $stamp = Join-Path $out 'VERSION.txt'
    if ((Test-Path "$out\bin\ffprobe.exe") -and (Test-Stamp $stamp $asset)) {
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
        # ffmpeg and ffprobe with the DLLs they use, all in bin; not ffplay, the docs, the headers
        # or lib (only what linking needs).
        Get-ChildItem "$top\bin" -File | Where-Object { $_.Name -ne 'ffplay.exe' } |
            Copy-Item -Destination "$out\bin"
        Copy-Item "$top\LICENSE.txt" "$out\FFmpeg-LICENSE.txt"
        Write-Lf $stamp $asset
        Write-Host "ffmpeg $series ready in $out."
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}

foreach ($w in $What) {
    switch ($w) {
        'pdfium' { Get-Pdfium }
        'ffmpeg' { Get-Ffmpeg }
    }
}
