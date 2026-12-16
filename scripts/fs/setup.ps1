#Requires -Version 5.1
# Building, installing and cleaning up, one subcommand each:
#
#   scripts\fs\setup.ps1 build [-NoRestart] [cargo args]         fsd, fs and sftpd, release mode
#   scripts\fs\setup.ps1 install [-Prefix p] [-System] [-Service] [-Uninstall]
#                                                                 copy them and a config, maybe a service
#   scripts\fs\setup.ps1 clean [-Report|-Confirm|-Force]         disk cleanup for a dev machine
#
# Each subcommand's options are described above its function below.
#
# A plain function call bound by splatting an array (`Invoke-X @rest`) only binds positionally -
# it never matches a string like "-Service" against a declared switch, unlike a script invoked
# from the command line (`pwsh setup.ps1 install -Service`), which does. So, like fsd.ps1 and
# worktree.ps1, every subcommand's flags are declared on this script's own top-level param()
# block, bound once by PowerShell itself, and passed on to each Invoke-* function explicitly.
param(
    [Parameter(Position = 0)]
    [string]$Command,

    # build
    [switch]$NoRestart,

    # install
    [string]$Prefix,
    [switch]$System,
    [switch]$Service,
    [switch]$Uninstall,

    # clean
    [switch]$Report,
    [switch]$Confirm,
    [switch]$Force,

    # build: extra cargo arguments
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Extra = @()
)

# --------------------------------------------------------------- build
# build: fsd, fs and the sftpd extension in release mode.
#
# A running fsd.exe from target\release locks it and its extensions, so the
# build stops that fsd first (scripts\fs\fsd.ps1 stop -Force) and starts it again
# after with the same config (scripts\fs\fsd.ps1 start). -NoRestart leaves it
# stopped.
function Invoke-Build {
param(
    [switch]$NoRestart,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Extra = @()
)

$ErrorActionPreference = "Stop"

Set-Location (Join-Path $PSScriptRoot "..\..")

$release = [IO.Path]::GetFullPath((Join-Path (Get-Location) "target\release"))
$running = @(Get-CimInstance Win32_Process -Filter "Name = 'fsd.exe'" |
    Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith("$release\", "OrdinalIgnoreCase") })
$config = $null
if ($running.Count -gt 0) {
    if ($running[0].CommandLine -match '(?:--config|-c)\s+(?:"([^"]+)"|(\S+))') {
        $config = if ($Matches[1]) { $Matches[1] } else { $Matches[2] }
    }
    Write-Host "==> fsd from target\release is running; stopping it for the build"
    & (Join-Path $PSScriptRoot "fsd.ps1") stop -Force -ProcessId ($running | ForEach-Object ProcessId)
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Could not stop fsd; the build would fail on its locked files"
        exit 1
    }
}

Write-Host "==> Building fsd + fs + sftpd (release)"
cargo build --release -p fs-daemon -p fs-cli -p fs-ext-sftpd @Extra
$code = $LASTEXITCODE

if ($running.Count -gt 0 -and -not $NoRestart) {
    Write-Host "==> Starting fsd again"
    $env:FS_BIN = Join-Path $release "fsd.exe"
    if ($config) { $env:FS_CONFIG = $config }
    & (Join-Path $PSScriptRoot "fsd.ps1") start
}

if ($code -ne 0) {
    Write-Error "cargo build failed"
    exit $code
}

Write-Host "==> Done: target\release\fsd.exe, target\release\fs.exe, target\release\fs-ext-sftpd.exe"
}

# ------------------------------------------------------------- install
# install: fsd and fs built by setup.ps1 build, or from the folder scripts\ferry.ps1 build fs
# bundles them in (this script is in it, beside fsd.exe).
#
# Usage:
#   scripts\fs\setup.ps1 install                 # user install ($env:LOCALAPPDATA\fs, no admin)
#   scripts\fs\setup.ps1 install -System         # system-wide install (needs admin)
#   scripts\fs\setup.ps1 install -System -Service # also register the Windows Service (needs admin;
#                                                 # a service is always machine-wide, so -Service
#                                                 # needs -System too - there's no per-user Windows
#                                                 # Service the way systemd --user or a launchd
#                                                 # gui-agent gives Unix a no-admin autostart)
#   scripts\fs\setup.ps1 install -Uninstall      # reverse a previous install
#   scripts\fs\setup.ps1 install -System -Uninstall
function Invoke-Install {
param(
    [string]$Prefix,
    [switch]$System,
    [switch]$Service,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

function Test-Admin {
    $principal = New-Object Security.Principal.WindowsPrincipal(
        [Security.Principal.WindowsIdentity]::GetCurrent())
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not $Prefix) {
    $Prefix = if ($System) { "$env:ProgramFiles\fs" } else { "$env:LOCALAPPDATA\fs" }
}
# System-wide: data under ProgramData, Windows' own convention for a machine-wide service's
# mutable state. User install: everything together under the one folder, as Prefix already is.
$dataDir = if ($System) { "$env:ProgramData\fs" } else { $Prefix }

# Where the programs come from: the bundle this script is in, else the repo's release build.
$bundled = Test-Path (Join-Path $PSScriptRoot "fsd.exe")
if ($bundled) {
    $from = $PSScriptRoot
    $extToml = { param($name) Join-Path $from "extensions\$name\extension.toml" }
    $extExe = { param($name) Join-Path $from "extensions\$name\fs-ext-$name.exe" }
} else {
    Set-Location (Join-Path $PSScriptRoot "..\..")
    $from = "target\release"
    $extToml = { param($name) "crates\fs-ext-$name\extension.toml" }
    $extExe = { param($name) "target\release\fs-ext-$name.exe" }
}

$configFile = Join-Path $Prefix "config.toml"
$exePath    = Join-Path $Prefix "fsd.exe"

if ($Service -and -not $System) {
    Write-Error "-Service needs -System too: a Windows Service is always machine-wide."
    exit 1
}

if ($Uninstall) {
    $svc = Get-Service FsDaemon -ErrorAction SilentlyContinue
    if (($svc -or $System) -and -not (Test-Admin)) {
        Write-Error "Removing the service, or a system-wide install, requires an elevated (Administrator) PowerShell session."
        exit 1
    }
    if ($svc) {
        Stop-Service FsDaemon -ErrorAction SilentlyContinue
        & $exePath uninstall-service
    }
    Remove-Item -Recurse -Force $Prefix -ErrorAction SilentlyContinue
    Write-Host "==> Removed $Prefix and its service registration."
    Write-Host "==> Data left in place: $dataDir"
    exit 0
}

if ($System -and -not (Test-Admin)) {
    Write-Error "A system-wide install (to $Prefix) requires an elevated (Administrator) PowerShell session. Leave -System out for a user install that needs none."
    exit 1
}

if (-not (Test-Path "$from\fsd.exe")) {
    Write-Error "$from\fsd.exe not found. Run scripts\fs\setup.ps1 build first."
    exit 1
}

Write-Host "==> Installing to $Prefix"
New-Item -ItemType Directory -Force -Path $Prefix | Out-Null
New-Item -ItemType Directory -Force -Path "$dataDir\data" | Out-Null
New-Item -ItemType Directory -Force -Path "$dataDir\logs" | Out-Null
Copy-Item "$from\fsd.exe" $exePath -Force
Copy-Item "$from\fs.exe" (Join-Path $Prefix "fs.exe") -Force

if (Test-Path (& $extExe sftpd)) {
    $extDir = Join-Path $Prefix "extensions\sftpd"
    Write-Host "==> Installing sftpd extension to $extDir"
    New-Item -ItemType Directory -Force -Path $extDir | Out-Null
    Copy-Item (& $extExe sftpd) $extDir -Force
    Copy-Item (& $extToml sftpd) $extDir -Force
    Write-Host "==> To enable it, set extensions_dir = '$Prefix\extensions' and add an [extensions.sftpd] section (see crates\fs-ext-sftpd\config.toml in fs's source)"
}

# Every drive of the PC's own: the disks, inside it or on USB, and removable drives (not
# network or optical ones), as Ferry Files' fsd config has them. One that's away is offline
# to fsd, and caught up when it's back.
function Get-LocalDrives {
    Get-CimInstance Win32_LogicalDisk -Filter "DriveType = 2 OR DriveType = 3" |
        ForEach-Object { "$($_.DeviceID)\" }
}

if (-not (Test-Path $configFile)) {
    $drives = @(Get-LocalDrives)
    if ($drives.Count -eq 0) { $drives = @($env:USERPROFILE) }
    # TOML literal strings ('...'), which take Windows paths' backslashes as they are.
    $watch = ($drives | ForEach-Object { "'$_'" }) -join ", "
    # System noise and churn that aren't real files to find, same idea as setup.sh's root
    # excludes. fsd already keeps its own data_dir/log_dir out regardless of these patterns.
    $exclude = (@(
        "$env:SystemRoot\**", "$env:SystemRoot\Temp\**", "$env:SystemDrive\`$Recycle.Bin\**",
        "$env:SystemDrive\System Volume Information\**", "$env:SystemDrive\pagefile.sys",
        "$env:SystemDrive\hiberfil.sys", "$env:SystemDrive\swapfile.sys"
    ) | ForEach-Object { "'$_'" }) -join ', '
    Write-Host "==> Writing default config to $configFile, indexing $($drives -join ', ')"
    @"
# fs config - generated by scripts\fs\setup.ps1 install.
# It indexes every drive of the PC's own. Edit watch_paths to change that, then run:
#   fsd.exe --config "$configFile" validate-config

watch_paths = [$watch]
data_dir    = '$dataDir\data'
log_dir     = '$dataDir\logs'

[exclusions]
path_patterns = [$exclude]

[api]
rest_port = 7700
grpc_port = 7701
"@ | Set-Content -Path $configFile -Encoding UTF8
} else {
    Write-Host "==> Config already exists at $configFile, leaving it untouched"
}

if ($Service) {
    Write-Host "==> Registering FsDaemon service"
    & $exePath --config $configFile install-service
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Start-Service FsDaemon
    Write-Host "==> Service started. Check with: Get-Service FsDaemon"
} elseif ($bundled) {
    Write-Host "==> Skipped service registration. Run: & '$exePath' --config '$configFile' daemon, or re-run with -System -Service."
} else {
    Write-Host "==> Skipped service registration. Run scripts\fs\fsd.ps1 run, or re-run with -System -Service."
}

Write-Host "==> Install complete. Edit $configFile, then validate with:"
Write-Host "      $exePath --config $configFile validate-config"
}

# --------------------------------------------------------------- clean
# clean: interactive disk cleanup for a Windows dev machine.
# Covers Node/pnpm, Docker, Rust/Go/Java/Python toolchains, NuGet/Chocolatey/
# Scoop, Visual Studio caches, and Windows system junk (Recycle Bin, Temp,
# Windows Update download cache). Not specific to this repo - it cleans up
# your whole machine, same as any other dev-machine housekeeping script.
#
# Usage:
#   scripts\fs\setup.ps1 clean              interactive mode menu
#   scripts\fs\setup.ps1 clean -Report      scan only, never deletes anything
#   scripts\fs\setup.ps1 clean -Confirm     per-category y/n before each delete (default when interactive)
#   scripts\fs\setup.ps1 clean -Force       delete every "safe" item with no prompts
#
# A few categories are ALWAYS confirmed individually regardless of mode
# (Docker volumes, emptying the Recycle Bin) because they can destroy data
# that isn't just a regenerable cache. -Force does not skip these.
#
# Some items (Windows Update download cache, DISM component cleanup) need an
# elevated (Run as Administrator) PowerShell session; this script reports
# their size either way but skips the actual cleanup command if not elevated.
function Invoke-Clean {
param(
    [switch]$Report,
    [switch]$Confirm,
    [switch]$Force
)

$ErrorActionPreference = "Continue"

# ---- search roots for node_modules / target / venv discovery ----
# Edit this list to match where your projects actually live.
$SearchRoots = @("$HOME\projects", "$HOME\source", "$HOME\Documents") |
    Where-Object { Test-Path $_ }

$modeCount = @($Report, $Confirm, $Force) | Where-Object { $_ } | Measure-Object | Select-Object -ExpandProperty Count
if ($modeCount -gt 1) {
    Write-Error "pass only one of -Report, -Confirm, -Force"
    exit 1
}

$Mode = if ($Report) { "report" } elseif ($Confirm) { "confirm" } elseif ($Force) { "force" } else { "" }

if (-not $Mode) {
    Write-Host "How should this run behave?"
    Write-Host "  1) Report only   - scan and print sizes, delete nothing"
    Write-Host "  2) Confirm each  - show what would be deleted, ask y/n per category (recommended)"
    Write-Host "  3) Force         - delete every 'safe' item automatically, no prompts"
    $choice = Read-Host "Choose [1/2/3]"
    $Mode = switch ($choice) {
        "1" { "report" }
        "2" { "confirm" }
        "3" { "force" }
        default { Write-Error "Invalid choice."; exit 1 }
    }
}

$isElevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

Write-Host "Mode: $Mode"
Write-Host "Elevated: $isElevated"
Write-Host ""

function Show-SectionHeader($title) {
    Write-Host ""
    Write-Host "== $title =="
}

function Confirm-Action($prompt) {
    $ans = Read-Host "$prompt [y/N]"
    return $ans -match '^[Yy]$'
}

function Get-SizeDisplay($path) {
    if (-not (Test-Path $path)) { return $null }
    $bytes = (Get-ChildItem -Path $path -Recurse -Force -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if (-not $bytes) { return "0B" }
    $units = "B", "KB", "MB", "GB", "TB"
    $i = 0
    while ($bytes -ge 1024 -and $i -lt $units.Length - 1) { $bytes /= 1024; $i++ }
    return "{0:N1}{1}" -f $bytes, $units[$i]
}

# Delete a path outright (dir + contents), or just its contents if $DelMode = "contents".
function Remove-Target($name, $path, $delMode = "dir") {
    if (-not (Test-Path $path)) {
        Write-Host ("  {0,-42} (not found)" -f $name)
        return
    }
    $size = Get-SizeDisplay $path
    Write-Host ("  {0,-42} {1,8}  {2}" -f $name, $size, $path)
    switch ($Mode) {
        "report" { return }
        "confirm" { if (-not (Confirm-Action "    Delete?")) { return } }
    }
    if ($delMode -eq "contents") {
        Get-ChildItem -Path $path -Force -ErrorAction SilentlyContinue |
            Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    } else {
        Remove-Item -Path $path -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host "    -> deleted"
}

# Show size at $sizePath (if it exists) then run a cleanup scriptblock instead of Remove-Item.
function Invoke-CleanupCommand($name, $sizePath, $cmdText, [scriptblock]$action, [bool]$requiresElevation = $false) {
    $size = "-"
    if ($sizePath -and (Test-Path $sizePath)) { $size = Get-SizeDisplay $sizePath }
    Write-Host ("  {0,-42} {1,8}" -f $name, $size)
    Write-Host "    cmd: $cmdText"
    if ($requiresElevation -and -not $isElevated) {
        Write-Host "    (skipped: requires an elevated/Administrator PowerShell session)"
        return
    }
    switch ($Mode) {
        "report" { return }
        "confirm" { if (-not (Confirm-Action "    Run it?")) { return } }
    }
    & $action
}

# List every path in $paths, one combined y/n, then bulk-delete.
function Remove-BulkTargets($title, [string[]]$paths) {
    Show-SectionHeader $title
    if ($paths.Count -eq 0) {
        Write-Host "  none found under: $($SearchRoots -join ', ')"
        return
    }
    foreach ($p in $paths) {
        Write-Host ("  {0,8}  {1}" -f (Get-SizeDisplay $p), $p)
    }
    Write-Host "  $($paths.Count) item(s) found."
    switch ($Mode) {
        "report" { return }
        "confirm" { if (-not (Confirm-Action "  Delete ALL $($paths.Count) listed above?")) { return } }
    }
    foreach ($p in $paths) { Remove-Item -Path $p -Recurse -Force -ErrorAction SilentlyContinue }
    Write-Host "  -> deleted $($paths.Count) item(s)"
}

$sysDrive = (Get-PSDrive -Name ($env:SystemDrive.TrimEnd(':')))
$freeBefore = "{0:N2} GB" -f ($sysDrive.Free / 1GB)

# =====================================================================
Show-SectionHeader "Dev tool caches"
# =====================================================================

if (Get-Command npm -ErrorAction SilentlyContinue) {
    Invoke-CleanupCommand "npm cache" "$env:APPDATA\npm-cache" "npm cache clean --force" { npm cache clean --force }
}
if (Get-Command pnpm -ErrorAction SilentlyContinue) {
    $pnpmStore = (pnpm store path 2>$null)
    Invoke-CleanupCommand "pnpm store" $pnpmStore "pnpm store prune" { pnpm store prune }
}
if (Get-Command yarn -ErrorAction SilentlyContinue) {
    $yarnCache = (yarn cache dir 2>$null)
    Invoke-CleanupCommand "yarn cache" $yarnCache "yarn cache clean" { yarn cache clean }
}
if (Get-Command choco -ErrorAction SilentlyContinue) {
    Invoke-CleanupCommand "Chocolatey cache" "$env:ChocolateyInstall\cache" "choco cache remove" { choco cache remove } -requiresElevation $true
}
if (Get-Command scoop -ErrorAction SilentlyContinue) {
    Invoke-CleanupCommand "Scoop cache" "$HOME\scoop\cache" "scoop cache rm *" { scoop cache rm * }
}
if (Get-Command dotnet -ErrorAction SilentlyContinue) {
    Invoke-CleanupCommand "NuGet caches" "$HOME\.nuget\packages" "dotnet nuget locals all --clear" { dotnet nuget locals all --clear }
}
Remove-Target "Visual Studio ComponentModelCache" "$env:LOCALAPPDATA\Microsoft\VisualStudio" contents

# =====================================================================
Show-SectionHeader "Java / Rust / Go / Python package caches"
# =====================================================================

Remove-Target "Maven repository (~\.m2\repository)" "$HOME\.m2\repository" contents

Remove-Target "Cargo registry cache" "$HOME\.cargo\registry\cache" contents
Remove-Target "Cargo registry src"   "$HOME\.cargo\registry\src"   contents
Remove-Target "Cargo git checkouts"  "$HOME\.cargo\git"            contents

if (Get-Command go -ErrorAction SilentlyContinue) {
    $goCache    = (go env GOCACHE 2>$null)
    $goModCache = (go env GOMODCACHE 2>$null)
    Invoke-CleanupCommand "Go build cache"  $goCache    "go clean -cache"    { go clean -cache }
    Invoke-CleanupCommand "Go module cache" $goModCache "go clean -modcache" { go clean -modcache }
}
if (Get-Command pip -ErrorAction SilentlyContinue) {
    $pipCache = (pip cache dir 2>$null)
    Invoke-CleanupCommand "pip cache" $pipCache "pip cache purge" { pip cache purge }
}
if (Get-Command conda -ErrorAction SilentlyContinue) {
    Invoke-CleanupCommand "conda caches (pkgs, tarballs)" "$HOME\.conda\pkgs" "conda clean --all --yes" { conda clean --all --yes }
}
if (Get-Command gem -ErrorAction SilentlyContinue) {
    Invoke-CleanupCommand "gem cache" "$HOME\.gem" "gem cleanup" { gem cleanup }
}

# =====================================================================
Show-SectionHeader "Docker"
# =====================================================================

if ((Get-Command docker -ErrorAction SilentlyContinue) -and $(docker info *>$null; $LASTEXITCODE -eq 0)) {
    Write-Host "  docker system df:"
    (docker system df 2>$null) | ForEach-Object { "    $_" } | Write-Host

    Invoke-CleanupCommand "Dangling images"    "-" "docker image prune -f"     { docker image prune -f }
    Invoke-CleanupCommand "Stopped containers" "-" "docker container prune -f" { docker container prune -f }
    Invoke-CleanupCommand "Build cache"        "-" "docker builder prune -f"   { docker builder prune -f }
    Invoke-CleanupCommand "Unused networks"    "-" "docker network prune -f"   { docker network prune -f }

    Write-Host ""
    Write-Host "  ! Docker volumes may hold a project's local Postgres/Redis data."
    Write-Host "    Unused (unattached) volumes only - attached ones are never touched - but"
    Write-Host "    always requires an explicit confirmation, in every mode:"
    (docker volume ls -f dangling=true 2>$null) | ForEach-Object { "    $_" } | Write-Host
    if (Confirm-Action "  Prune dangling Docker volumes?") {
        docker volume prune -f
    } else {
        Write-Host "  skipped"
    }
} else {
    Write-Host "  docker not running or not installed, skipping"
}

# =====================================================================
Show-SectionHeader "node_modules / target / venv across $($SearchRoots -join ', ')"
# =====================================================================

# Get-ChildItem -Recurse has no equivalent to find's -prune: it keeps
# descending into a matched directory looking for further matches, which is
# wasted work inside a multi-GB node_modules/target tree. Walk manually
# instead, and stop descending as soon as a directory name matches.
function Find-PrunedDirs {
    param([string[]]$Roots, [string[]]$Names)
    $result = New-Object System.Collections.Generic.List[string]
    $stack  = New-Object System.Collections.Generic.Stack[string]
    foreach ($r in $Roots) { $stack.Push($r) }
    while ($stack.Count -gt 0) {
        $dir = $stack.Pop()
        $children = Get-ChildItem -Path $dir -Directory -Force -ErrorAction SilentlyContinue
        foreach ($c in $children) {
            if ($Names -contains $c.Name) {
                $result.Add($c.FullName)
            } else {
                $stack.Push($c.FullName)
            }
        }
    }
    return $result
}

if ($SearchRoots.Count -gt 0) {
    $nmDirs = Find-PrunedDirs -Roots $SearchRoots -Names @("node_modules")
    Remove-BulkTargets "node_modules folders (reinstallable via pnpm/npm/yarn install)" $nmDirs

    $targetDirs = Find-PrunedDirs -Roots $SearchRoots -Names @("target") |
        Where-Object { (Test-Path (Join-Path (Split-Path $_ -Parent) "Cargo.toml")) -or (Test-Path (Join-Path (Split-Path $_ -Parent) "pom.xml")) }
    Remove-BulkTargets "Rust/Maven 'target' build output dirs" $targetDirs

    $venvDirs = Find-PrunedDirs -Roots $SearchRoots -Names @(".venv", "venv")
    Remove-BulkTargets "Python venv folders" $venvDirs
} else {
    Write-Host "  none of `$SearchRoots exist on this machine - edit `$SearchRoots at the top of this script"
}

# =====================================================================
Show-SectionHeader "Windows system junk"
# =====================================================================

Write-Host "  Recycle Bin:"
try {
    $shell = New-Object -ComObject Shell.Application
    $recycleBin = $shell.Namespace(0xA)
    $items = $recycleBin.Items()
    $sizeBytes = ($items | ForEach-Object { $_.ExtendedProperty("Size") } | Measure-Object -Sum).Sum
    Write-Host ("    {0} item(s), {1:N2} GB" -f $items.Count, ($sizeBytes / 1GB))
} catch {
    Write-Host "    (unable to enumerate Recycle Bin)"
}
switch ($Mode) {
    "report" { }
    default {
        if (Confirm-Action "  Empty the Recycle Bin?") {
            Clear-RecycleBin -Force -ErrorAction SilentlyContinue
            Write-Host "    -> emptied"
        } else {
            Write-Host "  skipped"
        }
    }
}

Remove-Target "User Temp (%TEMP%)" $env:TEMP contents
Remove-Target "Windows Temp (C:\Windows\Temp)" "$env:SystemRoot\Temp" contents
Remove-Target "Windows Error Reporting queue" "$env:LOCALAPPDATA\Microsoft\Windows\WER" contents
Remove-Target "Windows Explorer thumbnail cache" "$env:LOCALAPPDATA\Microsoft\Windows\Explorer" contents

Invoke-CleanupCommand "Windows Update download cache" "$env:SystemRoot\SoftwareDistribution\Download" `
    "net stop wuauserv; Remove-Item ...\SoftwareDistribution\Download\*; net start wuauserv" `
    {
        net stop wuauserv | Out-Null
        Remove-Item -Path "$env:SystemRoot\SoftwareDistribution\Download\*" -Recurse -Force -ErrorAction SilentlyContinue
        net start wuauserv | Out-Null
    } -requiresElevation $true

Invoke-CleanupCommand "DISM component store cleanup (superseded WinSxS files)" $null `
    "Dism.exe /Online /Cleanup-Image /StartComponentCleanup" `
    { Dism.exe /Online /Cleanup-Image /StartComponentCleanup } -requiresElevation $true

if (Test-Path "$env:SystemDrive\Windows.old") {
    Write-Host ""
    Write-Host "  Windows.old (previous Windows install, kept for ~10 days after an upgrade):"
    Write-Host ("    {0}" -f (Get-SizeDisplay "$env:SystemDrive\Windows.old"))
    Write-Host "  ! Only removable via Disk Cleanup / 'Cleanup system files' (Settings > Storage) or"
    Write-Host "    'Dism.exe /Online /Cleanup-Image /SPSuperseded'; not deleted directly by this script."
}

# =====================================================================
$freeAfter = "{0:N2} GB" -f ((Get-PSDrive -Name ($env:SystemDrive.TrimEnd(':'))).Free / 1GB)
Show-SectionHeader "Done"
Write-Host "  Free space before: $freeBefore"
Write-Host "  Free space after:  $freeAfter"
}

# ------------------------------------------------------------------ dispatch
switch ($Command) {
    "build" { Invoke-Build -NoRestart:$NoRestart -Extra $Extra }
    "install" { Invoke-Install -Prefix $Prefix -System:$System -Service:$Service -Uninstall:$Uninstall }
    "clean" { Invoke-Clean -Report:$Report -Confirm:$Confirm -Force:$Force }
    default {
        Get-Content $PSCommandPath -TotalCount 9 | Select-Object -Skip 1 | ForEach-Object { $_ -replace '^# ?', '' }
        if ($Command -notin "", "help", "-h", "--help", "-?") {
            Write-Error "Unknown subcommand '$Command'. Use build, install or clean."
            exit 1
        }
    }
}
