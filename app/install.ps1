# Install Rocker. The program goes in Program Files, where only an administrator can change it, and everything of his
# goes in a folder of his own. Windows asks once, for the part that needs an administrator.
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\install.ps1 [-NoBuild] [-Exe <file>] [-Settings <file>] [-Clipboard] [-NoStart] [-CloseAndReopen]
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\install.ps1 -Undo [-DeskControl]
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\install.ps1 -UndoSettings
#   powershell -NoProfile -ExecutionPolicy Bypass -File app\install.ps1 -Uninstall [-Everything]
#   powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\install.ps1 -DryRun -Json [any of the above]
#
# The public package installs Rocker.exe, Rocker Map.exe, rocker-cli.exe, rocker-dock.exe (the optional taskbar), the
# font licence, and this uninstaller. It leaves Desk Control and Ctrl+Shift+Esc alone. Only private installs include the starter
# and the migration below.
# Whatever this does, Windows' own taskbar is back as it was before any program that can bring it back is replaced or removed.
# The program:  %ProgramFiles%\Rocker          Rocker.exe (the window and the tray), Rocker Starter.exe (what Ctrl+Shift+Esc
#                                              runs), rocker-cli.exe (the command line), rocker-dock.exe, Font licence.txt,
#                                              Uninstall.ps1 (a copy of this file), before\ (the version before this one)
# His things:   %LOCALAPPDATA%\Rocker          settings.json, the logs, clipboard history, the search's lists, the mouse copies
# In Windows:   a task called Rocker that starts it in the tray at sign-in, a shortcut on the Desktop, a Rocker folder in
#               the Start menu with a shortcut for each tool, and one entry under Installed apps.
#
# The first install after Desk Control moves everything of his from %LOCALAPPDATA%\Programs\Desk Control into his new
# folder, takes over the old sign-in task, the old shortcuts, and Ctrl+Shift+Esc if that was switched on, and leaves the old
# program where it is as the way back. -Undo goes back one step: to the Rocker from before the last install, or to Desk
# Control when there's no earlier Rocker. -Undo -DeskControl goes all the way back whatever came between.
#
# Decision (26 Dec 2026): Windows asks once for an install, an update, an undo, or an uninstall, and never for anything that
# only touches his own folder (-Settings, -Clipboard, -UndoSettings). What runs as administrator is the first part of this
# file and nothing else. It's started with the SHA-256 of this file and of every file it copies, it checks each one on the
# copy it made inside Program Files, and it stops if one doesn't match. So a file swapped between the build and his Yes is
# never installed.
#
# -Settings adds what's in that file to his settings, so a new part can come up switched on. -Clipboard turns clipboard
# history on. If they can't be added, everything else is still installed, and it ends with 4. -Uninstall deletes what the
# program wrote about him (the day's history of the PC, clipboard history, the search's lists, the microphone's notes), and
# keeps his settings, log, and mouse copies, and any file in its folders that it didn't write, by name. -Everything deletes
# its whole folder, whatever is in it.
# -Test <folder> is only for tests\try_install.ps1: a made-up Program Files, a made-up folder of his, and a made-up
# registry key, and nobody is asked for anything. -Hold, with it, stops just before the administrator's part and writes down
# how that would have been started.
#
# For an agent, or any run with nobody at the PC. It never asks a question, no step waits without a limit, and every choice
# is a switch. Running it twice is safe: the second run finds everything in place and changes nothing.
#   -DryRun            works out what it would do, changes nothing, and says which code the real run would end with
#   -Json              prints one JSON object on the output stream and nothing else there. What's for people goes to the
#                      error stream. Folders in it are written as %ProgramFiles% and %LOCALAPPDATA%, with no user name
#   -NoStart           installs and doesn't start it in the tray
#   -Wait N            the longest it waits for the program to do one thing: --quit, --set, and the rest (60 seconds)
#   -CloseAndReopen    only after approval for this interactive update. Ask a known Rocker page to close and reopen it
#                       after success, failure, or declining Windows consent. An older build still asks you to close it.
#   -NoPrompt          nobody is there to answer Windows, so it ends with 3 and never starts Windows' question. A PowerShell
#                      started with -NonInteractive, and a run with no screen, are taken the same way
#   -PromptSeconds N   how long Windows' question may go unanswered (300). After that it ends with 3, and a late Yes does nothing
#   -BuildMinutes N    how long the build may take, when it builds (60). -NoBuild and -Exe don't build
# Started from a PowerShell that's already an administrator's, it asks nothing and all of it runs as that administrator. So
# start it that way only from a folder that only an administrator can write to, and as the person whose things they are.
#
# It ends with:
#   0  done, or it was already that way
#   1  it failed. "changed" lists what was done before it stopped, and the last line says what went wrong and what to run next
#   2  a switch or a file is wrong. Nothing was changed
#   3  a person is needed first, and nothing was changed. "needs" says for what: windows-yes (choose Yes when Windows asks),
#      close-window (close the program's window), or unmute (unmute the microphones by hand)
#   4  it's installed, but an extra part didn't go in. "skipped" says which: settings, sign-in-task, old-sign-in-task,
#      carry-over (something of his was left in Desk Control's folder), or start (it wasn't seen running)
# The JSON: schema (1: names are added, never renamed or taken away), action, exit, result (done, failed, wrong-use,
# needs-person, partly, or dry-run), needs, message, next (the line to run next), installed (version, scope, folder, data,
# console, sha256, or null when it isn't installed), changed, skipped, dry_run, would_exit, would_result, would_change,
# person (what only a person can do), and messages (every line a person would have seen).
# The administrator's part ends with codes of its own, which Stop-AfterStep below turns into the five above.
param([switch]$Uninstall, [switch]$Undo, [switch]$DeskControl, [switch]$UndoSettings, [switch]$Everything, [switch]$DryRun, [switch]$Json,
    [switch]$CloseAndReopen, [switch]$NoStart, [int]$Wait = 60, [switch]$NoPrompt, [int]$PromptSeconds = 300, [int]$BuildMinutes = 60, [switch]$NoBuild, [string]$Exe,
    [string]$Settings, [switch]$Clipboard, [switch]$EnableMic, [string]$Test, [switch]$Hold, [string]$Machine)
$ErrorActionPreference = 'Stop'
$publicPackage = $true # public export switch

# ---- what both parts go by. Nothing in here or in the administrator's part reads a file of his but the ones it's told to copy ----

function Get-Sha([string]$File) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $open = [IO.File]::OpenRead($File)
    try { [BitConverter]::ToString($sha.ComputeHash($open)).Replace('-', '') } finally { $open.Dispose(); $sha.Dispose() }
}

function Test-Administrator {
    $me = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Every place this touches. They're asked from Windows and never read from a variable, which another program could have set.
function Get-Places([string]$Root) {
    $at = @{ Test = $Root }
    if ($Root) {
        if (-not [IO.File]::Exists([IO.Path]::Combine($Root, 'made-up.txt'))) { throw "$Root isn't a made-up folder: it has no made-up.txt in it." }
        $keys = [IO.Path]::Combine($Root, 'Registry')
        $at.Files = [IO.Path]::Combine($Root, 'Program Files')
        $at.Local = [IO.Path]::Combine($Root, 'Local')
        $at.Desktop = [IO.Path]::Combine($Root, 'Desktop')
        $at.Start = [IO.Path]::Combine($Root, 'Start')
        $at.Tasks = [IO.Path]::Combine($Root, 'Tasks')
        $at.Takeover = "$keys\takeover.json"
        $at.Entry = "$keys\uninstall.json"
    } else {
        $at.Files = [Environment]::GetFolderPath('ProgramFiles')
        $at.Local = [Environment]::GetFolderPath('LocalApplicationData')
        # Asked from Windows, because OneDrive can move the Desktop.
        $at.Desktop = [Environment]::GetFolderPath('Desktop')
        $at.Start = [Environment]::GetFolderPath('Programs')
        $at.Hive = 'LocalMachine'
        $at.Takeover = 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe'
        $at.Entry = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Rocker'
    }
    $at.Programs = [IO.Path]::Combine($at.Files, 'Rocker')
    $at.Data = [IO.Path]::Combine($at.Local, 'Rocker')
    # Desk Control's two folders: its own, and the one its starter was copied to.
    $at.Was = [IO.Path]::Combine($at.Local, 'Programs\Desk Control')
    $at.WasStarter = [IO.Path]::Combine($at.Files, 'Desk Control')
    $at
}

function Open-Keys($at) { [Microsoft.Win32.RegistryKey]::OpenBaseKey($at.Hive, [Microsoft.Win32.RegistryView]::Registry64) }

function Read-StandInKey([string]$Key) {
    $values = @{}
    if ([IO.File]::Exists($Key)) {
        $stored = [IO.File]::ReadAllText($Key) | ConvertFrom-Json
        foreach ($property in $stored.PSObject.Properties) { $values[$property.Name] = $property.Value }
    }
    $values
}

function Write-StandInKey([string]$Key, [hashtable]$Values) {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Key))
    [IO.File]::WriteAllText($Key, ($Values | ConvertTo-Json -Compress))
}

function Get-Entry($at, [string]$Key, [string]$Name) {
    if ($at.Test) { return (Read-StandInKey $Key)[$Name] }
    $all = Open-Keys $at
    try {
        $one = $all.OpenSubKey($Key)
        if ($one) { try { $one.GetValue($Name) } finally { $one.Dispose() } }
    } finally { $all.Dispose() }
}

function Set-Entry($at, [string]$Key, [string]$Name, $Value, [string]$Kind = 'String') {
    if ($at.Test) {
        $values = Read-StandInKey $Key
        $values[$Name] = $Value
        Write-StandInKey $Key $values
        return
    }
    $all = Open-Keys $at
    try {
        $one = $all.CreateSubKey($Key)
        try { $one.SetValue($Name, $Value, [Microsoft.Win32.RegistryValueKind]$Kind) } finally { $one.Dispose() }
    } finally { $all.Dispose() }
}

# Windows has settings of its own under some of these, so the key only goes when nothing is left in it.
function Remove-Entry($at, [string]$Key, [string]$Name) {
    if ($at.Test) {
        $values = Read-StandInKey $Key
        $values.Remove($Name)
        if ($values.Count) { Write-StandInKey $Key $values }
        else { [IO.File]::Delete($Key) }
        return
    }
    $all = Open-Keys $at
    try {
        $one = $all.OpenSubKey($Key, $true)
        if (-not $one) { return }
        $one.DeleteValue($Name, $false)
        $empty = $one.ValueCount -eq 0 -and $one.SubKeyCount -eq 0
        $one.Dispose()
        if ($empty) { $all.DeleteSubKey($Key, $false) }
    } finally { $all.Dispose() }
}

# What Ctrl+Shift+Esc runs when it's ours: the new starter, and Desk Control's.
function Get-Starters($at) {
    @{ New = '"' + [IO.Path]::Combine($at.Programs, 'Rocker Starter.exe') + '"'; Was = '"' + [IO.Path]::Combine($at.WasStarter, 'Desk Control Starter.exe') + '"' }
}

# ---- the administrator's part. It copies the program's files and writes Windows' own entries, and that's all ----

function Test-PublicBinary([string]$File, $Fixture) {
    if (-not [IO.File]::Exists($File)) { return $false }
    $marker = 'Rocker public build'
    if ([Diagnostics.FileVersionInfo]::GetVersionInfo($File).Comments -eq $marker) { return $true }
    # Stand-in installer tests use short text files in place of Windows executables.
    return $Fixture -and (Get-Item -LiteralPath $File).Length -lt 1024 -and [IO.File]::ReadAllText($File).Contains($marker)
}

function Test-PublicFolder([string]$Folder, $Fixture) {
    if ([IO.File]::Exists((Join-Path $Folder 'Rocker Starter.exe'))) { return $false }
    $known = $false
    foreach ($name in 'Rocker.exe', 'rocker-cli.exe', 'Rocker Map.exe') {
        $file = Join-Path $Folder $name
        if (-not [IO.File]::Exists($file)) { continue }
        if ($known -and $name -eq 'Rocker Map.exe' -and [IO.FileInfo]::new($file).Length -eq 0) { continue }
        if (-not (Test-PublicBinary $file $Fixture)) { return $false }
        $known = $true
    }
    # Both editions have the same rocker-dock.exe, so what's beside it says which this is. An uninstaller counts too, because
    # an antivirus program can have taken the others away, and then this still has to be able to repair it.
    if ($known -or -not [IO.File]::Exists((Join-Path $Folder 'rocker-dock.exe'))) { return $true }
    $remove = Join-Path $Folder 'Uninstall.ps1'
    return [IO.File]::Exists($remove) -and [IO.File]::ReadAllText($remove) -match '(?m)^\$publicPackage = \$true # public export switch\r?$'
}

# Both editions shipped before the dock. A damaged install must never replace
# a working rollback set, especially the starter that Ctrl+Shift+Esc opens.
function Test-RollbackSet([string]$Folder) {
    $required = 'Rocker.exe', 'rocker-cli.exe'
    if (-not $publicPackage) { $required += 'Rocker Starter.exe' }
    foreach ($name in $required) {
        $file = [IO.FileInfo]::new((Join-Path $Folder $name))
        if (-not $file.Exists -or $file.Length -eq 0) { return $false }
    }
    if ($publicPackage) {
        # A repair of a missing companion must keep the last complete rollback set.
        # Earlier public versions shipped without Map. The fixture uses text in place of version resources.
        $main = Join-Path $Folder 'Rocker.exe'
        $version = [Diagnostics.FileVersionInfo]::GetVersionInfo($main).ProductVersion
        if ($at.Test -and [IO.FileInfo]::new($main).Length -lt 1024) {
            $version = [regex]::Match([IO.File]::ReadAllText($main), '\d+\.\d+\.\d+').Value
        }
        $map = [IO.FileInfo]::new((Join-Path $Folder 'Rocker Map.exe'))
        if ($map.Exists) {
            if (-not $map.Length -or -not (Test-PublicBinary $map.FullName $at.Test)) { return $false }
        } elseif (-not $version -or [version]$version -ge [version]'0.5.0') { return $false }
    }
    $dock = [IO.FileInfo]::new((Join-Path $Folder 'rocker-dock.exe'))
    return -not $dock.Exists -or $dock.Length -gt 0
}

function Copy-ProgramTree([string]$From, [string]$To) {
    if ([IO.File]::GetAttributes($From) -band [IO.FileAttributes]::ReparsePoint) { throw "$From isn't a plain folder." }
    [void][IO.Directory]::CreateDirectory($To)
    foreach ($one in Get-ChildItem -LiteralPath $From -Force) {
        if ($one.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$($one.FullName) isn't a plain file or folder." }
        $target = Join-Path $To $one.Name
        if ($one.PSIsContainer) { Copy-ProgramTree $one.FullName $target }
        else { [IO.File]::Copy($one.FullName, $target, $false) }
    }
}

# Everything the installer has ever put in Rocker's folder in Program Files, and in "before" in there.
$programFiles = 'Rocker.exe', 'Rocker Starter.exe', 'rocker-cli.exe', 'rocker-dock.exe', 'Font licence.txt', 'Uninstall.ps1', 'ctrl-shift-esc-was-desk-control.txt'
if ($publicPackage) { $programFiles += 'Rocker Map.exe' }

# What's in there that it didn't put there, by its place in the folder.
function Get-Others([string]$Folder) {
    foreach ($one in Get-ChildItem -LiteralPath $Folder -Force) {
        if (-not $one.PSIsContainer -and $one.Name -in $programFiles) { continue }
        if ($one.PSIsContainer -and $one.Name -eq 'before' -and -not ($one.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            foreach ($inside in Get-ChildItem -LiteralPath $one.FullName -Force) {
                if ($inside.PSIsContainer -or $inside.Name -notin $programFiles) { "before\$($inside.Name)" }
            }
        } else { $one.Name }
    }
}

function Get-Registration($at) {
    if ($at.Test -and [IO.Directory]::Exists($at.Entry)) { throw "The fixture registration path is a directory." }
    $result = [ordered]@{}
    foreach ($name in 'DisplayName', 'DisplayIcon', 'InstallLocation', 'UninstallString', 'NoModify', 'NoRepair', 'EstimatedSize', 'DisplayVersion') {
        $result[$name] = Get-Entry $at $at.Entry $name
    }
    $result
}

function Get-UninstallLine($at) {
    $shell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
    $remove = Join-Path $at.Programs 'Uninstall.ps1'
    "`"$shell`" -NoProfile -ExecutionPolicy Bypass -File `"$remove`" -Uninstall"
}

function Test-Registration($at) {
    (Get-Entry $at $at.Entry 'DisplayName') -eq 'Rocker' -and
    (Get-Entry $at $at.Entry 'InstallLocation') -eq $at.Programs -and
    (Get-Entry $at $at.Entry 'DisplayIcon') -eq (Join-Path $at.Programs 'Rocker.exe') -and
    (Get-Entry $at $at.Entry 'UninstallString') -eq (Get-UninstallLine $at)
}

function Write-Registration($at, $Values) {
    foreach ($name in $Values.Keys) {
        if ($null -eq $Values[$name]) { Remove-Entry $at $at.Entry $name; continue }
        $kind = if ($name -in 'NoModify', 'NoRepair', 'EstimatedSize') { 'DWord' } else { 'String' }
        Set-Entry $at $at.Entry $name $Values[$name] $kind
    }
}

function Invoke-Machine($at, $order) {
    $verb = $order['verb']
    if ($verb -notin 'install', 'back', 'leave', 'uninstall') { return 8 }
    if ($publicPackage -and $verb -eq 'leave') { return 8 }
    $programs = $at.Programs
    $program = Join-Path $programs 'Rocker.exe'
    $binaries = 'Rocker.exe', 'Rocker Starter.exe', 'rocker-cli.exe', 'rocker-dock.exe'
    if ($publicPackage) { $binaries = 'Rocker.exe', 'rocker-cli.exe', 'rocker-dock.exe', 'Rocker Map.exe' }
    $package = $binaries + @('Font licence.txt', 'Uninstall.ps1')
    $before = Join-Path $programs 'before'
    $markerName = 'ctrl-shift-esc-was-desk-control.txt'
    $hasPrograms = [IO.Directory]::Exists($programs)
    if ($hasPrograms -and ([IO.File]::GetAttributes($programs) -band [IO.FileAttributes]::ReparsePoint)) { return 7 }
    if ($publicPackage -and -not (Test-PublicFolder $programs $at.Test)) { return 8 }
    if ($verb -eq 'back' -and -not [IO.File]::Exists((Join-Path $before 'Rocker.exe'))) { return 6 }
    $starters = Get-Starters $at
    $debugger = if (-not $publicPackage) { Get-Entry $at $at.Takeover 'Debugger' }
    $registration = Get-Registration $at
    $nextDebugger = $debugger
    $parent = [IO.Path]::GetFullPath($at.Files).TrimEnd('\')
    $work = [IO.Path]::GetFullPath((Join-Path $parent ('.Rocker-' + [Guid]::NewGuid().ToString('N'))))
    if ([IO.Path]::GetDirectoryName($work) -ine $parent) { return 7 }
    $next = Join-Path $work 'next'
    $prior = Join-Path $work 'prior'
    $oldFiles = @()
    $others = @()
    $retired = $false; $promoted = $false; $registrationChanged = $false; $debuggerChanged = $false; $keep = $false
    try {
        if ($verb -in 'install', 'back') {
            # Check all active binaries before changing any of them. A reader may be holding one without delete sharing.
            foreach ($name in $binaries) {
                $file = Join-Path $programs $name
                if ([IO.File]::Exists($file)) {
                    $probe = [IO.File]::Open($file, 'Open', 'ReadWrite', 'None')
                    $probe.Dispose()
                }
            }
            if ($hasPrograms) { Copy-ProgramTree $programs $next }
            else { [void][IO.Directory]::CreateDirectory($next) }
            if ($verb -eq 'install') {
                $snapshot = @($binaries | Where-Object {
                    $file = Join-Path $programs $_
                    $order["from.$_"] -and (-not [IO.File]::Exists($file) -or (Get-Sha $file) -ne $order["sha.$_"])
                })
                if ($snapshot.Count -and (Test-RollbackSet $programs)) {
                    $backup = Join-Path $next 'before'
                    [void][IO.Directory]::CreateDirectory($backup)
                    foreach ($name in $package) {
                        $file = Join-Path $programs $name
                        $saved = Join-Path $backup $name
                        if ([IO.File]::Exists($file)) { [IO.File]::Copy($file, $saved, $true) } else { [IO.File]::Delete($saved) }
                    }
                }
                foreach ($name in $package) {
                    $from = $order["from.$name"]
                    if (-not $from) { continue }
                    $copy = Join-Path $next $name
                    [IO.File]::Copy($from, $copy, $true)
                    if ((Get-Sha $copy) -ne $order["sha.$name"]) { return 4 }
                }
                if (-not $publicPackage -and $debugger -ieq $starters.Was) {
                    [IO.File]::WriteAllText((Join-Path $next $markerName), "Ctrl+Shift+Esc opened Desk Control's page before Rocker was installed.`r`n")
                    $nextDebugger = $starters.New
                }
            } else {
                foreach ($name in $binaries) {
                    $saved = Join-Path $before $name
                    $file = Join-Path $next $name
                    if ([IO.File]::Exists($saved)) { [IO.File]::Copy($saved, $file, $true) } else { [IO.File]::Delete($file) }
                }
            }
            if ($verb -eq 'back') {
                # Older snapshots contain only binaries; keep their existing notices and repair script.
                foreach ($name in 'Font licence.txt', 'Uninstall.ps1') {
                    $saved = Join-Path $before $name
                    # Until 29 December 2026 it deleted everything in some of Rocker's folders, whoever's it was. This one stays in its place.
                    if ($name -eq 'Uninstall.ps1' -and [IO.File]::Exists($saved) -and -not [IO.File]::ReadAllText($saved).Contains('function Get-Others')) { continue }
                    if ([IO.File]::Exists($saved)) { [IO.File]::Copy($saved, (Join-Path $next $name), $true) }
                }
            }
            if ($verb -eq 'back' -and -not (Test-RollbackSet $next)) { return 6 }
            $stagedProgram = Join-Path $next 'Rocker.exe'
            if ($publicPackage) {
                foreach ($name in 'Rocker.exe', 'rocker-cli.exe', 'Rocker Map.exe') {
                    if ($verb -eq 'back' -and $name -eq 'Rocker Map.exe' -and -not [IO.File]::Exists((Join-Path $next $name))) { continue }
                    if (-not (Test-PublicBinary (Join-Path $next $name) $at.Test)) { return 8 }
                }
            }
            $newRegistration = [ordered]@{
                DisplayName = 'Rocker'; DisplayIcon = $program; InstallLocation = $programs; UninstallString = Get-UninstallLine $at
                NoModify = 1; NoRepair = 1; EstimatedSize = [int]((Get-Item -LiteralPath $stagedProgram).Length / 1024)
                DisplayVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo($stagedProgram).ProductVersion
            }
        } else {
            [void][IO.Directory]::CreateDirectory($work)
            $newRegistration = [ordered]@{}
            foreach ($name in $registration.Keys) { $newRegistration[$name] = $null }
            if ($verb -eq 'leave' -and $debugger -ieq $starters.New) {
                $nextDebugger = if ([IO.File]::Exists((Join-Path $programs $markerName)) -and [IO.File]::Exists($starters.Was.Trim('"'))) { $starters.Was }
            }
            if (-not $publicPackage -and $verb -eq 'uninstall' -and $debugger -in $starters.Values) { $nextDebugger = $null }
        }
        if (-not $publicPackage -and $verb -eq 'uninstall' -and [IO.Directory]::Exists($at.WasStarter)) {
            if ([IO.File]::GetAttributes($at.WasStarter) -band [IO.FileAttributes]::ReparsePoint) { return 7 }
            foreach ($name in 'Desk Control Starter.exe', 'app.txt') {
                $file = Join-Path $at.WasStarter $name
                if ([IO.File]::Exists($file)) {
                    [IO.File]::Move($file, (Join-Path $work $name))
                    $oldFiles += $name
                }
            }
        }
        if ($hasPrograms) { [IO.Directory]::Move($programs, $prior); $retired = $true }
        if ([IO.Directory]::Exists($next)) { [IO.Directory]::Move($next, $programs); $promoted = $true }
        $registrationChanged = $true
        Write-Registration $at $newRegistration
        if (-not $publicPackage -and $debugger -ine $nextDebugger) {
            $debuggerChanged = $true
            if ($nextDebugger) { Set-Entry $at $at.Takeover 'Debugger' $nextDebugger }
            else { Remove-Entry $at $at.Takeover 'Debugger' }
        }
        if ($retired -and $verb -in 'uninstall', 'leave') {
            # What somebody else put in the folder goes back where it was. This only renames, so it can be undone.
            foreach ($other in @(Get-Others $prior)) {
                $there = Join-Path $programs $other
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($there))
                [IO.Directory]::Move((Join-Path $prior $other), $there)
                $others += $other
            }
        }
        if ($at.Test -and [IO.File]::Exists((Join-Path $at.Test 'refuse-machine-commit.txt'))) { throw 'the fixture refused the final machine commit' }
    } catch {
        $keep = $true
        foreach ($other in $others) { [IO.Directory]::Move((Join-Path $programs $other), (Join-Path $prior $other)) }
        if ($promoted) { [IO.Directory]::Move($programs, $next) }
        elseif ($retired) {
            foreach ($made in (Join-Path $programs 'before'), $programs) { if ([IO.Directory]::Exists($made)) { [IO.Directory]::Delete($made) } }
        }
        if ($retired) { [IO.Directory]::Move($prior, $programs) }
        foreach ($name in $oldFiles) { [IO.File]::Move((Join-Path $work $name), (Join-Path $at.WasStarter $name)) }
        if ($registrationChanged) { Write-Registration $at $registration }
        if ($debuggerChanged) {
            if ($null -eq $debugger) { Remove-Entry $at $at.Takeover 'Debugger' }
            else { Set-Entry $at $at.Takeover 'Debugger' $debugger }
        }
        $keep = $false
        throw
    } finally {
        if (-not $keep -and [IO.Directory]::Exists($work)) {
            try { [IO.Directory]::Delete($work, $true) } catch { if ($at.Test) { Write-Verbose "Could not clear the transaction folder $work." } }
        }
    }
    if (-not $publicPackage -and $verb -eq 'uninstall' -and [IO.Directory]::Exists($at.WasStarter) -and -not [IO.Directory]::GetFileSystemEntries($at.WasStarter).Length) { [IO.Directory]::Delete($at.WasStarter) }
    return 0
}

# Both the installer and its child keep the name in use until the last one exits.
function Get-InstallLockName($Places) {
    if (-not $Places.Test) { return 'Global\Rocker.Install' }
    $path = [IO.Path]::GetFullPath($Places.Programs).ToUpperInvariant()
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return 'Local\Rocker.Test.' + [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($path))) }
    finally { $sha.Dispose() }
}

if ($Machine) {
    $code = 9
    try {
        $order = @{}
        foreach ($line in [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Machine)).Split("`n")) {
            $cut = $line.IndexOf('=')
            if ($cut -gt 0) { $order[$line.Substring(0, $cut)] = $line.Substring($cut + 1) }
        }
        # A made-up folder is never written to as administrator, and the real ones never without.
        if ([bool]$order['test'] -eq [bool](Test-Administrator)) { exit 5 }
        # He answered Windows after this script had given up waiting, and gone on as if he'd said No.
        if ($order['until'] -and [DateTime]::UtcNow.Ticks -gt [long]$order['until']) { exit 10 }
        $places = Get-Places $order['test']
        if ($order['caller']) {
            $childLock = [Threading.Mutex]::OpenExisting((Get-InstallLockName $places))
            # A new installer may have taken the name while an old prompt was up.
            $caller = [Diagnostics.Process]::GetProcessById([int]$order['caller'])
            if ($caller.StartTime.ToUniversalTime().Ticks -ne [long]$order['started']) { exit 10 }
        }
        $code = Invoke-Machine $places $order
    } catch {
        if ($order['test']) { [Console]::Out.WriteLine("the administrator's part stopped: $_") }
    }
    exit $code
}

# ---- everything else runs as him ----

$given = $PSBoundParameters
$said = New-Object Collections.ArrayList
$forPerson = New-Object Collections.ArrayList
$changed = New-Object Collections.ArrayList
$would = New-Object Collections.ArrayList
$skipped = New-Object Collections.ArrayList
# With -Json the output stream carries the one result and nothing else, so what's for people goes to the error stream.
function Say([string]$Text) {
    [void]$said.Add($Text)
    if ($Json) { [Console]::Error.WriteLine($Text) } else { [Console]::Out.WriteLine($Text) }
}
# Something only a person can do, said now and listed again at the end.
function Add-ForPerson([string]$Text) { [void]$forPerson.Add($Text); Say $Text }
function Add-Changed([string]$What) { if ($changed -notcontains $What) { [void]$changed.Add($What) } }
# An extra part that didn't go in. Everything else carries on, and the run ends with 4.
function Add-Skipped([string]$What, [string]$Text) { if ($skipped -notcontains $What) { [void]$skipped.Add($What) }; Say $Text }

try { $at = Get-Places $Test } catch {
    [Console]::Error.WriteLine("$_ Nothing was changed.")
    if ($Json) { [Console]::Out.WriteLine(([ordered]@{ schema = 1; exit = 2; result = 'wrong-use'; message = '-Test needs a made-up folder with made-up.txt in it. Nothing was changed.'; changed = @(); skipped = @() } | ConvertTo-Json -Compress)) }
    exit 2
}
# The program in a made-up folder works on made-up devices and settings, whatever the test forgot.
if ($Test) { $env:DESK_CONTROL_FAKE = $at.Data }
$name = 'Rocker'
$was = 'Desk Control'
$programs = $at.Programs
$program = Join-Path $programs "$name.exe"
$mapProgram = Join-Path $programs 'Rocker Map.exe'
$data = $at.Data
$kept = Join-Path $data 'settings.json'
# What -Undo puts back, of his. The program's own way back is beside the program.
$before = Join-Path $data 'before'
$wasProgram = Join-Path $at.Was "$was.exe"
# Desk Control's own files. Everything else in its folder is his.
$wasOwn = "$was.exe", "$was Starter.exe", 'Font licence.txt', 'before'
$exact = Join-Path $before 'desk-control-settings.json'
$wasTask = Join-Path $before 'desk-control-task.xml'
$wasLinks = @{ Desktop = Join-Path $at.Desktop "$was.lnk"; Start = Join-Path $at.Start "$was.lnk" }
# Each tool by its own name in the Start menu and in Windows' search: the name, what the program is started with, and what it
# says. The first is the window itself, with the lights and the mouse.
$tools = @(
    @('Rocker', '', 'Lights, mouse, and the tools by the clock', 0),
    @('Rocker Running Now', '--open pc', 'What every app is using', 2),
    @('Rocker Storage', '--open disk', 'What grew and what shrank', 3),
    @('Rocker Search', '--open search', 'Apps, files, settings, and sums', 4),
    @('Rocker Clipboard', '--open clipboard', 'What you copied', 5),
    @('Rocker Volume', '--open volume', 'Every app that is playing, and how loud', 6),
    @('Rocker Mic', '--open mic', 'Which apps are listening', 7)
)
if ($publicPackage) {
    $tools[0][2] = 'Windows desktop tools'
    $tools += ,@('Rocker Installed Apps', '--open apps', 'Installed programs', 0)
    $mapTools = @(
        @('Rocker Map', '', 'Open Map', 0),
        @('Rocker Library', '--library', 'Open Library', 0),
        @('Rocker Roadmap', '--roadmap', 'Open Roadmap', 0),
        @('Rocker Calendar', '--calendar', 'Open Calendar', 0)
    )
}
# What three of them were called until 28 December 2026. The window's own list has the new names.
$oldNames = [ordered]@{ 'Rocker Running Now' = 'Rocker Task Manager'; 'Rocker Storage' = 'Rocker Disk'; 'Rocker Installed Apps' = 'Rocker Apps' }
$startFolder = Join-Path $at.Start $name
$desktopLink = Join-Path $at.Desktop "$name.lnk"
$action = if ($UndoSettings) { 'undo-settings' } elseif ($Undo) { 'undo' } elseif ($Uninstall) { 'uninstall' } else { 'install' }
# Whoever started this PowerShell with -NonInteractive said nobody is there to answer anything.
$script:reopenPage = $null
$script:startedForUpdate = $false
$quiet = [bool]([Environment]::GetCommandLineArgs() | Where-Object { $_ -match '^[-/]noni' })

# In the JSON, a folder is written the way Windows names it, so a result pasted somewhere else has no user name in it.
function Hide-Name([string]$Text) {
    if (-not $Text) { return $Text }
    foreach ($pair in @($at.Files, '%ProgramFiles%'), @($at.Local, '%LOCALAPPDATA%'), @([Environment]::GetFolderPath('UserProfile'), '%USERPROFILE%')) {
        if ($pair[0]) { $Text = [regex]::Replace($Text, [regex]::Escape($pair[0]), $pair[1], 'IgnoreCase') }
    }
    $Text
}

# The line that runs this again with the same switches, but for the ones named.
function Get-Again([string[]]$Without = @()) {
    $me = $PSCommandPath
    if ($Json) {
        $near = Resolve-Path -LiteralPath $me -Relative
        if ($near -notlike '..*' -and -not [IO.Path]::IsPathRooted($near)) { $me = $near }
    }
    $line = 'powershell -NoProfile' + $(if ($quiet -and $Without -notcontains 'NonInteractive') { ' -NonInteractive' }) + " -ExecutionPolicy Bypass -File `"$me`""
    foreach ($key in $given.Keys) {
        if ('Machine', 'Hold', 'CloseAndReopen' -contains $key -or $Without -contains $key) { continue }
        $value = $given[$key]
        if ($value -is [switch]) { if ($value) { $line += " -$key" } }
        elseif ($value -is [int]) { $line += " -$key $value" }
        else { $line += " -$key `"$value`"" }
    }
    $line
}
$again = Get-Again
# For when Windows has to ask: the same, started so that it may.
$againThere = Get-Again 'NoPrompt', 'NonInteractive'

# What a dry run would do, said now and given again in the result.
function Set-Plan([string]$Text) { $script:plan = $Text; Say $Text }

# The one way out. With -Json, this prints the one thing on the output stream.
function Done([int]$Code, [string]$Text, [string]$Next, [string]$Needs) {
    if ($null -ne $script:reopenPage) {
        $page = $script:reopenPage
        $script:reopenPage = $null
        try { Restore-UpdatePage $page }
        catch {
            Add-Skipped 'open-window' "Could not reopen the previous page. $($_.Exception.Message)"
            if ($Code -eq 0) { $Code = 4; $Text = 'Rocker was updated. Open the app from the taskbar.' }
        }
    }
    if ($Text) { if ($Code -eq 3) { Add-ForPerson $Text } else { Say $Text } }
    if ($DryRun -and $script:plan) { $Text = "$($script:plan) $Text" }
    $ends = $Code
    $dry = $false
    # A dry run that could work it all out has done its job, whatever the real run would end with. 2 stays 2.
    if ($DryRun -and $Code -ne 2 -and -not $script:broke) {
        $ends = 0
        $dry = $true
        $Next = Get-Again (@('DryRun') + $(if ($Needs -eq 'windows-yes') { 'NoPrompt', 'NonInteractive' }))
        Say "That was a dry run. The real one would end with $Code."
    }
    if ($Json) {
        # Each of these is null when there's nothing to say. Left to PowerShell, nothing would be written as {}.
        $installed = $null; $needsWord = $null; $nextLine = $null; $wouldExit = $null; $wouldResult = $null; $consoleAt = $null; $dockAt = $null
        $word = @{ 0 = 'done'; 1 = 'failed'; 2 = 'wrong-use'; 3 = 'needs-person'; 4 = 'partly' }
        if ($Needs) { $needsWord = $Needs }
        if ($Next) { $nextLine = Hide-Name $Next }
        if ($DryRun) { $wouldExit = $Code; $wouldResult = $word[$Code] }
        if (Test-Path -LiteralPath $program) {
            $console = Join-Path $programs 'rocker-cli.exe'
            if (Test-Path -LiteralPath $console) { $consoleAt = Hide-Name $console }
            $dock = Join-Path $programs 'rocker-dock.exe'
            if (Test-Path -LiteralPath $dock) { $dockAt = Hide-Name $dock }
            $installed = [ordered]@{
                version = [Diagnostics.FileVersionInfo]::GetVersionInfo($program).ProductVersion; scope = 'machine'
                folder = Hide-Name $programs; data = Hide-Name $data; registered = [bool](Test-Registration $at)
                console = $consoleAt; dock = $dockAt; sha256 = Get-Sha $program
            }
            if ($publicPackage -and [IO.File]::Exists($mapProgram)) { $installed['map'] = Hide-Name $mapProgram }
        }
        $result = [ordered]@{
            schema = 1; action = $action; exit = $ends; result = $(if ($dry) { 'dry-run' } else { $word[$Code] })
            needs = $needsWord; message = Hide-Name $Text; next = $nextLine
            installed = $installed; changed = @($changed); skipped = @($skipped)
            dry_run = [bool]$DryRun; would_exit = $wouldExit; would_result = $wouldResult; would_change = @($would)
            person = @($forPerson | ForEach-Object { Hide-Name $_ }); messages = @($said | ForEach-Object { Hide-Name $_ })
        }
        [Console]::Out.WriteLine(($result | ConvertTo-Json -Compress -Depth 4))
    }
    if ($script:installLock) { $script:installLock.Dispose() }
    exit $ends
}

# Anything nobody planned for still ends the one way, with what it was and what to run.
trap {
    $script:broke = $true
    Done 1 "It stopped on something unexpected: $($_.Exception.Message) What was changed before that is listed, and the rest wasn't. Run app\tests\try_install.ps1 to see whether it's this script or this PC." $again
}

function Get-Running([string]$File) {
    if ($Test) { return }
    @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($File)) -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $File })
}

# Start the program for one thing and wait for it, but never for longer than -Wait. It gives back what the program ended
# with, or nothing when it didn't end in time. Then it's ended from here, because this script started it.
function Invoke-Program([string]$File, [string]$Words, [string]$Folder) {
    $ran = Start-Process -FilePath $File -ArgumentList $Words -WorkingDirectory $Folder -PassThru
    # Without this, Windows PowerShell forgets what the program ended with.
    $null = $ran.Handle
    if (-not $ran.WaitForExit($Wait * 1000)) {
        try { $ran.Kill() } catch { }
        return $null
    }
    $ran.ExitCode
}

# MainWindowHandle can report Winit's blank event target and can miss an editor in the same process.
function Get-InstallWindows([string]$File) {
    if ($Test) {
        $fixture = Join-Path $Test ('windows-' + [IO.Path]::GetFileNameWithoutExtension($File) + '.json')
        if ([IO.File]::Exists($fixture)) { Get-Content -LiteralPath $fixture -Raw | ConvertFrom-Json }
        return
    }
    $processes = @(Get-Running $File)
    if (-not $processes.Count) { return }
    if (-not ('RockerInstall.Windows' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

namespace RockerInstall {
    public static class Windows {
        public sealed class Window {
            public string ClassName { get; set; }
            public string Title { get; set; }
            public int Width { get; set; }
            public int Height { get; set; }
            public bool Minimized { get; set; }
            public bool TrayOwner { get; set; }
            public IntPtr Handle { get; set; }
            public uint Owner { get; set; }
        }
        [StructLayout(LayoutKind.Sequential)]
        struct Rect { public int Left, Top, Right, Bottom; }
        delegate bool Each(IntPtr window, IntPtr state);
        [DllImport("user32.dll", SetLastError = true)] static extern bool EnumWindows(Each each, IntPtr state);
        [DllImport("user32.dll", SetLastError = true)] static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")] static extern bool IsIconic(IntPtr window);
        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern int GetClassName(IntPtr window, StringBuilder name, int size);
        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
        [DllImport("user32.dll", SetLastError = true)] static extern bool GetWindowRect(IntPtr window, out Rect rect);
        [DllImport("kernel32.dll")] static extern void SetLastError(uint error);

        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string name, string title);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetProp(IntPtr window, string name);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern uint RegisterWindowMessage(string name);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr a, IntPtr b, uint flags, uint time, out IntPtr reply);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool PostMessage(IntPtr window, uint message, IntPtr a, IntPtr b);

        static bool IsMainWindow(Window item) {
            uint pid;
            if (GetWindowThreadProcessId(item.Handle, out pid) == 0 || pid != item.Owner) return false;
            // Original windows use 1. single.rs marks windows that always answer with 2.
            var marker = GetProp(item.Handle, "desk-control-main-window");
            return marker == new IntPtr(1) || marker == new IntPtr(2);
        }
        public static int Page(Window item) {
            var query = RegisterWindowMessage("desk-control-main-update-page");
            IntPtr reply;
            if (query == 0 || !IsMainWindow(item) || SendMessageTimeout(item.Handle, query, IntPtr.Zero, IntPtr.Zero,
                0x23, 500, out reply) == IntPtr.Zero || reply.ToInt64() < 1 || reply.ToInt64() > 11) return -1;
            return reply.ToInt32() - 1;
        }
        public static bool Close(Window item, int page) {
            return page >= 0 && Page(item) == page && IsMainWindow(item) && PostMessage(item.Handle, 0x10, IntPtr.Zero, IntPtr.Zero);
        }
        public static bool Reopen(uint[] owners, int page) {
            var tray = FindWindow("desk-control-main-tray", "Desk Control tray");
            var tab = RegisterWindowMessage("desk-control-main-tab");
            uint pid;
            return tray != IntPtr.Zero && tab != 0 && GetWindowThreadProcessId(tray, out pid) != 0 &&
                Array.IndexOf(owners, pid) >= 0 && PostMessage(tray, tab, new IntPtr(page), IntPtr.Zero);
        }

        public static Window[] ForProcesses(uint[] pids) {
            uint trayPid = 0;
            var tray = FindWindow("desk-control-main-tray", "Desk Control tray");
            if (tray != IntPtr.Zero) GetWindowThreadProcessId(tray, out trayPid);
            var children = new HashSet<uint>(pids);
            var windows = new List<Window>();
            Exception error = null;
            bool enumerated = EnumWindows((handle, state) => {
                try {
                    uint pid;
                    if (GetWindowThreadProcessId(handle, out pid) == 0) throw new Win32Exception();
                    if (!children.Contains(pid)) return true;
                    bool minimized = IsIconic(handle);
                    if (!IsWindowVisible(handle) && !minimized) return true;
                    var name = new StringBuilder(256);
                    var title = new StringBuilder(256);
                    Rect rect;
                    if (GetClassName(handle, name, name.Capacity) == 0 || !GetWindowRect(handle, out rect)) throw new Win32Exception();
                    SetLastError(0);
                    if (GetWindowText(handle, title, title.Capacity) == 0 && Marshal.GetLastWin32Error() != 0) throw new Win32Exception();
                    windows.Add(new Window { Handle = handle, Owner = pid, ClassName = name.ToString(), Title = title.ToString(), TrayOwner = pid == trayPid && trayPid != 0,
                        Width = rect.Right - rect.Left, Height = rect.Bottom - rect.Top, Minimized = minimized });
                    return true;
                } catch (Exception e) { error = e; return false; }
            }, IntPtr.Zero);
            if (error != null) throw error;
            if (!enumerated) throw new Win32Exception();
            return windows.ToArray();
        }
    }
}
'@
    }
    [RockerInstall.Windows]::ForProcesses([uint32[]]@($processes.Id))
}

# The page is per invocation. Never carry consent into a retry command or a later update.
function Restore-UpdatePage([int]$Page) {
    if ($Test) {
        [IO.File]::AppendAllText((Join-Path $Test 'update-window.txt'), "open $Page" + [Environment]::NewLine)
        return
    }
    if ($script:stopped -contains $program) { Start-Stopped }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $asked = $false
    do {
        if (-not $asked) {
            $running = @(Get-Running $program)
            if ($running.Count) { $asked = [RockerInstall.Windows]::Reopen([uint32[]]$running.Id, $Page) }
            elseif (-not $script:startedForUpdate) { Start-Tray $name $program }
        } else {
            foreach ($window in @(Get-InstallWindows $program)) {
                if ([RockerInstall.Windows]::Page($window) -eq $Page) { return }
            }
        }
        Start-Sleep -Milliseconds 100
    } while ($watch.Elapsed.TotalSeconds -lt 10)
    throw 'The tray did not confirm the previous page.'
}

function Request-UpdateClose($Window) {
    if ($Test) {
        if ($Window.Main -ne $true -or $null -eq $Window.Page -or $Window.Page -notin (0..10)) { return $false }
        $page = [int]$Window.Page
        [IO.File]::AppendAllText((Join-Path $Test 'update-window.txt'), "close $page" + [Environment]::NewLine)
        if (-not $Window.Stays) { [IO.File]::Delete((Join-Path $Test 'windows-Rocker.json')) }
    } else {
        $page = [RockerInstall.Windows]::Page($Window)
        if ($page -lt 0 -or -not [RockerInstall.Windows]::Close($Window, $page)) { return $false }
    }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        $remaining = @(Get-InstallWindows $program)
        if (-not ($remaining | Where-Object { $Test -or ($_.Handle -eq $Window.Handle -and $_.Owner -eq $Window.Owner) })) {
            $script:reopenPage = $page
            # The editor can still be writing settings after its window disappears.
            if ($Test -or $Window.TrayOwner -or -not (Get-Running $program | Where-Object { $_.Id -eq $Window.Owner })) {
                return $true
            }
        }
        Start-Sleep -Milliseconds 50
    } while ($watch.Elapsed.TotalSeconds -lt 5)
    return $false
}

# Only the blank event target and the installed tray's passive microphone sign can stay.
# The older sign shares a generic class. Bound that exception to its size up to 200% scaling.
function Assert-NoWindow([string]$File, [switch]$ConfirmedUpdate) {
    $short = [IO.Path]::GetFileNameWithoutExtension($File)
    try {
        $windows = @(Get-InstallWindows $File)
        foreach ($window in $windows) {
            if ($window.PSObject.Properties.Name -notcontains 'ClassName') { throw 'window details are unavailable' }
        }
    } catch {
        Start-Stopped
        Done 3 "Can't verify whether $short has an open window. Close it, then run this again. $($_.Exception.Message)" $again 'close-window'
    }
    $open = @($windows | Where-Object {
        $helper = $_.ClassName -ceq 'Winit Thread Event Target' -and $_.Title -ceq '' -and $_.Width -le 64 -and $_.Height -le 64
        $sign = $_.Title -ceq 'Rocker microphone warning' -and $_.PSObject.Properties.Name -contains 'TrayOwner' -and $_.TrayOwner -eq $true -and
            ($_.ClassName -ceq 'Rocker.MicrophoneWarning' -or ($_.ClassName -ceq 'Window Class' -and
                $_.Width -gt 0 -and $_.Height -gt 0 -and $_.Width -le 144 -and $_.Height -le 68))
        $_.Minimized -or -not ($helper -or $sign)
    })
    if ($open.Count -eq 1 -and $ConfirmedUpdate -and $CloseAndReopen -and -not $publicPackage -and
            $File -eq $program -and $action -eq 'install' -and -not ($NoPrompt -or $NoStart -or $DryRun -or $quiet -or $Hold) -and
            ($Test -or [Environment]::UserInteractive) -and (Test-Path -LiteralPath $program)) {
        if (Request-UpdateClose $open[0]) {
            # A new window, or a prompt left open during close, still stops the install.
            Assert-NoWindow $File
            return
        }
    }
    if ($open.Count) {
        Start-Stopped
        Done 3 "$short is open. Close its window, then run this again. Nothing was changed." $again 'close-window'
    }
}

# The installed dock, installed tray and verified package can each
# undo the same handover. Older builds may lack this command.
function Get-TaskbarRestorePrograms([string]$File, $Package) {
    $guards = @((Join-Path (Split-Path $File) 'rocker-dock.exe'), $File)
    if ($Package -is [hashtable]) { $guards += @($Package['rocker-dock.exe'], $Package['Rocker.exe']) }
    foreach ($guard in $guards) {
        if (-not $guard -or -not (Test-Path -LiteralPath $guard -PathType Leaf)) { continue }
        if (Test-Has $guard '--restore-taskbar') { $guard }
    }
}

# Where Rocker keeps the auto-hide setting Windows' taskbar had, until it's back: Rocker's taskbar, and the wide layout on a
# second screen. Each file is gone once Windows says the setting is.
function Get-TaskbarNotes { foreach ($note in 'taskbar-auto-hide-owed.txt', 'edge-bar-before.txt') { Join-Path $data $note } }
function Test-Notes([string[]]$Notes) { [bool]($Notes | Where-Object { Test-Path -LiteralPath $_ }) }

# End the copy in the tray.
function Stop-Tray([string]$File) {
    Assert-NoWindow $File
    $askedToQuit = $false
    if (Get-Running $File) {
        $short = [IO.Path]::GetFileNameWithoutExtension($File)
        $went = Invoke-Program $File '--quit' (Split-Path $File)
        if ($null -eq $went) { Start-Stopped; Done 1 "$short didn't answer --quit in $Wait seconds, so nothing was changed. End it from its icon by the clock, then run this again, or give it longer with -Wait." $again }
        # A Storage child can still be finishing after its owner closed the pipe.
        $remaining = @(Get-Running $File)
        if ($remaining.Count) {
            $remaining | Wait-Process -Timeout 2 -ErrorAction SilentlyContinue
            if (Get-Running $File) { Start-Stopped; Done 1 "$short is still running, so nothing was changed. Close any open window and let any Storage scan finish, then run this again." $again }
        }
        $script:stopped = @($script:stopped) + $File
        $askedToQuit = $true
    }
    # All three paths (update, undo and removal) stop here before replacing
    # either executable that can recover a power-cut marker.
    if ($File -ne $program) { return }
    $marker = Join-Path $data 'taskbar-before-dock.txt'
    $notes = Get-TaskbarNotes
    $dock = Join-Path (Split-Path $File) 'rocker-dock.exe'
    # The watcher and the bar outlive --quit. Get-Running matches the
    # installed path, so another checkout never holds up this update.
    if ($askedToQuit -or (Get-Running $dock)) {
        $grace = [Diagnostics.Stopwatch]::StartNew()
        while ($grace.ElapsedMilliseconds -lt 10000 -and
               ((Get-Running $dock) -or (Test-Path -LiteralPath $marker))) {
            Start-Sleep -Milliseconds 100
        }
    }
    if (-not $Test -and ((Test-Path -LiteralPath $marker) -or (Test-Notes $notes))) {
        $package = Get-Variable -Name files -ValueOnly -ErrorAction SilentlyContinue
        $tried = $false
        foreach ($guard in (Get-TaskbarRestorePrograms $File $package)) {
            if ($tried) { Start-Sleep -Milliseconds 250 }
            if (-not (Test-Path -LiteralPath $marker) -and -not (Test-Notes $notes)) { break }
            $null = Invoke-Program $guard ('--restore-taskbar "' + $data + '" all') $data
            $tried = $true
        }
    }
    if ((Test-Path -LiteralPath $marker) -or (Test-Notes $notes) -or (Get-Running $dock)) {
        Start-Stopped
        Done 1 "Windows' taskbar could not be restored or Rocker's taskbar is still running. The current Rocker files were kept." $again
    }
}

# The sign-in task. In a test it's a file in a made-up folder, and Windows never hears of it.
function Test-Task([string]$Task) {
    if ($Test) { return Test-Path -LiteralPath (Join-Path $at.Tasks "$Task.xml") }
    [bool](Get-ScheduledTask -TaskName $Task -TaskPath '\' -ErrorAction SilentlyContinue)
}
function Read-Task([string]$Task) {
    if ($Test) { return [IO.File]::ReadAllText((Join-Path $at.Tasks "$Task.xml")) }
    Export-ScheduledTask -TaskName $Task -TaskPath '\'
}
function Export-Task([string]$Task, [string]$File) {
    [IO.File]::WriteAllText($File, (Read-Task $Task), [Text.Encoding]::Unicode)
}
function Add-Task([string]$Task, [string]$Xml) {
    # For tests\try_install.ps1, which has to see what a task that Windows refuses ends with.
    if ($Test -and (Test-Path -LiteralPath (Join-Path $Test 'refuse-task.txt'))) { throw 'the made-up Windows refused the task' }
    if ($Test) { New-Item -ItemType Directory -Force -Path $at.Tasks | Out-Null; [IO.File]::WriteAllText((Join-Path $at.Tasks "$Task.xml"), $Xml, [Text.Encoding]::Unicode); return }
    Register-ScheduledTask -TaskName $Task -TaskPath '\' -Xml $Xml -Force | Out-Null
}
function Remove-Task([string]$Task) {
    if (-not (Test-Task $Task)) { return }
    if ($Test -and (Test-Path -LiteralPath (Join-Path $Test 'refuse-task-removal.txt')) -and
        [IO.File]::ReadAllText((Join-Path $Test 'refuse-task-removal.txt')).Trim() -eq $Task) { throw 'the made-up Windows kept the task' }
    if ($Test) { Remove-Item -LiteralPath (Join-Path $at.Tasks "$Task.xml") -Confirm:$false; return }
    Unregister-ScheduledTask -TaskName $Task -TaskPath '\' -Confirm:$false
}

function Register-RockerTask {
    $user = [Security.SecurityElement]::Escape([Security.Principal.WindowsIdentity]::GetCurrent().Name)
    $command = [Security.SecurityElement]::Escape($program)
    $description = 'Starts Rocker in the tray and restores saved lights. The switch is in Rocker, under Settings.'
    $xml = @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>$description</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>$user</UserId></LogonTrigger>
  </Triggers>
  <Principals><Principal id="Author"><UserId>$user</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>$command</Command><Arguments>--sign-in</Arguments><WorkingDirectory>$([Security.SecurityElement]::Escape($programs))</WorkingDirectory></Exec></Actions>
</Task>
"@
    Add-Task $name $xml
}

function Restore-LegacyStage($Stage) {
    [array]$moved = $Stage.moved.ToArray()
    [array]::Reverse($moved)
    foreach ($one in $moved) {
        try {
            if (Test-Path -LiteralPath $one.FullName) { throw "A different copy now exists at $($one.FullName)." }
            Move-Item -LiteralPath (Join-Path $data $one.Name) -Destination $one.FullName
        }
        catch { Add-Skipped 'carry-over' "FAILED to return $($one.Name). It is still in $data. $($_.Exception.Message)" }
    }
    if ($Stage.oldRemoved -and -not (Test-Task $was)) {
        try { Add-Task $was $Stage.oldXml }
        catch { Add-Skipped 'sign-in-task' "FAILED to put the Desk Control task back. Its backup is $wasTask. $($_.Exception.Message)" }
    }
    if ($Stage.newAdded) {
        try { Remove-Task $name }
        catch { Add-Skipped 'sign-in-task' "FAILED to remove the replacement task. $($_.Exception.Message)" }
    }
    if (-not $Stage.exactExisted -and (Test-Path -LiteralPath $exact) -and (Test-Path -LiteralPath (Join-Path $at.Was 'settings.json'))) { [IO.File]::Delete($exact) }
    if (-not $Stage.taskSaved -and (Test-Path -LiteralPath $wasTask) -and (-not $Stage.oldRemoved -or (Test-Task $was))) { [IO.File]::Delete($wasTask) }
    foreach ($folder in $before, $data) {
        if (($folder -eq $before -and $Stage.beforeExisted) -or ($folder -eq $data -and $Stage.dataExisted)) { continue }
        if ((Test-Path -LiteralPath $folder) -and -not @(Get-ChildItem -LiteralPath $folder -Force).Count) { [IO.Directory]::Delete($folder) }
    }
}

function Restore-SignInTasks($Tasks) {
    foreach ($task in $Tasks.Keys) {
        try { Add-Task $task $Tasks[$task] }
        catch { Add-Skipped 'sign-in-task' "FAILED to return the $task sign-in task. $($_.Exception.Message)" }
    }
}

# Whether he switched off starting with Windows. The sign-in task then starts nothing, whoever asks it. It's read as words,
# because ConvertFrom-Json refuses a whole file with two looks called Blue and blue.
function Test-SignInOff([string]$Task) {
    $file = Join-Path $(if ($Task -eq $was) { $at.Was } else { $data }) 'settings.json'
    try { return [IO.File]::ReadAllText($file) -cmatch '"sign_in"\s*:\s*false' } catch { return $false }
}

# Decision: Prefer the sign-in task so the tray survives the process that started the installer.
function Start-Tray([string]$Task, [string]$File) {
    if ($File -eq $program) { $script:startedForUpdate = $true }
    if (-not (Test-Path -LiteralPath $File)) { return }
    $byTask = (Test-Task $Task) -and -not (Test-SignInOff $Task)
    if ($Test) {
        # Nothing starts in a test. It can ask to be told which way it would have been.
        $asked = Join-Path $Test 'starts.txt'
        if (Test-Path -LiteralPath $asked) { [IO.File]::AppendAllText($asked, "$Task $(if ($byTask) { 'task' } else { 'tray' })`n") }
        return
    }
    if ($byTask) { Start-ScheduledTask -TaskName $Task -TaskPath '\' }
    else { Start-Process -FilePath $File -ArgumentList '--tray' -WorkingDirectory (Split-Path $File) }
}

# Whether it's seen running within -Wait. A test never starts one, so there's nothing to see.
function Test-Started([string]$File) {
    if ($Test) { return $true }
    $until = [DateTime]::UtcNow.AddSeconds($Wait)
    while ([DateTime]::UtcNow -lt $until) {
        # Seen twice, a second apart, because one that gives up at once is there for a moment too.
        if (Get-Running $File) { Start-Sleep -Seconds 1; if (Get-Running $File) { return $true } }
        Start-Sleep -Milliseconds 250
    }
    $false
}

# Whichever trays this run ended are started again, when the run ends without having put anything in their place.
function Start-Stopped {
    foreach ($one in @($script:stopped)) {
        if ($one -eq $wasProgram) { Start-Tray $was $wasProgram } elseif ($one) { Start-Tray $name $program }
    }
    $script:stopped = @()
}

# Whether this version of the program has this in it.
function Test-Has($file, $words) { [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file)).Contains($words) }

# A mute outlives the program, so before the last thing that could end it goes, the program ends it itself. Only a version
# that has the microphone writes this file.
function Clear-Mute([scriptblock]$BeforeFailure) {
    $muted = Join-Path $data 'mic-muted.txt'
    if (-not (Test-Path -LiteralPath $muted) -or @(Get-Content -LiteralPath $muted) -notcontains 'muted yes') { return }
    if ($publicPackage) {
        if ($BeforeFailure) { & $BeforeFailure }
        Start-Stopped
        Done 3 'Rocker has a microphone muted. Unmute it in Rocker before continuing.' $again 'unmute'
    }
    $went = Invoke-Program $program '--mic-let-go' $data
    if ($went -ne 0) {
        if ($BeforeFailure) { & $BeforeFailure }
        Start-Stopped
        Done 3 "Your microphones are muted, and they couldn't be unmuted$(if ($null -eq $went) { " in $Wait seconds" }), so nothing was changed. Unmute them from the microphone icon by the clock, then run this again." $again 'unmute'
    }
    Add-Changed 'microphones-unmuted'
    Say 'Your microphones were muted, and nothing would be left to unmute them with. So they are unmuted now.'
}

# A clean tray exit already restored Windows. Recover a crashed tray before removing the only
# program that knows the backup format. Keep the preference, so a cancelled install can restart it.
function Clear-WinV([scriptblock]$BeforeFailure) {
    try {
        if ($Test) {
            $fixture = Join-Path $data 'win-v-values.json'
            if (-not [IO.File]::Exists($fixture)) { return }
            $saved = ([IO.File]::ReadAllText($fixture) | ConvertFrom-Json).WinVBefore
        } else {
            $saved = [Microsoft.Win32.Registry]::GetValue('HKEY_CURRENT_USER\Software\Rocker', 'WinVBefore', $null)
        }
        if ($null -eq $saved) { return }
        if (-not [IO.File]::Exists($program) -or -not (Test-Has $program '--win-v') -or (Invoke-Program $program '--win-v restore' $data) -ne 0) {
            throw 'Rocker could not restore the saved clipboard setting.'
        }
    } catch {
        if ($BeforeFailure) { & $BeforeFailure }
        Start-Stopped
        Done 3 "Windows clipboard history needs attention. $($_.Exception.Message) See desk.log in $data." $again 'win-v'
    }
    Add-Changed 'win-v'
    Say 'Restored your Windows clipboard history setting after an interrupted session.'
}

# After the program has gone: what's still in its folder in Program Files, if anything.
function Say-ProgramsGone {
    if (-not (Test-Path -LiteralPath $programs)) { Say "Removed $programs"; return }
    Say "Removed $name from $programs, and kept what $name didn't put there: $(Join-Names @(Get-Others $programs))"
}

# The part in Program Files needs an administrator. This is asked before anything is changed, and it never starts Windows'
# question for someone who isn't there to answer it. A run that's already an administrator's has nothing to ask.
function Assert-CanBeAdministrator([string]$What) {
    if (-not $Test -and (Test-Administrator)) { return }
    if ($NoPrompt -or $quiet -or (-not $Test -and -not [Environment]::UserInteractive)) {
        $why = if ($NoPrompt) { '-NoPrompt says nobody is there' } elseif ($quiet) { 'this PowerShell was started with -NonInteractive, which says nobody is there' } else { 'this run has no screen to ask on' }
        Done 3 "Windows has to ask a person once, to $What, and $why. Nothing was changed. With someone at the PC to choose Yes, run the line in 'next'. Or run this from a PowerShell that's already an administrator's, and nothing is asked." $againThere 'windows-yes'
    }
}

# Run the administrator's part, and give back what it ended with: 0 when it's done, -1 when he said No, and -2 when nobody answered.
function Invoke-Step([string]$Verb, $Files) {
    if ($Test -and (Test-Path -LiteralPath (Join-Path $Test 'refuse-machine.txt'))) { return -1 }
    $lines = @("verb=$Verb", "test=$Test")
    # The held fixture replays its command after its parent has exited.
    if (-not ($Test -and $Hold)) {
        $lines += "caller=$PID", "started=$([Diagnostics.Process]::GetCurrentProcess().StartTime.ToUniversalTime().Ticks)"
    }
    if (-not $Test) { $lines += "until=$([DateTime]::UtcNow.AddSeconds($PromptSeconds).Ticks)" }
    foreach ($one in $Files.Keys) { $lines += "from.$one=$($Files[$one])"; $lines += "sha.$one=$(Get-Sha $Files[$one])" }
    $order = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($lines -join "`n"))
    $me = $PSCommandPath
    # This is all Windows is asked to run. It reads this file once, checks it's the one that was hashed here, and runs what it read.
    $start = @"
`$env:PSModulePath = [IO.Path]::Combine(`$PSHOME, 'Modules')
`$bytes = [IO.File]::ReadAllBytes('$($me.Replace("'", "''"))')
`$sha = [Security.Cryptography.SHA256]::Create()
if ([BitConverter]::ToString(`$sha.ComputeHash(`$bytes)).Replace('-', '') -ne '$(Get-Sha $me)') { exit 3 }
& ([scriptblock]::Create([Text.Encoding]::UTF8.GetString(`$bytes))) -Machine '$order'
exit 9
"@
    $words = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -EncodedCommand ' + [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($start))
    $shell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
    if ($Test -and $Hold) { [IO.File]::WriteAllText((Join-Path $Test 'held.txt'), $words); Done 0 'Held just before the part an administrator runs.' }
    # A made-up folder needs no administrator, and a run that already is one has nobody to ask.
    if ($Test -or (Test-Administrator)) {
        $ran = Start-Process -FilePath $shell -ArgumentList $words -PassThru -WindowStyle Hidden
        $null = $ran.Handle
        if (-not $ran.WaitForExit(($PromptSeconds + 60) * 1000)) { try { $ran.Kill() } catch { }; return 9 }
        return $ran.ExitCode
    }
    # On a thread of its own, so a question nobody answers can't hold this up for ever.
    $ask = [powershell]::Create().AddScript({
        param($shell, $words)
        try { (Start-Process -FilePath $shell -ArgumentList $words -Verb RunAs -Wait -PassThru -WindowStyle Hidden).ExitCode } catch { -1 }
    }).AddArgument($shell).AddArgument($words)
    $asking = $ask.BeginInvoke()
    if (-not $asking.AsyncWaitHandle.WaitOne([TimeSpan]::FromSeconds($PromptSeconds + 60))) { return -2 }
    [int]@($ask.EndInvoke($asking))[0]
}

# One companion alone can change. Record exactly which programs these settings came from.
function Get-ProgramSet([string]$Folder) {
    $hashes = foreach ($name in ($programFiles | Where-Object { $_ -like '*.exe' } | Sort-Object)) {
        $path = Join-Path $Folder $name
        if ([IO.File]::Exists($path)) { "$name=$(Get-Sha $path)" }
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($hashes -join '|')))).Replace('-', '') }
    finally { $sha.Dispose() }
}

function Resume-SettingsSnapshot {
    if (-not [IO.Directory]::Exists($before)) { return }
    foreach ($file in Get-ChildItem -LiteralPath $before -Filter '.rocker-*.pending.*' -File -Force) {
        if ($file.Name -cnotmatch '^\.rocker-([A-F0-9]{64})\.pending\.(json|absent)$') { continue }
        $source = $Matches[1]
        # Check the active set first. Immediately after Undo it can equal the backup.
        if ((Get-ProgramSet $programs) -eq $source) { [IO.File]::Delete($file.FullName); continue }
        if ((Get-ProgramSet (Join-Path $programs 'before')) -ne $source) {
            throw 'An interrupted upgrade left settings that match neither program version. The settings were kept.'
        }
        [IO.File]::Delete((Join-Path $before 'settings-only.json'))
        if ($file.Extension -eq '.absent') {
            [IO.File]::Delete($previousSettings)
            [IO.File]::Delete($file.FullName)
        } elseif ([IO.File]::Exists($previousSettings)) {
            [IO.File]::Replace($file.FullName, $previousSettings, [NullString]::Value)
        } else { [IO.File]::Move($file.FullName, $previousSettings) }
    }
}

# Leave the working Undo point alone until Windows has switched the programs.
function Invoke-InstallStep($Files, [bool]$SaveSettings) {
    if (-not $SaveSettings) { return Invoke-Step 'install' $Files }
    $hadFolder = [IO.Directory]::Exists($before)
    $pending = Join-Path $before ".rocker-$(Get-ProgramSet $programs).pending"
    if (Test-Path -LiteralPath $kept) { $pending += '.json' } else { $pending += '.absent' }
    if ([IO.File]::Exists($previousSettings)) {
        $probe = [IO.File]::Open($previousSettings, 'Open', 'ReadWrite', 'None')
        $probe.Dispose()
    }
    $started = $false
    $code = $null
    try {
        [void][IO.Directory]::CreateDirectory($before)
        if ($pending.EndsWith('.absent')) { [IO.File]::WriteAllText($pending, '') }
        else { [IO.File]::Copy($kept, $pending, $false) }
        $started = $true
        $code = Invoke-Step 'install' $Files
        return $code
    } finally {
        if (-not $started -or ($null -ne $code -and $code -notin 0, -2)) {
            # A failed child may have exited after the directory swap.
            if ($started) { Resume-SettingsSnapshot } else { [IO.File]::Delete($pending) }
            if (-not $hadFolder -and [IO.Directory]::Exists($before)) { Close-Folder $before }
        }
    }
}

# Why the administrator's part didn't happen, and the code this script ends with for it.
function Stop-AfterStep([int]$Code, [string]$Nothing) {
    Start-Stopped
    if ($changed -contains 'win-v') { $Nothing = 'The interrupted clipboard session was recovered.' }
    if ($changed -contains 'microphones-unmuted') { $Nothing += ' Your microphones were unmuted before Windows asked, and they still are.' }
    switch ($Code) {
        -1 { Done 3 "Windows asked, and the answer was No. $Nothing Run this again and choose Yes." $againThere 'windows-yes' }
        -2 { Done 3 "Nobody answered Windows' question in $PromptSeconds seconds. $Nothing If the question is still on screen, answering it now does nothing. Run this again with someone at the PC." $againThere 'windows-yes' }
        10 { Done 3 "Windows' question was answered too late. $Nothing Run this again and choose Yes within $PromptSeconds seconds." $againThere 'windows-yes' }
        3 { Done 1 "This script was changed between being checked and being run as administrator. $Nothing Find out what changed $PSCommandPath before running it again." }
        4 { Done 1 "A file was changed between being checked and being copied into Program Files. $Nothing Build it again with app\build.ps1, and find out what changed it, before running this again." }
        6 { Done 1 "There's no earlier version in $programs\before to go back to. $Nothing" }
        7 { Done 1 "$programs isn't a plain folder. $Nothing Look at what it is before running this again." }
        default { Done 1 "The part that runs as administrator stopped with $Code. $Nothing Run this again, and if it stops the same way, run app\tests\try_install.ps1 to see where." $again }
    }
}

# The start of a file, with a letter for each byte. One that can't be read stops here: nobody can say whose it is.
function Read-Head([string]$File) {
    $stream = [IO.File]::Open($File, 'Open', 'Read', 'ReadWrite, Delete')
    try {
        $bytes = New-Object byte[] 8192
        $count = $stream.Read($bytes, 0, $bytes.Length)
    } finally { $stream.Dispose() }
    [Text.Encoding]::GetEncoding(28591).GetString($bytes, 0, $count)
}

# Whether nothing is in it, so far as its start says: it was cut off before its first byte, or cleared before it went.
function Test-Blank([string]$Head) { -not $Head.Trim([char]0) }

# Rocker's own files are told by their name and by how they start, never by the name alone. These follow what the program
# writes: tools\src\disk\saved.rs, clipboard\src\store.rs and keep.rs, and app\src\taskbar.rs.
$scanNames = '^(latest-[a-z]\.rkl|snapshot-([a-z]-)?\d{4}-\d\d-\d\d\.txt)(\.[0-9a-f]{16}\.writing)?$'
function Test-Scan([string]$Name, [string]$Head, [string]$File) {
    # Match the format to this specific name, like disk/saved.rs. A prefix by itself proves nothing.
    $writing = $Name -cmatch '\.[0-9a-f]{16}\.writing$'
    $base = $Name -creplace '\.[0-9a-f]{16}\.writing$', ''
    if ($writing -and $Head.Length -eq 0) { return $true }
    $length = ([IO.FileInfo]$File).Length
    if ($base -cmatch '^latest-([a-z])\.rkl$') {
        $drive = $Matches[1].ToUpperInvariant()
        if ($Head.Length -lt 94 -or -not $Head.StartsWith('RKL1', [StringComparison]::Ordinal)) { return $false }
        # RKL1 has a 68-byte header. Its checksum covers the last seven little-endian numbers.
        $bytes = [Text.Encoding]::GetEncoding(28591).GetBytes($Head)
        $sum = [bigint]::Parse('14695981039346656037')
        $modulus = [bigint]::Pow(2, 64)
        for ($i = 12; $i -lt 68; $i++) {
            $sum = (($sum -bxor [bigint]$bytes[$i]) * 1099511628211) % $modulus
        }
        if ($sum -ne [bigint][BitConverter]::ToUInt64($bytes, 4)) { return $false }
        $front = [BitConverter]::ToUInt64($bytes, 36)
        $back = [BitConverter]::ToUInt64($bytes, 52)
        $text = [BitConverter]::ToUInt64($bytes, 68)
        $prefix = "== $drive" + ':\  (scanned in '
        if ($front -gt 1GB -or $back -gt 1GB -or $front + $back -gt 1GB -or $text -lt $prefix.Length -or $text -gt $front - 8) { return $false }
        $expected = 68 + $front + $back
        return ($length -eq $expected -or ($writing -and $length -lt $expected)) -and $Head.Substring(76).StartsWith($prefix, [StringComparison]::Ordinal)
    }
    if ($base -cnotmatch '^snapshot-(?:([a-z])-)?(\d{4}-\d\d-\d\d)\.txt$') { return $false }
    $drive = if ($Matches[1]) { $Matches[1].ToUpperInvariant() } else { 'C' }
    $date = $Matches[2]
    if ($Head -cnotmatch ('^== ' + $drive + ':\\  \(scanned in \d+ s, \d+ folders unread, ')) { return $false }
    if ($writing) { return $true }
    if ($length -gt 16MB) { return $false }
    $text = [IO.File]::ReadAllText($File)
    return $text -cmatch '^[^\r\n]*, smaller folders \d+\.\d GB, loose files \d+\.\d GB\)\r?\n' -and
        $text -cmatch ('\nDONE (?:' + $date + ' )?\d\d:\d\d(:\d\d)?\r?\n?\z')
}

$clipNames = '^([ab]\.(clips|new)|\d+\.clip|\d+-([ab]\.clips|\d+\.clip)\.locked|settings\.(txt|new|off))$'
function Test-Clip([string]$Name, [string]$Head) {
    if (Test-Blank $Head) { return $true }
    if ($Name -clike 'settings.*') { return $Head -cmatch '(?m)^(on|keep)=' }
    if ($Name -cmatch '\d\.clip(\.locked)?$') {
        # Which part it is, from 1 to 5, and how long that is. Nothing that's locked is shorter than 28 bytes. One that was
        # cut off before it said how long is Rocker's too.
        if ([int]$Head[0] -lt 1 -or [int]$Head[0] -gt 5) { return $false }
        return $Head.Length -lt 5 -or [int]$Head[1] -ge 28 -or [int]$Head[2] -or [int]$Head[3] -or [int]$Head[4]
    }
    # The mark is there twice, so damage to one is no matter. After both, everything copied begins the same way.
    $copied = -join [char[]](0xD5, 0x43, 0x4C, 0x9A)
    foreach ($mark in @(0, 'DCCLIPS1'), @(2048, 'DCCLIPS1'), @(4096, $copied)) {
        if ($Head.Length -ge $mark[0] + $mark[1].Length -and $Head.Substring($mark[0], $mark[1].Length) -ceq $mark[1]) { return $true }
    }
    $false
}

$squareNames = '^(off|rainbow|[0-9A-F]{6}(-[0-9A-F]{6})?)\.ico$'
function Test-Square([string]$Name, [string]$Head) {
    # A picture in five sizes.
    $start = -join [char[]](0, 0, 1, 0, 5, 0)
    (Test-Blank $Head) -or $Head.StartsWith($start, [StringComparison]::Ordinal)
}

# "a.txt, b.txt, and 3 more"
function Join-Names([string[]]$Names) {
    if ($Names.Count -gt 6) { return ($Names[0..4] -join ', ') + ", and $($Names.Count - 5) more" }
    $Names -join ', '
}

# A folder Rocker made goes only when it's empty. Otherwise what's still in it is named.
function Close-Folder([string]$Folder) {
    $rest = @(Get-ChildItem -LiteralPath $Folder -Force | ForEach-Object Name)
    if ($rest) { Say "Kept $Folder, because $name didn't make everything in it: $(Join-Names $rest)" } else { [IO.Directory]::Delete($Folder) }
}

# Takes away what Rocker wrote in one of its folders, and nothing else. $Asks gets a file's name and how it starts.
function Remove-Own([string]$Folder, [string]$What, [string]$Change, [string]$Names, [string]$Asks) {
    $gone = 0
    foreach ($one in Get-ChildItem -LiteralPath $Folder -Force -File) {
        if ($one.Name -cnotmatch $Names -or ($one.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
        try {
            if (-not (& $Asks $one.Name (Read-Head $one.FullName) $one.FullName)) { continue }
            Remove-Item -LiteralPath $one.FullName -Force -Confirm:$false
            $gone++
        } catch {
            if ($script:left -notcontains $What) { $script:left += $What }
            Say "FAILED to delete $($one.FullName). $($_.Exception.Message)"
        }
    }
    if ($gone) { Add-Changed $Change; Say "Deleted $What." }
    Close-Folder $Folder
}

# The installer's own folder of settings and shortcuts to go back to. It's the only one that writes there, by these names.
function Remove-Before {
    if (-not (Test-Path -LiteralPath $before)) { return }
    if ([IO.File]::GetAttributes($before) -band [IO.FileAttributes]::ReparsePoint) { Say "Kept $before, because it isn't a plain folder."; return }
    $own = '^(settings\.json|settings-only\.json(\.new)?|desk-control-settings\.json|desk-control-task\.xml|rocker-task\.xml|legacy-undo\.pending|\.desk-control-settings-[0-9a-f]{32}\.tmp)$'
    Get-ChildItem -LiteralPath $before -Force -File | Where-Object { $_.Name -cmatch $own } | Remove-Item -Force -Confirm:$false
    $links = Join-Path $before 'shortcuts'
    foreach ($folder in (Join-Path $links 'Desktop'), (Join-Path $links 'Start'), $links) {
        if (-not (Test-Path -LiteralPath $folder -PathType Container) -or ([IO.File]::GetAttributes($folder) -band [IO.FileAttributes]::ReparsePoint)) { continue }
        if ($folder -ne $links) { [IO.File]::Delete((Join-Path $folder "$was.lnk")) }
        if (-not @(Get-ChildItem -LiteralPath $folder -Force).Count) { [IO.Directory]::Delete($folder) }
    }
    Close-Folder $before
}

# What the program wrote about him, in this folder: the day's history of the PC, clipboard history and the key it's locked
# with, the search's lists, Storage's scans, the microphone's notes, when each app was last running, and the squares on the
# taskbar menu.
function Remove-Written([string]$Folder, [switch]$Archived) {
    if (-not (Test-Path -LiteralPath $Folder)) { return }
    if ([IO.File]::GetAttributes($Folder) -band [IO.FileAttributes]::ReparsePoint) { throw "$Folder isn't a plain folder." }
    $historyFiles = 'history.bin', 'search-names.bin', 'search-apps.json', 'search-opened.json', 'search-opened.bin', 'mic-apps.txt', 'mic-muted.txt', 'mic-extras.txt', 'opened.txt', 'opened.kept', 'last-exit', 'last-close'
    foreach ($one in Get-ChildItem -LiteralPath $Folder -Force) {
        # Move-Aside uses a GUID only when the first archive name is already taken.
        $kind = if ($Archived) { $one.Name -replace '-[0-9a-f]{32}$', '' } else { $one.Name }
        # One Search couldn't read any more is kept beside the new one, with a number.
        $kind = $kind -replace '^search-opened-damaged-\d+\.bin$', 'search-opened.bin'
        if ($kind -notin ($historyFiles + @('clips', 'storage', 'taskbar'))) { continue }
        if ($one.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$($one.FullName) isn't a plain file or folder." }
        if (-not $one.PSIsContainer -and $kind -in $historyFiles) {
            Remove-Item -LiteralPath $one.FullName -Confirm:$false
            Add-Changed 'history-deleted'
        } elseif ($one.PSIsContainer -and $kind -eq 'clips') {
            Remove-Own $one.FullName 'the clipboard history' 'clipboard-history-deleted' $clipNames 'Test-Clip'
        } elseif ($one.PSIsContainer -and $kind -eq 'storage') {
            Remove-Own $one.FullName "Storage's scans" 'history-deleted' $scanNames 'Test-Scan'
        } elseif ($one.PSIsContainer -and $kind -eq 'taskbar') {
            Remove-Own $one.FullName "the taskbar menu's squares" 'history-deleted' $squareNames 'Test-Square'
        }
    }
}

# Put the settings from before the last install back. The newer ones are kept beside them, in case he changed something since.
function Save-SettingsCopy([string]$From, [string]$To) {
    for ($i = 1; ; $i++) {
        $copy = if ($i -eq 1) { $To } else { Join-Path (Split-Path $To) "settings-newer-$i.json" }
        if (-not (Test-Path -LiteralPath $copy)) { [IO.File]::Copy($From, $copy, $false); return }
        if ((Get-Sha $copy) -eq (Get-Sha $From)) { return }
    }
}

function Restore-Settings([string]$From, [string]$To) {
    $newer = Join-Path (Split-Path $To) 'settings-newer.json'
    if (Test-Path -LiteralPath $From) {
        if ((Test-Path -LiteralPath $To) -and (Get-Sha $To) -ne (Get-Sha $From)) { Save-SettingsCopy $To $newer }
        Copy-Item -LiteralPath $From -Destination $To -Force
    } elseif (Test-Path -LiteralPath $To) {
        Save-SettingsCopy $To $newer
        Remove-Item -LiteralPath $To -Confirm:$false
    }
    Add-Changed 'settings'
}

# A version that has clipboard history has its window's title in it. One that doesn't would never clear it out.
function Archive-OrphanClips([string]$Folder, [string]$Version) {
    $clips = Join-Path $Folder 'clips'
    if ((Test-Path -LiteralPath $clips) -and -not (Test-Has $Version 'Desk Control clipboard')) {
        Move-Aside $clips 'clips'
    }
}

# What the search opened is locked with his sign-in (search\src\used.rs, which has the same words). A version from before
# the lock reads it in plain text, so going back to one unlocks it, and his list goes back with him.
function Unlock-Opened([string]$Folder, [string]$Version) {
    $locked = Join-Path $Folder 'search-opened.bin'
    if (-not (Test-Path -LiteralPath $locked) -or (Test-Has $Version 'search-opened.bin')) { return }
    $output = Join-Path $Folder 'search-opened.json'
    $pending = Join-Path $Folder ('.search-opened-' + [Guid]::NewGuid().ToString('N') + '.tmp')
    try {
        Add-Type -AssemblyName System.Security
        $plain = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($locked), [Text.Encoding]::ASCII.GetBytes('Rocker search: what was opened 1'), 'CurrentUser')
        [IO.File]::WriteAllBytes($pending, $plain)
        if (Test-Path -LiteralPath $output) {
            if ((Get-Sha $pending) -ne (Get-Sha $output)) { throw 'There is already a different search-opened.json.' }
        } else { [IO.File]::Move($pending, $output) }
        [IO.File]::Delete($locked)
    } catch {
        Add-Skipped 'search-history' "FAILED to convert the search history for the older version. Both original files were kept. $($_.Exception.Message) Resolve the conflict and run Undo again."
    } finally {
        [IO.File]::Delete($pending)
    }
}

# Keep an item that can't be returned to its original name, beside Rocker's data. The older copy remains usable as-is.
function Move-Aside([string]$From, [string]$Name) {
    $saved = Join-Path $rollbackArchive $Name
    while (Test-Path -LiteralPath $saved) {
        $unique = '-' + [Guid]::NewGuid().ToString('N')
        # A shortcut only opens while its name ends in .lnk.
        $saved = Join-Path $rollbackArchive $(if ($Name -like '*.lnk') { $Name -replace '\.lnk$', "$unique.lnk" } else { $Name + $unique })
    }
    [void][IO.Directory]::CreateDirectory($rollbackArchive)
    Move-Item -LiteralPath $From -Destination $saved
    Add-Changed 'data-moved'
    Say "Kept a separate copy in $saved."
}

# The program a shortcut starts, or nothing when there's no shortcut, it can't be read, or it opens something else.
function Get-LinkTarget([string]$File) {
    if (-not (Test-Path -LiteralPath $File -PathType Leaf)) { return '' }
    try {
        $target = [Environment]::ExpandEnvironmentVariables((New-Object -ComObject WScript.Shell).CreateShortcut($File).TargetPath)
        if ($target) { return [IO.Path]::GetFullPath($target) }
    } catch { }
    return ''
}

# Ours start our program. Any other shortcut is his, whatever it's called, and so is one that can't be read.
function Test-OurLink([string]$File, [string]$Target = $program) { (Get-LinkTarget $File) -eq [IO.Path]::GetFullPath($Target) }

# Desk Control's own, which starts the copy that was installed here.
function Test-WasLink([string]$File) { (Get-LinkTarget $File) -eq [IO.Path]::GetFullPath($wasProgram) }

function Remove-OurLinks([string[]]$Files, [string]$Target = $program) {
    foreach ($file in $Files) {
        if (Test-OurLink $file $Target) { Remove-Item -LiteralPath $file -Confirm:$false; Add-Changed 'shortcuts' }
        elseif (Test-Path -LiteralPath $file) { Say "Left $file as it is, because it doesn't open $name." }
    }
}

# An old name goes once the new one is there and opens Rocker. When a shortcut of his has the new name, ours keeps its old one.
function Remove-OldLinks {
    foreach ($new in $oldNames.Keys) {
        $old = Join-Path $startFolder "$($oldNames[$new]).lnk"
        if (-not (Test-OurLink $old)) { continue }
        if (Test-OurLink (Join-Path $startFolder "$new.lnk")) { Remove-OurLinks $old } else { Say "Kept $old, because $new is a shortcut of yours." }
    }
}

function Remove-MapLinks {
    Remove-OurLinks @($mapTools | ForEach-Object { Join-Path $startFolder "$($_[0]).lnk" }) $mapProgram
}

function Remove-Links {
    if ($publicPackage) { Remove-MapLinks }
    $all = @($tools | ForEach-Object { $_[0] }) + @($oldNames.Values)
    Remove-OurLinks (@($desktopLink) + @($all | ForEach-Object { Join-Path $startFolder "$_.lnk" }))
    if ((Test-Path -LiteralPath $startFolder) -and -not @(Get-ChildItem -LiteralPath $startFolder -Force).Count) { Remove-Item -LiteralPath $startFolder -Confirm:$false }
}

function Write-ToolLinks($Entries, [string]$Target) {
    New-Item -ItemType Directory -Force -Path $startFolder | Out-Null
    $shell = New-Object -ComObject WScript.Shell
    $leftAlone = 0
    foreach ($tool in $Entries) {
        foreach ($file in @(Join-Path $startFolder "$($tool[0]).lnk") + @(if ($tool[0] -eq $name) { $desktopLink })) {
            $fresh = -not (Test-Path -LiteralPath $file)
            if (-not $fresh -and -not (Test-OurLink $file $Target)) { Say "Left $file as it is, because it doesn't open $name."; $leftAlone++; continue }
            $link = $shell.CreateShortcut($file)
            $icon = "$Target,$($tool[3])"
            $savedIcon = $link.IconLocation -replace ',\s+(?=-?\d+$)', ','
            if ($fresh -or $link.TargetPath -ne $Target -or $link.Arguments -ne $tool[1] -or $savedIcon -ne $icon) { Add-Changed 'shortcuts' }
            $link.TargetPath = $Target
            $link.Arguments = $tool[1]
            $link.WorkingDirectory = $programs
            $link.IconLocation = $icon
            $link.Description = $tool[2]
            $link.Save()
        }
    }
    $leftAlone
}

# The last thing an install or an undo does, unless -NoStart says not to.
function Start-AtEnd([string]$Task, [string]$File) {
    if ($NoStart) { Say "$Task wasn't started, because of -NoStart. It starts $(if (-not (Test-SignInOff $Task)) { 'at the next sign-in, or ' })from the Start menu."; return }
    Start-Tray $Task $File
    if (-not (Test-Started $File)) { Add-Skipped 'start' "FAILED to see $Task running within $Wait seconds of starting it. Start it from the Start menu, and if its icon doesn't come up by the clock, desk.log in its folder says why." }
}

if (-not [Environment]::Is64BitProcess) { Done 2 'This was started from the 32-bit PowerShell, which is shown another Program Files. Nothing was changed. Run it from the 64-bit one: C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe.' }
if (@($UndoSettings, $Undo, $Uninstall) -eq $true | Select-Object -Skip 1) { Done 2 'Only one of -Undo, -UndoSettings, and -Uninstall at a time. Nothing was changed.' }
if ($Wait -lt 1 -or $PromptSeconds -lt 1 -or $BuildMinutes -lt 1) { Done 2 '-Wait, -PromptSeconds, and -BuildMinutes each need a number above 0. Nothing was changed.' }
$stopped = @()
$rollbackArchive = Join-Path $data 'rollback-data'
$legacyUndo = Join-Path $before 'legacy-undo.pending'
$previousSettings = Join-Path $before 'settings.json'
if (-not $DryRun) {
    $created = $false
    $script:installLock = [Threading.Mutex]::new($false, (Get-InstallLockName $at), [ref]$created)
    if (-not $created) { Done 1 'Another Rocker installation is in progress. Wait for it to finish and try again.' $again }
}
if ($publicPackage) {
    if ($DeskControl) { Done 2 'This package cannot restore Desk Control. Nothing was changed.' }
    if (-not (Test-PublicFolder $programs $Test)) { Done 2 'A different edition of Rocker is installed. Use its own installer to manage it. Nothing was changed.' }
    if (-not $UndoSettings -and (Get-Running $mapProgram)) {
        Done 3 'Close Rocker Map, then run this again.' $again 'close-window'
    }
}

if (-not $DryRun -and ($UndoSettings -or $Undo -or $Uninstall)) { Resume-SettingsSnapshot }

if ($UndoSettings) {
    $from = Join-Path $before 'settings-only.json'
    if (-not (Test-Path -LiteralPath $from)) { $from = Join-Path $before 'settings.json' }
    if (-not (Test-Path -LiteralPath $from)) { Done 0 "There are no earlier settings in $before, so there was nothing to put back." }
    if ($DryRun) {
        [void]$would.Add('settings')
        Done 0 "It would put $from back as $kept, keep the newer settings as settings-newer.json beside it, and start $name in the tray again. Windows wouldn't ask anything. Nothing was changed."
    }
    Stop-Tray $program
    Restore-Settings $from $kept
    Start-AtEnd $name $program
    if ($skipped.Count) { Done 4 "Your settings are back to the ones from before the last install, but $name didn't start again. See FAILED above." $again }
    Done 0 "Your settings are back to the ones from before the last install. The newer ones are in settings-newer.json, beside them."
}

if ($Undo) {
    $earlier = Join-Path $programs "before\$name.exe"
    $resumeLegacy = (Test-Path -LiteralPath $legacyUndo -PathType Leaf) -and -not (Test-Path -LiteralPath $program)
    if (-not $resumeLegacy -and -not (Test-Path -LiteralPath $program)) { Done 0 "$name isn't installed, so there was nothing to undo." }
    if ($publicPackage) {
        if (-not (Test-Path -LiteralPath $earlier)) { Done 1 'There is no earlier public Rocker build to restore. Nothing was changed.' }
        if (-not (Test-RollbackSet (Split-Path $earlier)) -or -not (Test-PublicFolder (Split-Path $earlier) $Test) -or -not (Test-PublicBinary $earlier $Test) -or -not (Test-PublicBinary (Join-Path $programs 'before\rocker-cli.exe') $Test)) {
            Done 2 'The previous files are not a complete public build. Nothing was changed.'
        }
    }
    if (-not $publicPackage -and -not $DeskControl -and -not $resumeLegacy) {
        # Missing Rocker.exe beside saved companions is a broken backup, not a request to switch to Desk Control.
        $savedFolder = Split-Path $earlier
        $savedFiles = $programFiles | Where-Object { Test-Path -LiteralPath (Join-Path $savedFolder $_) -PathType Leaf }
        if ($savedFiles -and -not (Test-RollbackSet $savedFolder)) {
            Done 2 'The previous Rocker build is incomplete. Keep the current version or install a complete build. Nothing was changed.'
        }
    }
    if (-not $publicPackage -and ($DeskControl -or -not (Test-Path -LiteralPath $earlier))) {
        # All the way back to Desk Control, as it was on the day Rocker was installed.
        if (-not (Test-Path -LiteralPath $wasProgram)) { Done 1 "There's no earlier $name in $programs\before, and no $was in $($at.Was), so there's nothing to go back to. Nothing was changed. To take $name off, run this with -Uninstall." }
        Assert-NoWindow $program
        Assert-NoWindow $wasProgram
        if ($DryRun) {
            $would.AddRange(@('program', 'ctrl-shift-esc', 'data-moved', 'settings', 'shortcuts', 'sign-in-task'))
            Set-Plan "It would go back to $was. Windows would ask once. Then: $name leaves Program Files, Ctrl+Shift+Esc goes back to what it opened before, everything in $data moves back to $($at.Was), the settings from the day $name was installed are put back, and $was's sign-in task and shortcuts come back."
        }
        if (-not $resumeLegacy) { Assert-CanBeAdministrator "take $name out of Program Files" }
        if ($DryRun) { Done 0 'Nothing was changed.' }
        if (-not $resumeLegacy) {
            [void][IO.Directory]::CreateDirectory($before)
            [IO.File]::WriteAllText($legacyUndo, 'Finish returning data to Desk Control after removing Rocker.')
        }
        $restoredTask = $false
        if (-not $resumeLegacy) {
            Stop-Tray $program
        } else { Stop-Tray $wasProgram }
        if ((Test-Path -LiteralPath $wasTask) -and -not (Test-Task $was)) {
            try { Add-Task $was ([IO.File]::ReadAllText($wasTask)); $restoredTask = $true }
            catch {
                Add-Skipped 'sign-in-task' "FAILED to put the Desk Control task back. Its backup is $wasTask. $($_.Exception.Message)"
                if ($resumeLegacy) { Remove-Task $name } else { [IO.File]::Delete($legacyUndo) }
                Start-Stopped
                Done 4 'Rollback stopped at sign-in task restoration. Run Undo again once Windows can restore the task.' $again
            }
        }
        if (-not $resumeLegacy) {
            if (-not (Test-Has $wasProgram 'mic-muted.txt')) {
                Clear-Mute { if ($restoredTask) { Remove-Task $was }; [IO.File]::Delete($legacyUndo) }
            }
            Clear-WinV { if ($restoredTask) { Remove-Task $was }; [IO.File]::Delete($legacyUndo) }
            $rockerTask = Join-Path $before 'rocker-task.xml'
            $retiredTask = Test-Task $name
            if ($retiredTask) {
                try { Export-Task $name $rockerTask; Remove-Task $name }
                catch {
                    if ($restoredTask) { Remove-Task $was }
                    [IO.File]::Delete($legacyUndo)
                    Add-Skipped 'sign-in-task' "FAILED to retire the Rocker task before removing the program. $($_.Exception.Message)"
                    Start-Stopped
                    Done 4 'Rollback stopped before removing Rocker. Run Undo again once Windows can remove its task.' $again
                }
            }
            if (-not $Test -and -not (Test-Administrator)) { Say "Windows will ask you once. It's to take $name out of Program Files." }
            $code = Invoke-Step 'leave' @{}
            if ($code -ne 0) {
                if ($retiredTask) { Add-Task $name ([IO.File]::ReadAllText($rockerTask)); [IO.File]::Delete($rockerTask) }
                if ($restoredTask) { Remove-Task $was }
                [IO.File]::Delete($legacyUndo)
                Stop-AfterStep $code 'Nothing else was changed.'
            }
            Add-Changed 'program'
            Say-ProgramsGone
            if ($retiredTask) { Add-Changed 'sign-in-task' }
        }
        if ((Test-Task $name) -or $restoredTask) { Remove-Task $name; Add-Changed 'sign-in-task' }
        # Everything of his goes back to where Desk Control looks for it.
        $legacySettings = Join-Path $at.Was 'settings.json'
        $hadLegacySettings = Test-Path -LiteralPath $legacySettings
        foreach ($one in @(Get-ChildItem -LiteralPath $data -Force | Where-Object { $_.Name -notin 'before', 'rollback-data' })) {
            try {
                $to = Join-Path $at.Was $one.Name
                if (Test-Path -LiteralPath $to) { Move-Aside $one.FullName $one.Name }
                else { Move-Item -LiteralPath $one.FullName -Destination $to; Add-Changed 'data-moved' }
            } catch { Add-Skipped 'data-moved' "FAILED to return $($one.Name): $($_.Exception.Message) Run Undo again after resolving the issue." }
        }
        if (-not $hadLegacySettings -and (Test-Path -LiteralPath $exact)) { Restore-Settings $exact $legacySettings }
        Archive-OrphanClips $at.Was $wasProgram
        Unlock-Opened $at.Was $wasProgram
        Remove-Links
        foreach ($where in 'Desktop', 'Start') {
            $set = Join-Path $before "shortcuts\$where\$was.lnk"
            if (-not (Test-Path -LiteralPath $set)) { continue }
            try {
                if (Test-Path -LiteralPath $wasLinks[$where]) { Move-Aside $wasLinks[$where] "Desk Control-$where.lnk" }
                Move-Item -LiteralPath $set -Destination $wasLinks[$where]
                Add-Changed 'shortcuts'
            } catch { Add-Skipped 'shortcuts' "FAILED to return the $where shortcut. $($_.Exception.Message)" }
        }
        Start-AtEnd $was $wasProgram
        if ($skipped.Count) { Done 4 "$was is back, but not all of it: $($skipped -join ', '). See FAILED above for what, and what to run." $again }
        try { Remove-Before } catch { Say "$before couldn't be cleared: $($_.Exception.Message)" }
        if ((Test-Path -LiteralPath $data) -and -not @(Get-ChildItem -LiteralPath $data -Force).Count) { Remove-Item -LiteralPath $data -Confirm:$false }
        Done 0 "$was is back as it was before $name was installed, with the settings it had then. If you changed any since, the newer ones are in settings-newer.json."
    }
    Assert-NoWindow $program
    if ($DryRun) {
        $would.AddRange(@('program', 'settings'))
        Set-Plan "It would go back to the $name from before the last install. Windows would ask once. Then the earlier program is put back from $programs\before, and the settings from $before."
    }
    Assert-CanBeAdministrator "put the earlier $name back in Program Files"
    if ($DryRun) { Done 0 'Nothing was changed.' }
    Stop-Tray $program
    if (-not (Test-Has $earlier 'mic-muted.txt')) { Clear-Mute }
    Clear-WinV
    if (-not $Test -and -not (Test-Administrator)) { Say "Windows will ask you once. It's to put the earlier $name back in Program Files." }
    $code = Invoke-Step 'back' @{}
    if ($code -ne 0) { Stop-AfterStep $code 'Nothing else was changed.' }
    Add-Changed 'program'
    if ($publicPackage) {
        if ([IO.File]::Exists($mapProgram)) { [void](Write-ToolLinks $mapTools $mapProgram) }
        else { Remove-MapLinks }
    }
    Restore-Settings (Join-Path $before 'settings.json') $kept
    Remove-Item -LiteralPath (Join-Path $before 'settings-only.json') -Force -ErrorAction SilentlyContinue
    Archive-OrphanClips $data $program
    Unlock-Opened $data $program
    Start-AtEnd $name $program
    if ($skipped.Count) { Done 4 "$name is back to the version from before the last install, but not all of it: $($skipped -join ', '). See FAILED above." }
    Done 0 "$name is back to the version from before the last install, with the settings it had. The newer settings are in settings-newer.json."
}

if ($Uninstall) {
    # Not $machine: PowerShell reads that as the -Machine switch, which is text, and the text "False" counts as true.
    # A folder with only somebody else's things in it is no program of Rocker's.
    $inPrograms = @(if (Test-Path -LiteralPath $programs) { Get-ChildItem -LiteralPath $programs -Force | ForEach-Object Name })
    $inFiles = [bool]($inPrograms | Where-Object { $_ -in $programFiles }) -or ((Test-Path -LiteralPath $programs) -and -not $inPrograms) -or (-not $publicPackage -and (Test-Path -LiteralPath $at.WasStarter)) -or [bool](Get-Entry $at $at.Entry 'DisplayName')
    $folders = @($data)
    $tasks = @($name)
    if (-not $publicPackage) { $folders += $at.Was; $tasks += $was }
    $his = @($folders | Where-Object { Test-Path -LiteralPath $_ })
    if (-not $inFiles -and -not $his -and -not (Test-Task $name) -and ($publicPackage -or -not (Test-Task $was))) { Done 0 "$name isn't installed, so there was nothing to uninstall." }
    Assert-NoWindow $program
    if (-not $publicPackage) { Assert-NoWindow $wasProgram }
    if ($DryRun) {
        if ($inFiles) {
            [void]$would.Add('program')
            if (-not $publicPackage) { [void]$would.Add('ctrl-shift-esc') }
        }
        $would.AddRange(@('sign-in-task', 'shortcuts', 'history-deleted', 'clipboard-history-deleted'))
        if ($Everything) { [void]$would.Add('settings-deleted') }
        $rest = if ($Everything -and -not $his) { 'and there is no folder of his to delete' } elseif ($Everything) { "and so does everything else in $($his -join ' and in '), whoever put it there: the settings, the log, the mouse copies, and any other file" } else { 'and keep his settings, log, and mouse copies (add -Everything to delete those too)' }
        $shortcut = if (-not $publicPackage) { " Ctrl+Shift+Esc opens Windows' own Task Manager again," }
        Set-Plan "It would uninstall $name. Windows would ask $(if ($inFiles) { 'once' } else { 'nothing' }). Then: $programs and its entry under Installed apps go,$shortcut the sign-in task and the shortcuts go, and so do the PC, clipboard, search, and microphone history and Storage's scans of C: in $data and its rollback archive, $rest.$(if (-not $Everything) { " Any file $name didn't make is kept, and named." })"
    }
    if ($inFiles) { Assert-CanBeAdministrator "take $name out of Program Files" }
    if ($DryRun) { Done 0 'Nothing was changed.' }
    Stop-Tray $program
    if (-not $publicPackage) { Stop-Tray $wasProgram }
    $left = @()
    $retired = [ordered]@{}
    try {
        foreach ($task in $tasks) {
            if (-not (Test-Task $task)) { continue }
            $xml = Read-Task $task
            Remove-Task $task
            $retired[$task] = $xml
        }
    } catch {
        $problem = $_.Exception.Message
        Restore-SignInTasks $retired
        Add-Skipped 'sign-in-task' "FAILED to retire the $task sign-in task. $problem"
        Start-Stopped
        Done 4 'Uninstall stopped before removing the programs. Run it again once Windows can remove the task.' $again
    }
    Clear-WinV { Restore-SignInTasks $retired }
    if (Test-Path -LiteralPath $program) {
        Clear-Mute { Restore-SignInTasks $retired }
        # In a test, his own taskbar menu isn't this copy's to take away.
        if (-not $publicPackage -and -not $Test -and (Invoke-Program $program '--no-taskbar-menu' $data) -ne 0) {
            $left += 'taskbar-menu'
            Say "FAILED to take $name's menu off the taskbar within $Wait seconds. It goes when the icon is unpinned from the taskbar."
        }
    }
    # One Yes: the program's folder, its entry under Installed apps, and Ctrl+Shift+Esc back to Windows' own Task Manager.
    if ($inFiles) {
        if (-not $Test -and -not (Test-Administrator)) { Say "Windows will ask you once. It's to take $name out of Program Files." }
        try { $code = Invoke-Step 'uninstall' @{} }
        catch { Restore-SignInTasks $retired; Start-Stopped; throw }
        if ($code -ne 0) {
            Restore-SignInTasks $retired
            if ($skipped.Count) { Start-Stopped; Done 4 'Uninstall stopped and a prior task needs attention. See the messages above.' $again }
            Stop-AfterStep $code 'Nothing was uninstalled.'
        }
        Add-Changed 'program'
        Say-ProgramsGone
    }
    $stopped = @()
    foreach ($task in $retired.Keys) { Add-Changed 'sign-in-task'; Say "Removed the sign-in task $task." }
    Remove-Links
    if (-not $publicPackage) {
        foreach ($file in $wasLinks.Values) { if (Test-WasLink $file) { Remove-Item -LiteralPath $file -Confirm:$false; Add-Changed 'shortcuts' } }
        # Desk Control's program, which was kept as the way back.
        foreach ($file in "$was.exe", "$was Starter.exe", 'Font licence.txt', "before\$was.exe", "before\$was Starter.exe", 'before\settings.json') {
            $old = Join-Path $at.Was $file
            if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Confirm:$false; Add-Changed 'program' }
        }
        $wasBefore = Join-Path $at.Was 'before'
        if ((Test-Path -LiteralPath $wasBefore) -and -not @(Get-ChildItem -LiteralPath $wasBefore -Force).Count) { Remove-Item -LiteralPath $wasBefore -Confirm:$false }
    }
    Remove-Written $rollbackArchive -Archived
    if ((Test-Path -LiteralPath $rollbackArchive) -and -not @(Get-ChildItem -LiteralPath $rollbackArchive -Force).Count) { [IO.Directory]::Delete($rollbackArchive) }
    foreach ($folder in $his) {
        Remove-Written $folder
        if ($folder -eq $data) { Remove-Before }
        if (-not @(Get-ChildItem -LiteralPath $folder -Force).Count) { Remove-Item -LiteralPath $folder -Confirm:$false; continue }
        # The rest is his: settings, the log, and the copies of the mouse's memory.
        if ($Everything) {
            Remove-Item -LiteralPath $folder -Recurse -Force -Confirm:$false
            Add-Changed 'settings-deleted'
            Say "Deleted $folder, with your settings, log, mouse copies, and everything else in it"
        } else {
            Say "Kept your settings, log, and mouse copies in $folder. To delete those too, run this again with -Uninstall -Everything."
        }
    }
    if ($left) { Done 1 "$name is uninstalled, but this is left: $($left -join ', '). See FAILED above." }
    Done 0 "$name is uninstalled."
}

# ---- install, or update ----

if (-not $Exe) {
    $Exe = Join-Path $PSScriptRoot 'target\release\rocker.exe'
    if (-not $NoBuild -and -not $DryRun) {
        Say "Building it. The first time takes about ten minutes, and it's given $BuildMinutes."
        $log = Join-Path ([IO.Path]::GetTempPath()) "rocker-build-$PID.txt"
        $shell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
        $buildArgs = "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$(Join-Path $PSScriptRoot 'build.ps1')`""
        if ($publicPackage) { $buildArgs += ' -Public' }
        $build = Start-Process -FilePath $shell -ArgumentList $buildArgs -PassThru -WindowStyle Hidden -RedirectStandardOutput $log
        $null = $build.Handle
        $ended = $build.WaitForExit($BuildMinutes * 60000)
        # The build and everything it started are this script's own, so they end with it.
        if (-not $ended) { & (Join-Path ([Environment]::SystemDirectory) 'taskkill.exe') /T /F /PID $build.Id 2>&1 | Out-Null }
        $end = @(Get-Content -LiteralPath $log -ErrorAction SilentlyContinue | Select-Object -Last 12)
        Remove-Item -LiteralPath $log -Confirm:$false -ErrorAction SilentlyContinue
        if (-not $ended) { Done 1 "The build wasn't done in $BuildMinutes minutes, so it was stopped and nothing was installed. Run app\build.ps1 by itself, then this with -NoBuild." (Get-Again) }
        if ($build.ExitCode -ne 0) { $end | ForEach-Object { Say "$_" }; Done 1 'The build failed, so nothing was installed. The lines above are the end of what it said. Run app\build.ps1 by itself to see all of it.' }
    }
}
if (-not (Test-Path -LiteralPath $Exe)) { Done 2 "There's no program at $Exe, so nothing was installed. Build it with app\build.ps1, or name another with -Exe." }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
if ($publicPackage -and -not (Test-PublicBinary $Exe $Test)) { Done 2 'Use the public Rocker build. Nothing was installed.' }
# The test switch puts the program on made-up devices and another folder. It belongs in a test and nowhere else.
$switch = Test-Has $Exe 'DESK_CONTROL_FAKE'
if ($Test -and -not $switch) { Done 2 "A made-up install needs a build with the test switch in it, or it would reach the real devices. Nothing was changed. Build one with app\build.ps1 -Walk, and name it with -Exe." }
if (-not $Test -and $switch) { Done 2 "$Exe still has the test switch in it, so it isn't installed. Nothing was changed. Build it with app\build.ps1 and no words after it, and install that." }
if ($Settings -and -not (Test-Path -LiteralPath $Settings)) { Done 2 "There are no settings at $Settings, so nothing was installed. Name a file that's there, or leave -Settings out." }

# What goes into Program Files: the name it has there, and the file it's copied from.
$files = @{ 'Rocker.exe' = $Exe; 'Uninstall.ps1' = $PSCommandPath }
$companions = @('Rocker Starter.exe', 'rocker-starter.exe'), @('rocker-cli.exe', 'rocker-cli.exe'), @('rocker-dock.exe', 'rocker-dock.exe')
if ($publicPackage) { $companions += ,@('Rocker Map.exe', 'Rocker Map.exe') }
foreach ($pair in $companions) {
    if ($publicPackage -and $pair[0] -eq 'Rocker Starter.exe') { continue }
    $built = Join-Path (Split-Path $Exe) $pair[1]
    if (Test-Path -LiteralPath $built) { $files[$pair[0]] = $built }
    elseif ($pair[0] -eq 'Rocker Map.exe') { Done 2 'Rocker Map.exe is missing. Use the complete public package. Nothing was installed.' }
    elseif ((Test-Path -LiteralPath $program) -and (Get-Sha $program) -ne (Get-Sha $Exe)) { Done 2 "There's no $($pair[1]) beside the changed main program. Use the complete build for an update. Nothing was installed." }
    elseif (-not (Test-Path -LiteralPath (Join-Path $programs $pair[0]))) { Done 2 "There's no $($pair[1]) beside $Exe, so nothing was installed. Run app\build.ps1 to build the complete package." }
    $source = if ($files.ContainsKey($pair[0])) { $files[$pair[0]] } else { Join-Path $programs $pair[0] }
    if ($publicPackage -and $pair[0] -in 'rocker-cli.exe', 'Rocker Map.exe' -and -not (Test-PublicBinary $source $Test)) { Done 2 "Use the public $($pair[0]). Nothing was installed." }
    $marker = if ($pair[0] -eq 'rocker-dock.exe') { 'DESK_DOCK_FIXTURE' } else { 'DESK_CONTROL_FAKE' }
    if ([bool](Test-Has $source $marker) -ne [bool]$Test) { Done 2 "The test setting for $($pair[1]) differs from the main program. Use all companions from the same build." }
}
$licence = Join-Path $PSScriptRoot 'brand\font\OFL.txt'
if (-not (Test-Path -LiteralPath $licence -PathType Leaf) -or (Get-Item -LiteralPath $licence).Length -eq 0) {
    Done 2 'The font licence is missing or empty. Restore brand\font\OFL.txt from the Rocker source and try again. Nothing was installed.'
}
$files['Font licence.txt'] = $licence

$same = $true
foreach ($one in @($files.Keys)) {
    $there = Join-Path $programs $one
    if (-not (Test-Path -LiteralPath $there) -or (Get-Sha $there) -ne (Get-Sha $files[$one])) { $same = $false }
}
# The programs that aren't in Program Files yet.
$fresh = @($files.Keys | Where-Object { $_ -like '*.exe' -and (-not (Test-Path -LiteralPath (Join-Path $programs $_)) -or (Get-Sha (Join-Path $programs $_)) -ne (Get-Sha $files[$_])) })
# A private build has a note beside it, which its own build wrote after passing its checks. No note, a program that changed since,
# or one the note doesn't name, and it isn't installed. A repair of what's already in place needs none, and neither does going
# back with -Undo, so the versions from before there were notes still work.
if ($fresh.Count -and -not $publicPackage -and -not $Test) {
    $noteCheck = Join-Path $PSScriptRoot 'private-release.ps1'
    if (-not (Test-Path -LiteralPath $noteCheck -PathType Leaf)) { Done 2 'app\private-release.ps1 is missing, and a private install needs it. Nothing was installed.' }
    $global:LASTEXITCODE = 2
    & $noteCheck -Ship @($files.Keys | Where-Object { $_ -like '*.exe' } | ForEach-Object { $files[$_] }) | ForEach-Object { Say "$_" }
    if ($LASTEXITCODE -ne 0) { Done 2 'These programs have no release note that fits them. The lines above say why. Nothing was installed.' }
}
if ($DryRun -and $fresh.Count -and (Test-RollbackSet $programs)) {
    Say "The way back: these are in $programs now. The install keeps a copy of them, and -Undo puts that copy back."
    foreach ($one in $files.Keys | Where-Object { $_ -like '*.exe' } | Sort-Object) {
        $there = Join-Path $programs $one
        Say $(if (Test-Path -LiteralPath $there) { "  $one, SHA-256 $((Get-Sha $there).ToLower())" } else { "  $one isn't there, so -Undo would take the new one away." })
    }
}
$carry = @()
if (-not $publicPackage -and (Test-Path -LiteralPath $at.Was)) { $carry = @(Get-ChildItem -LiteralPath $at.Was -Force | Where-Object { $wasOwn -notcontains $_.Name }) }
$interactiveUpdate = -not $same -and $CloseAndReopen -and -not ($NoPrompt -or $NoStart -or $DryRun -or $quiet -or $Hold)
if (-not $interactiveUpdate) { Assert-NoWindow $program }
if (-not $publicPackage) { Assert-NoWindow $wasProgram }
$collisions = @($carry | Where-Object { Test-Path -LiteralPath (Join-Path $data $_.Name) })
if ($collisions.Count) {
    Add-Skipped 'carry-over' "Both data folders contain $($collisions.Name -join ', '). Choose the copy to use and move the other to a backup folder."
    Done 4 'Both profiles are still where they were. Run installation again after resolving the conflicting files.' $again
}
$starters = Get-Starters $at
$takesOverShortcut = -not $publicPackage -and [string](Get-Entry $at $at.Takeover 'Debugger') -ieq $starters.Was
$needsMachine = -not $same -or $takesOverShortcut -or -not (Test-Registration $at)
if ($DryRun) {
    if ($needsMachine) { [void]$would.Add('program') }
    if ($carry.Count) { [void]$would.Add('data-moved') }
    if ($takesOverShortcut) { [void]$would.Add('ctrl-shift-esc') }
    # First install creates settings unless the migration already brings them along.
    $newSettings = -not (Test-Path -LiteralPath $kept) -and @($carry | ForEach-Object Name) -notcontains 'settings.json'
    if ($newSettings -or $Settings -or $Clipboard -or $EnableMic) { [void]$would.Add('settings') }
    $would.AddRange(@('shortcuts', 'sign-in-task'))
    $create = if ($newSettings) { ' It would also create settings.json.' } else { '' }
    $ask = if ($needsMachine) { "Windows would ask once, to put the program and its shortcuts in place." } else { "Windows wouldn't ask anything, because this version is already in $programs." }
    $move = if ($carry.Count) { " Then $($carry.Count) things of his move from $($at.Was) to $data ($(@($carry | ForEach-Object { $_.Name }) -join ', ')), and $was's sign-in task, shortcuts, and Ctrl+Shift+Esc are taken over." } else { '' }
    Set-Plan "It would install $Exe. $ask$move$create Then the sign-in task $name and the shortcuts are written$(if (-not $NoStart) { ", and $name starts in the tray" })."
}
if ($needsMachine) { Assert-CanBeAdministrator "put $name in Program Files" }
if ($DryRun) { Done 0 'Nothing was changed.' }
# The fixture can stop just before a privileged copy without preparing a migration.
if ($Test -and $Hold -and $needsMachine) { $null = Invoke-Step 'install' $files }

Resume-SettingsSnapshot
if ($interactiveUpdate) { Assert-NoWindow $program -ConfirmedUpdate }
# Desk Control's tray has his files open, so it ends first. It's started again if he says No.
Stop-Tray $program
if (-not $publicPackage) { Stop-Tray $wasProgram }
# Keep the settings paired with the same programs when repairing an incomplete install.
$newer = (Test-RollbackSet $programs) -and [bool]($files.Keys | Where-Object {
    $file = Join-Path $programs $_
    $_ -like '*.exe' -and (-not (Test-Path -LiteralPath $file) -or (Get-Sha $file) -ne (Get-Sha $files[$_]))
})
$hadRockerTask = Test-Task $name
$hasOldTask = -not $publicPackage -and (Test-Task $was)
$taskReady = $false
$stage = $null
if ($hasOldTask -or $carry.Count) {
    # Prepare the user part before the one privileged copy switches Ctrl+Shift+Esc. Keep the old shortcuts until that succeeds.
    $stage = @{
        moved = [Collections.Generic.List[IO.FileSystemInfo]]::new()
        exactExisted = Test-Path -LiteralPath $exact; taskSaved = Test-Path -LiteralPath $wasTask
        beforeExisted = Test-Path -LiteralPath $before; dataExisted = Test-Path -LiteralPath $data
        newAdded = $false; oldRemoved = $false; oldXml = $null
    }
    $preparing = 'sign-in-task'
    try {
        [void][IO.Directory]::CreateDirectory($before)
        if ($hasOldTask) {
            $stage.oldXml = Read-Task $was
            if (-not $stage.taskSaved) { [IO.File]::WriteAllText($wasTask, $stage.oldXml, [Text.Encoding]::Unicode) }
        }
        if (-not $hadRockerTask) { Register-RockerTask; $stage.newAdded = $true }
        if ($hasOldTask) { Remove-Task $was; $stage.oldRemoved = $true }
        $taskReady = $true
        $preparing = 'carry-over'
        foreach ($one in ($carry | Sort-Object { $_.Name -ne 'settings.json' })) {
            $to = Join-Path $data $one.Name
            if (Test-Path -LiteralPath $to) { throw "There is already a file at $to." }
            if ($one.Name -eq 'settings.json' -and -not (Test-Path -LiteralPath $exact)) {
                $pending = Join-Path $before ('.desk-control-settings-' + [Guid]::NewGuid().ToString('N') + '.tmp')
                try {
                    [IO.File]::Copy($one.FullName, $pending, $false)
                    [IO.File]::Move($pending, $exact)
                } finally { [IO.File]::Delete($pending) }
            }
            $refuse = if ($Test) { Join-Path $Test 'refuse-carry.txt' }
            if ($Test -and (Test-Path -LiteralPath $refuse) -and [IO.File]::ReadAllText($refuse).Trim() -eq $one.Name) { throw 'the fixture refused to move this file' }
            Move-Item -LiteralPath $one.FullName -Destination $to
            $stage.moved.Add($one)
        }
    } catch {
        $problem = $_.Exception.Message
        Restore-LegacyStage $stage
        Add-Skipped $preparing "FAILED to prepare the Desk Control migration: $problem"
        Start-Stopped
        Done 4 'The Desk Control migration stopped before switching Ctrl+Shift+Esc or shortcuts. See the messages above, then run installation again.' $again
    }
}

if ($needsMachine) {
    if (-not $Test -and -not (Test-Administrator)) { Say "Windows will ask you once. It's to put $name in Program Files." }
    try { $code = Invoke-InstallStep $files $newer }
    catch {
        if ($stage) { Restore-LegacyStage $stage }
        Start-Stopped
        throw
    }
    if ($code -ne 0) {
        if ($stage) { Restore-LegacyStage $stage }
        if ($skipped.Count) { Start-Stopped; Done 4 'Installation stopped and some of the staged changes need attention. See the messages above.' $again }
        Stop-AfterStep $code 'Nothing was installed.'
    }
    if ((Get-Sha $program) -ne (Get-Sha $Exe)) { Start-Stopped; Done 1 "$program isn't the program that was to be installed, though the administrator's part said it was done. Run this again." $again }
    Add-Changed 'program'
    if ($newer) { Resume-SettingsSnapshot }
    if ($takesOverShortcut) { Add-Changed 'ctrl-shift-esc' }
    Say "Installed $program"
} else { Say "$program is already this version." }

if (-not $taskReady) {
    try { Register-RockerTask; $taskReady = $true }
    catch { Add-Skipped 'sign-in-task' "FAILED to add the sign-in task: $($_.Exception.Message) Run the installer again to add the task." }
}
if ($stage -and $stage.moved.Count) { Add-Changed 'data-moved'; Say "Moved data from $($at.Was) to $data" }
if ($stage -and $stage.oldRemoved) { Add-Changed 'sign-in-task'; Say "$was no longer starts at sign-in. $name does." }

New-Item -ItemType Directory -Force -Path $data | Out-Null
if (-not $newer -and $carry.Count -and -not (Test-Path -LiteralPath $previousSettings) -and (Test-Path -LiteralPath $kept)) {
    Copy-Item -LiteralPath $kept -Destination $previousSettings -Force
}
$stopped = @()

# The first install of all brings the settings along from the project's own folder.
if (-not (Test-Path -LiteralPath $kept)) {
    $from = Join-Path (Split-Path $PSScriptRoot) 'settings.json'
    if (-not $publicPackage -and -not $Test -and (Test-Path -LiteralPath $from)) {
        Copy-Item -LiteralPath $from -Destination $kept
        Say 'Brought your looks and colours along.'
    } else {
        [IO.File]::WriteAllText($kept, "{}`n")
    }
    Add-Changed 'settings'
}
# Decision: settings-only installs have their own undo point, preserving binary rollback settings. One that's there
# is only replaced once his settings have really changed, so an install that leaves them alone leaves the way back alone too.
$undoPoint = Join-Path $before 'settings-only.json'
$settingsWere = $null
if (-not $newer -and ($Settings -or $Clipboard -or $EnableMic)) {
    New-Item -ItemType Directory -Force -Path $before | Out-Null
    $settingsWere = "$undoPoint.new"
    Copy-Item -LiteralPath $kept -Destination $settingsWere -Force
}
if ($EnableMic) {
    try {
        # Rocker leaves a choice he has made as it is, so it's asked every time.
        $had = if (Test-Path -LiteralPath $kept) { (Get-Sha $kept) }
        $went = Invoke-Program $program '--enable-mic-if-unset' $data
        if ($null -eq $went -or $went -ne 0) { throw 'Rocker could not set the microphone default.' }
        if ((Get-Sha $kept) -ne $had) { Add-Changed 'settings' }
    } catch {
        Add-Skipped 'mic-default' "FAILED: the microphone default couldn't be set. $($_.Exception.Message) Check settings.json and desk.log in $data, then run this again with -EnableMic."
    }
}
if ($Settings -or $Clipboard) {
    $emptyPatch = $null
    if (-not $Settings) {
        $emptyPatch = Join-Path $data ('.rocker-empty-' + [Guid]::NewGuid().ToString('N') + '.json')
        $Settings = $emptyPatch
        [IO.File]::WriteAllText($Settings, "{}")
    }
    try {
        $words = "--set `"$((Resolve-Path -LiteralPath $Settings).Path)`"" + $(if ($Clipboard) { ' clips' })
        $went = Invoke-Program $program $words $data
    } finally {
        if ($emptyPatch) { [IO.File]::Delete($emptyPatch) }
    }
    if ($null -eq $went) { Add-Skipped 'settings' "FAILED: the new settings weren't added within $Wait seconds, so yours may be as they were. Run this again with the same -Settings, or give it longer with -Wait." }
    elseif ($went -ne 0 -and $Clipboard) { Add-Skipped 'settings' "Couldn't confirm clipboard history was enabled. Other settings may have been saved. Check desk.log in $data before retrying." }
    elseif ($went -ne 0) { Add-Skipped 'settings' "FAILED: your settings were left as they were, because the new ones couldn't be added. desk.log in $data says why. Mend the file and run this again with the same -Settings." }
    else { Add-Changed 'settings'; Say 'Added the new settings to yours.' }
}
if ($settingsWere) {
    if (-not (Test-Path -LiteralPath $undoPoint) -or (Get-Sha $settingsWere) -ne (Get-Sha $kept)) { Move-Item -LiteralPath $settingsWere -Destination $undoPoint -Force }
    else { Remove-Item -LiteralPath $settingsWere -Force }
}

# Desk Control's shortcuts are set aside for the way back, so only one of the two is ever in the Start menu. The first one
# saved is the one that goes back, so a later one is kept beside it.
foreach ($where in 'Desktop', 'Start') {
    if (-not $publicPackage -and (Test-WasLink $wasLinks[$where])) {
        $aside = Join-Path $before "shortcuts\$where"
        $saved = Join-Path $aside "$was.lnk"
        if (Test-Path -LiteralPath $saved) { Move-Aside $wasLinks[$where] "$was-$where.lnk"; continue }
        New-Item -ItemType Directory -Force -Path $aside | Out-Null
        Move-Item -LiteralPath $wasLinks[$where] -Destination $saved
    }
}
$leftAlone = Write-ToolLinks $tools $program
if ($publicPackage) { $leftAlone += Write-ToolLinks $mapTools $mapProgram }
Remove-OldLinks
if (-not $leftAlone) { Say "Shortcuts: $desktopLink, and one for each tool in $startFolder" }

if ($taskReady) {
    if (-not $hadRockerTask) { Add-Changed 'sign-in-task' }
    if (Test-SignInOff $name) { Say "It doesn't start with Windows, because you switched that off in Settings." }
    elseif ($publicPackage) { Say 'It starts with Windows, in the tray.' }
    else { Say 'It starts with Windows, in the tray, and puts the lights back.' }
}
Start-AtEnd $name $program
if ($changed -contains 'program' -and -not $Test) { Add-ForPerson "Windows puts a new icon under the ^ arrow by the clock. Drag $name's out to keep it in sight." }
if ($skipped.Count) { Done 4 "$name is installed, but not everything went in: $($skipped -join ', '). See FAILED above for what, and what to run." $again }
Done 0 "$(if ($changed.Count) { "$name is installed" } else { "$name was already installed, and nothing had to change" })$(if (-not $NoStart) { ', and its icon is in the tray' })."
