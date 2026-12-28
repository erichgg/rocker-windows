# Build Rocker with nothing about this PC inside it: Rust writes source paths into a program for its
# error messages, and here they'd carry the user's name. Every build goes through this file, because a
# different setting means building everything again.
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 [-Public]      the program to install, in target\release
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 -Walk          the same with the test switch, in target\walk
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\build.ps1 "cargo words"  anything else, such as the tests
# Add -BuildJobs 1 to use one Cargo worker for both the app and dock builds.
#
# The program to install has no test switch (DESK_CONTROL_FAKE, which puts it on stand-in devices and another folder), and
# this file checks that before it ends. The scripts in tests\ that walk and measure the program need the switch, so they
# take the one from -Walk, which is otherwise the same build. Tests keep the switch too.
# His own build can ask another tool on this PC what the agents are working on (`jobs_command` in settings.json, which names
# a program to run). -Public leaves that out, and it's what anyone else gets.
param([string]$Cargo, [switch]$Public = $true, [switch]$Walk, [ValidateRange(1, 32)][int]$BuildJobs = 4)
$publicPackage = $true # public export switch
if ($publicPackage) { $Public = $true }
$programs = 'rocker', 'rocker-cli'
if (-not $Public) { $programs = 'rocker', 'rocker-starter', 'rocker-cli' }
$bins = ($programs | ForEach-Object { "--bin $_" }) -join ' '
$made = $null
$dockProfile = $null
if (-not $Cargo) {
    # The walk build also has the small program tests\try_install.ps1 makes a clipboard history with.
    if ($Walk) { $Cargo = "build --profile walk $bins --example clips"; $dockProfile = 'walk' }
    else { $Cargo = "build --release $bins --features released"; $dockProfile = 'release'; $made = Join-Path $PSScriptRoot 'target\release' }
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
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
cmd /c "cargo $Cargo -j $BuildJobs 2>&1"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if ($dockProfile -and -not $Public) {
    $dock = Join-Path (Split-Path $PSScriptRoot) 'dock'
    $argsForDock = @('build', '--manifest-path', (Join-Path $dock 'Cargo.toml'), '--profile', $dockProfile, '--bin', 'rocker-dock', '-j', $BuildJobs)
    if ($made) { $argsForDock += @('--features', 'released') }
    & cargo @argsForDock
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Copy-Item -LiteralPath (Join-Path $dock "target\$dockProfile\rocker-dock.exe") -Destination (Join-Path $PSScriptRoot "target\$dockProfile") -Force -ErrorAction Stop
    $programs += 'rocker-dock'
}
# The check: no program that gets installed may still have the switch in it.
if ($made) {
    foreach ($program in $programs) {
        $file = Join-Path $made "$program.exe"
        if ($Public -and [Diagnostics.FileVersionInfo]::GetVersionInfo($file).Comments -ne 'Rocker public build') {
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
exit 0
