![Rocker: what your PC is doing, and the way to change it. Free and open source, for Windows](docs/hero.png)

# Rocker for Windows

**Rocker is free.** It brings nine tools together in one Windows app. The [source](#build-and-install-from-source) is available under the [GNU General Public License version 3 only](LICENSE) (`GPL-3.0-only`).

## [Download Rocker for Windows](../../releases/latest/download/Rocker-Setup.exe)

Double-click the file, choose **Install**, and choose **Yes** when Windows asks. [More about installing](#install).

Every screen on this page is the real app with made-up data.

![Running now: an hour of memory use, and the apps behind it](docs/running.png)

![Storage: eight days of what fills the drive, and what grew](docs/storage.png)

![Search: pinned apps, recent files, and one box for apps, files, settings, and sums](docs/search.png)

![Clipboard history: notes, code, and a picture that were copied earlier](docs/clipboard.png)

![Installed apps: each app's size, when it was last opened, and whether it starts with Windows](docs/apps.png)

## Quick controls

Click Rocker's icon by the clock with either mouse button to open **Quick controls**. Adjust the volume, change the brightness of screens that support it, and switch Wi-Fi or Bluetooth there, or choose **Open** beside **Rocker app** for the full window. Click the icon again, or the X, to close the panel.

![Quick controls: volume, brightness, Wi-Fi, Bluetooth, and the way to the full window](docs/quick.png)

## A layout for wide touch screens

Put Rocker on a wide, low touch screen, such as a 2560 by 720 one, and make the window full size. Every page changes to a layout with targets big enough for a finger.

![The wide layout: Quick controls, Running now, Search, and Clipboard history on wide screens](docs/wide.png)

## What's in it

The window opens on **Running now**. The list on the left starts with **Search** and **Clipboard history**. **Settings** is at the bottom. In a narrow window, point to an icon to see its name.

| Tool | Where to start |
|---|---|
| Running now | See which apps are using the most memory or processor time. Choose **Startup** to see what starts with Windows. |
| Storage | See what grew, what shrank, and the biggest folders and files on your drives. [It scans by itself](#set-up-storage) the first time you open it. |
| Installed apps | Check an app's size, when it last ran, and whether it starts with Windows. |
| Search | Select **Search** and switch it on. It finds apps, files, and settings, in the window or from anywhere with Alt+Space. If another app has that shortcut, Rocker tries Ctrl+Alt+Space. |
| Clipboard history | In the installed copy, choose **Clipboard history** in the window, or press Ctrl+Alt+V from anywhere. |
| Volume | Open **Quick controls** to change the volume for one app or for everything. |
| Brightness | Open **Quick controls** and drag a screen's slider. A screen that can't be changed over its cable isn't listed. |
| Wi-Fi and Bluetooth | Switch either one on or off from **Quick controls**. Click its name for Windows' own page. |
| Mic | Turn on **Mic controls and tray icon** under **Settings > General**. You can then see which apps have a microphone open and mute your microphones from **Quick controls**. |

**Clipboard history is off by default.** If you turn it on, Rocker can save sensitive text you copy, including passwords that look like ordinary text.

In **Settings > Shortcuts**, you can also turn on **Clipboard history with Win+V**. You'll need Rocker's clipboard history on and its tray app running. This shortcut turns off Windows clipboard history and may clear old copies. Turning it off gives Win+V back to Windows but won't bring back copies Windows cleared.

The same page lets you set a shortcut to switch sound outputs and turn on file previews. With previews on, select a file in File Explorer or on the desktop. Press Space to preview it and Space again to close it.

The public build leaves out lights, mouse controls, Jobs, and the Theme page. The installer skips the dock and starter. It leaves Ctrl+Shift+Esc alone. No personal profiles ship with the source.

## Install

1. [Download **Rocker-Setup.exe**](../../releases/latest/download/Rocker-Setup.exe) and double-click it.
2. Choose **Install**, and choose **Yes** when Windows asks if Windows PowerShell can make changes.

If you can't see that question, look for a flashing shield on the taskbar. Rocker is then by the clock and in the Start menu. It needs 64-bit Windows.

Rocker isn't signed, so Windows may say it protected your PC. If you trust the download, choose **More info** and then **Run anyway**. If Smart App Control is on, Windows blocks unsigned apps such as Rocker and doesn't offer that.

**From a terminal:** the [newest release](../../releases/latest) has one line to paste into PowerShell. It downloads Rocker, checks it, and installs it. You can read [the script it runs](get.ps1) first.

**To update,** close Rocker's window and do the same again. Your settings and history stay, and the icon by the clock can keep running.

**To remove it,** find Rocker under **Settings > Apps > Installed apps** in Windows. That deletes its history and Storage scans, and keeps your settings and log.

**To check the download,** compare `Get-FileHash .\Rocker-Setup.exe` with the line for it in the release's `SHA256SUMS`. For a script, `Rocker-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES` installs it with no window of its own, and ends with 0 when it worked. Run it as the person who'll use Rocker. Windows still asks, unless it's started as an administrator.

## Build and install from source

Use PowerShell on Windows with Rust for MSVC, the C++ build tools, and the Windows SDK installed. Run these commands from the repository root. Cargo may need to download dependencies on the first build.

```powershell
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\build.ps1 -Public
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\install.ps1 -NoBuild -NoPrompt -DryRun -Json
```

Add `-BuildJobs 1` to the build command to use one Cargo worker. The second command previews the install without changing your system. Read `would_exit` and `needs` in its output.

When you're ready, install the app and its command-line tool from the same folder. Windows may ask for administrator approval to install under `%ProgramFiles%\Rocker`. Rocker keeps settings and history in `%LOCALAPPDATA%\Rocker`.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File app\install.ps1 -NoBuild
```

The installer adds a Rocker folder to the Start menu. Look for **Rocker Running Now**, **Rocker Storage**, and **Rocker Installed Apps**. If a shortcut already opens another program, the installer leaves it alone.

To update, close Rocker's window and repeat the build and install from the newer source. You can leave the tray icon running. The installer starts the tray again, even if you've switched off **Start with Windows**. That setting still applies at your next sign-in.

Run the installer with `-Undo` to restore the previous public build if there's one saved.

**Uninstalling deletes history**, including saved clipboard entries and Storage's scans. Run the installer with `-Uninstall` to remove Rocker and keep your settings and log. Rocker lists any files it didn't create and leaves them alone.

Add `-Everything` only if you also want to delete the whole Rocker data folder, whatever's in it. Add `-DryRun` first to see which folder that is.

## Set up Storage

The first time you open **Storage**, Rocker scans your C drive and shows its progress. It reads file information without opening documents and saves the results locally. You don't need administrator rights. If Windows won't let your account read some folders, **Not read** names each one.

After that the page keeps itself up to date. Each time you open it, it shows what it has and then reads the folders that changed, or the whole drive when reading only those might miss something. That's the case when Windows no longer has the list of changes, or when your account can read a folder it couldn't before, or the other way round.

Rocker also scans about once a week while it runs by the clock. It stays behind your other programs, and waits while a full-screen program is in front or memory is short. On battery it doesn't start by itself. **Scan now** is on every tab, and works on battery too.

**Unaccounted space** is the difference between what Windows reports as used and what Rocker counted. Point at it to see estimates for the Windows file table and list of changes. Restore points that your account can't read and deleted files that programs still have open can also take up space here.

When a folder could be read in one scan and not in the other, its change says **Unknown** and is in no total.

If your PC has more than one drive in it, there's a button for each at the top right. A drive is first scanned when you pick it, and each keeps its own scans. Network drives, memory sticks, and discs aren't listed.

**Biggest folders** is there after the first scan. It lists up to 50, and none of them is inside another: a folder that only leads to the big ones, such as `C:\Users`, is left out and they're listed instead. **Biggest files** lists 50 files, with a button that shows each one in File Explorer. Storage doesn't delete the files it scans. What grew and what shrank shows from the second day you scan on.

Rocker saves scans in `%LOCALAPPDATA%\Rocker\storage`. For each drive, Rocker keeps the latest one and one a week for a year, and then lets the oldest go. It never deletes or replaces a file there that it didn't write, and uninstalling leaves those too, unless you add `-Everything`.

The optional `disk_scans` setting lets you show scans you saved in another folder. Rocker never writes in that folder.

## Script Rocker

From the repository root, use the console executable built in `app\target\release`. That copy reads settings beside the executable. To check your installed settings, use `& "$env:ProgramFiles\Rocker\rocker-cli.exe" status --json` instead.

```powershell
.\app\target\release\rocker-cli.exe --help
.\app\target\release\rocker-cli.exe --version --json
.\app\target\release\rocker-cli.exe status --json
.\app\target\release\rocker-cli.exe scan --help
.\app\target\release\rocker-cli.exe priority --help
```

`status --json` reads settings and reports the tray and window state. Check `ok` and `tray_running` separately.

Add `--check search` to run the Search diagnostic. Other checks are `pc`, `clipboard`, `mic`, `volume`, `disk`, `apps`, and `all`. Use `pc` for **Running now**, `disk` for **Storage**, and `apps` for **Installed apps**. Diagnostics use the default profile and can read local state.

Before the first scan, `disk` returns `not set up`. That alone won't make `ok` false.

For a disk scan, pass the folder you intend to inspect. Add `--json` for a structured report and `--out` only to save the scan. Exit 4 means the scan finished with unreadable entries.

For unattended installer runs, pass `-Json -NoPrompt` and read the exit code and the single JSON object on standard output. Diagnostics go to standard error. A run that needs a person returns 3 and explains the action in `needs`.

In the installer's JSON output, check `installed.registered` for Windows registration and `installed.console` for the console executable path. See [AGENTS.md](AGENTS.md) for all installer exit codes and checks that use stand-ins.

## Report a problem

Use the [problem form](.github/ISSUE_TEMPLATE/problem.yml) as a guide. Include your Rocker version, your Windows version, and the steps that led to the problem. Review any status output before sharing it. Follow [SECURITY.md](SECURITY.md) for sensitive reports.

To send a fix, start with [CONTRIBUTING.md](CONTRIBUTING.md).

See [third-party notices](THIRD-PARTY.md) for the fonts, icons, and code used in Rocker.
