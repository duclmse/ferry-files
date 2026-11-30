#Requires -Version 5.1
# How long fsd takes to index whole drives, and how much memory and CPU it uses doing it.
#
# One run per store: a cold crawl of every root into a fresh index, a short idle after it,
# then a clean stop (Ctrl+C) so the index on disk is complete. The daemon's CPU time, working
# set and private bytes are sampled throughout.
#
# Usage (from PowerShell or Windows Terminal, not Git Bash: see the note on Ctrl+C below):
#   scripts\fs\bench-drives.ps1                      # every fixed drive, memory store
#   scripts\fs\bench-drives.ps1 -Store memory,sqlite # both stores, one after the other
#   scripts\fs\bench-drives.ps1 -Roots C:\,D:\       # only these drives (or any folders)
#   scripts\fs\bench-drives.ps1 -Enumeration walk    # never read the NTFS file table
#   scripts\fs\bench-drives.ps1 -Content             # also index text files' contents
#   scripts\fs\bench-drives.ps1 -OneDiskAtATime      # every root in turn (indexer.disks_at_once = false)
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
param(
    [string[]]$Roots = @(),
    [string[]]$Store = @("memory"),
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
$Store = @($Store | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
$Roots = @($Roots | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
foreach ($s in $Store) {
    if ($s -notin "memory", "sqlite") { throw "-Store takes memory, sqlite or both, not $s." }
}
Set-Location (Join-Path $PSScriptRoot "..\..")
$repoRoot = (Get-Location).Path

if (-not (Test-Path "target\release\fsd.exe")) {
    Write-Host "==> Building release binary first"
    & (Join-Path $PSScriptRoot "build.ps1")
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
# itself (as bench-windows.ps1 does).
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

[store]
mode = "$store"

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

    foreach ($s in $Store) { $runRows.Add((Invoke-Run $s)) }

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
