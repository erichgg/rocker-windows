# Build Rocker with nothing about this PC inside it: Rust writes source paths into a program for its
# error messages, and here they'd carry the user's name. Every build goes through this file, because a
# different setting means building everything again.
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 [-Public]      the program to install, in target\release
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 -Walk          the same with the test switch, in target\walk
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 -Small         the two test programs that draw the small windows, in target\small
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 "cargo words"  anything else, such as the tests
# Add -BuildJobs 1 to use one Cargo worker for both the app and dock builds.
#
# The program to install has no test switch (DESK_CONTROL_FAKE, which puts it on stand-in devices and another folder), and
# this file checks that before it ends. The scripts in tests\ that walk and measure the program need the switch, so they
# take the one from -Walk, which is otherwise the same build. Tests keep the switch too.
#
# A private build to install doesn't start until somebody has looked at a current picture of every page that changed since the
# installed one: tests\page_pictures.py. -Walk and -Small leave a stamp beside their programs, which says what those can draw.
# Decision (28 December 2026): no switch skips it. One look at a picture finds a moved label before a release is built, and not
# after. The public copy is left out, because it has no installed build to compare with.
# Then private-release.ps1 says what else a private build to install needs. Without that file the build refuses.
# At the end of a private release build, release-note.json goes beside the programs: the commit, the practice build that was
# tried, a SHA-256 for each program, and how the two builds differ, read from the words and the profiles they were built with.
# install.ps1 refuses programs without one. It's only written here, by a build that passed the checks itself, and not when the
# source changed while it compiled.
#
# His own build can ask another tool on this PC what the agents are working on (`jobs_command` in settings.json, which names
# a program to run). -Public leaves that out, and it's what anyone else gets.
param([string]$Cargo, [switch]$Public = $true, [switch]$Walk, [switch]$Small, [ValidateRange(1, 32)][int]$BuildJobs = 4)
$publicPackage = $true # public export switch
if ($publicPackage) { $Public = $true }
$programs = 'rocker', 'rocker-cli'  # rocker-dock, Rocker's taskbar, is built after them
if (-not $Public) { $programs = 'rocker', 'rocker-starter', 'rocker-cli' }
# Run the picture check, and end this build when it refuses. A Python that isn't there refuses too.
function Test-Pictures([string[]]$Words) {
    $global:LASTEXITCODE = 2
    & python -I -X utf8 (Join-Path $PSScriptRoot 'tests\page_pictures.py') @Words
    if ($LASTEXITCODE -ne 0) { Write-Output 'STOPPED by app\tests\page_pictures.py.'; exit $LASTEXITCODE }
}
$bins = ($programs | ForEach-Object { "--bin $_" }) -join ' '
# What cargo is asked for, for the app and for the dock. The walk build also has the small program tests\try_install.ps1 makes a
# clipboard history with.
$appWords = @{ walk = "build --profile walk $bins --example clips"; release = "build --release $bins --features released" }
$dockWords = @{ walk = @('--profile', 'walk', '--bin', 'rocker-dock'); release = @('--profile', 'release', '--bin', 'rocker-dock', '--features', 'released') }
# Not Get-FileHash, which Windows' PowerShell can't always load when a newer one started it.
function Get-Hash([string]$File) {
    $open = [IO.File]::OpenRead($File)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($open)).Replace('-', '').ToLower() } finally { $open.Dispose(); $sha.Dispose() }
}
# One of cargo's build profiles, with what it takes from the one it starts from.
function Get-BuildProfile([string]$Toml, [string]$Name) {
    $own = @{}
    $part = $null
    foreach ($line in [IO.File]::ReadAllLines($Toml)) {
        if ($line -match '^\s*\[(.+)\]\s*(?:#.*)?$') { $part = if ($Matches[1] -match "^profile\.$Name(?:\.(.+))?$") { "$($Matches[1])" } }
        elseif ($null -ne $part -and $line -match '^\s*([\w-]+)\s*=\s*(.*?)\s*(?:#.*)?$') { $own[("$part " + $Matches[1]).Trim()] = $Matches[2].Trim('"') }
    }
    $all = if ($own.inherits) { Get-BuildProfile $Toml $own.inherits } else { @{} }
    foreach ($key in $own.Keys) { if ($key -ne 'inherits') { $all[$key] = $own[$key] } }
    $all
}
function Get-Differences([string]$What, [string]$Toml, [string]$Walk, [string]$Release) {
    $one, $other = $Walk, $Release | ForEach-Object { , @($_ -split '\s+(?=--)') }
    foreach ($word in $one) { if ($word -notin $other) { "${What}: only the practice build has $word" } }
    foreach ($word in $other) { if ($word -notin $one) { "${What}: only this one has $word" } }
    $old, $new = (Get-BuildProfile $Toml 'walk'), (Get-BuildProfile $Toml 'release')
    foreach ($key in @($old.Keys) + @($new.Keys) | Sort-Object -Unique) {
        if ($old[$key] -ne $new[$key]) { "${What}: $key is $(if ($new.ContainsKey($key)) { $new[$key] } else { 'not set' }), and $(if ($old.ContainsKey($key)) { $old[$key] } else { 'not set' }) in the practice build" }
    }
}
# What's different from the commit that was checked, or was written to since. Nothing when it's all as it was.
function Get-SourceChange([string]$Commit, [datetime]$Since) {
    $repo = Split-Path $PSScriptRoot
    $head = "$(& git -C $repo rev-parse HEAD)"
    if ($LASTEXITCODE -ne 0) { return "git couldn't be asked" }
    if ($head -ne $Commit) { return "the checkout went from $Commit to $head" }
    $state = @(& git -C $repo -c core.quotepath=off status --porcelain --untracked-files=normal)
    if ($LASTEXITCODE -ne 0) { return "git couldn't be asked" }
    if ($state.Count) { return "$($state[0])".Trim() }
    # Also a file that was changed and put back while it compiled.
    foreach ($name in & git -C $repo -c core.quotepath=off ls-files) {
        if ([IO.File]::GetLastWriteTimeUtc((Join-Path $repo $name)) -gt $Since) { return "$name was written to" }
    }
}
$made = $null
$dockProfile = $null
if ($Small) { $Cargo = '' }
elseif (-not $Cargo) {
    if ($Walk) { $dockProfile = 'walk' }
    else { $dockProfile = 'release'; $made = Join-Path $PSScriptRoot 'target\release' }
    $Cargo = $appWords[$dockProfile]
}
# Before anything compiles. A build asked for in cargo's own words gets both checks too, when it could be installed: it uses the
# release profile, or it has no test switch. Tests and checks are left alone, unless they'd leave a program without the switch.
$stamped = $null
$passed = $null
$noteFile = Join-Path $PSScriptRoot 'target\release\release-note.json'
if (-not $Public) {
    $noSwitch = $Cargo -match '\breleased\b|--all-features'
    $release = $Cargo -match '(?:^|\s)(?:--release|-r|--profile[=\s]+["'']?release["'']?)(?=\s|$)'
    $makesNothing = $Cargo -match '^\s*(?:check|c|clippy|doc|d)\s[^&|]*$'
    $onlyTests = $Cargo -match '^\s*(?:test|t|bench)\s[^&|]*$'
    if (-not $makesNothing -and ($noSwitch -or ($release -and -not $onlyTests))) {
        Test-Pictures 'check'
        $needed = Join-Path $PSScriptRoot 'private-release.ps1'
        if (-not (Test-Path -LiteralPath $needed -PathType Leaf)) { Write-Output 'STOPPED: app\private-release.ps1 is missing, and a private build to install needs it.'; exit 1 }
        $started = [DateTime]::UtcNow
        $checked = "$(& git -C (Split-Path $PSScriptRoot) rev-parse HEAD)"
        $global:LASTEXITCODE = 2
        & $needed
        if ($LASTEXITCODE -ne 0) { Write-Output 'STOPPED by app\private-release.ps1. Nothing was compiled.'; exit 1 }
        # The note from the build before this one goes first, so it's never beside programs from another build.
        if (Test-Path -LiteralPath $noteFile) { Remove-Item -LiteralPath $noteFile -Force -Confirm:$false -ErrorAction Stop }
        if ($made) { $passed = @{ commit = $checked; started = $started; practice = "$(([IO.File]::ReadAllText($env:RELEASE_RECORD) | ConvertFrom-Json).candidate.build.sha256)" } }
    }
    if ($Small) { $stamped = 'app/target/small/debug' } elseif ($dockProfile -eq 'walk') { $stamped = 'app/target/walk' }
    if ($stamped) { Test-Pictures 'stamp', $stamped, '--begin' }
}
if ($Public) { $env:ROCKER_PUBLIC_BUILD = '1' }
else {
    $env:ROCKER_PUBLIC_BUILD = $null
    $Cargo += ' --features jobs'
}
# Every flag for the compiler, one to a line. Setting RUSTFLAGS takes the place of the flags in .cargo\config.toml, so a
# flag that every build needs goes in this list.
$flags = @(
    "--remap-path-prefix=$env:USERPROFILE=~"
    "--remap-path-prefix=$PSScriptRoot=app"
)
$env:RUSTFLAGS = $flags -join ' '
Set-Location $PSScriptRoot
$me = Get-Process -Id $PID
$first = $me.PriorityClass
$me.PriorityClass = 'BelowNormal'
if ($Small) {
    foreach ($one in @('mic', 'try_extras'), @('search', 'try-search')) {
        & cargo build --manifest-path (Join-Path (Split-Path $PSScriptRoot) "$($one[0])\Cargo.toml") --target-dir (Join-Path $PSScriptRoot 'target\small') --bin $one[1] -j $BuildJobs
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    $me.PriorityClass = $first
    if ($stamped) { Test-Pictures 'stamp', $stamped }
    exit 0
}
cmd /c "cargo $Cargo -j $BuildJobs 2>&1"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if ($dockProfile) {
    $dock = Join-Path (Split-Path $PSScriptRoot) 'dock'
    $argsForDock = @('build', '--manifest-path', (Join-Path $dock 'Cargo.toml')) + $dockWords[$dockProfile] + @('-j', $BuildJobs)
    & cargo @argsForDock
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Copy-Item -LiteralPath (Join-Path $dock "target\$dockProfile\rocker-dock.exe") -Destination (Join-Path $PSScriptRoot "target\$dockProfile") -Force -ErrorAction Stop
    $programs += 'rocker-dock'
}
if ($Public -and $made -and $dockProfile -eq 'release') {
    $map = Join-Path (Split-Path $PSScriptRoot) 'map'
    $beforeMap = $env:RUSTFLAGS
    try {
        $env:RUSTFLAGS = "$beforeMap --remap-path-prefix=$map=map"
        & cargo build --locked --release --manifest-path (Join-Path $map 'Cargo.toml') --target-dir (Join-Path $map 'target') --bin pc-map -j $BuildJobs
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Copy-Item -LiteralPath (Join-Path $map 'target\release\pc-map.exe') -Destination (Join-Path $made 'Rocker Map.exe') -Force -ErrorAction Stop
        $programs += 'Rocker Map'
    } finally { $env:RUSTFLAGS = $beforeMap }
}
# Only the compiler gives way to everything else. What's left takes a second, and behind another build it took a minute.
$me.PriorityClass = $first
if ($stamped) { Test-Pictures 'stamp', $stamped }
# The check: no program that gets installed may still have the switch in it.
if ($made) {
    foreach ($program in $programs) {
        $file = Join-Path $made "$program.exe"
        if ($Public -and $program -ne 'rocker-dock' -and [Diagnostics.FileVersionInfo]::GetVersionInfo($file).Comments -ne 'Rocker public build') {
            Write-Output "FAILED: $program.exe is missing the public build marker."
            exit 1
        }
        $bytes = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file))
        if ($bytes.Contains('DESK_CONTROL_FAKE') -or $bytes.Contains('DESK_DOCK_FIXTURE')) {
            Write-Output "FAILED: $program.exe still has the test switch in it, so it must not be installed."
            exit 1
        }
    }
    Write-Output 'Checked: the programs have no test switch in them.'
}
if ($passed) {
    $change = Get-SourceChange $passed.commit $passed.started
    if ($change) { Write-Output "FAILED: the source changed while this was being built: $change. There's no release note, so it can't be installed. Build it again."; exit 1 }
    $app = Split-Path $noteFile
    $hashes = [ordered]@{}
    foreach ($program in $programs) { $hashes["$program.exe"] = Get-Hash (Join-Path $app "$program.exe") }
    $note = [ordered]@{
        commit = $passed.commit; made_at = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'); practice = $passed.practice; programs = $hashes
        tried = "The practice build of this commit was tried. The programs beside this note weren't tried before they went out."
        differences = @(Get-Differences 'Rocker' (Join-Path $PSScriptRoot 'Cargo.toml') $appWords.walk $appWords.release) +
            @(Get-Differences "Rocker's taskbar" (Join-Path (Split-Path $PSScriptRoot) 'dock\Cargo.toml') ($dockWords.walk -join ' ') ($dockWords.release -join ' '))
    }
    [IO.File]::WriteAllText($noteFile, ($note | ConvertTo-Json))
    # Read back, the way the installer will.
    $global:LASTEXITCODE = 2
    & $needed -Ship $app
    if ($LASTEXITCODE -ne 0) { Remove-Item -LiteralPath $noteFile -Force -Confirm:$false; Write-Output "FAILED: the release note doesn't fit the programs."; exit 1 }
}
exit 0
