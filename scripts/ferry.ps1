#Requires -Version 5.1
<#
.SYNOPSIS
Builds and runs Ferry and fs on Windows. scripts/ferry.sh is the bash twin: change both together.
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

  run [app]        the desktop app, with fsd (-Web: and fsd's web page)
  run web          fsd's web page, with fsd
  build [app]      the app bundle
  build fs         fs alone, in a folder to install elsewhere
  build web        fsd's web page and its WebAssembly
  libs [NAME...]   pdfium, ffmpeg into libs\

COMMAND -Help for options; write them -Name or --name.
'@
    'build' = @'
usage: scripts\ferry.ps1 build [app] [-Debug] [-RebuildFsd] [-Fsd PATH] [-FsdFeatures LIST] [-Zip]

Builds the app into crates\ferry-ui\target\<profile>\bundle\Ferry, with fsd (as ferry-fsd.exe),
PDFium and ffmpeg; what's missing from libs\ is built or fetched first. PDFium and ffmpeg are hard
links to libs\, which take no more disk. When Ferry Service runs the bundle's ferry-fsd.exe and
fsd changed, it's stopped, given the new one and started again (Windows asks for an administrator).
  -Debug             debug build
  -RebuildFsd        rebuild libs\fsd (always a release build, also with -Debug) even if it's up to date
  -Fsd PATH          bundle this fsd.exe instead (or FERRY_FSD)
  -FsdFeatures LIST  fsd's features besides ipc (default http; http,grpc; none)
  -Zip               also zip the bundle
'@
    'build fs' = @'
usage: scripts\ferry.ps1 build fs [-NoRestart] [-Zip]

Builds fsd, fs and sftpd (release, via scripts\setup.ps1 build) and bundles them with
setup.ps1, a sample config and USAGE.md in target\release\bundle\fs.
  -NoRestart   leave a running target\release fsd stopped after the build
  -Zip         also zip the folder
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
usage: scripts\ferry.ps1 run [app] [-Release] [-Web] [-RebuildFsd] [-Config FILE] [-Watch DIR] [FOLDER...]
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
  -Web           also open the web page
  -RebuildFsd    build a debug fsd and run the app with it
  -Config FILE   default: FS_CONFIG, Ferry's own fsd config, else target\ferry-run\config.toml;
                 with -RebuildFsd, target\ferry-dev\config.toml
  -Watch DIR     what a new target\ferry-run or ferry-dev config watches (default: the repo)
  -NoOpen        print the page's address only
'@
}

# ── Shared ────────────────────────────────────────────────────────────────────

# Runs a program and stops the script when it fails. Its output goes to the console, not into
# what the calling function returns.
function Invoke-Checked([string]$what, [scriptblock]$run) {
    & $run | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)." }
}

# A folder with something in it (a fetch that failed can leave an empty one).
function Test-Filled([string]$dir) {
    (Test-Path $dir) -and @(Get-ChildItem -Force $dir).Count -gt 0
}

# Reads a command's options: $spec maps each name (lower case, without dashes) to 'switch' or
# 'value'; -Name, --name, --name=value and -Name value all work. What isn't an option is
# returned in .Rest; -Help and -h in .Help.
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

# fsd built into libs\fsd with these features (ipc first), when it's missing, older than its
# crates or built with others, or when $rebuild is set. Sets $script:FsdBuilt when it built.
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

# What Update-ServiceProgram runs as an administrator: stops the service, copies $from over $dest
# and starts it again, whether or not the copy worked. Exit code 1: not replaced; 2: not started.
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

# Replaces the program Ferry Service runs, in one step as an administrator, so Windows asks once
# and the service is down only for the copy.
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
    $o = Read-Options $list @{ debug = 'switch'; debugbuild = 'switch'; rebuildfsd = 'switch'; fsd = 'value'; fsdfeatures = 'value'; zip = 'switch' }
    if ($o.Help) { Write-Host $Usage['build']; return }
    if ($o.Rest) { throw "build: unexpected $($o.Rest -join ' ')" }
    $debugBuild = $o.debug -or $o.debugbuild
    $fsd = if ($o.fsd) { $o.fsd } else { $env:FERRY_FSD }
    $fsdFeatures = if ($o.ContainsKey('fsdfeatures')) { $o.fsdfeatures } else { 'http' }
    # ipc always (Ferry asks fsd over it), then the ones asked for, without repeats or spaces.
    $fsdFeatures = ((@('ipc') + ($fsdFeatures -split '[,\s]+')) |
        Where-Object { $_ -and $_ -ne 'none' } | Select-Object -Unique) -join ','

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
        if ($debugBuild) { Invoke-Checked 'Building Ferry' { cargo build } }
        else { Invoke-Checked 'Building Ferry' { cargo build --release } }
    } finally { Pop-Location }

    $out = Join-Path $appDir "target\$profileName"
    $version = (Select-String -Path (Join-Path $appDir 'Cargo.toml') -Pattern '^version = "(.*)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
    $dir = Join-Path $out 'bundle\Ferry'

    # The bundle is kept between builds: listed first (path in bundle -> source), then only
    # changed files (size or time) are copied and what it no longer gets is removed. The libraries
    # are hard links to libs\ (copies on another disk, or one without links). The programs are
    # copies: one that runs from the bundle would keep the next build from writing its own.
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
    # UnRAR's license, from the source the unrar crate compiled into the app (ferry-ext-archive):
    # its license asks that it go with the program.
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

function Build-Fs([string[]]$list) {
    $o = Read-Options $list @{ norestart = 'switch'; zip = 'switch' }
    if ($o.Help) { Write-Host $Usage['build fs']; return }
    if ($o.Rest) { throw "build fs: unexpected $($o.Rest -join ' ')" }
    $release = Join-Path $root "target\release"

    # setup.ps1 passes its options on as it got them, and "-NoRestart:$false" would come out as
    # -NoRestart and a stray "False": name the switch only when it's set.
    $setup = Join-Path $PSScriptRoot "fs\setup.ps1"
    if ($o.norestart) { Invoke-Checked 'Building fs' { & $setup build -NoRestart } }
    else { Invoke-Checked 'Building fs' { & $setup build } }

    $version = (Select-String -Path (Join-Path $root "crates\fs-daemon\Cargo.toml") -Pattern '^version = "(.*)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
    $dir = Join-Path $release "bundle\fs"
    Write-Host "==> Bundling fs $version in $dir"
    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    New-Item -ItemType Directory $dir | Out-Null
    Copy-Item "$release\fsd.exe", "$release\fs.exe" $dir
    foreach ($ext in "sftpd") {
        $to = Join-Path $dir "extensions\$ext"
        New-Item -ItemType Directory $to | Out-Null
        Copy-Item "$release\fs-ext-$ext.exe" $to
        Copy-Item (Join-Path $root "crates\ext\fs-ext-$ext\extension.toml") $to
    }
    Copy-Item (Join-Path $PSScriptRoot "fs\setup.ps1") $dir
    Copy-Item (Join-Path $PSScriptRoot "fs\config.default.toml") "$dir\config.example.toml"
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

function Build-Web([string[]]$list) {
    $o = Read-Options $list @{ notest = 'switch' }
    if ($o.Help) { Write-Host $Usage['build web']; return }
    if ($o.Rest) { throw "build web: unexpected $($o.Rest -join ' ')" }
    $web = Join-Path $root "web"
    $out = Join-Path $root "crates\fs-daemon\web"

    if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
        throw "npm isn't on the PATH: install Node.js (it comes with npm), then run this again."
    }
    # Without rustup, cargo says itself what's missing.
    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        if (-not (rustup target list --installed | Where-Object { $_ -eq "wasm32-unknown-unknown" })) {
            throw "Rust's WebAssembly target is missing: run rustup target add wasm32-unknown-unknown"
        }
    }

    Push-Location $web
    try {
        # npm install writes node_modules\.package-lock.json, so it's older than package.json only
        # when package.json changed since.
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
        # The third-party licenses PDFium is built with, in one file for the bundle, byte for
        # byte as ferry.sh joins them (some aren't UTF-8).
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
        # ffmpeg and ffprobe with the DLLs they use, all in bin; not ffplay, the docs, the headers
        # or lib (only what linking needs).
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
            # Homebrew's, for the macOS bundle only.
            'libmtp' { Write-Host "libmtp: only the macOS bundle carries it." }
            default { throw "libs: no library called $w (pdfium, ffmpeg)." }
        }
    }
}

# ── run ───────────────────────────────────────────────────────────────────────

# The fsd the commands below ask, and the one they started (stopped when they end).
$script:Config = $null
$script:Fs = $null
$script:Proc = $null

# Builds fsd's web page when a source is newer than what fsd embeds.
function Update-Web {
    $page = Join-Path $root "crates\fs-daemon\web\index.html"
    $wasm = Join-Path $root "crates\fs-daemon\web\logic.wasm"
    $sources = @("web\src", "web\scripts", "web\package.json", "web\vite.config.js",
        "crates\ferry-logic\src", "crates\ferry-logic\Cargo.toml",
        "crates\ferry-wasm\src", "crates\ferry-wasm\Cargo.toml") | ForEach-Object { Join-Path $root $_ }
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
# $watch); then fs.exe for it. With $dev, the one given or target\ferry-dev's, which has a pipe of
# its own.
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
    # Windows PowerShell turns a program's stderr, even sent to $null, into errors, which
    # 'Stop' would throw: no fsd answering is an answer here.
    $ErrorActionPreference = 'Continue'
    $out = & $script:Fs --config $script:Config config get $key 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $out) { return $null }
    $line = @($out)[0] -replace '  \(default\)$', ''
    return $line.Trim('"')
}

function Test-Running { [bool](Get-Value "data_dir") }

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
# False when it doesn't answer.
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

# Starts the fsd program on the config: Stop-Fsd stops it. With $keep, it runs in a hidden
# window of its own, logging only to its log_dir, and goes on after the command ends; Stop-Fsd
# then stops it only when it didn't start.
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
        # fsd stop saves the index first; a killed fsd loses what changed since its last snapshot.
        & $script:FsdProgram --config $script:Config stop | Out-Null
        if (-not $script:Proc.HasExited) { $script:Proc.WaitForExit(60000) | Out-Null }
    }
}

# Stops the fsd answering on the config if it's the program $built, which then starts again from
# the new build; another (Ferry's service, say) is only warned about.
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

function Run-App([string[]]$list) {
    $o = Read-Options $list @{ release = 'switch'; web = 'switch'; rebuildfsd = 'switch'; config = 'value'; watch = 'value' }
    if ($o.Help) { Write-Host $Usage['run']; return }
    $watch = if ($o.watch) { $o.watch } else { $root }
    $dev = [bool]$o.rebuildfsd

    Update-Web
    # What a debug build looks for in libs\ (a release build looks in its bundle: ferry.ps1 build).
    $fsd = if ($dev) { Join-Path $root 'target\debug\fsd.exe' } else { Build-Fsd 'ipc,http' }
    $fetch = @('pdfium', 'ffmpeg') | Where-Object { -not (Test-Filled (Join-Path $libs $_)) }
    if ($fetch) { Invoke-Libs $fetch }

    Find-Config $o.config $watch $dev
    $pipe = Select-String -Path $script:Config -Pattern '^\s*ipc_path\s*=\s*(["''])([^"'']*)' |
        Select-Object -First 1
    $ipcBefore = $env:FERRY_FSD_IPC
    try {
        # Where the app asks; unset, on the usual pipe.
        $env:FERRY_FSD_IPC = if ($pipe) {
            $path = $pipe.Matches[0].Groups[2].Value
            if ($pipe.Matches[0].Groups[1].Value -eq '"') { $path.Replace('\\', '\') } else { $path }
        }
        if ($dev) {
            # Stopped before the build, as Windows can't replace a program that runs.
            if (Test-Running) { Restart-BuiltFsd $fsd }
            if (Test-Running) { throw "another fsd runs on this config: stop it, or leave -Config out" }
            Write-Host "fsd: building it into target\debug..."
            Push-Location $root
            try { Invoke-Checked 'Building fsd' { cargo build -p fs-daemon --bin fsd } } finally { Pop-Location }
            Write-Host "==> Starting target\debug\fsd.exe; it stops when the app quits"
            Start-Fsd $fsd
        } elseif ($script:FsdBuilt -and (Test-Running)) { Restart-BuiltFsd $fsd }
        if ($dev) {
            # Started above.
        } elseif (Test-Running) {
            Write-Host "==> fsd is running on this config"
            Test-Page (Get-Url)
        } else {
            Write-Host "==> fsd isn't running on this config: starting libs\fsd\bin\fsd.exe"
            Start-Fsd $fsd $true
        }
        if ($o.web -and -not (Show-Page)) { Write-Warning "Running the app without the web page." }

        Write-Host "==> Ferry"
        Push-Location (Join-Path $root 'crates\ferry-ui')
        try {
            $folders = @($o.Rest)
            if ($o.release) { Invoke-Checked 'Ferry' { cargo run --release -- @folders } }
            else { Invoke-Checked 'Ferry' { cargo run -- @folders } }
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

# ── Commands ──────────────────────────────────────────────────────────────────

$command = if ($args.Count -gt 0) { [string]$args[0] } else { '' }
$rest = if ($args.Count -gt 1) { [string[]]$args[1..($args.Count - 1)] } else { [string[]]@() }
try {
    switch ($command) {
        'build' { Invoke-Build $rest }
        'libs' { Invoke-Libs $rest }
        'run' { Invoke-Run $rest }
        { $_ -in @('', '-h', '-help', '--help', 'help') } { Write-Host $Usage['']; break }
        default { Write-Host $Usage['']; throw "ferry.ps1: no command called $command" }
    }
} catch {
    Write-Host "error: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
}
