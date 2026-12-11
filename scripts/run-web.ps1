#Requires -Version 5.1
<#
.SYNOPSIS
Opens fsd's web page in the browser, with an fsd to serve it. scripts/run-web.sh does the same on
macOS and Linux.

.DESCRIPTION
- The page and its WebAssembly are built again (scripts\build-web.ps1 -NoTest) when a source is
  newer than what fsd embeds: web\, crates\ferry-logic, crates\ferry-wasm.
- An fsd already running on the config is used. If its REST server is off, it is turned on
  (fs config set api.rest_enabled true, which writes the config file); if the page it serves isn't
  the one just built, it says so, as fsd embeds the page when it's compiled.
- Otherwise a debug fsd (target\debug\fsd.exe, built first) runs until Ctrl+C.

The config: -Config FILE, else FS_CONFIG, .\config.toml or $env:ProgramFiles\fs\config.toml (as
scripts\fs\fsd.ps1 finds it). With none, one is written to target\run-web\config.toml: its own
pipe, data and port (7780), no gRPC, watching -Watch DIR (the repo, by default, without its
target\, .git\ and node_modules\).

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\run-web.ps1 -NoOpen
#>
param(
    [string]$Config = $env:FS_CONFIG,
    [string]$Watch,
    [switch]$NoOpen
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
if (-not $Watch) { $Watch = $root }

function Check-Exit {
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

# ── The page ──────────────────────────────────────────────────────────────────
$page = Join-Path $root "crates\fs-daemon\web\index.html"
$wasm = Join-Path $root "crates\fs-daemon\web\logic.wasm"
$sources = @("web\src", "web\scripts", "web\package.json", "web\vite.config.js",
    "crates\ferry-logic\src", "crates\ferry-logic\Cargo.toml",
    "crates\ferry-wasm\src", "crates\ferry-wasm\Cargo.toml")
$stale = -not ((Test-Path $page) -and (Test-Path $wasm))
if (-not $stale) {
    $built = @((Get-Item $page).LastWriteTimeUtc, (Get-Item $wasm).LastWriteTimeUtc) |
        Sort-Object | Select-Object -First 1
    $newest = Get-ChildItem -Path $sources -Recurse -File |
        Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
    $stale = $newest -and $newest.LastWriteTimeUtc -gt $built
}
if ($stale) {
    Write-Host "==> The web page is older than its sources: building it"
    & (Join-Path $PSScriptRoot "build-web.ps1") -NoTest
    Check-Exit
} else {
    Write-Host "==> The web page is up to date"
}

# ── The config ────────────────────────────────────────────────────────────────
if (-not $Config) {
    foreach ($candidate in @(".\config.toml", "$env:ProgramFiles\fs\config.toml")) {
        if (Test-Path $candidate) { $Config = $candidate; break }
    }
}
if (-not $Config) {
    $dir = Join-Path $root "target\run-web"
    $Config = Join-Path $dir "config.toml"
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    if (-not (Test-Path $Config)) {
        $w = (Resolve-Path $Watch).Path -replace '\\', '/'
        $d = $dir -replace '\\', '/'
        @"
# Written by scripts/run-web.ps1, for fsd's web page alone.
watch_paths = ["$w"]
data_dir    = "$d/data"
log_dir     = "$d/logs"

[exclusions]
path_patterns = ["**/.git/**", "**/node_modules/**", "**/target/**"]

[api]
rest_port    = 7780
grpc_enabled = false
ipc_path     = '\\.\pipe\fs-run-web'
"@ | Set-Content -Encoding UTF8 -Path $Config
    }
}
Write-Host "==> Config: $Config"

cargo build -q -p fs-cli
Check-Exit
$fs = Join-Path $root "target\debug\fs.exe"

# A key's value as the running fsd has it, without quotes; $null when no fsd answers.
function Value([string]$key) {
    $out = & $fs --config $Config config get $key 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $out) { return $null }
    $line = @($out)[0] -replace '  \(default\)$', ''
    return $line.Trim('"')
}

function Url-Of {
    $bind = Value "api.rest_bind"
    $port = Value "api.rest_port"
    if ($bind -eq "0.0.0.0") { $bind = "127.0.0.1" }
    elseif ($bind -eq "::") { $bind = "[::1]" }
    elseif ($bind -like "*:*") { $bind = "[$bind]" }
    return "http://${bind}:$port"
}

function Answers([string]$url) {
    try {
        Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 -Uri "$url/health" | Out-Null
        return $true
    } catch {
        return $false
    }
}

function Wait-For([string]$url, $proc) {
    for ($i = 0; $i -lt 300; $i++) {
        if (Answers $url) { return $true }
        if ($proc -and $proc.HasExited) { return $false }
        Start-Sleep -Milliseconds 100
    }
    return $false
}

function Open-Url([string]$url) {
    Write-Host "==> $url"
    if (-not $NoOpen) { Start-Process $url }
}

function Turn-On-Rest {
    if ((Value "api.rest_enabled") -ne "true") {
        Write-Host "==> Its REST server is off: turning it on"
        & $fs --config $Config config set api.rest_enabled true
        Check-Exit
    }
}

# ── An fsd already running ────────────────────────────────────────────────────
if (Value "api.rest_port") {
    Write-Host "==> fsd is running on this config"
    Turn-On-Rest
    $url = Url-Of
    if (-not (Wait-For $url $null)) {
        Write-Error "fsd doesn't answer at $url. An fsd older than its REST switch needs a restart: scripts\fs\fsd.ps1 restart"
    }
    if (-not (Value "api.web_dir")) {
        $served = Join-Path ([System.IO.Path]::GetTempPath()) "fsd-run-web-page.html"
        Invoke-WebRequest -UseBasicParsing -Uri "$url/" -OutFile $served
        $same = (Get-FileHash $served).Hash -eq (Get-FileHash $page).Hash
        Remove-Item $served
        if (-not $same) {
            Write-Warning "this fsd serves a page other than $page, as it was built before it; restart it from a new build to serve this one."
        }
    }
    Open-Url $url
    exit 0
}

# ── Start one ─────────────────────────────────────────────────────────────────
Write-Host "==> fsd isn't running on this config: starting target\debug\fsd.exe"
cargo build -q -p fs-daemon
Check-Exit
$fsd = Join-Path $root "target\debug\fsd.exe"
$proc = Start-Process -FilePath $fsd -ArgumentList @("--config", "`"$Config`"", "daemon") -NoNewWindow -PassThru
try {
    for ($i = 0; $i -lt 100; $i++) {
        if (Value "api.rest_port") { break }
        if ($proc.HasExited) { Write-Error "fsd stopped while starting" }
        Start-Sleep -Milliseconds 100
    }
    Turn-On-Rest
    $url = Url-Of
    if (-not (Wait-For $url $proc)) {
        Write-Error "fsd doesn't answer at ${url}: is the port in use? (fsd's log says)"
    }
    Open-Url $url
    Write-Host "==> fsd runs until Ctrl+C"
    # A loop rather than WaitForExit, which Ctrl+C can't interrupt.
    while (-not $proc.HasExited) { Start-Sleep -Milliseconds 500 }
} finally {
    if (-not $proc.HasExited) {
        Write-Host "==> Stopping fsd"
        # fsd stop saves the index first; a killed fsd loses what changed since its last snapshot.
        & $fsd --config $Config stop | Out-Null
        if (-not $proc.HasExited) { $proc.WaitForExit(60000) | Out-Null }
    }
}
