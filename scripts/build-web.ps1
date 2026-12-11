#Requires -Version 5.1
<#
.SYNOPSIS
Builds fsd's web page into crates\fs-daemon\web: ferry-logic as WebAssembly (logic.wasm, shrunk
with wasm-opt), then the page (index.html), then runs the page's tests.

.DESCRIPTION
fsd builds both files in and cargo doesn't run npm, so run this after a change to web\src,
crates\ferry-logic or crates\ferry-wasm, and commit the two files. scripts/build-web.sh does the
same on macOS and Linux.

Needs Node.js with npm, and Rust's wasm32-unknown-unknown target
(rustup target add wasm32-unknown-unknown). npm install runs first when web\node_modules is
missing or older than web\package.json. -NoTest skips the tests.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\build-web.ps1
#>
param(
    [switch]$NoTest
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$web = Join-Path $root "web"
$out = Join-Path $root "crates\fs-daemon\web"

if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
    Write-Error "npm isn't on the PATH: install Node.js (it comes with npm), then run this again."
}
# Without rustup, cargo says itself what's missing.
if (Get-Command rustup -ErrorAction SilentlyContinue) {
    if (-not (rustup target list --installed | Where-Object { $_ -eq "wasm32-unknown-unknown" })) {
        Write-Error "Rust's WebAssembly target is missing: run rustup target add wasm32-unknown-unknown"
    }
}

function Run-Npm {
    & npm @args
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Push-Location $web
try {
    # npm install writes node_modules\.package-lock.json, so it's older than package.json only
    # when package.json changed since.
    $stamp = Join-Path $web "node_modules\.package-lock.json"
    $package = Join-Path $web "package.json"
    if (-not (Test-Path $stamp) -or (Get-Item $package).LastWriteTime -gt (Get-Item $stamp).LastWriteTime) {
        Run-Npm install
    }
    Run-Npm run wasm
    Run-Npm run build
    if (-not $NoTest) { Run-Npm test }
} finally {
    Pop-Location
}

foreach ($name in "index.html", "logic.wasm") {
    $bytes = [System.IO.File]::ReadAllBytes((Join-Path $out $name))
    $packed = New-Object System.IO.MemoryStream
    $gz = New-Object System.IO.Compression.GZipStream($packed, [System.IO.Compression.CompressionLevel]::Optimal)
    $gz.Write($bytes, 0, $bytes.Length)
    $gz.Close()
    "{0,-11} {1,7} bytes, {2,7} gzipped" -f $name, $bytes.Length, $packed.ToArray().Length
}
