"""Exercise the documented CLI and Windows resources without starting the tray or opening a device."""
import argparse
import ctypes as c
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

APP = Path(__file__).resolve().parents[1]
ICONS = ("icon", "icon-on-light", "taskmanager", "disk", "search", "clipboard", "volume", "mic")


def verify_resources(exe):
    """Read the PE as data. Each group must contain the intended icon at every DPI."""
    kernel = c.WinDLL("kernel32", use_last_error=True)
    ptr = c.c_void_p

    def api(name, result, *args):
        call = getattr(kernel, name)
        call.argtypes, call.restype = args, result
        return call

    load = api("LoadLibraryExW", ptr, c.c_wchar_p, ptr, c.c_uint)
    find = api("FindResourceW", ptr, ptr, ptr, ptr)
    get = api("LoadResource", ptr, ptr, ptr)
    lock = api("LockResource", ptr, ptr)
    size = api("SizeofResource", c.c_uint, ptr, ptr)
    free = api("FreeLibrary", c.c_int, ptr)
    module = load(str(exe), None, 0x02 | 0x20)
    if not module:
        raise c.WinError(c.get_last_error())

    def read(kind, number):
        entry = find(module, number, kind)
        handle = entry and get(module, entry)
        address = handle and lock(handle)
        if not address:
            raise ValueError(f"Missing resource {kind}/{number} in {exe.name}")
        return c.string_at(address, size(module, entry))

    try:
        for group_id, name in enumerate(ICONS, 1):
            source = (APP / "brand" / (name + ".ico")).read_bytes()
            group = read(14, group_id)
            if source[:6] != group[:6]:
                raise ValueError(f"Wrong icon count for {name}")
            for n in range(struct.unpack_from("<H", source, 4)[0]):
                length, offset = struct.unpack_from("<II", source, 14 + n * 16)
                number = struct.unpack_from("<H", group, 18 + n * 14)[0]
                if read(3, number) != source[offset:offset + length]:
                    raise ValueError(f"Wrong picture for {name}, size index {n}")
    finally:
        free(module)


def check(folder):
    cli, app = folder / "rocker-cli.exe", folder / "rocker.exe"
    if not all(b"DESK_CONTROL_FAKE" in binary.read_bytes() for binary in (cli, app)):
        raise ValueError("Use the walk build. The installed programs have no test switch.")
    with tempfile.TemporaryDirectory(prefix="rocker-contract-") as temp:
        root = Path(temp)
        home, drive, system = (root / part for part in ("data", "test drive", "made-up PC"))
        for path in (home, drive, system):
            path.mkdir()
        (system / "made-up.txt").touch()
        settings = home / "settings.json"
        settings.write_text('{"mic":true,"search":false}', encoding="utf-8")
        # Disk counts allocated bytes. Tiny resident files can be padded inside the file table.
        (drive / "test file.txt").write_bytes(os.urandom(65536))
        env = dict(os.environ, DESK_CONTROL_FAKE=str(home), DESK_CONTROL_TEST=f"-commands-{os.getpid()}")

        def run(*args, code=0):
            result = subprocess.run(args, env=env, cwd=APP.parent, capture_output=True, timeout=30,
                                    creationflags=subprocess.CREATE_NO_WINDOW)
            if result.returncode != code:
                raise RuntimeError(f"{Path(args[0]).name} returned {result.returncode}, expected {code}: {result.stderr[:240]!r}")
            return result.stdout.decode("utf-8-sig")

        if "status" not in run(cli, "--help") or "--out" not in run(cli, "scan", "--help"):
            raise ValueError("Incomplete usage")
        version = json.loads(run(cli, "--version", "--json"))
        if version["name"] != "Rocker" or not version["version"]:
            raise ValueError("Missing Rocker version")
        # A different desk, with no recognised vendor protocol. Listing it must
        # report the actual device types without sending any device commands.
        marker = home / "other-inputs"
        marker.touch()
        names = run(cli, "devices")
        marker.unlink()
        for kind in ("Keyboard", "Mouse", "Touchscreen", "Lighting"):
            if f"{kind}: {kind} (Windows)" not in names:
                raise ValueError(f"Did not identify the {kind} fixture")
        if any(s in names for s in ("G502", "Z790", "BlackWidow", "Goliathus", "AUDA0", "not found")):
            raise ValueError("Device discovery assumed a different computer")
        if (home / "sent.log").exists() and (home / "sent.log").stat().st_size:
            raise ValueError("An unrecognised device received a command")
        status = json.loads(run(cli, "status", "--json"))
        if not status["ok"] or not status["tools"]["mic"] or status["tools"]["search"]:
            raise ValueError("Wrong profile")
        if status["version"] != version["version"] or status["installation"] != "portable" or "checks" in status or "registered" in status:
            raise ValueError("The default report must identify this build without running diagnostics")
        if "Fixture task" not in run(cli, "pc", "startup") or "T: 412" not in run(cli, "pc"):
            raise ValueError("The This PC console routes must use the stand-ins")
        if "ram" not in run(cli, "light", "112244", "--only", "ram"):
            raise ValueError("Memory lights must be addressable from the console")
        run(cli, "mouse", "--dpi", "1250")
        (home / "clips").mkdir(exist_ok=True)
        (home / "clips/settings.txt").write_text("on=1\nignore=private-app.exe\n", encoding="utf-8")
        report = run(cli, "status", "--json", "--check", "search")
        health = json.loads(report)
        if not health["tools"]["clipboard"] or health["checks"] != {"search": "ok"} or "private-app" in report:
            raise ValueError("Expected one private stand-in result and no clipboard details")
        all_checks = json.loads(run(cli, "status", "--json", "--check", "all"))
        expected = dict.fromkeys(("pc", "search", "clipboard", "mic", "volume", "disk", "apps"), "ok")
        # A new PC names no folder of scans, and nothing is wrong with it.
        if all_checks.get("checks") != expected | {"disk": "not set up"} or not all_checks["ok"]:
            raise ValueError("Without saved scans, only disk says so, and the PC is still fine")
        settings.write_text(json.dumps({"mic": True, "search": False, "disk_scans": str(root / "scans")}), encoding="utf-8")
        if json.loads(run(cli, "status", "--json", "--check", "all")).get("checks") != expected:
            raise ValueError("The seven diagnostics must pass on stand-ins")
        run(cli, "status", "--json", "--check", "unknown", code=2)
        run(cli, "status", "--json", "--check", "search", "--home", drive, code=2)
        settings.write_text("{", encoding="utf-8")
        failure = json.loads(run(cli, "status", "--json", code=1))
        if failure["ok"] or not failure.get("next") or settings.read_bytes() != b"{":
            raise ValueError("A damaged profile must stay intact and give a recovery step")
        run(cli, "--version", "--unknown-option", code=2)
        scan = json.loads(run(cli, "scan", drive, "--json"))
        if not scan["finished"] or scan["files"] != 1 or scan["bytes"] != 65536 or scan["saved"]:
            raise ValueError("The scan must report the fixture without saving it")
        plan = json.loads(run("powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                              "-File", APP / "install.ps1", "-NoBuild", "-Exe", app, "-Test", system,
                              "-DryRun", "-NoPrompt", "-Json"))
        if not plan["dry_run"] or plan["changed"] or plan["would_exit"] != 3 or plan["needs"] != "windows-yes":
            raise ValueError("Expected an unchanged system and a human consent step")
        if list(system.iterdir()) != [system / "made-up.txt"]:
            raise ValueError("The dry run wrote an installation file")
        return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", nargs="?", type=Path, default=APP / "target/walk")
    parser.add_argument("--resources-only", action="store_true", help="Inspect a release file without executing it")
    args = parser.parse_args()
    version = None if args.resources_only else check(args.folder.resolve())
    verify_resources(args.folder.resolve() / "rocker.exe")
    print(json.dumps({"ok": True, "resources": len(ICONS), "cli": version}))
