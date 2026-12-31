"""Exercise the companion's offscreen renderer in an empty Windows profile.

Use a debug pc-map build, never an installed or packaged executable. Review
each saved picture as well as the assertions in the renderer.
"""
import argparse
import datetime
import json
import os
from pathlib import Path
import subprocess
import tempfile


def picture(exe, output, home, size, *steps):
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR", "SystemDrive", "ProgramFiles",
           "ProgramFiles(x86)", "ProgramData", "COMSPEC") if key in os.environ}
    env.update(USERPROFILE=str(home), HOME=str(home), USERNAME="Fixture",
               APPDATA=str(home/"AppData/Roaming"), LOCALAPPDATA=str(home/"AppData/Local"),
               TEMP=str(home/"Temp"), TMP=str(home/"Temp"), PC_MAP_PICTURE=size,
               PATH=str(Path(env["SystemRoot"])/"System32"), DESK_TEST_NAME=home.name)
    for name in ("APPDATA", "LOCALAPPDATA", "TEMP"):
        Path(env[name]).mkdir(parents=True, exist_ok=True)
    print("Checking", output.name, flush=True)
    try:
        subprocess.run([exe, "picture", output, "live", "expect-local", *steps],
                       env=env, cwd=home, timeout=225, check=True, creationflags=subprocess.CREATE_NO_WINDOW)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
        # Only the temporary fixture can write here. Surface its last assertion.
        log = home/"AppData/Local/Rocker Map/log.txt"
        if log.is_file():
            print(log.read_text(encoding="utf8", errors="replace")[-2500:], flush=True)
        raise
    log = Path(str(output) + ".txt").read_text(encoding="utf-8")
    if not log.endswith("picture complete") or "skipped " in log:
        skips = [line for line in log.splitlines() if line.startswith("skipped ")]
        raise RuntimeError(f"Incomplete steps for {output.name}: {skips}")
    header = output.read_bytes()[:24]
    if header[:8] != b"\x89PNG\r\n\x1a\n" or tuple(int.from_bytes(header[i:i+4], "big") for i in (16, 20)) != tuple(map(int, size.split("x"))):
        raise RuntimeError(f"Unexpected capture for {output.name}")


def main():
    args = argparse.ArgumentParser()
    args.add_argument("exe", type=Path)
    args.add_argument("output", type=Path)
    opt = args.parse_args()
    exe = opt.exe.resolve(strict=True)
    if exe.name != "pc-map.exe" or exe.parent.name != "debug":
        raise SystemExit("Use the debug pc-map.exe only")
    out = opt.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="map-fixture-") as temp:
        home = Path(temp).resolve(strict=True)
        data = home/"AppData/Local/Rocker Map"
        project = home/"Studio"
        def capture(name, *steps, size="1280x800"):
            picture(exe, out/(name+".png"), home, size, *steps)
        capture("empty", "expect-page=map")
        project.mkdir()
        (project/"design.md").write_text("# Layout notes\n\nPaper sizes and print margins.", encoding="utf8")
        (project/"proof.txt").write_text("Print the cover on matte paper.", encoding="utf8")
        (project/"passwords.txt").write_text("Never list this fixture.", encoding="utf8")
        data.mkdir(parents=True, exist_ok=True)
        (data/"folders.json").write_text(json.dumps([str(project)]), encoding="utf8")
        capture("project", "expect-folder=Studio", "expect-page=map")
        capture("library", "launch=library", "tick=loaded", "expect-page=library", "expect-documents=2")
        capture("roadmap", "launch=roadmap", "tick=loaded", "road=new", "tick=form", "expect-planner")
        agenda = data/"roadmap.json"
        calendar = ("launch=calendar", "tick=loaded", "expect-page=calendar")
        capture("empty-week", *calendar, "expect-grid=7")
        capture("empty-month", *calendar, "road=range/Month", "tick=month", "expect-grid=month")
        capture("empty-day", *calendar, "road=range/Day", "tick=day", "expect-grid=1", size="800x640")
        if agenda.exists():
            raise RuntimeError("Opening a blank calendar wrote a plan file")
        capture("calendar", *calendar, "ctrl=n", "tick=form", "expect-planner", "fixture-add", "expect-review")
        saved = json.loads(agenda.read_text(encoding="utf8"))
        [event] = saved["items"]
        if (event["title"], event["source"], event["due"]) != ("Cover review", "local",
                dict(day=datetime.date.today().isoformat(), time="14:30")):
            raise RuntimeError("The calendar saved a different plan")
        capture("reopened", *calendar, "expect-review")
        # Remove just the test event from this disposable profile, leaving a valid empty list.
        saved["items"].clear()
        saved["sources"]["local"]["items"] = 0
        agenda.write_text(json.dumps(saved), encoding="utf8")
        capture("cleared", *calendar, "expect-grid=7")
        if json.loads(agenda.read_text(encoding="utf8")) != saved:
            raise RuntimeError("An empty calendar acquired data on reopen")
        capture("narrow", "launch=library", "tick=loaded", "expect-documents=2", size="800x640")
        (data/"folders.json").write_text("[]", encoding="utf8")
        capture("removed", "launch=library", "tick=loaded", "expect-documents=0")
        if not (project/"design.md").exists():
            raise RuntimeError("Removing a folder affected its source files")
    print("Review the synthetic first-run pictures in", out)


if __name__ == "__main__":
    main()
