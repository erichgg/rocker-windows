# Rocker for Windows

**Rocker is free.** It puts seven tools in one Windows app. This is a source release under the [GNU General Public License version 3 only](LICENSE) (`GPL-3.0-only`). You'll need to build it first.

Click Rocker's icon by the clock with either mouse button to open **Quick controls**. Adjust the volume there, or choose **Open Rocker** for the full window. Click the icon again to close the panel.

The window opens on **Running now**. Use the list on the left to switch pages, open tools, or change **Settings**. In a narrow window, point to an icon to see its name.

| Tool | Where to start |
|---|---|
| Running now | See which apps are using the most memory or processor time. Choose **Startup** to see what starts with Windows. |
| Storage | Compare saved scans of your C drive. [Set up your first scan](#set-up-storage) to see the figures. |
| Installed apps | Check an app's size, when it last ran, and whether it starts with Windows. |
| Search | Select **Search** and turn on its shortcut. Use Alt+Space to find apps, files, and settings. If another app has that shortcut, Rocker tries Ctrl+Alt+Space. |
| Clipboard | In the installed copy, choose **Clipboard** or press Ctrl+Alt+V to open your history. |
| Volume | Open **Quick controls** to change the volume for one app or for everything. |
| Mic | Turn on **Microphone icon by the clock** under **Settings > General**. You can then see who's listening and mute your microphones from **Quick controls**. |

**Clipboard history is off by default.** If you turn it on, Rocker can save sensitive text you copy, including passwords that look like ordinary text.

The public build leaves out lights, mouse controls, Jobs, and the Theme page. The installer skips the dock and starter. It leaves Ctrl+Shift+Esc alone. No personal profiles ship with the source.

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

**Uninstalling deletes history**, including saved clipboard entries. Run the installer with `-Uninstall` to remove Rocker and keep your settings and log. Add `-Everything` only if you also want to delete the remaining Rocker data folder.

## Set up Storage

Rocker reads saved scans. It doesn't schedule them. In a PowerShell window without administrator rights, run this from the source folder to scan your C drive and save the result.

```powershell
$scans = Join-Path $env:LOCALAPPDATA 'Rocker\disk-scans'
.\app\target\release\rocker-cli.exe scan C:\ --out $scans
$scans
```

Exit Rocker from **Quick controls**. Open `%LOCALAPPDATA%\Rocker\settings.json` or create it if it's missing. Set `disk_scans` to the folder path printed above. Use forward slashes or double each backslash in the JSON string.

Reopen Rocker and choose **Storage**. Run the scan again on another day to compare the two dates.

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

If `disk_scans` isn't set, `disk` returns `not set up`. That alone won't make `ok` false.

For a disk scan, pass the folder you intend to inspect. Add `--json` for a structured report and `--out` only to save the scan. Exit 4 means the scan finished with unreadable entries.

For unattended installer runs, pass `-Json -NoPrompt` and read the exit code and the single JSON object on standard output. Diagnostics go to standard error. A run that needs a person returns 3 and explains the action in `needs`.

In the installer's JSON output, check `installed.registered` for Windows registration and `installed.console` for the console executable path. See [AGENTS.md](AGENTS.md) for all installer exit codes and checks that use stand-ins.

## Report a problem

Use the [problem form](.github/ISSUE_TEMPLATE/problem.yml) as a guide. Include your Rocker version, your Windows version, and the steps that led to the problem. Review any status output before sharing it. Follow [SECURITY.md](SECURITY.md) for sensitive reports.

See [third-party notices](THIRD-PARTY.md) for the fonts, icons, and code used in Rocker.
