#Requires -Version 5.1
<#
.SYNOPSIS
Builds, runs and installs Ferry and fs on Windows. scripts/ferry.sh is the bash twin: change both together.
scripts\ferry.ps1 -Help lists the commands; COMMAND -Help their options.
#>
# No param block: with one, -Debug would be PowerShell's own switch rather than the build's.
# Each command reads its own options from what follows it.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Invoke-WebRequest and Compress-Archive are many times slower with it.

$root = Split-Path -Parent $PSScriptRoot
$libs = Join-Path $root 'libs'
$arm = $env:PROCESSOR_ARCHITECTURE -eq 'ARM64'

# ── Help ──────────────────────────────────────────────────────────────────────

$Usage = @{
    '' = @'
usage: scripts\ferry.ps1 COMMAND [OPTIONS]

  run [app]             the desktop app, with fsd (-Web: and fsd's web page)
  run web               fsd's web page, with fsd
  build [app]           the app bundle
  build fs              fsd, fs and fsd's extensions, in a folder to install elsewhere
  build ext [NAME...]   fsd's extensions, into its extensions folder
  build db [NAME...]    the database drivers, into Ferry's drivers folder
  build web             fsd's web page and its WebAssembly
  libs [NAME...]        pdfium, ffmpeg into libs\
  install fs            the fs that build fs made, with a config and maybe a service
  clean                 deletes this repo's build output, to free disk space

COMMAND -Help for options; write them -Name or --name.
'@
    'build' = @'
usage: scripts\ferry.ps1 build [app] [-Debug] [-Cuda] [-RebuildFsd] [-Fsd PATH] [-FsdFeatures LIST] [-Zip]

Builds the app into crates\ferry-ui\target\<profile>\bundle\Ferry, with fsd (as ferry-fsd.exe),
PDFium and ffmpeg; what's missing from libs\ is built or fetched first. PDFium and ffmpeg are hard
links to libs\, which take no more disk. When Ferry Service runs the bundle's ferry-fsd.exe and
fsd changed, it's stopped, given the new one and started again (Windows asks for an administrator).
  -Debug             debug build
  -Cuda              Find similar pictures' AI model on an NVIDIA GPU: needs NVIDIA's CUDA toolkit
                     and Visual Studio's C++ tools to build (taken from the newest Visual Studio this
                     CUDA works with: before CUDA 13.2, 2019 or 2022), and the app then needs CUDA's
                     libraries and NVIDIA's driver to start
  -RebuildFsd        rebuild libs\fsd (always a release build, also with -Debug) even if it's up to date
  -Fsd PATH          bundle this fsd.exe instead (or FERRY_FSD)
  -FsdFeatures LIST  fsd's features besides ipc (default http; http,grpc; http,ai: grpc with picture vectors; none)
  -Zip               also zip the bundle
'@
    'build fs' = @'
usage: scripts\ferry.ps1 build fs [-NoRestart] [-NoBundle | -Zip]

Builds fsd, fs and fsd's extensions (release) and bundles them with this script, a sample config
and USAGE.md in target\release\bundle\fs; .\ferry.ps1 install fs there installs them. An fsd
running from target\release is stopped for the build and started again on the new one.
  -NoRestart   leave that fsd stopped after the build
  -NoBundle    only build, into target\release
  -Zip         also zip the folder
'@
    'build ext' = @'
usage: scripts\ferry.ps1 build ext [NAME...] [-Debug] [-System | -To DIR]

Builds fsd's extensions and copies each, with its extension.toml, to a folder of its own in fsd's
extensions folder, {dir}. A file that's
already the same is left alone. fsd loads them once its config names that folder (extensions_dir)
and it's restarted. Stop fsd first when it runs them: Windows can't replace a running program.
  NAME      {names} (default: all)
  -Debug    debug build
  -System   to the system-wide install's folder in Program Files (needs an administrator)
  -To DIR   to this folder instead
'@
    'build db' = @'
usage: scripts\ferry.ps1 build db [NAME...] [-Debug] [-To DIR]

Builds the database drivers and copies them to Ferry's drivers folder,
{dir}. Turn them on in Settings > Databases:
Ferry turns a driver off when its file changes. One that's already the same is left alone. Quit
Ferry first when it uses them: Windows can't replace a running program.
  NAME      {names} (default: all)
  -Debug    debug build
  -To DIR   to this folder instead
'@
    'install' = @'
usage: scripts\ferry.ps1 install fs [-System [-Service]] [-Prefix DIR] [-Uninstall]

Installs the fsd, fs and extensions that build fs made, and writes a config that indexes every
drive of the PC's own when there's none. In build fs's folder it installs the programs beside it.
  -System       for the whole computer, in Program Files (needs an administrator); default:
                %LOCALAPPDATA%\fs
  -Service      with -System: also register fsd as the Windows service FsDaemon and start it
  -Prefix DIR   install to this folder
  -Uninstall    remove the programs, extensions and their service; the config and data stay
'@
    'clean' = @'
usage: scripts\ferry.ps1 clean [-Report | -Confirm | -Force]

Deletes this repo's build output, and nothing outside the repo: target, crates\ferry-ui\target,
web\node_modules and libs. The next build makes or fetches them again, which takes a while.
A folder that a running program or the fsd service uses is left alone, and so are the configs and
indexes of run (target\ferry-run and ferry-dev). Benchmark results in target go.
Without an option it asks before each folder.
  -Report    only list the folders and their sizes
  -Confirm   ask before each folder (the default)
  -Force     delete without asking
'@
    'build web' = @'
usage: scripts\ferry.ps1 build web [-NoTest]

Builds crates\fs-daemon\web\logic.wasm and index.html (neither is kept in git), then runs the page's tests.
Needs npm and the wasm32-unknown-unknown target.
  -NoTest   skip the tests
'@
    'libs' = @'
usage: scripts\ferry.ps1 libs [pdfium] [ffmpeg]

Puts the libraries the app loads into libs\ (default: both); up-to-date ones are kept.
  pdfium   PDFium 8125, for PDF previews
  ffmpeg   LGPL ffmpeg 9.1 (BtbN's build), for video and sound
Versions are also in ferry.sh.
'@
    'run' = @'
usage: scripts\ferry.ps1 run [app] [-Release] [-Cuda] [-Web] [-RebuildFsd] [-Clean] [-Config FILE]
           [-Watch DIR] [FOLDER...]
       scripts\ferry.ps1 run web [-Config FILE] [-Watch DIR] [-NoOpen]

run starts the desktop app (opening FOLDER), run web opens fsd's web page. Both rebuild the page
when stale and use the fsd answering on the config's pipe, or start one: run leaves its fsd
running after the app quits (it prints how to stop it); run web's stops on Ctrl+C. run also
rebuilds libs\fsd and fetches PDFium and ffmpeg when needed; an fsd from libs\fsd that is running
is restarted after a rebuild, another is left as it is. The app asks on the config's pipe.
-RebuildFsd is for working on fsd: it builds a debug fsd (target\debug) and runs the app with it
on a config, index and pipe of its own, so an installed Ferry Service goes on undisturbed. That
fsd logs here and stops when the app quits; libs\fsd is left as it is.
  -Release       release build of the app
  -Cuda          Find similar pictures' AI model on an NVIDIA GPU (needs the CUDA toolkit and
                 Visual Studio's C++ tools, as build -Cuda)
  -Web           also open the web page
  -RebuildFsd    build a debug fsd and run the app with it
  -Clean         first delete the debug builds of ferry-core and ferry-ui, which pile up as cargo
                 keeps every old one; every other crate's stay
  -Config FILE   default: FS_CONFIG, Ferry's own fsd config, else target\ferry-run\config.toml;
                 with -RebuildFsd, target\ferry-dev\config.toml
  -Watch DIR     what a new target\ferry-run or ferry-dev config watches (default: the repo)
  -NoOpen        print the page's address only
'@
}

# ── Shared ────────────────────────────────────────────────────────────────────

# Runs a program and stops the script when it fails. Its output goes to the console, not into the
# caller's return value.
function Invoke-Checked([string]$what, [scriptblock]$run) {
    & $run | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)." }
}

# A folder with something in it (a fetch that failed can leave an empty one).
function Test-Filled([string]$dir) {
    (Test-Path $dir) -and @(Get-ChildItem -Force $dir).Count -gt 0
}

# Reads a command's options: $spec maps each name (lower case, no dashes) to 'switch' or 'value'.
# Takes -Name, --name, --name=value and -Name value. The rest is in .Rest; -Help and -h in .Help.
function Read-Options([string[]]$list, [hashtable]$spec) {
    $got = @{ Rest = @(); Help = $false }
    for ($i = 0; $i -lt $list.Count; $i++) {
        $arg = $list[$i]
        if ($arg -eq '--') {
            if ($i + 1 -lt $list.Count) { $got.Rest += $list[($i + 1)..($list.Count - 1)] }
            break
        }
        if ($arg -notmatch '^--?([A-Za-z][A-Za-z-]*)(?:[=:](.*))?$') { $got.Rest += $arg; continue }
        $name = $Matches[1].Replace('-', '').ToLowerInvariant()
        $inline = $Matches[2]
        if ($name -in @('help', 'h')) { $got.Help = $true; continue }
        if (-not $spec.ContainsKey($name)) {
            $known = ($spec.Keys | Sort-Object | ForEach-Object { "-$_" }) -join ', '
            throw "Unknown option $arg. The options are $known."
        }
        if ($spec[$name] -eq 'switch') { $got[$name] = $true; continue }
        if ($null -ne $inline) { $got[$name] = $inline; continue }
        $i++
        if ($i -ge $list.Count) { throw "$arg needs a value." }
        $got[$name] = $list[$i]
    }
    $got
}

# Before a cuda build: candle compiles its GPU kernels with nvcc, which on Windows needs MSVC's
# cl.exe on PATH. Unless it's there already (an x64 Native Tools prompt) or NVCC_CCBIN names one,
# this takes the environment of an installed Visual Studio that this CUDA builds with: CUDA before
# 13.2 only with Visual Studio 2019 or 2022 (2026's C++ library asks for CUDA 13.2 or newer).
function Use-CudaToolchain {
    $nvcc = Get-Command nvcc.exe -ErrorAction SilentlyContinue
    if (-not $nvcc) {
        throw "cuda: NVIDIA's CUDA toolkit (nvcc) isn't on PATH. It's at https://developer.nvidia.com/cuda-downloads"
    }
    $release = & $nvcc.Source --version | Select-String 'release (\d+\.\d+)' | Select-Object -First 1
    if (-not $release) { throw "cuda: can't tell nvcc's version ($($nvcc.Source) --version)." }
    $cuda = [version]$release.Matches[0].Groups[1].Value
    $takes2026 = $cuda -ge [version]'13.2'
    $fix = if ($takes2026) {
        "Install Visual Studio (or its Build Tools) with Desktop development with C++ (https://visualstudio.microsoft.com/downloads/)."
    } else {
        "Install CUDA 13.2 or newer (https://developer.nvidia.com/cuda-downloads), or Visual Studio 2022's " +
            "Build Tools with Desktop development with C++ (https://aka.ms/vs/17/release/vs_BuildTools.exe)."
    }
    # Put back when the script ends (Restore-Environment), so the shell it ran in is left as it was.
    if (-not $script:EnvBefore) { $script:EnvBefore = @(Get-ChildItem env:) }

    # cudarc (under candle) has bindings up to CUDA 13.4 (0.19.10) and stops on a newer toolkit;
    # a newer 13.x takes 13.4's, as it loads CUDA's 13 libraries when the app starts.
    $cudarcNewest = [version]'13.4'
    if (-not $env:CUDARC_CUDA_VERSION -and $cuda.Major -eq $cudarcNewest.Major -and $cuda -gt $cudarcNewest) {
        $env:CUDARC_CUDA_VERSION = '{0}0{1}0' -f $cudarcNewest.Major, $cudarcNewest.Minor
        Write-Host "cuda: CUDA $cuda is newer than cudarc's bindings, building with $cudarcNewest's (CUDARC_CUDA_VERSION=$env:CUDARC_CUDA_VERSION)"
    }

    if ($env:NVCC_CCBIN) { Write-Host "cuda: CUDA $cuda, host compiler from NVCC_CCBIN ($env:NVCC_CCBIN)"; return }
    if (Get-Command cl.exe -ErrorAction SilentlyContinue) {
        # MSVC 14.50 and up is Visual Studio 2026's.
        if (-not $takes2026 -and $env:VCToolsVersion -and [version]$env:VCToolsVersion -ge [version]'14.50') {
            throw "cuda: CUDA $cuda can't build with this prompt's Visual Studio 2026 (MSVC $env:VCToolsVersion). " +
                "Run from a plain PowerShell to let the script pick Visual Studio 2022, or: $fix"
        }
        Write-Host "cuda: CUDA $cuda, cl.exe from PATH"
        return
    }

    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $cpp = 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64'
    $vs = $null
    if (Test-Path $vswhere) {
        $range = if ($takes2026) { '[16.0,)' } else { '[16.0,18.0)' }
        $vs = & $vswhere -latest -products * -version $range -requires $cpp -property installationPath
    }
    if (-not $vs -and (Test-Path $vswhere)) {
        # vswhere leaves out an install that isn't complete (being installed or updated, or stopped).
        # (Nor does one of those list its components.)
        $all = (& $vswhere -all -products * -version $range -format json) -join "`n" | ConvertFrom-Json
        $partial = @($all) | Where-Object { -not $_.isComplete } | ForEach-Object { $_.installationPath } |
            Select-Object -First 1
        if ($partial) {
            throw "cuda: Visual Studio at $partial isn't completely installed (being installed or updated, or an " +
                "update stopped): let the Visual Studio Installer finish, or Repair it there."
        }
    }
    if (-not $vs) {
        $newer = if (Test-Path $vswhere) { & $vswhere -latest -products * -requires $cpp -property installationPath }
        if ($newer) {
            throw "cuda: CUDA $cuda builds only with Visual Studio 2019 or 2022, and the one here ($newer) is newer. $fix"
        }
        throw "cuda: nvcc needs MSVC (cl.exe), and no Visual Studio with C++ tools was found. $fix"
    }
    $vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
    $env:FERRY_VCVARS = $vcvars
    try { $vars = cmd /c 'call "%FERRY_VCVARS%" >nul 2>nul && set' } finally { Remove-Item env:FERRY_VCVARS }
    if ($LASTEXITCODE -ne 0) { throw "cuda: $vcvars failed (exit code $LASTEXITCODE)." }
    # Only what vcvars changed: setting an empty value would delete the variable.
    foreach ($line in $vars) {
        if ($line -match '^([^=]+)=(.+)$' -and [Environment]::GetEnvironmentVariable($Matches[1]) -cne $Matches[2]) {
            Set-Item -Path "env:$($Matches[1])" -Value $Matches[2]
        }
    }
    if (@(Get-Command cl.exe, link.exe -ErrorAction SilentlyContinue).Count -lt 2) {
        throw "cuda: Visual Studio at $vs has no cl.exe or link.exe in its C++ tools: Repair it in the Visual Studio Installer."
    }
    Write-Host "cuda: CUDA $cuda, MSVC $env:VCToolsVersion from $vs"
}

# The environment as it was before Use-CudaToolchain took Visual Studio's.
function Restore-Environment {
    if (-not $script:EnvBefore) { return }
    $was = @{}
    foreach ($v in $script:EnvBefore) { $was[$v.Name] = $v.Value }
    foreach ($v in @(Get-ChildItem env:)) {
        if (-not $was.ContainsKey($v.Name)) { Remove-Item -Path "env:$($v.Name)" }
    }
    foreach ($name in $was.Keys) {
        if ($was[$name] -and [Environment]::GetEnvironmentVariable($name) -cne $was[$name]) {
            Set-Item -Path "env:$name" -Value $was[$name]
        }
    }
    $script:EnvBefore = $null
}

function Test-Admin {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Whether this is the copy in build fs's folder, beside the programs it installs.
function Test-Bundled { Test-Path (Join-Path $PSScriptRoot 'fsd.exe') }

# The crates of fsd's extensions ('ext') or of the database drivers ('db').
function Get-Addons([string]$kind) {
    $found = if ($kind -eq 'ext') { Join-Path $root 'crates\ext\fs-ext-*\extension.toml' }
        else { Join-Path $root 'crates\db\ferry-db-*\src\main.rs' }
    Get-Item $found | ForEach-Object {
        $dir = if ($kind -eq 'ext') { $_.Directory } else { $_.Directory.Parent }
        $dir.Name
    }
}

# Where install fs puts fs: for this user, or for the whole computer.
function Get-FsPrefix([bool]$system) {
    if ($system) { Join-Path $env:ProgramFiles 'fs' } else { Join-Path $env:LOCALAPPDATA 'fs' }
}

# Where Ferry looks for database drivers (platform::db_ext_dir in ferry-core).
function Get-FerryDbDir { Join-Path $env:APPDATA 'ferry-files\db-drivers' }

# Copies a file unless $dest is already the same. Returns whether it copied.
function Copy-Changed([string]$from, [string]$dest) {
    if ((Test-Path -LiteralPath $dest) -and
        (Get-FileHash -LiteralPath $from).Hash -eq (Get-FileHash -LiteralPath $dest).Hash) { return $false }
    New-Item -ItemType Directory -Force (Split-Path $dest) | Out-Null
    try { Copy-Item -Force -LiteralPath $from -Destination $dest }
    catch { throw "Couldn't replace $dest. If it's running, stop fsd or quit Ferry, whichever uses it, and run this again. ($($_.Exception.Message))" }
    $true
}

# An extension, in a folder of its name in $dir. Returns whether something was copied.
function Copy-Extension([string]$name, [string]$program, [string]$toml, [string]$dir) {
    $to = Join-Path $dir $name
    $a = Copy-Changed $program (Join-Path $to (Split-Path $program -Leaf))
    $b = Copy-Changed $toml (Join-Path $to 'extension.toml')
    $a -or $b
}

# fsd in libs\fsd with these features (ipc first): built when missing, older than its crates or
# built with others, or when $rebuild is set. Sets $script:FsdBuilt when it built.
function Build-Fsd([string]$features, [bool]$rebuild = $false) {
    $built = Join-Path $libs 'fsd\bin\fsd.exe'
    $script:FsdBuilt = $false
    $stale = $rebuild -or -not (Test-Path $built)
    if (-not $stale) {
        # Built with other features (libs\fsd\features says which; none means unknown).
        $stamp = Join-Path $libs 'fsd\features'
        $had = if (Test-Path $stamp) { (Get-Content $stamp -Raw).Trim() } else { '' }
        $stale = $had -ne $features
    }
    if (-not $stale) {
        $at = (Get-Item $built).LastWriteTimeUtc
        $sources = @('crates\fs-daemon', 'crates\fs-common', 'crates\fs-protocol') |
            ForEach-Object { Get-ChildItem -Recurse -File (Join-Path $root $_) }
        $sources += Get-Item (Join-Path $root 'Cargo.lock')
        $stale = [bool]($sources | Where-Object { $_.LastWriteTimeUtc -gt $at } | Select-Object -First 1)
    }
    if ($stale) {
        $script:FsdBuilt = $true
        Write-Host "fsd: building it into libs\fsd (release, features $features)..."
        Push-Location $root
        try {
            Invoke-Checked 'Building fsd' {
                cargo install --locked --quiet --force --path crates/fs-daemon --bin fsd `
                    --no-default-features --features $features --root "$libs\fsd" --target-dir target/ferry-fsd
            }
        } finally { Pop-Location }
        Set-Content -Path (Join-Path $libs 'fsd\features') -Value $features
    } else {
        Write-Host "fsd: libs\fsd is up to date (features $features)"
    }
    $built
}

# ── build ─────────────────────────────────────────────────────────────────────

function Invoke-Build([string[]]$list) {
    $what = if ($list.Count -gt 0) { $list[0] } else { '' }
    $more = if ($list.Count -gt 1) { $list[1..($list.Count - 1)] } else { @() }
    switch ($what) {
        'app' { Build-App $more }
        'fs' { Build-Fs $more }
        'ext' { Build-Addons 'ext' $more }
        'db' { Build-Addons 'db' $more }
        'web' { Build-Web $more }
        default { Build-App $list }
    }
}

# Whether Ferry Service (FsDaemon) is running from the program $exe.
function Test-ServiceRuns([string]$exe) {
    $service = Get-CimInstance Win32_Service -Filter "Name='FsDaemon'"
    [bool]($service -and $service.State -ne 'Stopped' -and
        $service.PathName.IndexOf($exe, [StringComparison]::OrdinalIgnoreCase) -ge 0)
}

# What Update-ServiceProgram runs elevated: stops the service, copies $from over $dest and starts it
# again, even if the copy failed. Exit code 1: not replaced; 2: not started.
function Get-SwapScript([string]$from, [string]$dest) {
    $from = $from.Replace("'", "''")
    $dest = $dest.Replace("'", "''")
    @"
`$ErrorActionPreference = 'Stop'
`$code = 1
try {
    Stop-Service FsDaemon
    # Windows can hold the program for a moment after the service has stopped.
    for (`$i = 0; `$i -lt 50 -and `$code; `$i++) {
        try { Copy-Item -Force -LiteralPath '$from' -Destination '$dest'; `$code = 0 }
        catch { Start-Sleep -Milliseconds 200 }
    }
} catch { } finally {
    try { Start-Service FsDaemon } catch { `$code = 2 }
}
exit `$code
"@
}

# Replaces the program Ferry Service runs in one elevated step: one prompt, and down only for the
# copy.
function Update-ServiceProgram([string]$from, [string]$dest) {
    Write-Host "Ferry Service: stopping it to replace $dest, then starting it again (Windows asks for an administrator)..."
    $code = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes((Get-SwapScript $from $dest)))
    try {
        $swap = Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -Wait -PassThru `
            -ArgumentList '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $code
    } catch {
        throw "Ferry Service runs $dest, and it wasn't stopped to replace it: $($_.Exception.Message) Build again and allow it, or stop the service first (Stop-Service FsDaemon, as an administrator)."
    }
    switch ($swap.ExitCode) {
        0 { Write-Host "Ferry Service: running the new build" }
        2 { throw "Ferry Service didn't start again. Start it as an administrator: Start-Service FsDaemon" }
        default { throw "Couldn't replace $dest; Ferry Service is running the build it had." }
    }
}

function Build-App([string[]]$list) {
    $o = Read-Options $list @{ debug = 'switch'; debugbuild = 'switch'; cuda = 'switch'; rebuildfsd = 'switch'; fsd = 'value'; fsdfeatures = 'value'; zip = 'switch' }
    if ($o.Help) { Write-Host $Usage['build']; return }
    if ($o.Rest) { throw "build: unexpected $($o.Rest -join ' ')" }
    $debugBuild = $o.debug -or $o.debugbuild
    $fsd = if ($o.fsd) { $o.fsd } else { $env:FERRY_FSD }
    $fsdFeatures = if ($o.ContainsKey('fsdfeatures')) { $o.fsdfeatures } else { 'http' }
    # ipc always (Ferry asks fsd over it), then the ones asked for, without repeats or spaces.
    $fsdFeatures = ((@('ipc') + ($fsdFeatures -split '[,\s]+')) |
        Where-Object { $_ -and $_ -ne 'none' } | Select-Object -Unique) -join ','
    if ($o.cuda -or (-not $fsd -and ($fsdFeatures -split ',') -contains 'cuda')) { Use-CudaToolchain }

    $appDir = Join-Path $root 'crates\ferry-ui'
    $profileName = if ($debugBuild) { 'debug' } else { 'release' }

    if ($fsd) {
        if (-not (Test-Path $fsd -PathType Leaf)) { throw "The fsd given ($fsd) isn't a file." }
        Write-Host "fsd: using $fsd"
        if ($o.ContainsKey('fsdfeatures')) { Write-Warning "fsd: -FsdFeatures is for a build of fsd, not the one given: left out" }
    } else {
        $fsd = Build-Fsd $fsdFeatures ([bool]$o.rebuildfsd)
    }

    $fetch = @('pdfium', 'ffmpeg') | Where-Object { -not (Test-Filled (Join-Path $libs $_)) }
    if ($fetch) { Invoke-Libs $fetch }

    Write-Host "Ferry: building ($profileName)..."
    Push-Location $appDir
    try {
        $features = if ($o.cuda) { @('--features', 'cuda') } else { @() }
        if ($debugBuild) { Invoke-Checked 'Building Ferry' { cargo build @features } }
        else { Invoke-Checked 'Building Ferry' { cargo build --release @features } }
    } finally { Pop-Location }

    $out = Join-Path $appDir "target\$profileName"
    $version = (Select-String -Path (Join-Path $appDir 'Cargo.toml') -Pattern '^version = "(.*)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
    $dir = Join-Path $out 'bundle\Ferry'

    # The bundle is kept between builds: listed first (path in bundle -> source), then only what
    # changed (size or time) is copied and what it no longer gets is removed. Libraries are hard
    # links to libs\ (copies where that can't be); programs are copies, as one running from the
    # bundle would block the next build.
    $files = [ordered]@{}
    $addTree = {
        param([string]$to, [string]$from)
        $base = (Resolve-Path $from).Path.TrimEnd('\')
        Get-ChildItem -Recurse -File -Force $base | ForEach-Object {
            $files[(Join-Path $to $_.FullName.Substring($base.Length + 1))] = $_.FullName
        }
    }

    $files['Ferry.exe'] = "$out\Ferry.exe"
    $files['ferry-fsd.exe'] = $fsd
    Get-ChildItem (Join-Path $libs 'pdfium') -Recurse -Filter 'pdfium.dll' | Select-Object -First 1 |
        ForEach-Object { $files['pdfium.dll'] = $_.FullName }
    if (Test-Filled (Join-Path $libs 'ffmpeg')) { & $addTree 'ffmpeg' (Join-Path $libs 'ffmpeg') }
    Get-ChildItem (Join-Path $libs 'pdfium') -Filter '*LICENSE*.txt' -ErrorAction SilentlyContinue |
        ForEach-Object { $files["licenses\$($_.Name)"] = $_.FullName }
    Get-ChildItem $libs -Filter '*-COPYING.txt' -ErrorAction SilentlyContinue |
        ForEach-Object { $files["licenses\$($_.Name)"] = $_.FullName }
    # UnRAR's licence must go with the program: it's in the source the unrar crate compiled.
    Push-Location $appDir
    try {
        $meta = cargo metadata --format-version 1 --locked | ConvertFrom-Json
    } finally { Pop-Location }
    $unrar = $meta.packages | Where-Object { $_.name -eq "unrar_sys" } | Select-Object -First 1
    $license = if ($unrar) { Join-Path (Split-Path $unrar.manifest_path) "vendor\unrar\license.txt" }
    if ($license -and (Test-Path $license)) {
        $files['licenses\UnRAR-license.txt'] = $license
    } else {
        Write-Warning "UnRAR's license.txt wasn't found in the unrar_sys crate; the bundle goes without it."
    }

    New-Item -ItemType Directory -Force $dir | Out-Null
    $copied = 0
    $canLink = $true
    foreach ($to in $files.Keys) {
        $from = Get-Item -Force $files[$to]
        $dest = Join-Path $dir $to
        $there = Get-Item -Force $dest -ErrorAction SilentlyContinue
        $same = $there -and $there.Length -eq $from.Length -and $there.LastWriteTimeUtc -eq $from.LastWriteTimeUtc
        $link = $canLink -and ($to -like 'ffmpeg\*' -or $to -eq 'pdfium.dll')
        if ($same -and (-not $link -or $there.LinkType -eq 'HardLink')) { continue }
        New-Item -ItemType Directory -Force (Split-Path $dest) | Out-Null
        try {
            if ($to -eq 'ferry-fsd.exe' -and (Test-ServiceRuns $dest)) {
                Update-ServiceProgram $from.FullName $dest
                $copied++
                continue
            }
            if ($link) {
                if ($there) { Remove-Item -Force $dest }
                try { New-Item -ItemType HardLink -Path $dest -Value $from.FullName | Out-Null }
                catch { $canLink = $false }
            }
            if (-not $link -or -not $canLink) { Copy-Item -Force $from.FullName $dest }
        } catch {
            # The same file, in use: it's made a link another time.
            if ($link -and $same -and (Test-Path $dest)) { continue }
            if ($to -eq 'ferry-fsd.exe' -and $_.Exception.Message -match 'Ferry Service') { throw }
            throw "Couldn't replace $dest. If Ferry runs from the bundle, quit it and build again. ($_)"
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
    Write-Host "Ferry ${version}: $dir ($copied updated, $unchanged unchanged$(if ($removed) { ", $removed removed" }))"

    if ($o.zip) {
        $archName = if ($arm) { 'arm64' } else { 'x64' }
        $zipPath = Join-Path $out "bundle\Ferry-$version-windows-$archName.zip"
        if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
        Compress-Archive -Path $dir -DestinationPath $zipPath
        Write-Host "Zipped: $zipPath"
    }
}

# fsd, fs and fsd's extensions, in release mode. An fsd running from target\release locks them, so
# it's stopped, then started again with the same config, unless $noRestart is set.
function Build-FsRelease([bool]$noRestart) {
    $release = Join-Path $root 'target\release'
    $fsdScript = Join-Path $PSScriptRoot 'fsd.ps1'
    $running = @(Get-CimInstance Win32_Process -Filter "Name = 'fsd.exe'" |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith("$release\", 'OrdinalIgnoreCase') })
    $config = $null
    $binBefore = $env:FS_BIN
    $configBefore = $env:FS_CONFIG
    Push-Location $root
    try {
        if ($running.Count -gt 0) {
            if ($running[0].CommandLine -match '(?:--config|-c)\s+(?:"([^"]+)"|(\S+))') {
                $config = if ($Matches[1]) { $Matches[1] } else { $Matches[2] }
            }
            Write-Host "==> fsd from target\release is running; stopping it for the build"
            Invoke-Checked 'Stopping fsd' { & $fsdScript stop -Force -ProcessId @($running | ForEach-Object { [int]$_.ProcessId }) }
        }

        $packages = @('-p', 'fs-daemon', '-p', 'fs-cli')
        foreach ($crate in Get-Addons 'ext') { $packages += '-p', $crate }
        Write-Host "==> Building fsd, fs and fsd's extensions (release)"
        try {
            Invoke-Checked 'Building fs' { cargo build --release @packages }
        } finally {
            # Also after a failed build, on the program it had.
            if ($running.Count -gt 0 -and -not $noRestart) {
                Write-Host "==> Starting fsd again"
                $env:FS_BIN = Join-Path $release 'fsd.exe'
                if ($config) { $env:FS_CONFIG = $config }
                & $fsdScript start | Out-Host
            }
        }
    } finally {
        $env:FS_BIN = $binBefore
        $env:FS_CONFIG = $configBefore
        Pop-Location
    }
}

function Build-Fs([string[]]$list) {
    $o = Read-Options $list @{ norestart = 'switch'; nobundle = 'switch'; zip = 'switch' }
    if ($o.Help) { Write-Host $Usage['build fs']; return }
    if ($o.Rest) { throw "build fs: unexpected $($o.Rest -join ' ')" }
    if ($o.nobundle -and $o.zip) { throw "-Zip packs the bundle, so it can't go with -NoBundle." }
    $release = Join-Path $root "target\release"

    Build-FsRelease ([bool]$o.norestart)
    if ($o.nobundle) {
        Write-Host "==> Built: $release\fsd.exe, fs.exe and the extensions"
        return
    }

    $version = (Select-String -Path (Join-Path $root "crates\fs-daemon\Cargo.toml") -Pattern '^version = "(.*)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
    $dir = Join-Path $release "bundle\fs"
    Write-Host "==> Bundling fs $version in $dir"
    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    New-Item -ItemType Directory $dir | Out-Null
    Copy-Item "$release\fsd.exe", "$release\fs.exe" $dir
    foreach ($crate in Get-Addons 'ext') {
        Copy-Extension ($crate -replace '^fs-ext-') "$release\$crate.exe" `
            (Join-Path $root "crates\ext\$crate\extension.toml") "$dir\extensions" | Out-Null
    }
    Copy-Item (Join-Path $PSScriptRoot "ferry.ps1") $dir
    Copy-Item (Join-Path $PSScriptRoot "config.default.toml") "$dir\config.example.toml"
    Copy-Item (Join-Path $root "docs\fs\USAGE.md") $dir

    Write-Host "==> fs ${version}: $dir"

    if ($o.zip) {
        $archName = if ($arm) { "arm64" } else { "x64" }
        $zipPath = Join-Path $release "bundle\fs-$version-windows-$archName.zip"
        if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
        Compress-Archive -Path $dir -DestinationPath $zipPath
        Write-Host "==> Zipped: $zipPath"
    }
}

# Builds fsd's extensions ('ext') or the database drivers ('db') into the folder they load from.
function Build-Addons([string]$kind, [string[]]$list) {
    $spec = @{ debug = 'switch'; to = 'value' }
    if ($kind -eq 'ext') { $spec.system = 'switch' }
    $o = Read-Options $list $spec
    $prefix = if ($kind -eq 'ext') { 'fs-ext-' } else { 'ferry-db-' }
    $all = @(Get-Addons $kind)
    $names = ($all | ForEach-Object { $_.Substring($prefix.Length) }) -join ' '
    $system = [bool]$o.system
    $to = if ($kind -eq 'ext') { Join-Path (Get-FsPrefix $system) 'extensions' } else { Get-FerryDbDir }
    if ($o.Help) { Write-Host $Usage["build $kind"].Replace('{names}', $names).Replace('{dir}', $to); return }
    if ($system -and $o.to) { throw "-System and -To both name the folder: give one of them." }

    $crates = @(foreach ($name in $o.Rest) {
        $crate = if ($name.StartsWith($prefix)) { $name } else { "$prefix$name" }
        if ($all -notcontains $crate) { throw "build ${kind}: there's no $name. There is: $names" }
        $crate
    })
    if ($crates.Count -eq 0) { $crates = $all }
    # Asked before the build, which would be for nothing.
    if ($system -and -not (Test-Admin)) { throw "$to is for the whole computer: run this in PowerShell as an administrator, or leave -System out." }
    if ($o.to) { $to = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($o.to) }

    $profileName = if ($o.debug) { 'debug' } else { 'release' }
    $build = @('build')
    if (-not $o.debug) { $build += '--release' }
    foreach ($crate in $crates) { $build += '-p', $crate }
    Write-Host "==> Building $($crates -join ' ') ($profileName)"
    Push-Location $root
    try { Invoke-Checked 'The build' { cargo @build } } finally { Pop-Location }

    Write-Host "==> Copying to $to"
    $changed = $false
    foreach ($crate in $crates) {
        $name = $crate.Substring($prefix.Length)
        $program = Join-Path $root "target\$profileName\$crate.exe"
        $copied = if ($kind -eq 'ext') {
            Copy-Extension $name $program (Join-Path $root "crates\ext\$crate\extension.toml") $to
        } else { Copy-Changed $program (Join-Path $to "$crate.exe") }
        if ($copied) { $changed = $true }
        Write-Host "${name}: $(if ($copied) { 'copied' } else { 'unchanged' })"
    }

    if ($kind -eq 'ext') {
        Write-Host "==> fsd loads them when its config has this line above its first [section]:"
        Write-Host "      extensions_dir = '$to'"
        Write-Host "    and an [extensions.NAME] section for each (an example is in crates\ext\$($crates[0])\config.toml)."
        if ($changed) { Write-Host "    Restart fsd to run what was copied." }
    } elseif ($changed) {
        Write-Host "==> Turn on what was copied in Ferry's Settings > Databases."
    }
}

function Build-Web([string[]]$list) {
    $o = Read-Options $list @{ notest = 'switch' }
    if ($o.Help) { Write-Host $Usage['build web']; return }
    if ($o.Rest) { throw "build web: unexpected $($o.Rest -join ' ')" }
    $web = Join-Path $root "web"
    $out = Join-Path $root "crates\fs-daemon\web"

    if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
        throw "npm isn't on the PATH: install Node.js (it comes with npm), then run this again."
    }
    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        if (-not (rustup target list --installed | Where-Object { $_ -eq "wasm32-unknown-unknown" })) {
            throw "Rust's WebAssembly target is missing: run rustup target add wasm32-unknown-unknown"
        }
    }

    Push-Location $web
    try {
        $stamp = Join-Path $web "node_modules\.package-lock.json"
        $package = Join-Path $web "package.json"
        if (-not (Test-Path $stamp) -or (Get-Item $package).LastWriteTime -gt (Get-Item $stamp).LastWriteTime) {
            Invoke-Checked 'npm install' { npm install }
        }
        Invoke-Checked 'npm run wasm' { npm run wasm }
        Invoke-Checked 'npm run build' { npm run build }
        if (-not $o.notest) { Invoke-Checked 'npm test' { npm test } }
    } finally {
        Pop-Location
    }

    foreach ($name in "index.html", "logic.wasm") {
        $bytes = [System.IO.File]::ReadAllBytes((Join-Path $out $name))
        $packed = New-Object System.IO.MemoryStream
        $gz = New-Object System.IO.Compression.GZipStream($packed, [System.IO.Compression.CompressionLevel]::Optimal)
        $gz.Write($bytes, 0, $bytes.Length)
        $gz.Close()
        Write-Host ("{0,-11} {1,7} bytes, {2,7} gzipped" -f $name, $bytes.Length, $packed.ToArray().Length)
    }
}

# ── libs ──────────────────────────────────────────────────────────────────────

function Get-File([string]$url, [string]$to) {
    for ($try = 1; ; $try++) {
        try { Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $to; return }
        catch { if ($try -ge 3) { throw "Couldn't download ${url}: $_" } ; Start-Sleep -Seconds 2 }
    }
}

# Text with LF line ends and no BOM, as ferry.sh writes it, so both read the stamps alike.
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
    $archName = if ($arm) { 'winarm64' } else { 'win64' }
    $asset = "ffmpeg-n$series-latest-$archName-lgpl-shared-$series.zip"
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
        Get-ChildItem "$top\bin" -File | Where-Object { $_.Name -ne 'ffplay.exe' } |
            Copy-Item -Destination "$out\bin"
        Copy-Item "$top\LICENSE.txt" "$out\FFmpeg-LICENSE.txt"
        Write-Lf $stamp $asset
        Write-Host "ffmpeg $series ready in $out."
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}

function Invoke-Libs([string[]]$list) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $o = Read-Options $list @{}
    if ($o.Help) { Write-Host $Usage['libs']; return }
    $what = if ($o.Rest) { $o.Rest } else { @('pdfium', 'ffmpeg') }
    foreach ($w in $what) {
        switch ($w) {
            'pdfium' { Get-Pdfium }
            'ffmpeg' { Get-Ffmpeg }
            'libmtp' { Write-Host "libmtp: only the macOS bundle carries it." }
            default { throw "libs: no library called $w (pdfium, ffmpeg)." }
        }
    }
}

# The fsd the commands below ask, and the one they started (stopped when they end).
$script:Config = $null
$script:Fs = $null
$script:Proc = $null

# Builds fsd's web page when a source is newer than what fsd embeds.
function Update-Web {
    $page = Join-Path $root "crates\fs-daemon\web\index.html"
    $wasm = Join-Path $root "crates\fs-daemon\web\logic.wasm"
    $sources = @("web\src", "web\scripts", "web\package.json", "web\vite.config.js", "crates\ferry-logic\src",
        "crates\ferry-logic\Cargo.toml", "crates\ferry-wasm\src", "crates\ferry-wasm\Cargo.toml"
        ) | ForEach-Object { Join-Path $root $_ }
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
        Build-Web @('-NoTest')
    } else {
        Write-Host "==> The web page is up to date"
    }
}

# The config given, FS_CONFIG, Ferry's, or target\ferry-run's (written when missing, watching
# $watch); then fs.exe for it. With $dev: the one given or target\ferry-dev's, with its own pipe.
function Find-Config([string]$given, [string]$watch, [bool]$dev = $false) {
    $config = if ($given -or $dev) { $given } else { $env:FS_CONFIG }
    if (-not $config -and -not $dev) {
        $local = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $HOME 'AppData\Local' }
        $ferry = Join-Path $local 'ferry-files\fsd\config.toml'
        if (Test-Path $ferry) { $config = $ferry }
    }
    if (-not $config) {
        $dir = Join-Path $root $(if ($dev) { "target\ferry-dev" } else { "target\ferry-run" })
        $port = if ($dev) { 7781 } else { 7780 }
        $listens = if ($dev) { "ipc_path     = '\\.\pipe\ferry-dev'" } else { "# On the usual pipe." }
        $config = Join-Path $dir "config.toml"
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        if (-not (Test-Path $config)) {
            $w = (Resolve-Path $watch).Path -replace '\\', '/'
            $d = $dir -replace '\\', '/'
            @"
# Written by scripts/ferry.ps1 run, for an fsd the app and fsd's web page use while working on them.
watch_paths = ["$w"]
data_dir    = "$d/data"
log_dir     = "$d/logs"

[exclusions]
path_patterns = ["**/.git/**", "**/node_modules/**", "**/target/**"]

[api]
rest_port    = $port
grpc_enabled = false
# The web page's sign-in: this computer's user name and password.
os_login     = true 
$listens
"@ | Set-Content -Encoding UTF8 -Path $config
        }
    }
    Write-Host "==> Config: $config"
    $script:Config = $config
    Push-Location $root
    try { Invoke-Checked 'Building fs' { cargo build -q -p fs-cli } } finally { Pop-Location }
    $script:Fs = Join-Path $root "target\debug\fs.exe"
}

# A key's value as the running fsd has it, without quotes; $null when no fsd answers.
function Get-Value([string]$key) {
    # Windows PowerShell makes errors of a program's stderr, which 'Stop' would throw
    $ErrorActionPreference = 'Continue'
    $out = & $script:Fs --config $script:Config config get $key 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $out) { return $null }
    $line = @($out)[0] -replace '  \(default\)$', ''
    return $line.Trim('"')
}

function Test-Running { [bool](Get-Value "data_dir") }

# What fs says when the fsd on this config speaks another protocol (an older service, say), which
# Test-Running can't tell from none; $null otherwise. A new fsd started beside it would stop at once.
# The pid of the fsd running on this config, from the process list: one speaking another protocol
# doesn't answer `fs info`.
function Get-ConfigPid {
    $p = Get-CimInstance Win32_Process -Filter "Name = 'fsd.exe' OR Name = 'ferry-fsd.exe'" |
        Where-Object { $_.CommandLine -and $_.CommandLine.Contains($script:Config) } | Select-Object -First 1
    if ($p) { return $p.ProcessId }
    return 'unknown'
}

function Get-OtherVersion {
    $ErrorActionPreference = 'Continue'
    $said = & $script:Fs --config $script:Config config get data_dir 2>&1 |
        ForEach-Object { "$_" } | Where-Object { $_ -like '*protocol version*' } | Select-Object -First 1
    if ($said) { return ($said -replace '^config error: ', '') }
    return $null
}

function Get-Url {
    $bind = Get-Value "api.rest_bind"
    $port = Get-Value "api.rest_port"
    if ($bind -eq "0.0.0.0") { $bind = "127.0.0.1" }
    elseif ($bind -eq "::") { $bind = "[::1]" }
    elseif ($bind -like "*:*") { $bind = "[$bind]" }
    return "http://${bind}:$port"
}

function Test-Answers([string]$url) {
    try {
        Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 -Uri "$url/health" | Out-Null
        return $true
    } catch {
        return $false
    }
}

function Wait-For([string]$url) {
    for ($i = 0; $i -lt 300; $i++) {
        if (Test-Answers $url) { return $true }
        if ($script:Proc -and $script:Proc.HasExited) { return $false }
        Start-Sleep -Milliseconds 100
    }
    return $false
}

# Warns when the fsd running serves a page other than the one built.
function Test-Page([string]$url) {
    if (Get-Value "api.web_dir") { return }
    $page = Join-Path $root "crates\fs-daemon\web\index.html"
    $served = Join-Path ([System.IO.Path]::GetTempPath()) "fsd-ferry-run-page.html"
    Invoke-WebRequest -UseBasicParsing -Uri "$url/" -OutFile $served
    $same = (Get-FileHash $served).Hash -eq (Get-FileHash $page).Hash
    Remove-Item $served
    if (-not $same) {
        Write-Warning "this fsd serves a page other than $page, as it was built before it; restart it from a new build to serve this one."
    }
}

# Turns the running fsd's REST server on if it's off, and opens its page (unless $open is off).
function Show-Page([bool]$open = $true) {
    if ((Get-Value "api.rest_enabled") -ne "true") {
        Write-Host "==> Its REST server is off: turning it on"
        Invoke-Checked 'Turning REST on' { & $script:Fs --config $script:Config config set api.rest_enabled true }
    }
    $url = Get-Url
    if (-not (Wait-For $url)) {
        Write-Warning "fsd doesn't answer at ${url}: is the port in use? (fsd's log says)"
        return $false
    }
    Test-Page $url
    Write-Host "==> $url"
    if ($open) { Start-Process $url }
    return $true
}

# Starts the fsd program on the config; Stop-Fsd stops it. With $keep, it runs hidden, logs only to
# its log_dir and outlives the command; Stop-Fsd then stops it only when it didn't start.
function Start-Fsd([string]$fsd, [bool]$keep = $false) {
    $argList = @("--config", "`"$script:Config`"", "daemon")
    $script:Proc = if ($keep) { Start-Process -FilePath $fsd -ArgumentList $argList -WindowStyle Hidden -PassThru }
        else { Start-Process -FilePath $fsd -ArgumentList $argList -NoNewWindow -PassThru }
    $script:FsdProgram = $fsd
    for ($i = 0; $i -lt 100; $i++) {
        if (Test-Running) {
            if ($keep) {
                Write-Host "==> fsd runs on after the app (pid $($script:Proc.Id)): $fsd --config `"$script:Config`" stop stops it"
                $script:Proc = $null
            }
            return
        }
        if ($script:Proc.HasExited) { throw "fsd stopped while starting (its log says why)" }
        Start-Sleep -Milliseconds 100
    }
    throw "fsd didn't answer on its pipe within 10 s"
}

function Stop-Fsd {
    if ($script:Proc -and -not $script:Proc.HasExited) {
        Write-Host "==> Stopping fsd"
        & $script:FsdProgram --config $script:Config stop | Out-Null
        if (-not $script:Proc.HasExited) { $script:Proc.WaitForExit(60000) | Out-Null }
    }
}

# Stops the running fsd if it's the program $built, to start again from the new build
function Restart-BuiltFsd([string]$built) {
    $ErrorActionPreference = 'Continue'
    $info = & $script:Fs --config $script:Config info 2>$null
    $id = @($info) | ForEach-Object { if ($_ -match '^pid:\s*(\d+)') { [int]$Matches[1] } } | Select-Object -First 1
    $proc = if ($id) { Get-Process -Id $id -ErrorAction SilentlyContinue }
    if ($proc -and $proc.Path -and ($proc.Path -eq [System.IO.Path]::GetFullPath($built))) {
        Write-Host "==> Stopping the fsd running from $built (pid $id), to start the new build"
        & $built --config $script:Config stop | Out-Null
        if (-not $proc.WaitForExit(60000)) { throw "fsd (pid $id) didn't stop within 60 s" }
    } else {
        $who = if ($id) { $id } else { 'unknown' }
        Write-Warning "the fsd running on this config (pid $who) isn't $built, so it is left as it is and doesn't run the new build."
    }
}

function Invoke-Run([string[]]$list) {
    $what = if ($list.Count -gt 0) { $list[0] } else { '' }
    $more = if ($list.Count -gt 1) { $list[1..($list.Count - 1)] } else { @() }
    switch ($what) {
        'app' { Run-App $more }
        'web' { Run-Web $more }
        default { Run-App $list }
    }
}

# Deletes the debug builds of ferry-core and ferry-ui, in both target folders, and no other crate's.
function Remove-OwnBuilds {
    $inUse = Get-ProgramsInUse
    foreach ($dir in $root, (Join-Path $root 'crates\ferry-ui')) {
        $debug = Join-Path $dir 'target\debug'
        if (-not (Test-Path $debug)) { continue }
        if (Test-InUse $debug $inUse) {
            Write-Host "==> ${debug}: in use by a running program or the fsd service, so not cleaned"
            continue
        }
        $packages = @('-p', 'ferry-core')
        if ($dir -ne $root) { $packages += '-p', 'ferry-ui' }
        Write-Host "==> Deleting the old debug builds of Ferry's crates ($debug)"
        Push-Location $dir
        try { Invoke-Checked 'cargo clean' { cargo clean --profile dev @packages } }
        catch { Write-Warning "Not all of them could be deleted: $($_.Exception.Message)" }
        finally { Pop-Location }
    }
}

function Run-App([string[]]$list) {
    $o = Read-Options $list @{ release = 'switch'; cuda = 'switch'; web = 'switch'; rebuildfsd = 'switch'; clean = 'switch'; config = 'value'; watch = 'value' }
    if ($o.Help) { Write-Host $Usage['run']; return }
    $watch = if ($o.watch) { $o.watch } else { $root }
    $dev = [bool]$o.rebuildfsd
    if ($o.cuda) { Use-CudaToolchain }

    if ($o.clean) { Remove-OwnBuilds }
    Update-Web
    $fsd = if ($dev) { Join-Path $root 'target\debug\fsd.exe' } else { Build-Fsd 'ipc,http' }
    $fetch = @('pdfium', 'ffmpeg') | Where-Object { -not (Test-Filled (Join-Path $libs $_)) }
    if ($fetch) { Invoke-Libs $fetch }

    Find-Config $o.config $watch $dev
    $pipe = Select-String -Path $script:Config -Pattern '^\s*ipc_path\s*=\s*(["''])([^"'']*)' |
        Select-Object -First 1
    $ipcBefore = $env:FERRY_FSD_IPC
    try {
        $env:FERRY_FSD_IPC = if ($pipe) {
            $path = $pipe.Matches[0].Groups[2].Value
            if ($pipe.Matches[0].Groups[1].Value -eq '"') { $path.Replace('\\', '\') } else { $path }
        }
        if ($dev) {
            if (Test-Running) { Restart-BuiltFsd $fsd }
            if (Test-Running) { throw "another fsd runs on this config: stop it, or leave -Config out" }
            Write-Host "fsd: building it into target\debug..."
            Push-Location $root
            try { Invoke-Checked 'Building fsd' { cargo build -p fs-daemon --bin fsd } } finally { Pop-Location }
            Write-Host "==> Starting target\debug\fsd.exe; it stops when the app quits"
            Start-Fsd $fsd
        } elseif ($script:FsdBuilt -and (Test-Running)) { Restart-BuiltFsd $fsd }
        $other = if (Test-Running) { $null } else { Get-OtherVersion }
        if (Test-Running) {
            Write-Host "==> fsd is running on this config"
            Test-Page (Get-Url)
        } elseif ($other) {
            Write-Warning ("the fsd on this config (pid $(Get-ConfigPid)) is another build: $other. No second fsd is started on its " +
                "index. If it's Ferry Service, install it again in Ferry's Settings > Search to run this build; " +
                "-RebuildFsd runs a debug fsd on its own index and pipe instead.")
            $o.web = $false
        } else {
            Write-Host "==> fsd isn't running on this config: starting libs\fsd\bin\fsd.exe"
            Start-Fsd $fsd $true
        }
        if ($o.web -and -not (Show-Page)) { Write-Warning "Running the app without the web page." }

        Write-Host "==> Ferry"
        Push-Location (Join-Path $root 'crates\ferry-ui')
        try {
            $folders = @($o.Rest)
            $features = if ($o.cuda) { @('--features', 'cuda') } else { @() }
            if ($o.release) { Invoke-Checked 'Ferry' { cargo run --release @features -- @folders } }
            else { Invoke-Checked 'Ferry' { cargo run @features -- @folders } }
        } finally { Pop-Location }
    } finally {
        $env:FERRY_FSD_IPC = $ipcBefore
        Stop-Fsd
    }
}

function Run-Web([string[]]$list) {
    $o = Read-Options $list @{ config = 'value'; watch = 'value'; noopen = 'switch' }
    if ($o.Help) { Write-Host $Usage['run']; return }
    if ($o.Rest) { throw "run web: unexpected $($o.Rest -join ' ')" }
    $watch = if ($o.watch) { $o.watch } else { $root }

    Update-Web
    Find-Config $o.config $watch
    try {
        if (Test-Running) {
            Write-Host "==> fsd is running on this config"
        } elseif ($other = Get-OtherVersion) {
            throw "the fsd on this config (pid $(Get-ConfigPid)) is another build: $other. Install it again (Ferry's Settings > Search), or give run web another -Config."
        } else {
            Write-Host "==> fsd isn't running on this config: starting target\debug\fsd.exe"
            Push-Location $root
            try { Invoke-Checked 'Building fsd' { cargo build -q -p fs-daemon } } finally { Pop-Location }
            Start-Fsd (Join-Path $root "target\debug\fsd.exe")
        }
        if (-not (Show-Page (-not $o.noopen))) { throw "fsd doesn't answer on its REST port." }
        if ($script:Proc) {
            Write-Host "==> fsd runs until Ctrl+C"
            # A loop rather than WaitForExit, which Ctrl+C can't interrupt.
            while (-not $script:Proc.HasExited) { Start-Sleep -Milliseconds 500 }
        }
    } finally {
        Stop-Fsd
    }
}

# ── install ───────────────────────────────────────────────────────────────────

# The PC's own drives, as Ferry's fsd config has them: disks (USB ones too) and removable drives,
# not network or optical ones. One that's away is offline to fsd, and caught up when it's back.
function Get-LocalDrives {
    Get-CimInstance Win32_LogicalDisk -Filter "DriveType = 2 OR DriveType = 3" |
        ForEach-Object { "$($_.DeviceID)\" }
}

# fs's programs, extensions, a config and, with -Service, the Windows service, which needs -System:
# Windows has no per-user services.
function Invoke-Install([string[]]$list) {
    $o = Read-Options $list @{ prefix = 'value'; system = 'switch'; service = 'switch'; uninstall = 'switch' }
    if ($o.Help) { Write-Host $Usage['install']; return }
    if (($o.Rest -join ' ') -ne 'fs') { throw "install what? scripts\ferry.ps1 install fs" }
    if ($o.service -and -not $o.system) { throw "-Service needs -System too: a Windows service is for the whole computer." }
    $prefix = if ($o.prefix) { $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($o.prefix) }
        else { Get-FsPrefix ([bool]$o.system) }
    # System-wide, the data goes under ProgramData, Windows' own place for a service's.
    $dataDir = if ($o.system) { Join-Path $env:ProgramData 'fs' } else { $prefix }
    $config = Join-Path $prefix 'config.toml'
    $fsd = Join-Path $prefix 'fsd.exe'
    $extDir = Join-Path $prefix 'extensions'

    if ($o.uninstall) {
        $service = Get-CimInstance Win32_Service -Filter "Name='FsDaemon'" |
            Where-Object { $_.PathName -and $_.PathName.IndexOf($fsd, [StringComparison]::OrdinalIgnoreCase) -ge 0 }
        if (($service -or $o.system) -and -not (Test-Admin)) {
            throw "Removing the service or a system-wide install needs an administrator: run this in PowerShell as one."
        }
        if ($service) {
            Stop-Service FsDaemon -ErrorAction SilentlyContinue
            Invoke-Checked 'Removing the service' { & $fsd uninstall-service }
        }
        foreach ($path in $fsd, (Join-Path $prefix 'fs.exe'), $extDir) {
            if (-not (Test-Path -LiteralPath $path)) { continue }
            try { Remove-Item -Recurse -Force -LiteralPath $path }
            catch { throw "Couldn't remove $path. If fsd is running, stop it and run this again. ($($_.Exception.Message))" }
        }
        Write-Host "==> Removed fsd.exe, fs.exe and extensions from $prefix, and their service if there was one."
        Write-Host "==> Config and data left in place: $((@($prefix, $dataDir) | Select-Object -Unique) -join ', ')"
        return
    }

    if ($o.system -and -not (Test-Admin)) {
        throw "A system-wide install (to $prefix) needs an administrator: run this in PowerShell as one, or leave -System out to install for you alone."
    }
    $bundled = Test-Bundled
    $from = if ($bundled) { $PSScriptRoot } else { Join-Path $root 'target\release' }
    if (-not (Test-Path "$from\fsd.exe") -or -not (Test-Path "$from\fs.exe")) {
        throw "There's no fsd.exe and fs.exe in $from. Run scripts\ferry.ps1 build fs first."
    }

    Write-Host "==> Installing to $prefix"
    foreach ($dir in $prefix, "$dataDir\data", "$dataDir\logs") { New-Item -ItemType Directory -Force $dir | Out-Null }
    Copy-Changed "$from\fsd.exe" $fsd | Out-Null
    Copy-Changed "$from\fs.exe" (Join-Path $prefix 'fs.exe') | Out-Null

    $names = @()
    if ($bundled) {
        foreach ($toml in @(Get-Item "$from\extensions\*\extension.toml" -ErrorAction SilentlyContinue)) {
            $name = $toml.Directory.Name
            Copy-Extension $name (Join-Path $toml.DirectoryName "fs-ext-$name.exe") $toml.FullName $extDir | Out-Null
            $names += $name
        }
    } else {
        foreach ($crate in Get-Addons 'ext') {
            if (-not (Test-Path "$from\$crate.exe")) { continue }
            $name = $crate -replace '^fs-ext-'
            Copy-Extension $name "$from\$crate.exe" (Join-Path $root "crates\ext\$crate\extension.toml") $extDir | Out-Null
            $names += $name
        }
    }
    if ($names) {
        Write-Host "==> Installed extensions to ${extDir}: $($names -join ' ')"
        Write-Host "==> To enable them, set extensions_dir = '$extDir' above the config's first [section] and add an [extensions.NAME] section for each (USAGE.md)"
    }

    if (-not (Test-Path $config)) {
        $drives = @(Get-LocalDrives)
        if ($drives.Count -eq 0) { $drives = @($env:USERPROFILE) }
        # TOML literal strings ('...') take backslashes as they are.
        $watch = ($drives | ForEach-Object { "'$_'" }) -join ', '
        # System noise and churn, as ferry.sh leaves out of /. fsd leaves its own data and logs out
        # by itself.
        $exclude = (@(
            "$env:SystemRoot\**", "$env:SystemRoot\Temp\**", "$env:SystemDrive\`$Recycle.Bin\**",
            "$env:SystemDrive\System Volume Information\**", "$env:SystemDrive\pagefile.sys",
            "$env:SystemDrive\hiberfil.sys", "$env:SystemDrive\swapfile.sys"
        ) | ForEach-Object { "'$_'" }) -join ', '
        Write-Host "==> Writing default config to $config, indexing $($drives -join ', ')"
        @"
# fs config - written by ferry.ps1 install fs.
# It indexes every drive of the PC's own. Edit watch_paths to change that, then run:
#   fsd.exe --config "$config" validate-config

watch_paths = [$watch]
data_dir    = '$dataDir\data'
log_dir     = '$dataDir\logs'

[exclusions]
path_patterns = [$exclude]

[api]
rest_port = 7700
grpc_port = 7701
"@ | Set-Content -Path $config -Encoding UTF8
    } else {
        Write-Host "==> Config already exists at $config, leaving it untouched"
    }

    if ($o.service) {
        Write-Host "==> Registering the FsDaemon service"
        Invoke-Checked 'Registering the service' { & $fsd --config $config install-service }
        Start-Service FsDaemon
        Write-Host "==> Service started. Check with: Get-Service FsDaemon"
    } else {
        Write-Host "==> No service registered. Start fsd with: & '$fsd' --config '$config' daemon, or install again with -System -Service."
    }

    Write-Host "==> Install complete. Edit $config, then validate with:"
    Write-Host "      & '$fsd' --config '$config' validate-config"
}

# ── clean ─────────────────────────────────────────────────────────────────────

# The programs running, and the one fsd's service runs.
function Get-ProgramsInUse {
    Get-Process | ForEach-Object { $_.Path } | Where-Object { $_ }
    Get-CimInstance Win32_Service -Filter "Name='FsDaemon'" | ForEach-Object { $_.PathName }
}

# Whether one of them is in the folder $dir.
function Test-InUse([string]$dir, [string[]]$programs) {
    $prefix = $dir + [IO.Path]::DirectorySeparatorChar
    [bool]($programs | Where-Object { $_ -and $_.IndexOf($prefix, [StringComparison]::OrdinalIgnoreCase) -ge 0 })
}

# Deletes build output, only ever in the folders listed here, all in this repo.
function Invoke-Clean([string[]]$list) {
    $o = Read-Options $list @{ report = 'switch'; confirm = 'switch'; force = 'switch' }
    if ($o.Help) { Write-Host $Usage['clean']; return }
    if ($o.Rest) { throw "clean: unexpected $($o.Rest -join ' ')" }
    $modes = @('report', 'confirm', 'force' | Where-Object { $o[$_] })
    if ($modes.Count -gt 1) { throw "Pass only one of -Report, -Confirm, -Force." }
    $mode = if ($modes) { $modes[0] } else { 'confirm' }

    $inUse = Get-ProgramsInUse
    $failed = $false
    foreach ($name in 'target', 'crates\ferry-ui\target', 'web\node_modules', 'libs') {
        $dir = Join-Path $root $name
        $item = Get-Item -LiteralPath $dir -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Write-Host "${name}: a link to another folder, left alone"
            continue
        }
        $children = @(if ($item) {
            Get-ChildItem -LiteralPath $dir -Force | Where-Object { $_.Name -notin 'ferry-run', 'ferry-dev' }
        })
        if ($children.Count -eq 0) {
            Write-Host "${name}: nothing to delete"
            continue
        }
        $bytes = (Get-ChildItem -LiteralPath $dir -Recurse -File -Force -ErrorAction SilentlyContinue |
            Measure-Object -Property Length -Sum).Sum
        Write-Host ("{0}: {1:N2} GB" -f $name, ($bytes / 1GB))
        if (Test-InUse $item.FullName $inUse) {
            Write-Host "  in use by a running program or the fsd service: left alone"
            continue
        }
        if ($mode -eq 'report') { continue }
        if ($mode -eq 'confirm' -and "$(Read-Host "  Delete it? [y/N]")" -notmatch '^[Yy]$') {
            Write-Host "  kept"
            continue
        }
        $left = 0
        foreach ($child in $children) {
            try {
                if ($child.PSIsContainer) { [IO.Directory]::Delete($child.FullName, $true) } else { $child.Delete() }
            } catch {
                Write-Host "  $($child.Name): $($_.Exception.InnerException.Message)"
                $left++
            }
        }
        if ($left) { $failed = $true } else { Write-Host "  deleted" }
    }
    if ($failed) { throw "Not all of it could be deleted." }
}

# ── Commands ──────────────────────────────────────────────────────────────────

$command = if ($args.Count -gt 0) { [string]$args[0] } else { '' }
$rest = if ($args.Count -gt 1) { [string[]]$args[1..($args.Count - 1)] } else { [string[]]@() }
try {
    if ($command -in @('build', 'libs', 'run', 'clean') -and (Test-Bundled)) {
        throw "This copy of ferry.ps1 came with fs and only installs it: .\ferry.ps1 install fs"
    }
    switch ($command) {
        'build' { Invoke-Build $rest }
        'libs' { Invoke-Libs $rest }
        'run' { Invoke-Run $rest }
        'install' { Invoke-Install $rest }
        'clean' { Invoke-Clean $rest }
        { $_ -in @('', '-h', '-help', '--help', 'help') } { Write-Host $Usage['']; break }
        default { Write-Host $Usage['']; throw "ferry.ps1: no command called $command" }
    }
} catch {
    Restore-Environment
    Write-Host "error: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
} finally {
    Restore-Environment
}
