#Requires -Version 5.1
# Run, start or stop fsd.
#
# Usage:
#   scripts\fs\fsd.ps1 run       # in the foreground (direct mode, not via the Windows Service)
#   scripts\fs\fsd.ps1 start     # unless it is already running (see below)
#   scripts\fs\fsd.ps1 stop      # cleanly, wherever it runs (see below)
#   scripts\fs\fsd.ps1 restart   # stop, then start
#
# start:
#   - Installed as the FsDaemon service: starts the service if it is stopped.
#   - Otherwise: starts `fsd daemon` in the background, with no window, and
#     waits until it answers over IPC. With neither $env:FS_CONFIG nor a
#     config.toml, it uses scripts\fs\config.default.toml.
# stop:
#   - The FsDaemon service: stops the service (needs an elevated PowerShell).
#   - A background fsd (from start): runs `fsd --config <its config> stop` for
#     each one, which lets it save its index first.
#
# $env:FS_BIN / $env:FS_CONFIG override where fsd and its config are found
# (run, start). -WaitSeconds sets how long to wait (default 30 to start, 60
# to stop). -ProcessId stops only those fsd processes (the service too, if it
# is one). -Force kills an fsd that does not stop that way: one built before
# `fsd stop` existed, or one that is still busy after -WaitSeconds. A killed
# memory store loses what changed since its last snapshot and catches up on
# the next start.
param(
    [Parameter(Position = 0)]
    [ValidateSet("run", "start", "stop", "restart")]
    [string]$Command,
    [int]$WaitSeconds = 0,
    [int[]]$ProcessId = @(),
    [switch]$Force
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")

# fsd: $env:FS_BIN, the release build, an installed one, or the one on PATH.
function Find-Bin {
    $bin = $env:FS_BIN
    if (-not $bin) {
        foreach ($candidate in @("target\release\fsd.exe", "$env:ProgramFiles\fs\fsd.exe", "$env:LOCALAPPDATA\fs\fsd.exe")) {
            if (Test-Path $candidate) { $bin = $candidate; break }
        }
        if (-not $bin -and (Get-Command fsd.exe -ErrorAction SilentlyContinue)) {
            $bin = (Get-Command fsd.exe).Source
        }
    }
    if (-not $bin) {
        Write-Error "fsd.exe not found. Run scripts\fs\setup.ps1 build or scripts\fs\setup.ps1 install first."
        exit 1
    }
    return (Resolve-Path $bin).Path
}

# $env:FS_CONFIG, or the first config found.
function Find-Config {
    $config = $env:FS_CONFIG
    if (-not $config) {
        # $PSScriptRoot (this script's own folder) rather than a path relative to the repo root
        # the Set-Location above leaves us in, so this candidate doesn't depend on that staying
        # in effect by the time Find-Config runs.
        foreach ($candidate in @(".\config.toml", "$env:ProgramFiles\fs\config.toml", "$env:LOCALAPPDATA\fs\config.toml", (Join-Path $PSScriptRoot "config.default.toml"))) {
            if (Test-Path $candidate) { $config = $candidate; break }
        }
    }
    if (-not $config) {
        Write-Error "No config found. Run scripts\fs\setup.ps1 install, or set `$env:FS_CONFIG."
        exit 1
    }
    return (Resolve-Path $config).Path
}

function Invoke-Run {
    $bin = Find-Bin
    $config = Find-Config
    Write-Host "==> Binary: $bin"
    Write-Host "==> Config: $config"
    & $bin --config $config daemon
    exit $LASTEXITCODE
}

function Invoke-Start([int]$wait) {
    $service = Get-Service FsDaemon -ErrorAction SilentlyContinue
    if ($service) {
        if ($service.Status -eq "Running") {
            Write-Host "==> fsd is running as the FsDaemon service"
            return
        }
        Write-Host "==> Starting the FsDaemon service (it is $($service.Status))"
        try {
            Start-Service FsDaemon
            $service.WaitForStatus("Running", [TimeSpan]::FromSeconds($wait))
        } catch {
            Write-Error "Could not start FsDaemon: $($_.Exception.Message). Starting a service needs an elevated PowerShell."
            exit 1
        }
        Write-Host "==> FsDaemon is running"
        return
    }

    $running = Get-Process fsd -ErrorAction SilentlyContinue
    if ($running) {
        Write-Host "==> fsd is already running (PID $(($running | ForEach-Object Id) -join ', '))"
        return
    }

    $bin = Find-Bin
    $config = Find-Config

    & $bin --config $config validate-config | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Error "$config is not valid; see: $bin --config $config validate-config"
        exit 1
    }

    # fsd logs to the config's log_dir; these catch only what it prints before
    # its logger is up, such as a config it cannot read.
    $out = Join-Path $env:TEMP "fsd.out.txt"
    $err = Join-Path $env:TEMP "fsd.err.txt"
    Write-Host "==> Starting $bin with $config"
    $proc = Start-Process -FilePath $bin -ArgumentList "--config", "`"$config`"", "daemon" `
        -WindowStyle Hidden -PassThru -RedirectStandardOutput $out -RedirectStandardError $err

    $fs = Join-Path (Split-Path $bin) "fs.exe"
    $deadline = (Get-Date).AddSeconds($wait)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        if ($proc.HasExited) {
            Write-Error "fsd exited with code $($proc.ExitCode). See $err and the config's log_dir."
            exit 1
        }
        if (-not (Test-Path $fs)) { break }
        & $fs --config $config stats *> $null
        if ($LASTEXITCODE -eq 0) {
            Write-Host "==> fsd is running (PID $($proc.Id)) and answering"
            return
        }
    }
    if (Test-Path $fs) {
        # IPC may be off in the config (api.ipc_enabled = false).
        Write-Warning "fsd is running (PID $($proc.Id)) but did not answer over IPC within $wait s"
    } else {
        Write-Host "==> fsd is running (PID $($proc.Id))"
    }
}

# The config is read from each one's command line, so `fsd stop` finds its
# data folder. A relative one is read from the repository root; start and the
# service pass absolute paths.
function Get-ConfigArg([string]$commandLine) {
    if ($commandLine -match '(?:--config|-c)\s+(?:"([^"]+)"|(\S+))') {
        if ($Matches[1]) { return $Matches[1] } else { return $Matches[2] }
    }
    return "config.toml"
}

function Invoke-Stop([int]$wait) {
    $service = Get-Service FsDaemon -ErrorAction SilentlyContinue
    if ($service -and $ProcessId.Count -gt 0) {
        $servicePid = (Get-CimInstance Win32_Service -Filter "Name = 'FsDaemon'").ProcessId
        if ($ProcessId -notcontains $servicePid) { $service = $null }
    }
    if ($service -and $service.Status -ne "Stopped") {
        Write-Host "==> Stopping the FsDaemon service"
        try {
            Stop-Service FsDaemon
            $service.WaitForStatus("Stopped", [TimeSpan]::FromSeconds($wait))
        } catch {
            Write-Error "Could not stop FsDaemon: $($_.Exception.Message). Stopping a service needs an elevated PowerShell."
            exit 1
        }
        Write-Host "==> FsDaemon is stopped"
    }

    $procs = @(Get-CimInstance Win32_Process -Filter "Name = 'fsd.exe'" |
        Where-Object { $ProcessId.Count -eq 0 -or $ProcessId -contains $_.ProcessId })
    if ($procs.Count -eq 0) {
        if (-not $service) { Write-Host "==> fsd is not running" }
        return
    }

    $failed = $false
    foreach ($p in $procs) {
        $exe = $p.ExecutablePath
        $config = Get-ConfigArg $p.CommandLine
        Write-Host "==> Stopping fsd (PID $($p.ProcessId)) with $config"
        $stopped = $false
        if ($exe -and (Test-Path $exe)) {
            & $exe --config $config stop --wait $wait
            $stopped = ($LASTEXITCODE -eq 0) -or -not (Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue)
        }
        if (-not $stopped) {
            if ($Force) {
                Write-Warning "Killing fsd (PID $($p.ProcessId))"
                Stop-Process -Id $p.ProcessId -Force
                Wait-Process -Id $p.ProcessId -Timeout 10 -ErrorAction SilentlyContinue
            } else {
                Write-Warning "fsd (PID $($p.ProcessId)) did not stop; rerun with -Force to kill it"
                $failed = $true
            }
        }
    }
    if ($failed) { exit 1 }
    Write-Host "==> fsd is stopped"
}

function Get-Wait([int]$default) {
    if ($WaitSeconds -gt 0) { return $WaitSeconds } else { return $default }
}

switch ($Command) {
    "run" { Invoke-Run }
    "start" { Invoke-Start (Get-Wait 30) }
    "stop" { Invoke-Stop (Get-Wait 60) }
    "restart" {
        Invoke-Stop (Get-Wait 60)
        Invoke-Start (Get-Wait 30)
    }
    default {
        Write-Host "Usage: scripts\fs\fsd.ps1 run|start|stop|restart [-WaitSeconds N] [-ProcessId ID,...] [-Force]"
        exit 2
    }
}
exit 0
