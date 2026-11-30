#Requires -Version 5.1
# Benchmarks fsd: a real daemon, from the release build (built first if
# missing), in an isolated scratch config.
#
# Usage:
#   scripts\fs\bench.ps1 [crawl] [-TargetDir <path>] [-WithContent] [-KeepDb] [-DataDir <path>]
#                       [-Store sqlite|memory|auto]
#   scripts\fs\bench.ps1 query <DataDir> [Iterations]
#
# crawl (the default) runs the daemon against a real directory tree, times the
# initial full crawl via GET /stats, and reports throughput. -TargetDir
# defaults to crates/, the fs crates' sources. -WithContent turns on full-text content
# extraction for common source extensions; by default it's off, which
# isolates pure filesystem-crawl throughput (stat + store upsert only).
# Archive-inner-file indexing is always off, so results are comparable across
# runs regardless of how many archives happen to live under TargetDir.
#
# -Store defaults to sqlite, not the daemon's default (auto, the memory
# store): the daemon is hard-killed below, and the memory store writes
# index.fsid only on a clean stop, so a kept memory index would be empty.
#
# -KeepDb leaves the scratch config/data/logs directory in place instead of
# deleting it on exit (its path is printed at the end). -DataDir <path> uses a
# specific directory instead of a fresh temp one (implies -KeepDb); reuse the
# same path across runs to re-crawl on top of an existing index.
#
# query reuses such a kept directory (a config.toml plus its already-crawled
# index), starts a daemon against it, waits for the daemon's startup
# (re)crawl to finish, then times a fixed set of queries chosen to cover each
# evaluator strategy (glob, size, date, ext, fuzzy, and content when the
# index has one) via GET /search. Iterations defaults to 20 per query.
#
# Note: the daemon is stopped with Stop-Process (hard-kill), not a graceful
# SIGTERM-equivalent - this is a benchmark helper, not a production stop path.
param(
    [Parameter(Position = 0)]
    [ValidateSet("crawl", "query")]
    [string]$Mode = "crawl",
    [Parameter(Position = 1)]
    [string]$DataDir = "",
    [Parameter(Position = 2)]
    [int]$Iterations = 20,
    [string]$TargetDir = "",
    [switch]$WithContent,
    [switch]$KeepDb,
    [ValidateSet("sqlite", "memory", "auto")]
    [string]$Store = "sqlite"
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
$repoRoot = (Get-Location).Path

if (-not (Test-Path "target\release\fsd.exe")) {
    Write-Host "==> Building release binary first"
    & (Join-Path $PSScriptRoot "build.ps1")
}
$bin = Join-Path $repoRoot "target\release\fsd.exe"

# Waits up to 10 s for the daemon's REST API to answer.
function Wait-Health([string]$port, [string]$log) {
    for ($i = 0; $i -lt 50; $i++) {
        try { Invoke-RestMethod -Uri "http://127.0.0.1:$port/health" -TimeoutSec 1 | Out-Null; return }
        catch { Start-Sleep -Milliseconds 200 }
    }
    throw "daemon did not come up; see $log"
}

function Invoke-Crawl {
    if (-not $TargetDir) { $TargetDir = Join-Path $repoRoot "crates" }
    $TargetDir = (Resolve-Path $TargetDir).Path

    if ($DataDir) { $KeepDb = $true }

    if ($DataDir) {
        New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
        $workDir = (Resolve-Path $DataDir).Path
    } else {
        $workDir = Join-Path $env:TEMP ("fs-bench-" + [guid]::NewGuid().ToString("N"))
    }
    New-Item -ItemType Directory -Force -Path "$workDir\data" | Out-Null
    New-Item -ItemType Directory -Force -Path "$workDir\logs" | Out-Null
    $config = Join-Path $workDir "config.toml"

    $restPort = 17700
    $grpcPort = 17701

    $contentToml = ""
    if ($WithContent) {
        $contentToml = @"

[content.extension_limits]
rs = 524288
py = 524288
js = 262144
ts = 262144
go = 524288
md = 131072
txt = 131072
"*" = 32768
"@
    }

    @"
watch_paths = ["$($TargetDir -replace '\\','/')"]
data_dir    = "$($workDir -replace '\\','/')/data"
log_dir     = "$($workDir -replace '\\','/')/logs"

[store]
mode = "$Store"

[archive_index]
enabled = false

[api]
rest_port    = $restPort
grpc_port    = $grpcPort
grpc_enabled = false
ipc_enabled  = false
$contentToml
"@ | Set-Content -Path $config -Encoding UTF8

    Write-Host "==> Validating config"
    & $bin --config $config validate-config
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> Target:  $TargetDir"
    Write-Host "==> Content: $(if ($WithContent) {'enabled'} else {'disabled'})"
    Write-Host "==> Starting daemon"

    $startEpoch = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $proc = Start-Process -FilePath $bin -ArgumentList "--config", $config, "daemon" `
        -RedirectStandardOutput "$workDir\daemon.out.log" `
        -RedirectStandardError  "$workDir\daemon.err.log" `
        -PassThru -WindowStyle Hidden

    try {
        Wait-Health $restPort "$workDir\daemon.err.log"

        # daemon.rs skips the initial crawl entirely when the data dir already has
        # a built index (see "needs_crawl" there), which is exactly the -DataDir
        # reuse case this script documents. Detect that from the daemon's own log
        # and force a fresh crawl via the reindex API so there's actually
        # something to time; otherwise the wait below for a crawl after
        # $startEpoch hangs until timeout.
        # The daemon logs to stderr; stdout stays empty.
        $logPath = "$workDir\daemon.err.log"
        for ($i = 0; $i -lt 20; $i++) {
            if ((Test-Path $logPath) -and (Select-String -Path $logPath -Pattern "catch-up: |index already built|full crawl starting" -Quiet)) {
                break
            }
            Start-Sleep -Milliseconds 500
        }
        if ((Test-Path $logPath) -and (Select-String -Path $logPath -Pattern "catch-up: |index already built" -Quiet)) {
            Write-Host "==> Existing index found; forcing a fresh crawl via /reindex to benchmark"
            $startEpoch = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
            Invoke-RestMethod -Uri "http://127.0.0.1:$restPort/reindex" -Method Post -ContentType "application/json" -Body '{"full": true}' | Out-Null
        }

        Write-Host "==> Waiting for full crawl to finish (timeout 600s)"
        $stats = $null
        $lastCrawl = 0
        for ($i = 0; $i -lt 600; $i++) {
            if ($proc.HasExited) {
                Get-Content "$workDir\daemon.err.log" | Write-Host
                throw "daemon exited unexpectedly"
            }
            $stats = Invoke-RestMethod -Uri "http://127.0.0.1:$restPort/stats" -TimeoutSec 5
            # A kept index reports its previous crawl's time from the start.
            $lastCrawl = [int64]$stats.last_crawl_secs
            if ($lastCrawl -ge $startEpoch) { break }
            Start-Sleep -Seconds 1
        }
        if ($lastCrawl -lt $startEpoch) { throw "crawl did not finish within timeout" }

        $elapsed = $lastCrawl - $startEpoch
        if ($elapsed -lt 1) { $elapsed = 1 }
        $filesPerSec   = [math]::Round($stats.total_files / $elapsed)
        $entriesPerSec = [math]::Round(($stats.total_files + $stats.total_dirs) / $elapsed)

        Write-Host ""
        Write-Host "==================== Benchmark Results ===================="
        Write-Host "Target directory:   $TargetDir"
        Write-Host "Content extraction: $(if ($WithContent) {'enabled'} else {'disabled'})"
        Write-Host "Elapsed:            ${elapsed}s"
        Write-Host "Files indexed:      $($stats.total_files)"
        Write-Host "Dirs indexed:       $($stats.total_dirs)"
        Write-Host "Content indexed:    $($stats.content_indexed)"
        Write-Host "Throughput:         $filesPerSec files/sec, $entriesPerSec entries/sec"
        if ($KeepDb) {
            Write-Host "Data dir kept at:   $workDir"
            Write-Host "  Query it with:    scripts\fs\bench.ps1 query $workDir"
        }
        Write-Host "=============================================================="
    }
    finally {
        if (-not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            $proc.WaitForExit(10000) | Out-Null
        }
        if (-not $KeepDb) {
            Remove-Item -Recurse -Force $workDir -ErrorAction SilentlyContinue
        }
    }
}

function Invoke-Query {
    $DataDir = (Resolve-Path $DataDir).Path
    $config  = Join-Path $DataDir "config.toml"
    if (-not (Test-Path $config)) {
        Write-Error "no config.toml found in $DataDir (run scripts\fs\bench.ps1 -KeepDb first)"
        exit 1
    }

    $restPortLine = Select-String -Path $config -Pattern '^rest_port\s*=\s*(\d+)' | Select-Object -First 1
    $restPort = if ($restPortLine) { $restPortLine.Matches[0].Groups[1].Value } else { 17700 }

    Write-Host "==> Validating config"
    & $bin --config $config validate-config
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> Starting daemon against existing data dir: $DataDir"
    $proc = Start-Process -FilePath $bin -ArgumentList "--config", $config, "daemon" `
        -RedirectStandardOutput "$DataDir\daemon.query-bench.out.log" `
        -RedirectStandardError  "$DataDir\daemon.query-bench.err.log" `
        -PassThru -WindowStyle Hidden

    try {
        Wait-Health $restPort "$DataDir\daemon.query-bench.err.log"

        # /stats cannot tell a finished crawl from a kept index: both report a
        # last crawl time and counts from the start. The only reliable readiness
        # signal is which branch the daemon actually logged: either it skipped
        # the crawl (ready as soon as it logged that), or it ran one (ready once
        # it logs completion).
        Write-Host "==> Waiting for the daemon to be ready to serve queries (timeout 600s)"
        # The daemon logs to stderr; stdout stays empty.
        $logPath = "$DataDir\daemon.query-bench.err.log"
        $ready = $false
        for ($i = 0; $i -lt 600; $i++) {
            if ($proc.HasExited) {
                Get-Content "$DataDir\daemon.query-bench.err.log" | Write-Host
                throw "daemon exited unexpectedly"
            }
            if ((Test-Path $logPath) -and (Select-String -Path $logPath -Pattern "catch-up: |index already built|full crawl complete" -Quiet)) {
                $ready = $true
                break
            }
            Start-Sleep -Seconds 1
        }
        if (-not $ready) {
            Get-Content $logPath -ErrorAction SilentlyContinue | Write-Host
            throw "daemon did not become ready within timeout"
        }

        $stats = Invoke-RestMethod -Uri "http://127.0.0.1:$restPort/stats" -TimeoutSec 5

        # total_files is counted from the index shortly after start, so 0 means
        # that count has not run yet. A /search total isn't a substitute: it's
        # capped by config search.max_limit (10000 by default), so it silently
        # undercounts larger indices.
        $totalFilesDisplay = if ($stats.total_files -gt 0) { $stats.total_files } else { "unknown (not counted yet; see search hits below for scale)" }

        $queries = [ordered]@{
            "glob:*.rs"    = "*.rs"
            "glob:*.toml"  = "*.toml"
            "size:>1mb"    = "size:>1mb"
            "date:today"   = "dm:today"
            "ext:rs"       = "ext:rs"
            "fuzzy:main"   = "fuzzy:main"
            "content:fn"   = "content:fn"
        }

        Write-Host ""
        Write-Host "==> Index: $totalFilesDisplay files, content_indexed=$($stats.content_indexed)"
        Write-Host "==================== Query Benchmark ($Iterations iters each) ===================="
        "{0,-14} {1,8} {2,8} {3,8} {4,10} {5,8}" -f "query", "min_ms", "avg_ms", "max_ms", "server_ms", "hits" | Write-Host

        foreach ($name in $queries.Keys) {
            $q = [uri]::EscapeDataString($queries[$name])
            $timesMs = @()
            $serverMs = @()
            $hits = 0
            for ($i = 0; $i -lt $Iterations; $i++) {
                $sw = [System.Diagnostics.Stopwatch]::StartNew()
                $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$restPort/search?q=$q&limit=50" -TimeoutSec 30
                $sw.Stop()
                $timesMs  += $sw.ElapsedMilliseconds
                $serverMs += [int64]$resp.took_ms
                $hits = $resp.total
            }
            $min = ($timesMs | Measure-Object -Minimum).Minimum
            $avg = [math]::Round(($timesMs | Measure-Object -Average).Average)
            $max = ($timesMs | Measure-Object -Maximum).Maximum
            $serverAvg = [math]::Round(($serverMs | Measure-Object -Average).Average)
            "{0,-14} {1,8} {2,8} {3,8} {4,10} {5,8}" -f $name, $min, $avg, $max, $serverAvg, $hits | Write-Host
        }
        Write-Host "==================================================================================="
    }
    finally {
        if (-not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            $proc.WaitForExit(10000) | Out-Null
        }
    }
}

if ($Mode -eq "query") {
    if (-not $DataDir) {
        Write-Error "usage: scripts\fs\bench.ps1 query <DataDir> [Iterations]"
        exit 1
    }
    Invoke-Query
} else {
    Invoke-Crawl
}
