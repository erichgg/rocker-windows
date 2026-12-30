# Rocker

Use PowerShell from the repository root on Windows. Keep settings, shortcuts, history keys, and file formats compatible with upgrades and rollback.

Rocker is free. This source package uses [GPL-3.0-only](LICENSE). Keep [third-party notices](THIRD-PARTY.md) and the [font license](app/brand/font/OFL.txt) with the source.

The public window first opens on **Running now**. The sidebar starts with **Quick controls**, **Search**, **Installed apps** when enabled, and **Running now**. **Jobs** follows when the profile contains a local queue report. Next come **Storage** and **Clipboard history**. The packaged **Rocker Map** executable supplies **Map**, **Library**, **Roadmap**, and **Calendar**. A clean profile starts with an empty calendar. Check the date grid before adding a plan, then reopen the app to check the saved event. The last three entries are **Theme**, **Lights and mouse**, and **Settings**. Narrow windows show icons with tooltips. Either mouse button on the tray icon opens **Quick controls** for volume and the optional microphone controls.

Keep clipboard history and Rocker's taskbar opt-in. Check device support before sending a command. Jobs reads a local report and never runs a command from settings. Keep profiles, reports, and local recordings out of the package.

## Build and test

```powershell
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\build.ps1 -Public
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\build.ps1 -Public -Walk
$env:DESK_TEST_NAME = [guid]::NewGuid().ToString('N')
python -I -X utf8 app\tests\agent_contract.py
python -I -X utf8 app\tests\public_install.py
cargo build --locked --manifest-path map\Cargo.toml --bin pc-map
python -I -X utf8 map\first_run.py map\target\debug\pc-map.exe map\target\first-run
```

The public build writes `rocker.exe`, `rocker-cli.exe`, and `rocker-dock.exe` under `app\target\release`. The public installer leaves Ctrl+Shift+Esc alone. Add `-BuildJobs 1` to limit Cargo to one worker.

The `-Walk` build puts test programs in `app\target\walk`. Both checks need Python 3.9 or later. Use the [command-line check](app/tests/agent_contract.py) and [installer check](app/tests/public_install.py) with stand-ins.

Give each test session its own `DESK_TEST_NAME`. Run interactive tests on a hidden desktop with stand-ins. Keep them away from release binaries, existing profiles, real devices, the system clipboard, and live programs.

## Automate

Start with the commands in [README.md](README.md). Read standard output as one JSON object for the documented JSON commands. Read standard error separately and check the process exit code.

Use the release build for an install preview.

```powershell
powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File app\install.ps1 -NoBuild -NoPrompt -DryRun -Json
```

| Installer exit | Meaning |
|---|---|
| 0 | Done or already in place |
| 1 | Failed. Read `changed` and `next`. |
| 2 | An argument or required file is invalid. |
| 3 | A person must take the action in `needs`. |
| 4 | An operation completed in part. Read `skipped` and `next`. |

In a dry run, also read `would_exit`. Leave Windows approval prompts to the person using the computer.

Use `rocker-cli devices` to list connected input and lighting devices. Match a device protocol before offering hardware controls. For a settings and tray check, use `rocker-cli status --json`. Run explicit `--check` diagnostics in a standard Windows session with the default profile and `rocker.exe` beside the console executable.

For status, exit 1 can mean unreadable settings, missing registration, or a failed, busy, or unavailable diagnostic. The `disk` check returns `not set up` before the first scan is available. This counts as a successful check. Exit 2 signals invalid arguments.

Keep the diagnostic names `pc`, `disk`, and `apps` for **Running now**, **Storage**, and **Installed apps**. The Start menu shortcuts use these same names after `--open`.

For scans, name the folder explicitly and add `--out` only when the result should be saved. Exit 4 means some entries were unreadable.

## Report a problem

Check existing issues first. Use the problem form and review any output for personal data before sharing it. Follow [SECURITY.md](SECURITY.md) for security reports.
