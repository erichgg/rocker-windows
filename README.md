# Rocker for Windows

Track CPU and RAM by app, see what filled your drive, and turn down a game without muting a call. Rocker is a free, open source Windows utility built in Rust.

**[Download for Windows x64](../../releases/latest/download/Rocker-Setup.exe)** · [Notes and ZIP](../../releases/latest)

Rocker 0.4.0 is unsigned. [Check the installer](#code-signing-policy) before opening it. Windows may show **Unknown publisher**.

[Install](#install) · [Map preview](#rocker-map-library-and-roadmap) · [Tools](#windows-tools) · [Build](#build-and-install-from-source) · [Help](#report-a-problem)

![Rocker showing memory use by app and the folders taking up disk space](docs/hero.png)

## Rocker Map, Library, and Roadmap

**Companion preview.** These views are in development and aren't included in Rocker 0.4.0. The tour uses fictional projects and a mockup of the photo viewer.

Zoom from 38 projects into Orbit, then follow the chat about building a photo gallery. Read the JavaScript that groups Apollo photos by mission.

![Rocker Map zooms into the Orbit project, then shows a Library report and a week in Roadmap](docs/rocker-tour.webp)

[Download the 60 fps tour](docs/rocker-tour.mp4?raw=true) · 23 seconds · 9.2 MB

**Library** shows a report beside its findings. **Roadmap** puts your meetings and tasks on one calendar. Switch to the team view to see who owns the other work.

Photos from NASA, [Earthrise](https://commons.wikimedia.org/wiki/File:NASA-Apollo8-Dec24-Earthrise.jpg) and [The Blue Marble](https://commons.wikimedia.org/wiki/File:AS17-148-22727.med.png).

## Windows tools

Rocker opens on **Running now**. The sidebar starts with **Quick controls**, **Search**, and **Installed apps** when enabled. Point to an icon in a narrow window to see its name. **Settings** is at the bottom.

The screenshots below use sample data.

### CPU and memory usage

Find the app using the most processor time or RAM in **Running now**. Check the graph to see when usage climbed. Choose **Startup** to see what runs when you sign in.

![An hour of memory usage broken down by app, with sample readings](docs/running.png)

### Disk usage and installed apps

Open **Storage** to see your biggest files and folders. Compare scans to see what grew or shrank. In **Installed apps**, check an app's size, when it last ran, and whether it starts with Windows.

[How Storage scans work](#set-up-storage)

<details>
<summary>See disk usage over eight days and the installed apps list</summary>

![Eight days of storage scans showing which folders grew](docs/storage.png)

![Installed apps sorted by size, with startup status and last use](docs/apps.png)

</details>

### Search and clipboard history

Switch on **Search** and press **Alt+Space** to find apps, files, or Windows settings. You can also type a calculation. If another app uses that shortcut, Rocker tries **Ctrl+Alt+Space**.

In the installed app, open **Clipboard history** or press **Ctrl+Alt+V**. History is off by default. If you turn it on, Rocker can save sensitive text you copy, including passwords that look like ordinary text.

<details>
<summary>See Search and Clipboard history with sample data</summary>

![Search with pinned apps and recent files](docs/search.png)

![Clipboard history with copied text, code, and an image](docs/clipboard.png)

</details>

**Switching Win+V to Rocker turns off Windows clipboard history and may clear old copies.** Switching back won't restore them. To use the shortcut, turn on Rocker's history, keep its tray app running, and enable **Settings > Shortcuts > Clipboard history with Win+V**.

Ctrl+C and Ctrl+V work as usual. Release any other shortcut keys before choosing a saved item. If automatic paste fails, press Ctrl+V in the destination app.

Under **Settings > Shortcuts**, you can also set a shortcut to switch audio outputs or turn on file previews. With previews on, select a file in File Explorer or on the desktop, then press **Space** to open or close its preview.

## Quick controls

Click Rocker's icon by the clock with either mouse button. Click again or use the X to close the panel. Choose **Open** beside **Rocker app** for the full window.

- **Sound and brightness.** Change the volume for one app or the whole PC. Adjust each monitor that supports brightness control over its cable.
- **Wi-Fi and Bluetooth.** Switch either one on or off. Click its name to open Windows settings.
- **Microphone.** Enable **Mic controls and tray icon** under **Settings > General**. See which apps have a microphone open and mute your microphones from Quick controls.

![Quick controls for individual app volumes, screen brightness, Wi-Fi, and Bluetooth](docs/quick.png)

## A layout for wide touch screens

Put Rocker on a wide touch screen, such as a 2560 × 720 display, and make the window full size. On **Quick**, tap an open app to switch to it, or tap a pinned app to start it. For an app with several windows, choose the window you want. Open its three-dot menu to start a new window, change its pin, or close the group.

The top row opens Start, the window switcher, the desktop, hidden icons, the calendar, and notifications. Drag the sound or brightness anywhere along its row. Tap the arrow beside Sound for individual app volumes.

![Quick controls, Running now, Search, and Clipboard history on a wide touchscreen](docs/wide.png)

## Taskbar and controls

**Settings > General** lets you switch to **Rocker’s taskbar** and back. Windows keeps its own taskbar by default. Leave `rocker-dock.exe` beside Rocker.

A watcher restores the Windows taskbar if Rocker stops unexpectedly. If Windows hasn't confirmed the restore, the installer keeps the current programs so you can retry. Ctrl+Shift+Esc still opens Task Manager.

Open **Theme** to change colours and text size.

**Lights and mouse** supports specific USB devices. The keyboard and mousemat use IDs `1532:0293` and `1532:0C02`, the motherboard controller uses `0B05:19AF`, and the G502 X mouse uses `046D:C099`. Memory lights need a compatible helper already installed. The installer adds no driver.

## Install

Rocker requires 64-bit Windows. You can also [install from the ZIP](#install-from-the-zip).

1. Download [**Rocker-Setup.exe**](../../releases/latest/download/Rocker-Setup.exe) and [verify the download](#code-signing-policy).
2. Open the installer and choose **Install**. Windows asks whether PowerShell can make changes. If the prompt is hidden, look for a flashing shield on the taskbar.
3. Open Rocker from the Start menu or the icon by the clock.

Some Windows security settings block unsigned apps.

**PowerShell.** Download and review [get.ps1](get.ps1), then run `.\get.ps1` in its folder. The script downloads the latest x64 ZIP, checks its SHA-256 hash against GitHub's record, and runs the installer.

**To update**, close Rocker's window and run the latest installer. Your settings and history stay, and the icon by the clock can keep running.

**To uninstall Rocker**, open **Settings > Apps > Installed apps** and choose Rocker. Uninstalling deletes clipboard history and Storage scans. It keeps your settings and log.

**For scripts**, `Rocker-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES` installs it with no window of its own, and ends with 0 when it worked. Run it as the person who'll use Rocker. Windows still asks, unless it's started as an administrator.

## Code signing policy

The 0.4.0 installer and programs are unsigned. In PowerShell, run `Get-FileHash .\Rocker-Setup.exe` and compare the result with the installer entry in `SHA256SUMS` on the [release page](../../releases/tag/v0.4.0). Stop if they differ.

A matching hash checks the file contents. It doesn't verify the publisher.

For future signed releases, the repository owner reviews contributions from outside the project and approves each signing request. Only builds from reviewed source in this repository qualify.

**Privacy.** Rocker keeps its settings, scans, and clipboard history on your PC. It doesn't send usage reports. The optional PowerShell installer downloads files from GitHub.

## Install from the ZIP

<details>
<summary>Check the ZIP and install with PowerShell</summary>

Download `rocker-windows-0.4.0-x64.zip` and `SHA256SUMS` from the [0.4.0 release](../../releases/tag/v0.4.0). In PowerShell, run `Get-FileHash .\rocker-windows-0.4.0-x64.zip` in the download folder. Check the result against the x64 ZIP entry in `SHA256SUMS`. Stop if the hashes differ.

Choose **Extract All** in File Explorer. Open PowerShell in the extracted folder containing `README.txt` and `app`, then run the installer.

```powershell
powershell -NoProfile -File .\app\install.ps1 -NoBuild
```

Keep the extracted files together. The installer uses the app, the command-line tool, and the optional taskbar. Windows may ask for administrator approval.

</details>

## Set up Storage

<details>
<summary>Scans, disk space, and retention</summary>

The first time you open **Storage**, Rocker scans your C drive and shows its progress. It reads file information without opening documents and saves the results locally. You don't need administrator rights. If Windows won't let your account read some folders, **Not read** names each one.

After that the page keeps itself up to date. Each time you open it, it shows what it has and then reads the folders that changed, or the whole drive when reading only those might miss something. That's the case when Windows no longer has the list of changes, or when your account can read a folder it couldn't before, or the other way round.

Rocker also scans about once a week while it runs by the clock. It stays behind your other programs, and waits while a full-screen program is in front or memory is short. On battery it doesn't start by itself. **Scan now** is on every tab, and works on battery too.

**Unaccounted space** is the difference between what Windows reports as used and what Rocker counted. Point at it to see estimates for the Windows file table and list of changes. Restore points that your account can't read and deleted files that programs still have open can also take up space here.

When a folder could be read in one scan and not in the other, its change says **Unknown** and is in no total.

If your PC has more than one drive in it, there's a button for each at the top right. A drive is first scanned when you pick it, and each keeps its own scans. Network drives, memory sticks, and discs aren't listed.

**Biggest folders** is there after the first scan. It lists up to 50, and none of them is inside another: a folder that only leads to the big ones, such as `C:\Users`, is left out and they're listed instead. **Biggest files** lists 50 files, with a button that shows each one in File Explorer. Storage doesn't delete the files it scans. What grew and what shrank shows from the second day you scan on.

Rocker saves scans in `%LOCALAPPDATA%\Rocker\storage`. For each drive, Rocker keeps the latest one and one a week for a year, and then lets the oldest go. It never deletes or replaces a file there that it didn't write, and uninstalling leaves those too, unless you add `-Everything`.

The optional `disk_scans` setting lets you show scans you saved in another folder. Rocker never writes in that folder.

</details>

## Jobs

<details>
<summary>Show running and waiting jobs from a local queue</summary>

Jobs appears when you open the window with a `jobs.json` report beside `settings.json`. For an installed copy that's `%LOCALAPPDATA%\Rocker`. Rocker reads the file while the page is open. It doesn't start a queue or run commands from the report.

Have your queue replace the file with UTF-8 JSON at least every 20 seconds. Use `version` 1, `at` in Unix seconds, and a `jobs` array. Each row needs a unique `id` and a `state` of `running` or `waiting`.

Send an empty array when the queue is empty. Rocker marks the last reading as old if the file disappears or stops updating. See the [report fields and examples](app/src/pc/jobs.rs).

</details>

## Build and install from source

<details>
<summary>Build with Rust on Windows, update, or roll back</summary>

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

</details>

## Script Rocker

<details>
<summary>Command-line examples, JSON status, and exit codes</summary>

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

</details>

## Report a problem

[Report a bug](../../issues/new?template=problem.yml) or [check existing issues](../../issues). Include your Rocker version, your Windows version, and the steps that led to the problem. Review any status output before sharing it. Follow [SECURITY.md](SECURITY.md) for sensitive reports.

To send a fix, start with [CONTRIBUTING.md](CONTRIBUTING.md).

Rocker is licensed under [GPL-3.0-only](LICENSE). See [third-party notices](THIRD-PARTY.md) for the fonts, icons, and code used in Rocker.
