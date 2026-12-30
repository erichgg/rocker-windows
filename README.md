![Rocker: what your PC is doing, and the way to change it. Free and open source, for Windows](docs/hero.png)

# Rocker for Windows

See which app is using your CPU and memory, find out what filled your drive, and switch windows from one panel. Rocker is free and [open source under GPL-3.0-only](LICENSE) for 64-bit Windows.

**[Download Rocker for Windows](../../releases/latest/download/Rocker-Setup.exe)** · [Install](#install) · [Build from source](#build-and-install-from-source)

Version 0.4.0 is unsigned. Windows may show **Unknown publisher**. [Check the download](#code-signing-policy) before you open it.

## Rocker Map, Library, and Roadmap

**Companion preview.** These views are in development and aren't included in the 0.4.0 download. The tour uses fictional projects and a mockup of the photo viewer.

![A tour from a map of 38 projects into the Orbit chat, JavaScript and Apollo photos, then a Library report and a week on Roadmap](docs/rocker-tour.webp)

[Download the 60 fps tour](docs/rocker-tour.mp4?raw=true) · 23 seconds · 9.2 MB

**Map** starts with 38 projects. Zoom into Orbit, follow the chat about a photo gallery, and read the code that groups pictures by mission.

**Library** puts a report beside its findings. **Roadmap** shows the week's meetings and tasks together, with a separate view for the team's work.

Photos from NASA, [Earthrise](https://commons.wikimedia.org/wiki/File:NASA-Apollo8-Dec24-Earthrise.jpg) and [The Blue Marble](https://commons.wikimedia.org/wiki/File:AS17-148-22727.med.png).

## Inside Rocker 0.4.0

The screenshots below show Rocker with sample data.

![Running now: an hour of memory use, and the apps behind it](docs/running.png)

![Storage: eight days of what fills the drive, and what grew](docs/storage.png)

![Search: pinned apps, recent files, and one box for apps, files, settings, and sums](docs/search.png)

![Clipboard history: notes, code, and a picture that were copied earlier](docs/clipboard.png)

![Installed apps: each app's size, when it was last opened, and whether it starts with Windows](docs/apps.png)

## Quick controls

Click Rocker's icon by the clock with either mouse button to open **Quick controls**. Adjust the volume, change the brightness of screens that support it, and switch Wi-Fi or Bluetooth there, or choose **Open** beside **Rocker app** for the full window. Click the icon again, or the X, to close the panel.

![Quick controls: volume, brightness, Wi-Fi, Bluetooth, and the way to the full window](docs/quick.png)

## A layout for wide touch screens

Put Rocker on a wide, low touch screen, such as a 2560 by 720 one, and make the window full size. On **Quick**, tap an open app to switch to it, or tap a pinned app to start it. For an app with several windows, choose the window you want. Open its three-dot menu to start a new window, change its pin, or close the group.

The top row opens Start, the window switcher, the desktop, hidden icons, the calendar, and notifications. Drag the sound or brightness anywhere along its row. Tap the arrow beside Sound for individual app volumes.

![The wide layout: Quick controls, Running now, Search, and Clipboard history on wide screens](docs/wide.png)

## What's in it

The window first opens on **Running now**. The list on the left starts with **Quick controls**, **Search**, and **Installed apps** when enabled. **Settings** is at the bottom. In a narrow window, point to an icon to see its name.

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

Ctrl+C and Ctrl+V still work in the app you're using. If you hold another shortcut while choosing an entry from history, release the keys first. If Rocker can't paste automatically, press Ctrl+V in the destination app.

The same page lets you set a shortcut to switch sound outputs and turn on file previews. With previews on, select a file in File Explorer or on the desktop. Press Space to preview it and Space again to close it.

## Taskbar and controls

**Settings > General** lets you switch to **Rocker’s taskbar** and back. Windows keeps its taskbar by default. Leave `rocker-dock.exe` beside Rocker. A watcher restores Windows’ taskbar if Rocker stops unexpectedly. If Windows hasn't confirmed the restore, the installer keeps the current programs so you can retry. Ctrl+Shift+Esc still opens Task Manager.

Open **Theme** to change colours and text size. **Lights and mouse** supports specific USB devices. The keyboard and mousemat use IDs `1532:0293` and `1532:0C02`, the motherboard controller uses `0B05:19AF`, and the G502 X mouse uses `046D:C099`. Memory lights need a compatible helper already installed. The installer adds no driver.

## Jobs

Jobs appears when you open the window with a `jobs.json` report beside `settings.json`. For an installed copy that's `%LOCALAPPDATA%\Rocker`. Rocker reads the file while the page is open. It doesn't start a queue or run commands from the report.

Have your queue replace the file with UTF-8 JSON at least every 20 seconds. Use `version` 1, `at` in Unix seconds, and a `jobs` array. Each row needs a unique `id` and a `state` of `running` or `waiting`. Send an empty array when the queue is empty. Rocker marks the last reading as old if the file disappears or stops updating. See the [report fields and examples](app/src/pc/jobs.rs).

## Code signing policy

The 0.4.0 installer and programs are unsigned. In PowerShell, run `Get-FileHash .\Rocker-Setup.exe` and compare the result with the installer entry in `SHA256SUMS` on the [release page](../../releases/tag/v0.4.0). Stop if they differ. A matching hash checks the file contents. It doesn't verify the publisher.

For future signed releases, the repository owner reviews contributions from outside the project and approves each signing request. Only builds from reviewed source in this repository qualify.

**Privacy.** Rocker keeps its settings, scans, and clipboard history on your PC. It doesn't send usage reports. The optional PowerShell installer downloads files from GitHub.

## Install

1. [Download **Rocker-Setup.exe**](../../releases/latest/download/Rocker-Setup.exe) and double-click it.
2. Choose **Install**, and choose **Yes** when Windows asks if Windows PowerShell can make changes.

If you can't see that question, look for a flashing shield on the taskbar. Rocker is then by the clock and in the Start menu. It needs 64-bit Windows.

Some Windows security settings block unsigned apps. See the [code signing policy](#code-signing-policy).

**From a terminal:** the [newest release](../../releases/latest) has one line to paste into PowerShell. It downloads Rocker, checks it, and installs it. You can read [the script it runs](get.ps1) first.

**To update,** close Rocker's window and do the same again. Your settings and history stay, and the icon by the clock can keep running.

**To remove it,** find Rocker under **Settings > Apps > Installed apps** in Windows. That deletes its history and Storage scans, and keeps your settings and log.

**For scripts,** `Rocker-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES` installs it with no window of its own, and ends with 0 when it worked. Run it as the person who'll use Rocker. Windows still asks, unless it's started as an administrator.

## Install from the ZIP

Download `rocker-windows-0.4.0-x64.zip` and `SHA256SUMS` from the same release. In PowerShell, run `Get-FileHash .\rocker-windows-0.4.0-x64.zip` in the download folder. Check the result against the x64 ZIP entry in `SHA256SUMS`. Stop if the hashes differ.

Choose **Extract All** in File Explorer. Open PowerShell in the extracted folder containing `README.txt` and `app`, then run the installer.

```powershell
powershell -NoProfile -File .\app\install.ps1 -NoBuild
```

Keep the extracted files together. The installer uses the app, the command-line tool, and the optional taskbar. Windows may ask for administrator approval.

## Build and install from source

Use PowerShell on Windows with Rust for MSVC, the C++ build tools, and the Windows SDK installed. Run these commands from the repository root. Cargo may need to download dependencies on the first build.

```powershell
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\build.ps1 -Public
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\install.ps1 -NoBuild -NoPrompt -DryRun -Json
```

Add `-BuildJobs 1` to the build command to use one Cargo worker. The second command previews the install without changing your system. Read `would_exit` and `needs` in its output.

When you're ready, install the app, its command-line tool, and the optional taskbar from the same folder. Windows may ask for administrator approval to install under `%ProgramFiles%\Rocker`. Rocker keeps settings and history in `%LOCALAPPDATA%\Rocker`.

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
