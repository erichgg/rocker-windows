"""Exercise the source package installer with an isolated Windows fixture."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

APP = Path(__file__).resolve().parents[1]
SHELL = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
MARK = "$publicPackage = $true # public export switch"


def check(root):
    script = APP / "install.ps1"
    if MARK not in script.read_text(encoding="utf-8-sig"):
        raise RuntimeError("Run this check in the exported source package.")
    program = root / "Program Files/Rocker"
    source = root / "source"
    old = root / "Local/Programs/Desk Control"
    standalone = root / "Local/Programs/PC map"
    views = ["Map", "Library", "Roadmap", "Calendar"]
    shortcuts = [root / f"Start/Rocker/Rocker {view}.lnk" for view in views]
    for folder in (source, old, standalone, root / "Desktop", root / "Start", root / "Tasks", root / "Registry"):
        folder.mkdir(parents=True, exist_ok=True)
    (root / "made-up.txt").touch()
    preserved = {
        old / "Desk Control.exe": b"previous program",
        old / "settings.json": b'{"search":true}',
        standalone / "PC map.exe": b"separate installation",
        standalone / "library.ready": b"yes",
        standalone / "roadmap.ready": b"yes",
        root / "Desktop/Desk Control.lnk": b"previous shortcut",
        root / "Start/Desk Control.lnk": b"previous shortcut",
        root / "Tasks/Desk Control.xml": "<Task/>".encode("utf-16"),
        root / "Registry/takeover.json": b'{"Debugger":"unrelated program"}',
    }
    for path, content in preserved.items():
        path.write_bytes(content)

    def run(*args, expected=0):
        command = [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden",
                   "-File", script, "-Test", root, "-NoStart", "-Json", "-NoBuild", *args]
        proc = subprocess.run(command, capture_output=True, timeout=60, creationflags=subprocess.CREATE_NO_WINDOW)
        result = json.loads(proc.stdout.decode("utf-8-sig").strip().splitlines()[-1])
        if proc.returncode != expected or result["exit"] != expected:
            raise RuntimeError(f"{args} failed: {result['message']}")
        for path, content in preserved.items():
            if path.read_bytes() != content:
                raise RuntimeError(f"Existing Windows state changed at {path.name}")
        if (program / "Rocker Starter.exe").exists():
            raise RuntimeError("Unexpected shell integration")
        return result

    def bundle(version):
        return {"rocker.exe": f"DESK_CONTROL_FAKE Rocker public build main 0.5.{version}".encode(),
                "rocker-cli.exe": f"DESK_CONTROL_FAKE Rocker public build cli {version}".encode(),
                "Rocker Map.exe": f"DESK_CONTROL_FAKE Rocker public build map {version}".encode(),
                "rocker-dock.exe": f"DESK_DOCK_FIXTURE dock {version}".encode()}

    def verify(files):
        if "Rocker Map.exe" in files:
            assert all(link.is_file() for link in shortcuts), "Missing Map shortcuts"
        else:
            assert not (program / "Rocker Map.exe").exists() and not any(link.exists() for link in shortcuts)
        for name, content in files.items():
            if (program / name).read_bytes() != content:
                raise RuntimeError(f"Wrong {name} after installation or rollback")
        if (program / "Uninstall.ps1").read_bytes() != script.read_bytes():
            raise RuntimeError("Uninstaller does not match its source")

    install = ("-Exe", source / "rocker.exe")
    first, second = bundle(1), bundle(2)
    (source / "rocker.exe").write_bytes(first["rocker.exe"])
    run(*install, expected=2)
    (source / "rocker-cli.exe").write_bytes(first["rocker-cli.exe"])
    run(*install, expected=2)
    (source / "rocker-dock.exe").write_bytes(first["rocker-dock.exe"])
    run(*install, expected=2)
    (source / "Rocker Map.exe").write_bytes(b"DESK_CONTROL_FAKE standalone")
    run(*install, expected=2)
    (source / "Rocker Map.exe").write_bytes(first["Rocker Map.exe"])
    plan = run(*install, "-DryRun", "-NoPrompt")
    if plan["changed"] or plan["would_exit"] != 3 or program.exists():
        raise RuntimeError("Dry run changed state or missed consent")
    actual = run(*install)
    assert actual["installed"]["map"] == r"%ProgramFiles%\Rocker\Rocker Map.exe"
    if set(plan["would_change"]) != set(actual["changed"]) or "settings" not in actual["changed"]:
        raise RuntimeError(f"First install differs from preview: {plan['would_change']} vs {actual['changed']}")
    verify(first)
    (source / "Rocker Map.exe").unlink()
    run(*install, expected=2)
    verify(first)
    for name, content in second.items():
        (source / name).write_bytes(content)
    update = run(*install, "-DryRun", "-NoPrompt")
    if "settings" in update["would_change"]:
        raise RuntimeError("An update without settings changes shouldn't predict them")
    run(*install)
    verify(second)
    # Repairing a missing console must keep the previous, complete package and its settings.
    settings = root / "Local/Rocker/settings.json"
    original = settings.read_bytes()
    settings.write_bytes(b'{"sign_in":false}')
    (program / "rocker-cli.exe").unlink()
    run(*install)
    verify(second)
    # Missing and empty companions need repair, never a new rollback snapshot.
    (program / "Rocker Map.exe").unlink()
    shortcuts[-1].unlink()
    run(*install)
    verify(second)
    (program / "Rocker Map.exe").write_bytes(b"")
    run(*install)
    verify(second)
    saved = program / "before/Rocker Map.exe"
    saved.unlink()
    run("-Undo", expected=2)
    verify(second)
    saved.write_bytes(first["Rocker Map.exe"])
    for name in ("taskbar-before-dock.txt", "taskbar-auto-hide-owed.txt", "edge-bar-before.txt"):
        marker = root / "Local/Rocker" / name
        marker.write_text("2", encoding="utf-8")
        for args in (install, ("-Undo",), ("-Uninstall",)):
            run(*args, expected=1)
            verify(second)
            assert marker.is_file()
        marker.unlink()
    run("-Undo")
    verify(first)
    if settings.read_bytes() != original:
        raise RuntimeError("Repair overwrote the previous package's settings")
    # The release before Map had a taskbar. Undo must remove the new shortcuts too.
    previous = dict(first)
    previous.pop("Rocker Map.exe")
    previous["rocker.exe"] = b"DESK_CONTROL_FAKE Rocker public build main 0.4.0"
    (program / "rocker.exe").write_bytes(previous["rocker.exe"])
    (program / "Rocker Map.exe").unlink()
    for link in shortcuts:
        link.unlink()
    run(*install)
    verify(second)
    run("-Undo")
    verify(previous)
    # A still earlier package only had the main program and the console.
    (program / "rocker-dock.exe").unlink()
    previous.pop("rocker-dock.exe")
    previous["rocker.exe"] = b"DESK_CONTROL_FAKE Rocker public build main 0.2.0"
    (program / "rocker.exe").write_bytes(previous["rocker.exe"])
    run(*install)
    verify(second)
    run("-Undo")
    verify(previous)
    if (program / "rocker-dock.exe").exists():
        raise RuntimeError("A newer taskbar survived rollback to a two-program package")
    run(*install)
    verify(second)
    run("-Undo", "-DeskControl", expected=2)
    run("-Uninstall")
    assert not any(link.exists() for link in shortcuts), "Map shortcuts survived removal"
    if any((program / name).exists() for name in second) or (root / "Tasks/Rocker.xml").exists():
        raise RuntimeError("Program or sign-in task survived removal")
    print("Passed public package checks, upgrade, undo and removal. Existing Windows state preserved.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="rocker-public-install-") as temp:
        check(Path(temp))
