#Requires -Version 5.1
# fsd's benchmarks, one subcommand each:
#
#   scripts\fs\bench.ps1 crawl [-TargetDir <path>] ...   crawl throughput (the default)
#   scripts\fs\bench.ps1 query <DataDir> [Iterations]   query latency on a kept index
#   scripts\fs\bench.ps1 windows [-TargetDir <path>] ... the Windows end-to-end benchmark
#   scripts\fs\bench.ps1 drives [-Roots C:\,D:\] ...     indexing whole drives
#   scripts\fs\bench.ps1 everything [-OutDir <path>] ... bench windows' measurements of voidtools Everything
#   scripts\fs\bench.ps1 live [--backends ...]           live-change latency per watcher backend
#                                                        (bench-live.py, with Python)
#
# Each subcommand's options are described above its function below. With no subcommand, or
# options only, it is crawl. fsd's release build is built first when it is missing.
#
# This script has no param() block of its own: every subcommand's raw tokens come through $args,
# same as `live`'s always did (forwarded untouched to bench-live.py's own, Python-style, "--"
# flags). That rules out giving this script a single shared top-level param() block the way
# fsd.ps1 and setup.ps1 have one each - it would have to declare $DataDir/$Iterations as
# positional for crawl/query's sake, and those would then also swallow live's first two free-form
# tokens (e.g. "--backends native,usn") before Invoke-Live ever saw them.
#
# A plain function call bound by splatting an array (`Invoke-X @rest`) only binds positionally -
# it never matches a string like "-KeepDb" against a declared switch, unlike a script invoked
# from the command line (`pwsh bench.ps1 crawl -KeepDb`), which does. ConvertTo-ArgMap below does
# by hand what a param() block would otherwise do for us: turns crawl/query/windows/drives/
# everything's raw tokens into a hashtable, which (unlike an array) splats into the right Invoke-*
# function by name; a flag left out keeps that function's own default.
function ConvertTo-ArgMap {
param(
    [string[]]$Tokens,
    [string[]]$SwitchNames,     # flags that take no value
    [string[]]$PositionalNames  # non-flag tokens bind here, in order, before any -Flag appears
)
    $map = @{}
    $i = 0
    $posIdx = 0
    while ($i -lt $Tokens.Count) {
        $t = $Tokens[$i]
        if ($t -match '^-(.+)$') {
            $name = $Matches[1]
            if ($SwitchNames -contains $name) {
                $map[$name] = $true
                $i++
            } else {
                if ($i + 1 -ge $Tokens.Count) { throw "$t needs a value" }
                $map[$name] = $Tokens[$i + 1]
                $i += 2
            }
        } else {
            if ($posIdx -ge $PositionalNames.Count) { throw "unexpected argument: $t" }
            $map[$PositionalNames[$posIdx]] = $t
            $posIdx++
            $i++
        }
    }
    return $map
}


# ----------------------------------------------------- crawl and query
# Benchmarks fsd: a real daemon, from the release build (built first if
# missing), in an isolated scratch config.
#
# Usage:
#   scripts\fs\bench.ps1 crawl [-TargetDir <path>] [-WithContent] [-KeepDb] [-DataDir <path>]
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
# -KeepDb leaves the scratch config/data/logs directory in place instead of
# deleting it on exit (its path is printed at the end). The daemon is
# hard-killed below and writes index.fsid only on a clean stop or every
# [store] snapshot_interval_secs, so a kept index may be older than the crawl. -DataDir <path> uses a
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
function Invoke-CrawlOrQuery {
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
    [switch]$KeepDb
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
$repoRoot = (Get-Location).Path

if (-not (Test-Path "target\release\fsd.exe")) {
    Write-Host "==> Building release binary first"
    & (Join-Path $PSScriptRoot "setup.ps1") build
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

[archive_index]
enabled = false

[api]
rest_port    = $restPort
grpc_port    = $grpcPort
grpc_enabled = false
ipc_enabled  = false
auth_mode    = "writes"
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
}

# ------------------------------------------------------------- windows
# Windows end-to-end benchmark. One run covers:
#   cold crawl -> idle -> single-client query latency -> concurrent query load
#   -> clean stop -> offline changes -> warm restart and catch-up -> idle
#   -> query latency again -> clean stop
# while sampling the daemon's CPU time, working set and private bytes.
#
# Usage:
#   scripts\fs\bench.ps1 windows [-TargetDir <path>]
#       [-DataDir <path>] [-OutDir <path>] [-RootStyle forward|backslash]
#       [-Clients 8] [-LoadSeconds 20] [-IdleSeconds 15] [-Iterations 5]
#       [-CrawlTimeout 3600] [-UseMft] [-NoContent]
#
# Catch-up has two paths on Windows, and one run exercises only one of them:
#   - USN journal replay needs admin rights, as the service's LocalSystem
#     account has. Run from an elevated prompt to get it.
#   - From a normal prompt, replay fails and the timestamp scan runs instead.
# Run once of each to compare. The summary says which path ran and why.
#
# Besides TargetDir, the daemon watches a small fixture root that the script
# creates under the work dir. All offline changes happen there; TargetDir is
# only read. The changes are: create, modify, delete, rename, a directory
# moved in from outside the roots, a directory deleted with its contents, and
# a new directory with a file in it. After the restart, each one is checked
# through GET /search until all pass or 300s elapse.
#
# -DataDir keeps the index across runs. A later run warm-starts instead of
# crawling, which keeps repeated runs over a large TargetDir (e.g. C:\) cheap.
# Without it, a fresh temp dir is used and deleted at the end.
#
# -UseMft sets indexer.use_mft, so a cold crawl reads the NTFS file table
# instead of walking directories. It needs an elevated prompt; otherwise the
# daemon falls back to the walk. The summary says which one ran per root.
#
# -NoContent turns off full-text content extraction, so a crawl measures
# enumeration and the index writes alone, as when comparing -UseMft over a
# whole volume.
#
# The script exits 1 when a catch-up check fails, or with -UseMft when no root
# was read from the file table, so CI can run it as a test.
#
# -RootStyle backslash writes watch_paths with '\' separators instead of '/',
# to check that replayed paths match crawled ones either way.
#
# Results go to -OutDir, default target\bench-windows\<timestamp>:
#   summary.txt    the report printed at the end
#   samples.csv    one row per process sample
#   queries.csv    per-query latency
#   daemon logs and the config used
function Invoke-Windows {
param(
    [string]$TargetDir = "",
    [string]$DataDir = "",
    [string]$OutDir = "",
    [ValidateSet("forward", "backslash")]
    [string]$RootStyle = "forward",
    [int]$Clients = 8,
    [int]$LoadSeconds = 20,
    [int]$IdleSeconds = 15,
    [int]$Iterations = 5,
    [int]$CrawlTimeout = 3600,
    [switch]$UseMft,
    [switch]$NoContent
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
$repoRoot = (Get-Location).Path

# WebClient shares a per-host connection limit of 2 across the whole process,
# which would cap the concurrent load phase at two in-flight requests.
[Net.ServicePointManager]::DefaultConnectionLimit = [math]::Max(64, $Clients * 2)

if (-not $TargetDir) { $TargetDir = Join-Path $repoRoot "crates" }
$TargetDir = (Resolve-Path $TargetDir).Path

if (-not (Test-Path "target\release\fsd.exe")) {
    Write-Host "==> Building release binary first"
    & (Join-Path $PSScriptRoot "setup.ps1") build
}
$bin = Join-Path $repoRoot "target\release\fsd.exe"

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
if (-not $OutDir) { $OutDir = Join-Path $repoRoot "target\bench-windows\$stamp" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

$keepData = [bool]$DataDir
if ($DataDir) {
    New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
    $workDir = (Resolve-Path $DataDir).Path
} else {
    $workDir = Join-Path $env:TEMP ("fs-winbench-" + [guid]::NewGuid().ToString("N"))
}
$fixture = Join-Path $workDir "fixture"
$outside = Join-Path $workDir "outside"
foreach ($d in "data", "logs", "fixture", "outside") {
    New-Item -ItemType Directory -Force -Path (Join-Path $workDir $d) | Out-Null
}
$config   = Join-Path $workDir "config.toml"
$restPort = 17700
$base     = "http://127.0.0.1:$restPort"

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

# ---------------------------------------------------------------------------
# Report and samples
# ---------------------------------------------------------------------------

$report     = New-Object System.Collections.Generic.List[string]
$samples    = New-Object System.Collections.Generic.List[object]
$queryRows  = New-Object System.Collections.Generic.List[object]
$phaseRows  = New-Object System.Collections.Generic.List[object]
$checkRows  = New-Object System.Collections.Generic.List[object]

function Say([string]$line) {
    Write-Host $line
    $report.Add($line)
}

function Format-MB([double]$bytes) { [math]::Round($bytes / 1MB, 1) }

function Add-Sample($d, [string]$phase) {
    $p = $d.Proc
    try { $p.Refresh() } catch { return }
    if ($p.HasExited) { return }
    $samples.Add([pscustomobject]@{
        run        = $d.Label
        phase      = $phase
        t_s        = [math]::Round($d.Clock.Elapsed.TotalSeconds, 2)
        cpu_s      = [math]::Round($p.TotalProcessorTime.TotalSeconds, 3)
        ws_mb      = Format-MB $p.WorkingSet64
        private_mb = Format-MB $p.PrivateMemorySize64
        peak_ws_mb = Format-MB $p.PeakWorkingSet64
    })
}

# A phase is bracketed by samples, so its duration and CPU time come from the
# first and last sample tagged with its name.
function Close-Phase($d, [string]$phase) {
    Add-Sample $d $phase
    $rows = @($samples | Where-Object { $_.run -eq $d.Label -and $_.phase -eq $phase })
    if ($rows.Count -lt 2) { return }
    $first = $rows[0]; $last = $rows[-1]
    $secs = $last.t_s - $first.t_s
    $cpu  = $last.cpu_s - $first.cpu_s
    $phaseRows.Add([pscustomobject]@{
        run        = $d.Label
        phase      = $phase
        secs       = [math]::Round($secs, 1)
        cpu_s      = [math]::Round($cpu, 1)
        cpu_pct    = if ($secs -gt 0) { [math]::Round(100 * $cpu / $secs) } else { 0 }
        peak_ws_mb = ($rows | Measure-Object ws_mb -Maximum).Maximum
        end_ws_mb  = $last.ws_mb
        end_priv_mb = $last.private_mb
    })
}

function Get-Percentile([double[]]$sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return 0 }
    $i = [math]::Min($sorted.Count - 1, [math]::Floor($p * $sorted.Count))
    return [math]::Round($sorted[$i], 1)
}

# ---------------------------------------------------------------------------
# Daemon control
# ---------------------------------------------------------------------------

function Read-Shared([string]$path) {
    if (-not (Test-Path $path)) { return "" }
    $fs = [IO.File]::Open($path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try { return (New-Object IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Dispose() }
}

# fsd logs plain text lines ("<time>  INFO <target>: <message>") to stderr,
# one file per daemon run, so a check never sees an earlier run's lines.
function Get-LogMessages($d) {
    $esc = [char]27
    $text = (Read-Shared $d.Err) -replace "$esc\[[0-9;]*m", ''
    $re = [regex]'(?m)^\S+\s+(?:TRACE|DEBUG|INFO|WARN|ERROR)\s+\S+:\s(.*?)\r?$'
    @($re.Matches($text) | ForEach-Object { $_.Groups[1].Value })
}

# Seconds from launch to the first log line matching $pattern, by the
# daemon's own clock. /health also counts this script's polling and HTTP
# client: on a runner it came about half a second after the daemon logged
# that REST was listening.
function Find-LogTime($d, [string]$pattern) {
    $esc = [char]27
    $text = (Read-Shared $d.Err) -replace "$esc\[[0-9;]*m", ''
    $re = [regex]'(?m)^(\S+)\s+(?:TRACE|DEBUG|INFO|WARN|ERROR)\s+\S+:\s(.*?)\r?$'
    foreach ($m in $re.Matches($text)) {
        if ($m.Groups[2].Value -match $pattern) {
            $at = [DateTime]::Parse($m.Groups[1].Value, [Globalization.CultureInfo]::InvariantCulture,
                [Globalization.DateTimeStyles]::AdjustToUniversal)
            return ($at - $d.Launched).TotalSeconds
        }
    }
    return $null
}

function Find-Log($d, [string]$pattern) {
    Get-LogMessages $d | Where-Object { $_ -match $pattern } | Select-Object -First 1
}

function Start-Daemon([string]$label) {
    $d = [pscustomobject]@{
        Label = $label
        Out   = Join-Path $workDir "logs\daemon.$label.out.log"
        Err   = Join-Path $workDir "logs\daemon.$label.err.log"
        Clock = [Diagnostics.Stopwatch]::StartNew()
        Launched = [DateTime]::UtcNow
        Proc  = $null
        Ready = 0.0
    }
    # Start-Process gives the child its own (hidden) console unless
    # -NoNewWindow is passed; Stop-Daemon needs that to send it Ctrl+C.
    $d.Proc = Start-Process -FilePath $bin -ArgumentList "--config", "`"$config`"", "daemon" `
        -RedirectStandardOutput $d.Out -RedirectStandardError $d.Err `
        -PassThru -WindowStyle Hidden
    Add-Sample $d "startup"
    $up = $false
    for ($i = 0; $i -lt 1200; $i++) {
        if ($d.Proc.HasExited) {
            Get-Content $d.Err -ErrorAction SilentlyContinue | Write-Host
            throw "daemon ($label) exited during startup; see $($d.Err)"
        }
        try { Invoke-RestMethod -Uri "$base/health" -TimeoutSec 1 | Out-Null; $up = $true; break }
        catch { Start-Sleep -Milliseconds 100 }
        if ($i % 10 -eq 0) { Add-Sample $d "startup" }
    }
    if (-not $up) { throw "daemon ($label) did not answer /health; see $($d.Out)" }
    $d.Ready = $d.Clock.Elapsed.TotalSeconds
    Close-Phase $d "startup"
    return $d
}

# tokio's ctrl_c is the daemon's only clean-shutdown trigger on Windows, and
# the memory store writes index.fsid only then. A process can only send
# Ctrl+C to a console it is attached to, so a helper process detaches from
# its own console, attaches to the daemon's and sends it there, ignoring it
# itself.
function Send-CtrlC([int]$targetPid) {
    $helper = @'
$sig = @"
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool FreeConsole();
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool AttachConsole(uint pid);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool SetConsoleCtrlHandler(IntPtr h, bool add);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool GenerateConsoleCtrlEvent(uint ev, uint group);
"@
$k = Add-Type -MemberDefinition $sig -Name K -Namespace FsBench -PassThru
[void]$k::FreeConsole()
if (-not $k::AttachConsole(__PID__)) { exit 2 }
[void]$k::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
if (-not $k::GenerateConsoleCtrlEvent(0, 0)) { exit 3 }
Start-Sleep -Milliseconds 500
exit 0
'@
    $helper = $helper -replace '__PID__', $targetPid
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($helper))
    $h = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-EncodedCommand", $enc `
        -WindowStyle Hidden -PassThru -Wait
    return $h.ExitCode
}

function Stop-Daemon($d) {
    if ($d.Proc.HasExited) { return "already exited (code $($d.Proc.ExitCode))" }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $code = Send-CtrlC $d.Proc.Id
    if ($d.Proc.WaitForExit(60000)) {
        return "Ctrl+C, exited in $([math]::Round($sw.Elapsed.TotalSeconds, 1))s"
    }
    Stop-Process -Id $d.Proc.Id -Force -ErrorAction SilentlyContinue
    $d.Proc.WaitForExit(10000) | Out-Null
    return "KILLED after Ctrl+C did not stop it (helper exit $code)"
}

# ---------------------------------------------------------------------------
# Queries
# ---------------------------------------------------------------------------

function Search([string]$q, [int]$limit = 100) {
    Invoke-RestMethod -Uri "$base/search?q=$([uri]::EscapeDataString($q))&limit=$limit" -TimeoutSec 60
}

$latencyQueries = @(
    "*.rs", "*.toml", "size:>1mb", "dm:today", "ext:rs", "fuzzy:main",
    "!ext:rs size:>100kb", "ext:md | ext:toml",
    "zzqx", "readme", "depth:99", "dupe: count:10",
    "parent:$TargetDir", "path:$TargetDir\zzqx"
)
$loadQueries = @("*.rs", "*.toml", "size:>1mb", "dm:today", "ext:rs", "fuzzy:main", "!ext:rs size:>100kb", "ext:md | ext:toml")

function Measure-Queries($d, [string]$phase) {
    Add-Sample $d $phase
    foreach ($q in $latencyQueries) {
        $ms = New-Object System.Collections.Generic.List[double]
        $server = New-Object System.Collections.Generic.List[double]
        $hits = 0
        $failed = ""
        for ($i = 0; $i -lt $Iterations; $i++) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            try { $r = Search $q 100 }
            catch { $failed = $_.Exception.Message; break }
            $ms.Add($sw.Elapsed.TotalMilliseconds)
            $server.Add([double]$r.took_ms)
            $hits = $r.total
        }
        $sorted = [double[]]($ms | Sort-Object)
        $queryRows.Add([pscustomobject]@{
            run       = $d.Label
            query     = $q
            min_ms    = Get-Percentile $sorted 0
            med_ms    = Get-Percentile $sorted 0.5
            max_ms    = Get-Percentile $sorted 0.999
            server_ms = if ($server.Count) { [math]::Round(($server | Measure-Object -Average).Average) } else { 0 }
            hits      = $hits
            error     = $failed
        })
        Add-Sample $d $phase
    }
    Close-Phase $d $phase
}

function Measure-Load($d) {
    $worker = {
        param($base, $queries, $seconds, $offset)
        $wc = New-Object System.Net.WebClient
        $wc.Proxy = $null
        $lat = New-Object System.Collections.Generic.List[double]
        $errors = 0
        $n = $offset
        $sw = [Diagnostics.Stopwatch]::StartNew()
        while ($sw.Elapsed.TotalSeconds -lt $seconds) {
            $q = [uri]::EscapeDataString($queries[$n % $queries.Count])
            $t0 = $sw.Elapsed.TotalMilliseconds
            try { [void]$wc.DownloadString("$base/search?q=$q&limit=50") } catch { $errors++ }
            $lat.Add($sw.Elapsed.TotalMilliseconds - $t0)
            $n++
        }
        [pscustomobject]@{ Latencies = $lat.ToArray(); Errors = $errors }
    }
    $pool = [runspacefactory]::CreateRunspacePool(1, $Clients)
    $pool.Open()
    $jobs = @()
    try {
        Add-Sample $d "load"
        $sw = [Diagnostics.Stopwatch]::StartNew()
        for ($i = 0; $i -lt $Clients; $i++) {
            $ps = [powershell]::Create()
            $ps.RunspacePool = $pool
            [void]$ps.AddScript($worker).AddArgument($base).AddArgument($loadQueries).AddArgument($LoadSeconds).AddArgument($i)
            $jobs += [pscustomobject]@{ PS = $ps; Handle = $ps.BeginInvoke() }
        }
        while (@($jobs | Where-Object { -not $_.Handle.IsCompleted }).Count -gt 0) {
            Start-Sleep -Seconds 1
            Add-Sample $d "load"
        }
        $wall = $sw.Elapsed.TotalSeconds
        Close-Phase $d "load"
        $all = New-Object System.Collections.Generic.List[double]
        $errors = 0
        foreach ($j in $jobs) {
            foreach ($r in $j.PS.EndInvoke($j.Handle)) {
                $all.AddRange([double[]]$r.Latencies)
                $errors += $r.Errors
            }
        }
        $sorted = [double[]]($all | Sort-Object)
        return [pscustomobject]@{
            Requests = $all.Count
            Errors   = $errors
            Qps      = [math]::Round($all.Count / $wall)
            P50      = Get-Percentile $sorted 0.5
            P95      = Get-Percentile $sorted 0.95
            P99      = Get-Percentile $sorted 0.99
            Max      = Get-Percentile $sorted 1
        }
    } finally {
        foreach ($j in $jobs) { $j.PS.Dispose() }
        $pool.Close()
    }
}

function Wait-Idle($d, [string]$phase, [int]$seconds) {
    Add-Sample $d $phase
    for ($i = 0; $i -lt $seconds; $i++) {
        Start-Sleep -Seconds 1
        Add-Sample $d $phase
    }
    Close-Phase $d $phase
}

# ---------------------------------------------------------------------------
# Fixture: offline changes and how each must look after catch-up
# ---------------------------------------------------------------------------

$tag = [guid]::NewGuid().ToString("N").Substring(0, 8)
function Fx([string]$kind) { "fsb_${kind}_$tag.txt" }

function Write-Bytes([string]$path, [int]$count) {
    [IO.File]::WriteAllText($path, ("x" * $count))
}

function New-Fixture {
    Write-Bytes (Join-Path $fixture (Fx "modify")) 100
    Write-Bytes (Join-Path $fixture (Fx "delete")) 10
    Write-Bytes (Join-Path $fixture (Fx "renold")) 10
    $dd = Join-Path $fixture "fsb_deldir_$tag"
    New-Item -ItemType Directory -Force -Path $dd | Out-Null
    Write-Bytes (Join-Path $dd (Fx "deldirchild")) 10
}

function Invoke-OfflineChanges {
    Write-Bytes (Join-Path $fixture (Fx "new")) 10
    [IO.File]::AppendAllText((Join-Path $fixture (Fx "modify")), ("y" * 4000))
    Remove-Item (Join-Path $fixture (Fx "delete"))
    Rename-Item (Join-Path $fixture (Fx "renold")) (Fx "rennew")
    $md = Join-Path $outside "fsb_movedir_$tag"
    New-Item -ItemType Directory -Force -Path (Join-Path $md "sub") | Out-Null
    Write-Bytes (Join-Path $md (Fx "movedchild")) 10
    Write-Bytes (Join-Path $md ("sub\" + (Fx "moveddeep"))) 10
    Move-Item $md $fixture
    Remove-Item -Recurse (Join-Path $fixture "fsb_deldir_$tag")
    $nd = Join-Path $fixture "fsb_newdir_$tag"
    New-Item -ItemType Directory -Force -Path $nd | Out-Null
    Write-Bytes (Join-Path $nd (Fx "newdirchild")) 10
}

function Expect([string]$desc, [string]$name, [string]$state, [int64]$size = -1) {
    [pscustomobject]@{ Desc = $desc; Name = $name; State = $state; Size = $size; Seen = ""; Ok = $false; At = $null }
}

$baseline = @(
    (Expect "file to modify, original size" (Fx "modify") "size" 100),
    (Expect "file to delete"                (Fx "delete") "present"),
    (Expect "file to rename"                (Fx "renold") "present"),
    (Expect "file in dir to delete"         (Fx "deldirchild") "present")
)
$afterChanges = @(
    (Expect "created file"                  (Fx "new") "present"),
    (Expect "modified file, new size"       (Fx "modify") "size" 4100),
    (Expect "deleted file"                  (Fx "delete") "absent"),
    (Expect "renamed file, old name"        (Fx "renold") "absent"),
    (Expect "renamed file, new name"        (Fx "rennew") "present"),
    (Expect "file in dir moved in"          (Fx "movedchild") "present"),
    (Expect "file in subdir of dir moved in" (Fx "moveddeep") "present"),
    (Expect "file in deleted dir"           (Fx "deldirchild") "absent"),
    (Expect "file in new dir"               (Fx "newdirchild") "present")
)

function Test-Expect($e) {
    try { $r = Search $e.Name 100 } catch { $e.Seen = "search failed: $($_.Exception.Message)"; return $false }
    $hits = @($r.result | Where-Object { $_.name -eq $e.Name })
    $e.Seen = if ($hits.Count -eq 0) { "no hit" } else { "$($hits.Count) hit(s), size $($hits[0].size_bytes), $($hits[0].path)" }
    switch ($e.State) {
        "present" { return $hits.Count -ge 1 }
        "absent"  { return $hits.Count -eq 0 }
        "size"    { return ($hits.Count -ge 1) -and ([int64]$hits[0].size_bytes -eq $e.Size) }
    }
    return $false
}

# Polls every pending expectation until all hold or the timeout passes, and
# records when each first held, measured on the daemon's clock.
function Wait-Expectations($d, $list, [int]$timeoutSecs, [string]$phase) {
    $deadline = (Get-Date).AddSeconds($timeoutSecs)
    while ($true) {
        foreach ($e in $list | Where-Object { -not $_.Ok }) {
            if (Test-Expect $e) { $e.Ok = $true; $e.At = [math]::Round($d.Clock.Elapsed.TotalSeconds, 2) }
        }
        Add-Sample $d $phase
        if (@($list | Where-Object { -not $_.Ok }).Count -eq 0) { return $true }
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Milliseconds 250
    }
}

# ---------------------------------------------------------------------------
# Config
# ---------------------------------------------------------------------------

function Format-Root([string]$p) {
    # A TOML literal string takes backslashes as they are.
    if ($RootStyle -eq "backslash") { return "'" + $p + "'" }
    return '"' + ($p -replace '\\', '/') + '"'
}

$leaf = Split-Path $workDir -Leaf
@"
watch_paths = [$(Format-Root $TargetDir), $(Format-Root $fixture)]
data_dir    = "$($workDir -replace '\\','/')/data"
log_dir     = "$($workDir -replace '\\','/')/logs"

[exclusions]
# The work dir may sit under TargetDir (e.g. TargetDir = C:\); without these
# the daemon would index its own database and log writes.
path_patterns = ["**/$leaf/data/**", "**/$leaf/logs/**", "**/$leaf/outside/**"]

[archive_index]
enabled = false

[indexer]
use_mft = $(if ($UseMft) { 'true' } else { 'false' })
$(if ($NoContent) { "`n[content.extension_limits]`n`"*`" = 0" })

[api]
rest_port    = $restPort
grpc_port    = $($restPort + 1)
grpc_enabled = false
ipc_enabled  = false
auth_mode    = "writes"
"@ | Set-Content -Path $config -Encoding UTF8

& $bin --config $config validate-config
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# ---------------------------------------------------------------------------
# Run
# ---------------------------------------------------------------------------

$running = $null
$catchUp = $null
$exitCode = 1
try {
    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
    $fsTypes = @($TargetDir, $fixture | ForEach-Object {
        $root = [IO.Path]::GetPathRoot($_)
        "$root $((New-Object IO.DriveInfo($root)).DriveFormat)"
    }) -join ", "
    $gitRev = (& git rev-parse --short HEAD 2>$null)
    $dirty = if (& git status --porcelain --untracked-files=no 2>$null) { " (dirty)" } else { "" }

    Say "==================== fs Windows benchmark ===================="
    Say "Date:         $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
    Say "Commit:       $gitRev$dirty"
    Say "OS:           $($os.Caption) $($os.Version)"
    Say "CPU:          $($cpu.Name.Trim()) ($([Environment]::ProcessorCount) logical)"
    Say "RAM:          $([math]::Round($os.TotalVisibleMemorySize / 1MB, 1)) GB"
    Say "Elevated:     $isAdmin $(if ($isAdmin) {'(USN replay expected)'} else {'(timestamp scan expected)'})"
    Say "File table:   $(if ($UseMft) {'requested (indexer.use_mft)'} else {'off'})"
    Say "Content:      $(if ($NoContent) {'off'} else {'indexed'})"
    Say "Roots:        $TargetDir, $fixture  [$RootStyle separators]"
    Say "Volumes:      $fsTypes"
    Say "Work dir:     $workDir$(if ($keepData) {' (kept)'})"
    Say ""

    # ---- first start: cold crawl, or warm start on a kept index -----------
    New-Fixture
    # The first HTTP request in a PowerShell session sets up its HTTP stack,
    # which would otherwise land in the first /health time.
    try { Invoke-RestMethod -Uri "http://127.0.0.1:9/" -TimeoutSec 1 | Out-Null } catch {}
    Write-Host "==> Starting daemon (first run)"
    $running = Start-Daemon "first"
    $d1 = $running
    Add-Sample $d1 "crawl"
    $decision = $null
    $crawled = $false
    $deadline = (Get-Date).AddSeconds($CrawlTimeout)
    while ($true) {
        if ($d1.Proc.HasExited) { throw "daemon exited during first start; see $($d1.Err)" }
        if (-not $decision) {
            $decision = Find-Log $d1 '^full crawl: |^catch-up: |^index already built'
        }
        if ($decision -and $decision -notmatch '^full crawl: ') { break }
        if ($decision -and (Find-Log $d1 '^full crawl complete')) { $crawled = $true; break }
        if ((Get-Date) -gt $deadline) { throw "first start did not finish within $CrawlTimeout s" }
        Start-Sleep -Milliseconds 500
        Add-Sample $d1 "crawl"
    }
    $firstDone = $d1.Clock.Elapsed.TotalSeconds
    Close-Phase $d1 "crawl"
    $stats = Invoke-RestMethod -Uri "$base/stats" -TimeoutSec 10

    Say "---- first start ----"
    Say "Decision:     $decision"
    if ($crawled) {
        $crawlSecs = $firstDone - $d1.Ready
        $entries = [int64]$stats.total_files + [int64]$stats.total_dirs
        Say ("Crawl:        {0:N1}s after /health ({1:N1}s after launch), {2:N0} files, {3:N0} dirs, {4:N0} entries/s" -f `
            $crawlSecs, $firstDone, [int64]$stats.total_files, [int64]$stats.total_dirs, ($entries / [math]::Max($crawlSecs, 0.1)))
    } else {
        Say ("Warm start:   ready {0:N1}s after launch (index reused, no crawl)" -f $firstDone)
    }
    $fromTable = @(Get-LogMessages $d1 | Where-Object { $_ -match '^file table: ' })
    $walked = @(Get-LogMessages $d1 | Where-Object { $_ -match '^file table (unavailable|unusable), walking ' })
    if ($crawled -and $UseMft) {
        foreach ($m in $fromTable) { Say "Enumeration:  $m" }
        foreach ($m in $walked) { Say "Enumeration:  $m" }
    }
    # The memory store logs its own heap use, to set against private bytes.
    $heap = Find-Log $d1 '^memory store: \d+ MB for'
    if ($heap) { Say "Store heap:   $($heap -replace '^memory store: ', '')" }

    if (-not (Wait-Expectations $d1 $baseline 60 "baseline")) {
        foreach ($e in $baseline | Where-Object { -not $_.Ok }) { Say "  BASELINE FAIL  $($e.Desc): $($e.Seen)" }
        throw "the fixture is not searchable after the first start, so catch-up cannot be checked"
    }
    Close-Phase $d1 "baseline"

    Write-Host "==> Idle $IdleSeconds s"
    Wait-Idle $d1 "idle" $IdleSeconds
    Write-Host "==> Query latency ($Iterations iterations each)"
    Measure-Queries $d1 "queries"
    Write-Host "==> Query load: $Clients clients for $LoadSeconds s"
    $load = Measure-Load $d1
    Wait-Idle $d1 "after-load" 5
    # Watcher events handled since the crawl; a burst here means the daemon
    # was busy with changes while the queries above were timed.
    $eventsAfter = [int64](Invoke-RestMethod -Uri "$base/stats" -TimeoutSec 10).events_processed
    Say ("Events:       {0:N0} after the crawl, {1:N0} by the end of the query load" -f `
        [int64]$stats.events_processed, $eventsAfter)

    # The stored change-log position is written once a crawl is over, or 60s
    # after a start without one. Stopping before that turns the restart into
    # a full crawl ("no change-log position stored yet").
    $minUp = if ($crawled) { $firstDone + 5 } else { 65 }
    if ($d1.Clock.Elapsed.TotalSeconds -lt $minUp) {
        Write-Host "==> Waiting for the daemon to store its change-log position"
        Wait-Idle $d1 "position-wait" ([int][math]::Ceiling($minUp - $d1.Clock.Elapsed.TotalSeconds))
    }

    Write-Host "==> Stopping daemon"
    $stop1 = Stop-Daemon $d1
    $running = $null
    Say "Stop:         $stop1"
    $dataFiles = @(Get-ChildItem -Recurse -File (Join-Path $workDir "data") -ErrorAction SilentlyContinue)
    $dataMb = Format-MB (($dataFiles | Measure-Object Length -Sum).Sum)
    $biggest = $dataFiles | Sort-Object Length -Descending | Select-Object -First 3 |
        ForEach-Object { "$($_.Name) $(Format-MB $_.Length)" }
    Say "Disk:         $dataMb MB in the data dir ($($biggest -join ', '))"

    # ---- offline changes ---------------------------------------------------
    Write-Host "==> Making changes while stopped"
    Invoke-OfflineChanges

    # ---- second start: catch-up --------------------------------------------
    Write-Host "==> Starting daemon (catch-up)"
    $running = Start-Daemon "catchup"
    $d2 = $running
    Add-Sample $d2 "catch-up"
    $decision2 = $null
    $decisionAt = $null
    $deadline = (Get-Date).AddSeconds($CrawlTimeout)
    while (-not $decision2) {
        if ($d2.Proc.HasExited) { throw "daemon exited during catch-up; see $($d2.Err)" }
        $decision2 = Find-Log $d2 '^full crawl: |^catch-up: |^index already built'
        if ($decision2) { $decisionAt = $d2.Clock.Elapsed.TotalSeconds; break }
        if ((Get-Date) -gt $deadline) { throw "no catch-up decision within $CrawlTimeout s" }
        Start-Sleep -Milliseconds 100
        Add-Sample $d2 "catch-up"
    }
    $fallback = Find-Log $d2 '^USN journal replay not possible'
    $path = if ($decision2 -match '^full crawl: ') { "full crawl" }
        elseif ($decision2 -match '^index already built') { "none (no change log)" }
        elseif ($fallback) { "timestamp scan" }
        else { "USN journal replay" }
    $timeout = if ($decision2 -match '^full crawl: ') { $CrawlTimeout } else { 300 }
    $allOk = Wait-Expectations $d2 $afterChanges $timeout "catch-up"
    $verifiedAt = $d2.Clock.Elapsed.TotalSeconds
    Close-Phase $d2 "catch-up"

    Say ""
    Say "---- catch-up after restart ----"
    Say "Path:         $path"
    if ($fallback) { Say "Fallback:     $fallback" }
    Say "Decision:     $decision2"
    $heap2 = Find-Log $d2 '^memory store: \d+ MB for'
    if ($heap2) { Say "Store heap:   $($heap2 -replace '^memory store: ', '') after loading index.fsid" }
    Say ("Timing:       /health {0:N2}s, decision logged {1:N2}s, all changes visible {2}" -f `
        $d2.Ready, $decisionAt, $(if ($allOk) { "{0:N2}s" -f $verifiedAt } else { "NEVER (timed out)" }))
    $loadedAt = Find-LogTime $d2 '^memory store: loaded'
    $servingAt = Find-LogTime $d2 '^REST listening'
    if ($null -ne $servingAt) {
        Say ("Daemon log:   first line {0:N2}s, store loaded {1}, REST listening {2:N2}s after launch" -f `
            (Find-LogTime $d2 '.'), $(if ($null -ne $loadedAt) { "{0:N2}s" -f $loadedAt } else { "-" }), $servingAt)
    }
    Say "Checks:"
    foreach ($e in $afterChanges) {
        $mark = if ($e.Ok) { "ok  " } else { "FAIL" }
        $when = if ($e.Ok) { "at {0:N2}s" -f $e.At } else { "seen: $($e.Seen)" }
        Say ("  {0} {1,-32} {2}" -f $mark, $e.Desc, $when)
        $checkRows.Add([pscustomobject]@{ check = $e.Desc; name = $e.Name; ok = $e.Ok; at_s = $e.At; seen = $e.Seen })
    }

    Write-Host "==> Idle $IdleSeconds s"
    Wait-Idle $d2 "idle" $IdleSeconds
    Write-Host "==> Query latency after restart"
    Measure-Queries $d2 "queries"
    Write-Host "==> Stopping daemon"
    $stop2 = Stop-Daemon $d2
    $running = $null
    Say "Stop:         $stop2"

    # ---- report ------------------------------------------------------------
    Say ""
    Say "---- process (CPU % is of one core; MB are working set / private bytes) ----"
    Say ("{0,-8} {1,-14} {2,8} {3,8} {4,6} {5,9} {6,9} {7,9}" -f "run", "phase", "secs", "cpu_s", "cpu%", "peak_ws", "end_ws", "end_priv")
    foreach ($r in $phaseRows) {
        Say ("{0,-8} {1,-14} {2,8} {3,8} {4,6} {5,9} {6,9} {7,9}" -f `
            $r.run, $r.phase, $r.secs, $r.cpu_s, $r.cpu_pct, $r.peak_ws_mb, $r.end_ws_mb, $r.end_priv_mb)
    }
    $peak = ($samples | Measure-Object peak_ws_mb -Maximum).Maximum
    Say "Peak working set over the whole run: $peak MB"

    # Measured after the clean stop, when the store has written index.fsid.
    Say ""
    Say "---- index on disk ----"
    $dataDir = Join-Path $workDir "data"
    $entriesNow = [int64]$stats.total_files + [int64]$stats.total_dirs
    $total = 0
    foreach ($item in Get-ChildItem -Path $dataDir -Force -ErrorAction SilentlyContinue) {
        $bytes = if ($item.PSIsContainer) {
            [int64](Get-ChildItem -Path $item.FullName -Recurse -File -Force -ErrorAction SilentlyContinue |
                Measure-Object Length -Sum).Sum
        } else { [int64]$item.Length }
        $total += $bytes
        $per = if ($entriesNow -gt 0) { "{0:N1} B/entry" -f ($bytes / $entriesNow) } else { "" }
        Say ("{0,-24} {1,10} MB  {2}" -f $item.Name, (Format-MB $bytes), $per)
    }
    Say ("{0,-24} {1,10} MB" -f "total", (Format-MB $total))

    Say ""
    Say "---- query load: $Clients clients, $LoadSeconds s ----"
    Say ("Requests {0}, errors {1}, {2} req/s; latency ms p50 {3}, p95 {4}, p99 {5}, max {6}" -f `
        $load.Requests, $load.Errors, $load.Qps, $load.P50, $load.P95, $load.P99, $load.Max)

    Say ""
    Say "---- query latency ms ($Iterations iterations; client min/median/max, server avg) ----"
    Say ("{0,-8} {1,-40} {2,8} {3,8} {4,8} {5,8} {6,8}" -f "run", "query", "min", "med", "max", "server", "hits")
    foreach ($r in $queryRows) {
        $q = if ($r.query.Length -gt 40) { $r.query.Substring(0, 37) + "..." } else { $r.query }
        $line = "{0,-8} {1,-40} {2,8} {3,8} {4,8} {5,8} {6,8}" -f $r.run, $q, $r.min_ms, $r.med_ms, $r.max_ms, $r.server_ms, $r.hits
        if ($r.error) { $line += "  ERROR: $($r.error)" }
        Say $line
    }

    $failed = @($afterChanges | Where-Object { -not $_.Ok }).Count
    Say ""
    Say "Result: catch-up via $path, $($afterChanges.Count - $failed)/$($afterChanges.Count) checks passed"
    Say "======================================================================"
    $exitCode = 0
    if ($failed -gt 0) { $exitCode = 1 }
    if ($UseMft -and $crawled -and $fromTable.Count -eq 0) {
        Say "FAIL: indexer.use_mft was set but no root was read from the file table"
        $exitCode = 1
    }
}
finally {
    if ($running -and -not $running.Proc.HasExited) {
        Stop-Process -Id $running.Proc.Id -Force -ErrorAction SilentlyContinue
        $running.Proc.WaitForExit(10000) | Out-Null
    }
    $samples   | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "samples.csv")
    $phaseRows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "phases.csv")
    $queryRows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "queries.csv")
    $checkRows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "checks.csv")
    $report    | Set-Content -Path (Join-Path $OutDir "summary.txt") -Encoding UTF8
    Copy-Item $config $OutDir -ErrorAction SilentlyContinue
    Copy-Item (Join-Path $workDir "logs\daemon.*.log") $OutDir -ErrorAction SilentlyContinue
    if (-not $keepData) {
        Remove-Item -Recurse -Force $workDir -ErrorAction SilentlyContinue
    } else {
        # Fixture names carry a per-run tag, so old ones would only pile up
        # in the kept index; the next run catches up their removal.
        Remove-Item -Recurse -Force (Join-Path $workDir "fixture\*"), (Join-Path $workDir "outside\*") -ErrorAction SilentlyContinue
    }
    Write-Host ""
    Write-Host "Results: $OutDir"
}
exit $exitCode
}

# -------------------------------------------------------------- drives
# How long fsd takes to index whole drives, and how much memory and CPU it uses doing it.
#
# One run: a cold crawl of every root into a fresh index, a short idle after it,
# then a clean stop (Ctrl+C) so the index on disk is complete. The daemon's CPU time, working
# set and private bytes are sampled throughout.
#
# Usage (from PowerShell or Windows Terminal, not Git Bash: see the note on Ctrl+C below):
#   scripts\fs\bench.ps1 drives                 # every fixed drive
#   scripts\fs\bench.ps1 drives -Roots C:\,D:\       # only these drives (or any folders)
#   scripts\fs\bench.ps1 drives -Enumeration walk    # never read the NTFS file table
#   scripts\fs\bench.ps1 drives -Content             # also index text files' contents
#   scripts\fs\bench.ps1 drives -OneDiskAtATime      # every root in turn (indexer.disks_at_once = false)
#
# Run it from an elevated prompt to let fsd read each NTFS drive's file table (the default,
# -Enumeration auto, reads it for a root that is a whole volume): over all of C: that took 33 s
# against 650 s for the directory walk in docs/BENCHMARKS.md. Not elevated, fsd walks.
#
# Content is off by default, as Ferry Files sets fsd up (it searches by name). Archives are
# never looked into.
#
# The benchmark daemon has its own index, port and logs under %TEMP%, removed afterwards; it
# leaves an fsd service you already run alone. Both read the same disks, though: -PauseService
# stops the FsDaemon service for the run (it saves its index as it stops) and starts it again
# at the end, whatever happens. Stopping a service needs an elevated prompt.
#
# Ctrl+C: tokio's ctrl_c is the daemon's clean stop on Windows, and the memory store writes
# index.fsid only then. Started from Git Bash, the daemon inherits "ignore Ctrl+C", the clean
# stop fails, and the on-disk size is left out.
#
# Results go to -OutDir, default target\bench-drives\<timestamp> at the repo root:
#   summary.txt   the report printed at the end
#   samples.csv   one row per sample (every -SampleMs)
#   roots.csv     each root's entries and crawl times
#   the config and daemon logs of each run
function Invoke-Drives {
param(
    [string[]]$Roots = @(),
    [ValidateSet("auto", "table", "walk")]
    [string]$Enumeration = "auto",
    [switch]$Content,
    [int]$IdleSeconds = 15,
    [int]$SampleMs = 1000,
    [int]$CrawlTimeout = 14400,
    [string]$OutDir = "",
    [switch]$PauseService,
    [switch]$OneDiskAtATime
)

$ErrorActionPreference = "Stop"
# "a,b" comes as one string through powershell -File: split it as a prompt would.
$Roots = @($Roots | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
Set-Location (Join-Path $PSScriptRoot "..\..")
$repoRoot = (Get-Location).Path

if (-not (Test-Path "target\release\fsd.exe")) {
    Write-Host "==> Building release binary first"
    & (Join-Path $PSScriptRoot "setup.ps1") build
}
$bin = (Resolve-Path "target\release\fsd.exe").Path

# Every fixed local drive (not removable, network or optical), as a root.
if ($Roots.Count -eq 0) {
    $Roots = @(Get-CimInstance Win32_LogicalDisk -Filter "DriveType=3" |
        Sort-Object DeviceID | ForEach-Object { "$($_.DeviceID)\" })
}
$Roots = @($Roots | ForEach-Object { (Resolve-Path $_).Path })
if ($Roots.Count -eq 0) { throw "No drives to index." }

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
if (-not $OutDir) { $OutDir = Join-Path $repoRoot "target\bench-drives\$stamp" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
$pausedService = $false
if ($PauseService) {
    $svc = Get-Service FsDaemon -ErrorAction SilentlyContinue
    if (-not $svc) {
        Write-Host "==> No FsDaemon service: nothing to pause"
    } elseif ($svc.Status -ne "Stopped") {
        if (-not $isAdmin) { throw "-PauseService needs an elevated prompt: stopping a service does." }
        Write-Host "==> Stopping the FsDaemon service for the run"
        Stop-Service FsDaemon
        $svc.WaitForStatus("Stopped", [TimeSpan]::FromSeconds(120))
        $pausedService = $true
    }
}
$restPort = 17710
$base = "http://127.0.0.1:$restPort"

$report  = New-Object System.Collections.Generic.List[string]
$samples = New-Object System.Collections.Generic.List[object]
$rootRows = New-Object System.Collections.Generic.List[object]
$runRows = New-Object System.Collections.Generic.List[object]

function Say([string]$line) { Write-Host $line; $report.Add($line) }
function MB([double]$bytes) { [math]::Round($bytes / 1MB, 1) }

function Add-Sample($r, [string]$phase) {
    $p = $r.Proc
    try { $p.Refresh() } catch { return $null }
    if ($p.HasExited) { return $null }
    $s = [pscustomobject]@{
        store      = $r.Store
        phase      = $phase
        t_s        = [math]::Round($r.Clock.Elapsed.TotalSeconds, 2)
        cpu_s      = [math]::Round($p.TotalProcessorTime.TotalSeconds, 2)
        ws_mb      = MB $p.WorkingSet64
        private_mb = MB $p.PrivateMemorySize64
        peak_ws_mb = MB $p.PeakWorkingSet64
        entries    = $null
    }
    $samples.Add($s)
    return $s
}

function Read-Shared([string]$path) {
    if (-not (Test-Path $path)) { return "" }
    $fs = [IO.File]::Open($path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try { return (New-Object IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Dispose() }
}

# The daemon's log messages ("<time>  INFO <target>: <message>"), from stderr.
function Get-LogMessages($r) {
    $esc = [char]27
    $text = (Read-Shared $r.Err) -replace "$esc\[[0-9;]*m", ''
    $re = [regex]'(?m)^\S+\s+(?:TRACE|DEBUG|INFO|WARN|ERROR)\s+\S+:\s(.*?)\r?$'
    @($re.Matches($text) | ForEach-Object { $_.Groups[1].Value })
}

# A helper process attaches to the daemon's console and sends it Ctrl+C there, ignoring it
# itself (as bench windows does).
function Send-CtrlC([int]$targetPid) {
    $helper = @'
$sig = @"
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool FreeConsole();
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool AttachConsole(uint pid);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool SetConsoleCtrlHandler(IntPtr h, bool add);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool GenerateConsoleCtrlEvent(uint ev, uint group);
"@
$k = Add-Type -MemberDefinition $sig -Name K -Namespace FsDrives -PassThru
[void]$k::FreeConsole()
if (-not $k::AttachConsole(__PID__)) { exit 2 }
[void]$k::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
if (-not $k::GenerateConsoleCtrlEvent(0, 0)) { exit 3 }
Start-Sleep -Milliseconds 500
exit 0
'@
    $helper = $helper -replace '__PID__', $targetPid
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($helper))
    $h = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-EncodedCommand", $enc `
        -WindowStyle Hidden -PassThru -Wait
    return $h.ExitCode
}

function Format-Root([string]$p) { '"' + ($p -replace '\\', '/') + '"' }

# One cold crawl into a fresh index with `$store`; returns its row for the summary.
function Invoke-Run([string]$store) {
    $work = Join-Path $env:TEMP ("fs-drivebench-" + [guid]::NewGuid().ToString("N"))
    foreach ($d in "data", "logs") { New-Item -ItemType Directory -Force -Path (Join-Path $work $d) | Out-Null }
    $leaf = Split-Path $work -Leaf
    $config = Join-Path $work "config.toml"
    $mft = switch ($Enumeration) { "auto" { '"auto"' } "table" { 'true' } "walk" { 'false' } }
    @"
watch_paths = [$(($Roots | ForEach-Object { Format-Root $_ }) -join ', ')]
data_dir    = "$($work -replace '\\','/')/data"
log_dir     = "$($work -replace '\\','/')/logs"

[exclusions]
# The work dir is under %TEMP%, inside a root when C: is one: without this the daemon would
# index its own index and logs as it writes them.
path_patterns = ["**/$leaf/**"]

[archive_index]
enabled = false

[indexer]
use_mft = $mft
disks_at_once = $(if ($OneDiskAtATime) { 'false' } else { 'true' })
$(if (-not $Content) { "`n[content.extension_limits]`n`"*`" = 0" })

[api]
rest_port    = $restPort
grpc_port    = $($restPort + 1)
grpc_enabled = false
ipc_enabled  = false
auth_mode    = "writes"
"@ | Set-Content -Path $config -Encoding UTF8
    & $bin --config $config validate-config | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "fsd refused the config; see $config" }

    $r = [pscustomobject]@{
        Store = $store
        Err   = Join-Path $work "logs\daemon.err.log"
        Out   = Join-Path $work "logs\daemon.out.log"
        Clock = [Diagnostics.Stopwatch]::StartNew()
        Proc  = $null
    }
    Write-Host "==> $store store: starting fsd on $($Roots -join ', ')"
    $r.Proc = Start-Process -FilePath $bin -ArgumentList "--config", "`"$config`"", "daemon" `
        -RedirectStandardOutput $r.Out -RedirectStandardError $r.Err -PassThru -WindowStyle Hidden
    try {
        $ready = $null
        for ($i = 0; $i -lt 1200 -and -not $ready; $i++) {
            if ($r.Proc.HasExited) { throw "fsd exited during startup; see $($r.Err)" }
            try { Invoke-RestMethod -Uri "$base/health" -TimeoutSec 1 | Out-Null; $ready = $r.Clock.Elapsed.TotalSeconds }
            catch { Start-Sleep -Milliseconds 100 }
        }
        if (-not $ready) { throw "fsd didn't answer /health; see $($r.Err)" }
        $first = Add-Sample $r "crawl"

        # Crawling until the first full crawl is over (last_crawl_secs set).
        $deadline = (Get-Date).AddSeconds($CrawlTimeout)
        $stats = $null
        $lastShown = -1
        while ($true) {
            if ($r.Proc.HasExited) { throw "fsd exited during the crawl; see $($r.Err)" }
            $s = Add-Sample $r "crawl"
            try { $stats = Invoke-RestMethod -Uri "$base/stats" -TimeoutSec 10 } catch { $stats = $null }
            if ($stats) {
                $n = [int64]$stats.total_files + [int64]$stats.total_dirs
                if ($s) { $s.entries = $n }
                $secs = [int]$r.Clock.Elapsed.TotalSeconds
                if ($secs -ge $lastShown + 10) {
                    $lastShown = $secs
                    Write-Host ("    {0,6}s  {1,12:N0} entries  ws {2,8} MB  private {3,8} MB" -f `
                        $secs, $n, $s.ws_mb, $s.private_mb)
                }
                if ([int64]$stats.last_crawl_secs -ne 0) { break }
            }
            if ((Get-Date) -gt $deadline) { throw "the crawl didn't finish within $CrawlTimeout s" }
            Start-Sleep -Milliseconds $SampleMs
        }
        $crawlEnd = Add-Sample $r "crawl"
        $crawlSecs = $crawlEnd.t_s - $ready
        $entries = [int64]$stats.total_files + [int64]$stats.total_dirs
        $crawlRows = @($samples | Where-Object { $_.store -eq $store -and $_.phase -eq "crawl" })

        $wp = Invoke-RestMethod -Uri "$base/watch_paths" -TimeoutSec 10
        foreach ($root in $wp.roots) {
            $rootRows.Add([pscustomobject]@{
                store   = $store
                root    = $root.path
                state   = $root.state
                entries = $root.entries
                secs    = if ($root.finished -and $root.started) { $root.finished - $root.started } else { $null }
            })
        }

        Write-Host "==> $store store: idle $IdleSeconds s"
        $idleEnd = $r.Clock.Elapsed.TotalSeconds + $IdleSeconds
        while ($r.Clock.Elapsed.TotalSeconds -lt $idleEnd) { Add-Sample $r "idle" | Out-Null; Start-Sleep -Milliseconds $SampleMs }
        $idle = Add-Sample $r "idle"

        Write-Host "==> $store store: clean stop"
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $code = Send-CtrlC $r.Proc.Id
        $stop = if ($r.Proc.WaitForExit(120000)) { "Ctrl+C, {0:N1}s" -f $sw.Elapsed.TotalSeconds } else {
            Stop-Process -Id $r.Proc.Id -Force -ErrorAction SilentlyContinue
            $r.Proc.WaitForExit(10000) | Out-Null
            "KILLED: Ctrl+C didn't stop it (helper exit $code), so the index on disk is incomplete"
        }

        $disk = [int64](Get-ChildItem -Path (Join-Path $work "data") -Recurse -File -Force -ErrorAction SilentlyContinue |
            Measure-Object Length -Sum).Sum
        $logs = Get-LogMessages $r
        $table = @($logs | Where-Object { $_ -match '^file table: ' })
        $walked = @($logs | Where-Object { $_ -match '^file table (unavailable|unusable), walking ' })
        $heap = $logs | Where-Object { $_ -match '^memory store: \d+ MB for' } | Select-Object -Last 1
        $row = [pscustomobject]@{
            store         = $store
            crawl_s       = [math]::Round($crawlSecs, 1)
            entries       = $entries
            files         = [int64]$stats.total_files
            dirs          = [int64]$stats.total_dirs
            per_s         = [math]::Round($entries / [math]::Max($crawlSecs, 0.1))
            cpu_s         = [math]::Round($crawlEnd.cpu_s - $first.cpu_s, 1)
            cores         = [math]::Round(($crawlEnd.cpu_s - $first.cpu_s) / [math]::Max($crawlSecs, 0.1), 1)
            peak_ws_mb    = ($crawlRows | Measure-Object peak_ws_mb -Maximum).Maximum
            peak_priv_mb  = ($crawlRows | Measure-Object private_mb -Maximum).Maximum
            idle_ws_mb    = $idle.ws_mb
            idle_priv_mb  = $idle.private_mb
            bytes_entry   = if ($entries) { [math]::Round(($idle.private_mb * 1MB) / $entries) } else { 0 }
            disk_mb       = MB $disk
            stop          = $stop
            heap          = if ($heap) { $heap -replace '^memory store: ', '' } else { "" }
            table         = $table
            walked        = $walked
        }
        Copy-Item $config (Join-Path $OutDir "config.$store.toml") -ErrorAction SilentlyContinue
        Copy-Item $r.Err (Join-Path $OutDir "daemon.$store.err.log") -ErrorAction SilentlyContinue
        return $row
    }
    finally {
        if ($r.Proc -and -not $r.Proc.HasExited) {
            Stop-Process -Id $r.Proc.Id -Force -ErrorAction SilentlyContinue
            $r.Proc.WaitForExit(10000) | Out-Null
        }
        Copy-Item $r.Err (Join-Path $OutDir "daemon.$store.err.log") -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
    }
}

try {
    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
    $gitRev = (& git rev-parse --short HEAD 2>$null)
    $dirty = if (& git status --porcelain --untracked-files=no 2>$null) { " (dirty)" } else { "" }
    $vols = @($Roots | ForEach-Object {
        $v = New-Object IO.DriveInfo([IO.Path]::GetPathRoot($_))
        "{0} {1}, {2:N0} GB used" -f $_, $v.DriveFormat, (($v.TotalSize - $v.TotalFreeSpace) / 1GB)
    })

    Say "==================== fsd: indexing whole drives ===================="
    Say "Date:         $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
    Say "Commit:       $gitRev$dirty"
    Say "OS:           $($os.Caption) $($os.Version)"
    Say "CPU:          $($cpu.Name.Trim()) ($([Environment]::ProcessorCount) logical)"
    Say "RAM:          $([math]::Round($os.TotalVisibleMemorySize / 1MB, 1)) GB"
    if ($pausedService) { Say "Service:      FsDaemon stopped for the run, started again at the end" }
    Say "Elevated:     $isAdmin $(if (-not $isAdmin -and $Enumeration -ne 'walk') {'(no file table: every root is walked)'})"
    Say "Enumeration:  $Enumeration"
    Say "Disks:        $(if ($OneDiskAtATime) {'one at a time'} else {'at once, one thread per physical disk'})"
    Say "Content:      $(if ($Content) {'indexed'} else {'off (names only, as Ferry sets it up)'})"
    foreach ($v in $vols) { Say "Root:         $v" }
    if (Get-Process fsd -ErrorAction SilentlyContinue) {
        Say "Note:         another fsd is running (a service?); it shares the disks with this run"
    }
    Say ""

    $runRows.Add((Invoke-Run "memory"))

    Say ""
    Say "---- crawl (CPU is of one core: 4.0 = four cores busy) ----"
    Say ("{0,-7} {1,9} {2,13} {3,9} {4,9} {5,6}" -f "store", "secs", "entries", "per sec", "cpu_s", "cores")
    foreach ($r in $runRows) {
        Say ("{0,-7} {1,9:N1} {2,13:N0} {3,9:N0} {4,9:N1} {5,6:N1}" -f $r.store, $r.crawl_s, $r.entries, $r.per_s, $r.cpu_s, $r.cores)
    }
    Say ""
    Say "---- memory (MB; private bytes are what fsd itself holds, the working set what's in RAM) ----"
    Say ("{0,-7} {1,12} {2,12} {3,12} {4,12} {5,11} {6,10}" -f "store", "peak ws", "peak priv", "idle ws", "idle priv", "B/entry", "on disk")
    foreach ($r in $runRows) {
        Say ("{0,-7} {1,12} {2,12} {3,12} {4,12} {5,11} {6,10}" -f $r.store, $r.peak_ws_mb, $r.peak_priv_mb, $r.idle_ws_mb, $r.idle_priv_mb, $r.bytes_entry, $r.disk_mb)
    }
    foreach ($r in $runRows) {
        if ($r.heap) { Say "$($r.store): store heap $($r.heap)" }
        Say "$($r.store): stop $($r.stop)"
        foreach ($m in $r.table) { Say "$($r.store): $m" }
        foreach ($m in $r.walked) { Say "$($r.store): $m" }
    }
    Say ""
    Say "---- each root (seconds by the daemon's clock, whole seconds) ----"
    foreach ($x in $rootRows) {
        Say ("{0,-7} {1,-24} {2,-9} {3,13:N0} entries  {4}" -f $x.store, $x.root, $x.state, [int64]$x.entries,
            $(if ($null -ne $x.secs) { "$($x.secs)s" } else { "" }))
    }
    Say "===================================================================="
}
finally {
    if ($pausedService) {
        Write-Host "==> Starting the FsDaemon service again"
        try { Start-Service FsDaemon } catch { Write-Warning "Couldn't start FsDaemon again: $($_.Exception.Message). Start it with: Start-Service FsDaemon" }
    }
    $samples  | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "samples.csv")
    $rootRows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "roots.csv")
    $report   | Set-Content -Path (Join-Path $OutDir "summary.txt") -Encoding UTF8
    Write-Host ""
    Write-Host "Results: $OutDir"
}
}

# ---------------------------------------------------------- everything
# The same measurements as bench windows, taken from voidtools
# Everything on the same machine, so the two can be compared side by side:
#   cold index build -> query latency -> clean exit -> offline changes
#   -> restart and catch-up -> query latency again -> clean exit
# while sampling Everything's working set and private bytes.
#
# Usage:
#   scripts\fs\bench.ps1 everything [-OutDir <path>] [-Iterations 3]
#       [-IndexTimeout 1800] [-EverythingVersion 1.4.1.1032] [-EsVersion 1.1.0.38]
#
# Everything reads the file table of every fixed NTFS volume, which needs an
# elevated prompt (or its service, which this script does not install). It
# runs portable: Everything.ini and Everything.db stay in the work dir.
#
# Queries go through es.exe, one process per query, so each timing includes
# starting es.exe and the IPC round trip. The summary gives the time of
# `es.exe -get-everything-version` as that baseline; bench windows'
# timings likewise include an HTTP request from PowerShell. Hits are the
# total result count, where bench windows reports up to 100.
#
# Everything and es.exe run as a named instance (-Instance), so an
# Everything already running on the machine neither takes over the launch
# (a second plain Everything.exe hands off to the running one and exits) nor
# answers the queries.
#
# Results go to -OutDir: summary.txt, samples.csv, queries.csv, checks.csv.
function Invoke-Everything {
param(
    [string]$OutDir = "",
    [int]$Iterations = 3,
    [int]$IndexTimeout = 1800,
    [string]$EverythingVersion = "1.4.1.1032",
    [string]$EsVersion = "1.1.0.38",
    [string]$Instance = "fs-bench"
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
$repoRoot = (Get-Location).Path

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
if (-not $OutDir) { $OutDir = Join-Path $repoRoot "target\bench-everything\$stamp" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

$workDir = Join-Path $env:TEMP ("fs-evbench-" + [guid]::NewGuid().ToString("N"))
$tools   = Join-Path $workDir "tools"
$fixture = Join-Path $workDir "fixture"
$outside = Join-Path $workDir "outside"
foreach ($d in $tools, $fixture, $outside) { New-Item -ItemType Directory -Force -Path $d | Out-Null }

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

$report    = New-Object System.Collections.Generic.List[string]
$samples   = New-Object System.Collections.Generic.List[object]
$queryRows = New-Object System.Collections.Generic.List[object]
$checkRows = New-Object System.Collections.Generic.List[object]

function Say([string]$line) {
    Write-Host $line
    $report.Add($line)
}

function Format-MB([double]$bytes) { [math]::Round($bytes / 1MB, 1) }

function Get-Percentile([double[]]$sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return 0 }
    $i = [math]::Min($sorted.Count - 1, [math]::Floor($p * $sorted.Count))
    return [math]::Round($sorted[$i], 1)
}

# ---------------------------------------------------------------------------
# Tools
# ---------------------------------------------------------------------------

function Get-Tool([string]$name) {
    $zip = Join-Path $tools $name
    $dir = Join-Path $tools ([IO.Path]::GetFileNameWithoutExtension($name))
    Invoke-WebRequest -Uri "https://www.voidtools.com/$name" -OutFile $zip -UseBasicParsing
    Expand-Archive -Path $zip -DestinationPath $dir -Force
    [pscustomobject]@{ Dir = $dir; Sha256 = (Get-FileHash $zip -Algorithm SHA256).Hash }
}

$evTool = Get-Tool "Everything-$EverythingVersion.x64.zip"
$esTool = Get-Tool "ES-$EsVersion.x64.zip"
$exe = Join-Path $evTool.Dir "Everything.exe"
$es  = Join-Path $esTool.Dir "es.exe"
$ini = Join-Path $evTool.Dir "Everything.ini"
$db  = Join-Path $workDir "Everything.db"

# app_data=0 keeps settings and the database beside Everything.exe instead of
# %APPDATA%; Everything reads that one setting only from the ini beside it.
@"
[Everything]
app_data=0
run_as_admin=0
check_for_updates_on_startup=0
"@ | Set-Content -Path $ini -Encoding ASCII

function Invoke-Es([string[]]$esArgs) {
    # Until Everything is up, es.exe prints "IPC not found" on stderr. Under
    # Windows PowerShell with "Stop", native stderr is a terminating error
    # even when redirected (PowerShell 7, which CI uses, does not do that).
    $ErrorActionPreference = "Continue"
    $out = & $es -instance $Instance @esArgs 2>$null
    [pscustomobject]@{ Code = $LASTEXITCODE; Out = $out }
}

# Everything syntax takes space-separated terms; one quoted argument would
# be searched as a phrase.
function Split-Query([string]$q) { @($q -split ' ' | Where-Object { $_ }) }

function Get-Count([string]$q) {
    $r = Invoke-Es (@("-get-result-count") + (Split-Query $q))
    if ($r.Code -ne 0) { return -1 }
    return [int64](@($r.Out)[0])
}

# ---------------------------------------------------------------------------
# Everything control
# ---------------------------------------------------------------------------

function Add-Sample($ev, [string]$phase) {
    $p = $ev.Proc
    try { $p.Refresh() } catch { return }
    if ($p.HasExited) { return }
    $samples.Add([pscustomobject]@{
        run        = $ev.Label
        phase      = $phase
        t_s        = [math]::Round($ev.Clock.Elapsed.TotalSeconds, 2)
        cpu_s      = [math]::Round($p.TotalProcessorTime.TotalSeconds, 3)
        ws_mb      = Format-MB $p.WorkingSet64
        private_mb = Format-MB $p.PrivateMemorySize64
        peak_ws_mb = Format-MB $p.PeakWorkingSet64
    })
}

function Start-Everything([string]$label) {
    $ev = [pscustomobject]@{
        Label  = $label
        Clock  = [Diagnostics.Stopwatch]::StartNew()
        Proc   = $null
        IpcAt  = $null
        LoadAt = $null
    }
    $ev.Proc = Start-Process -FilePath $exe -ArgumentList "-instance", $Instance, "-config", "`"$ini`"", "-db", "`"$db`"", "-startup" -PassThru
    # A failed start throws before $running is set; the cleanup still needs it.
    $script:launched = $ev.Proc
    $deadline = (Get-Date).AddSeconds($IndexTimeout)
    while ($true) {
        if ($ev.Proc.HasExited) { throw "Everything ($label) exited during startup (code $($ev.Proc.ExitCode))" }
        if (-not $ev.IpcAt) {
            if ((Invoke-Es @("-get-everything-version")).Code -eq 0) { $ev.IpcAt = $ev.Clock.Elapsed.TotalSeconds }
        }
        # Until its database is loaded, es.exe gets no results rather than
        # an error; every file on C: matches "C:\".
        if ($ev.IpcAt -and (Get-Count "C:\") -gt 0) { $ev.LoadAt = $ev.Clock.Elapsed.TotalSeconds; break }
        if ((Get-Date) -gt $deadline) { throw "Everything ($label) did not load its database within $IndexTimeout s" }
        Add-Sample $ev "index"
        # Short, so a restart's load time is not rounded up to a long step.
        Start-Sleep -Milliseconds 50
    }
    Add-Sample $ev "index"
    return $ev
}

function Stop-Everything($ev) {
    if ($ev.Proc.HasExited) { return "already exited (code $($ev.Proc.ExitCode))" }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    & $exe -instance $Instance -exit | Out-Null
    if ($ev.Proc.WaitForExit(60000)) { return "-exit, exited in $([math]::Round($sw.Elapsed.TotalSeconds, 1))s" }
    Stop-Process -Id $ev.Proc.Id -Force -ErrorAction SilentlyContinue
    $ev.Proc.WaitForExit(10000) | Out-Null
    return "KILLED after -exit did not stop it (database not saved)"
}

# ---------------------------------------------------------------------------
# Queries: bench windows' list for TargetDir C:\, without fuzzy:, which
# Everything does not have.
# ---------------------------------------------------------------------------

$latencyQueries = @(
    "*.rs", "*.toml", "size:>1mb", "dm:today", "ext:rs",
    "!ext:rs size:>100kb", "ext:md | ext:toml",
    "zzqx", "readme", "depth:99", "dupe: count:10",
    "parent:C:\", "path:C:\zzqx"
)

function Measure-Overhead {
    $ms = New-Object System.Collections.Generic.List[double]
    for ($i = 0; $i -lt [math]::Max($Iterations, 5); $i++) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        Invoke-Es @("-get-everything-version") | Out-Null
        $ms.Add($sw.Elapsed.TotalMilliseconds)
    }
    Get-Percentile ([double[]]($ms | Sort-Object)) 0.5
}

function Measure-Queries($ev) {
    foreach ($q in $latencyQueries) {
        $ms = New-Object System.Collections.Generic.List[double]
        $failed = ""
        for ($i = 0; $i -lt $Iterations; $i++) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $r = Invoke-Es (@("-n", "100") + (Split-Query $q))
            $ms.Add($sw.Elapsed.TotalMilliseconds)
            if ($r.Code -ne 0) { $failed = "es.exe exit $($r.Code)"; break }
        }
        $sorted = [double[]]($ms | Sort-Object)
        $queryRows.Add([pscustomobject]@{
            run    = $ev.Label
            query  = $q
            min_ms = Get-Percentile $sorted 0
            med_ms = Get-Percentile $sorted 0.5
            max_ms = Get-Percentile $sorted 0.999
            hits   = Get-Count $q
            error  = $failed
        })
        Add-Sample $ev "queries"
    }
}

# ---------------------------------------------------------------------------
# Fixture: bench windows' offline changes and checks
# ---------------------------------------------------------------------------

$tag = [guid]::NewGuid().ToString("N").Substring(0, 8)
function Fx([string]$kind) { "fsb_${kind}_$tag.txt" }
function Write-Bytes([string]$path, [int]$count) { [IO.File]::WriteAllText($path, ("x" * $count)) }

function New-Fixture {
    Write-Bytes (Join-Path $fixture (Fx "modify")) 100
    Write-Bytes (Join-Path $fixture (Fx "delete")) 10
    Write-Bytes (Join-Path $fixture (Fx "renold")) 10
    $dd = Join-Path $fixture "fsb_deldir_$tag"
    New-Item -ItemType Directory -Force -Path $dd | Out-Null
    Write-Bytes (Join-Path $dd (Fx "deldirchild")) 10
}

function Invoke-OfflineChanges {
    Write-Bytes (Join-Path $fixture (Fx "new")) 10
    [IO.File]::AppendAllText((Join-Path $fixture (Fx "modify")), ("y" * 4000))
    Remove-Item (Join-Path $fixture (Fx "delete"))
    Rename-Item (Join-Path $fixture (Fx "renold")) (Fx "rennew")
    $md = Join-Path $outside "fsb_movedir_$tag"
    New-Item -ItemType Directory -Force -Path (Join-Path $md "sub") | Out-Null
    Write-Bytes (Join-Path $md (Fx "movedchild")) 10
    Write-Bytes (Join-Path $md ("sub\" + (Fx "moveddeep"))) 10
    Move-Item $md $fixture
    Remove-Item -Recurse (Join-Path $fixture "fsb_deldir_$tag")
    $nd = Join-Path $fixture "fsb_newdir_$tag"
    New-Item -ItemType Directory -Force -Path $nd | Out-Null
    Write-Bytes (Join-Path $nd (Fx "newdirchild")) 10
}

# Everything indexes all of C:, so "moved in" is a move from one folder to
# another; it is the same journal record either way.
function Expect([string]$desc, [string]$query, [bool]$present) {
    [pscustomobject]@{ Desc = $desc; Query = $query; Present = $present; Seen = ""; Ok = $false; At = $null }
}

$baseline = @(
    (Expect "file to modify, original size" "wfn:$(Fx 'modify') size:100" $true),
    (Expect "file to delete"                "wfn:$(Fx 'delete')" $true),
    (Expect "file to rename"                "wfn:$(Fx 'renold')" $true),
    (Expect "file in dir to delete"         "wfn:$(Fx 'deldirchild')" $true)
)
$afterChanges = @(
    (Expect "created file"                   "wfn:$(Fx 'new')" $true),
    (Expect "modified file, new size"        "wfn:$(Fx 'modify') size:4100" $true),
    (Expect "deleted file"                   "wfn:$(Fx 'delete')" $false),
    (Expect "renamed file, old name"         "wfn:$(Fx 'renold')" $false),
    (Expect "renamed file, new name"         "wfn:$(Fx 'rennew')" $true),
    (Expect "file in dir moved in"           "wfn:$(Fx 'movedchild')" $true),
    (Expect "file in subdir of dir moved in" "wfn:$(Fx 'moveddeep')" $true),
    (Expect "file in deleted dir"            "wfn:$(Fx 'deldirchild')" $false),
    (Expect "file in new dir"                "wfn:$(Fx 'newdirchild')" $true)
)

function Wait-Expectations($ev, $list, [int]$timeoutSecs) {
    $deadline = (Get-Date).AddSeconds($timeoutSecs)
    while ($true) {
        foreach ($e in $list | Where-Object { -not $_.Ok }) {
            $n = Get-Count $e.Query
            $e.Seen = "$n hit(s)"
            if (($e.Present -and $n -ge 1) -or (-not $e.Present -and $n -eq 0)) {
                $e.Ok = $true; $e.At = [math]::Round($ev.Clock.Elapsed.TotalSeconds, 2)
            }
        }
        Add-Sample $ev "catch-up"
        if (@($list | Where-Object { -not $_.Ok }).Count -eq 0) { return $true }
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Milliseconds 250
    }
}

function Write-Phase($ev, [string]$phase) {
    $rows = @($samples | Where-Object { $_.run -eq $ev.Label -and $_.phase -eq $phase })
    if ($rows.Count -eq 0) { return }
    Say ("{0,-8} {1,-10} {2,9} {3,9} {4,9}" -f $ev.Label, $phase,
        ($rows | Measure-Object ws_mb -Maximum).Maximum, $rows[-1].ws_mb, $rows[-1].private_mb)
}

# ---------------------------------------------------------------------------
# Run
# ---------------------------------------------------------------------------

$running = $null
$exitCode = 1
try {
    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
    $vols = @(Get-Volume | Where-Object { $_.DriveLetter -and $_.DriveType -eq 'Fixed' } |
        ForEach-Object { "$($_.DriveLetter): $($_.FileSystem)" }) -join ", "

    Say "==================== Everything Windows benchmark ===================="
    Say "Date:         $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
    Say "OS:           $($os.Caption) $($os.Version)"
    Say "CPU:          $($cpu.Name.Trim()) ($([Environment]::ProcessorCount) logical)"
    Say "RAM:          $([math]::Round($os.TotalVisibleMemorySize / 1MB, 1)) GB"
    Say "Elevated:     $isAdmin$(if (-not $isAdmin) {' (Everything cannot read the file table without its service)'})"
    Say "Everything:   $EverythingVersion x64 portable, sha256 $($evTool.Sha256)"
    Say "es.exe:       $EsVersion x64, sha256 $($esTool.Sha256)"
    Say "Volumes:      $vols (Everything indexes every fixed NTFS volume)"
    Say "Work dir:     $workDir"
    Say ""

    New-Fixture
    Write-Host "==> Starting Everything (first run, no database)"
    $running = Start-Everything "first"
    $e1 = $running
    $total = Get-Count "*"
    $onC = Get-Count "C:\"
    Say "---- first start ----"
    Say ("Index:        IPC up {0:N1}s, database built {1:N1}s after launch; {2:N0} entries on C:, {3:N0} in all" -f `
        $e1.IpcAt, $e1.LoadAt, $onC, $total)
    if (-not (Wait-Expectations $e1 $baseline 60)) {
        foreach ($e in $baseline | Where-Object { -not $_.Ok }) { Say "  BASELINE FAIL  $($e.Desc): $($e.Seen)" }
        throw "the fixture is not searchable after the first start, so catch-up cannot be checked"
    }
    $overhead = Measure-Overhead
    Write-Host "==> Query latency ($Iterations iterations each)"
    Measure-Queries $e1
    $stop1 = Stop-Everything $e1
    $running = $null
    Say "Stop:         $stop1"
    Say ("Disk:         {0:N1} MB Everything.db" -f (Format-MB (Get-Item $db -ErrorAction SilentlyContinue).Length))

    Write-Host "==> Making changes while stopped"
    Invoke-OfflineChanges

    Write-Host "==> Starting Everything (catch-up)"
    $running = Start-Everything "catchup"
    $e2 = $running
    $allOk = Wait-Expectations $e2 $afterChanges 300
    $verifiedAt = $e2.Clock.Elapsed.TotalSeconds
    Say ""
    Say "---- catch-up after restart ----"
    Say ("Timing:       IPC up {0:N2}s, database loaded {1:N2}s, all changes visible {2}" -f `
        $e2.IpcAt, $e2.LoadAt, $(if ($allOk) { "{0:N2}s" -f $verifiedAt } else { "NEVER (timed out)" }))
    Say "Checks:"
    foreach ($e in $afterChanges) {
        $mark = if ($e.Ok) { "ok  " } else { "FAIL" }
        $when = if ($e.Ok) { "at {0:N2}s" -f $e.At } else { "seen: $($e.Seen)" }
        Say ("  {0} {1,-32} {2}" -f $mark, $e.Desc, $when)
        $checkRows.Add([pscustomobject]@{ check = $e.Desc; query = $e.Query; ok = $e.Ok; at_s = $e.At; seen = $e.Seen })
    }
    Write-Host "==> Query latency after restart"
    Measure-Queries $e2
    $stop2 = Stop-Everything $e2
    $running = $null
    Say "Stop:         $stop2"

    Say ""
    Say "---- process (MB are working set / private bytes) ----"
    Say ("{0,-8} {1,-10} {2,9} {3,9} {4,9}" -f "run", "phase", "peak_ws", "end_ws", "end_priv")
    foreach ($ev in $e1, $e2) { foreach ($ph in "index", "queries", "catch-up") { Write-Phase $ev $ph } }
    Say "Peak working set over the whole run: $(($samples | Measure-Object peak_ws_mb -Maximum).Maximum) MB"

    Say ""
    Say "---- query latency ms ($Iterations iterations via es.exe; es.exe baseline $overhead ms) ----"
    Say ("{0,-8} {1,-40} {2,8} {3,8} {4,8} {5,10}" -f "run", "query", "min", "med", "max", "hits")
    foreach ($r in $queryRows) {
        $line = "{0,-8} {1,-40} {2,8} {3,8} {4,8} {5,10}" -f $r.run, $r.query, $r.min_ms, $r.med_ms, $r.max_ms, $r.hits
        if ($r.error) { $line += "  ERROR: $($r.error)" }
        Say $line
    }

    $failed = @($afterChanges | Where-Object { -not $_.Ok }).Count
    Say ""
    Say "Result: Everything catch-up, $($afterChanges.Count - $failed)/$($afterChanges.Count) checks passed"
    Say "======================================================================"
    $exitCode = if ($failed -gt 0) { 1 } else { 0 }
}
finally {
    if ($launched -and -not $launched.HasExited) {
        Stop-Process -Id $launched.Id -Force -ErrorAction SilentlyContinue
    }
    $samples   | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "samples.csv")
    $queryRows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "queries.csv")
    $checkRows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "checks.csv")
    $report    | Set-Content -Path (Join-Path $OutDir "summary.txt") -Encoding UTF8
    Remove-Item -Recurse -Force $workDir -ErrorAction SilentlyContinue
    Write-Host ""
    Write-Host "Results: $OutDir"
}
exit $exitCode
}


# --------------------------------------------------------------------- live
function Invoke-Live {
    Set-Location (Join-Path $PSScriptRoot "..\..")
    if (-not (Test-Path "target\release\fsd.exe")) {
        Write-Host "==> Building release binary first"
        & (Join-Path $PSScriptRoot "setup.ps1") build
    }
    $python = @(Get-Command python, py -ErrorAction SilentlyContinue)[0]
    if (-not $python) {
        Write-Error "bench live needs Python 3 (python or py on the PATH)."
        exit 1
    }
    & $python.Source -I (Join-Path $PSScriptRoot "bench-live.py") (Resolve-Path "target\release\fsd.exe").Path @args
    exit $LASTEXITCODE
}

# ------------------------------------------------------------------ dispatch
$CrawlQuerySwitches = @("WithContent", "KeepDb")
$CrawlQueryPositional = @("DataDir", "Iterations")

$all = $args
$command = if ($all.Count -gt 0) { "$($all[0])" } else { "" }
$rest = @(if ($all.Count -gt 1) { $all[1..($all.Count - 1)] })
switch ($command) {
    "crawl" {
        $m = ConvertTo-ArgMap -Tokens $rest -SwitchNames $CrawlQuerySwitches -PositionalNames $CrawlQueryPositional
        Invoke-CrawlOrQuery crawl @m
    }
    "query" {
        $m = ConvertTo-ArgMap -Tokens $rest -SwitchNames $CrawlQuerySwitches -PositionalNames $CrawlQueryPositional
        Invoke-CrawlOrQuery query @m
    }
    "windows" {
        $m = ConvertTo-ArgMap -Tokens $rest -SwitchNames @("UseMft", "NoContent") -PositionalNames @()
        Invoke-Windows @m
    }
    "drives" {
        $m = ConvertTo-ArgMap -Tokens $rest -SwitchNames @("Content", "PauseService", "OneDiskAtATime") -PositionalNames @()
        Invoke-Drives @m
    }
    "everything" {
        $m = ConvertTo-ArgMap -Tokens $rest -SwitchNames @() -PositionalNames @()
        Invoke-Everything @m
    }
    "live" { Invoke-Live @rest }
    { $_ -in "help", "-h", "--help", "-?" } {
        Get-Content $PSCommandPath -TotalCount 13 | Select-Object -Skip 1 | ForEach-Object { $_ -replace '^# ?', '' }
    }
    default {
        if ($command -and -not $command.StartsWith("-")) {
            Write-Error "Unknown subcommand '$command'. Use crawl, query, windows, drives, everything or live."
            exit 1
        }
        $m = ConvertTo-ArgMap -Tokens $all -SwitchNames $CrawlQuerySwitches -PositionalNames $CrawlQueryPositional
        Invoke-CrawlOrQuery crawl @m
    }
}
