"""Stage and gate only WebSockets and Socket.IO with versioned registry dependencies."""
import argparse
from pathlib import Path
import re
import shutil
import sys
import time
import tomllib

sys.path.insert(0, str(Path(__file__).parent))
from release import registry_status

ROOT = Path(__file__).resolve().parents[2]
WEBSOCKETS = "packages/websockets"
PLATFORM = "packages/platform-socket.io"
LOCK = ROOT / ".github/locks/socketio.lock"
PINNED = {
    "nestrs-testing": "0.1.2",
}
PATH = re.compile(r', path = "[^"]+"')
VERSION = re.compile(r'version = "[^"]+"')
DEPENDENCY = re.compile(r'package = "([^"]+)"')

def package(member):
    return tomllib.loads((ROOT / member / "Cargo.toml").read_text())["package"]

def stage(destination, registry_platform):
    members = [PLATFORM] if registry_platform else [WEBSOCKETS, PLATFORM]
    destination.mkdir(parents=True, exist_ok=True)
    if any(destination.iterdir()):
        raise SystemExit(f"Staging destination must be empty: {destination}")
    ws = package(WEBSOCKETS)
    for member in members:
        target = destination / member
        shutil.copytree(ROOT / member, target)
        manifest = target / "Cargo.toml"
        lines = []
        for line in manifest.read_text().splitlines(keepends=True):
            match = DEPENDENCY.search(line)
            # Keep the compatible manifest ranges for Common, Core and macros. The
            # release lockfile selects the exact versions exercised by CI.
            if match and match[1] in {"nestrs-common", "nestrs-nest", "nestrs-nest-macros"}:
                line = PATH.sub("", line)
            elif match and match[1] in PINNED:
                line = VERSION.sub(f'version = "={PINNED[match[1]]}"', PATH.sub("", line))
            elif match and match[1] == ws["name"] and registry_platform:
                line = PATH.sub("", line)
            lines.append(line)
        manifest.write_text("".join(lines))
        shutil.copy2(ROOT / "LICENSE", target / "LICENSE")

    (destination / "Cargo.toml").write_text(
        f'[workspace]\nresolver = "3"\nmembers = {["./" + m for m in members]!r}\n'
    )
    shutil.copy2(LOCK, destination / "Cargo.lock")

def registry(member, attempts):
    pkg = package(member)
    for attempt in range(attempts):
        try:
            item = registry_status(pkg["name"], pkg["version"])
        except OSError:
            if attempts == 1 or attempt == attempts - 1:
                raise
            item = None
        if item is not None:
            if item["yanked"]:
                raise SystemExit(f'{pkg["name"]} {pkg["version"]} is yanked; prepare a new version.')
            return True
        if attempt + 1 < attempts:
            time.sleep(8)
    return False

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["stage-pair", "stage-registry-platform", "status", "await"])
    parser.add_argument("value")
    args = parser.parse_args()
    if args.command.startswith("stage-"):
        stage(Path(args.value), args.command == "stage-registry-platform")
        return
    members = {"websockets": WEBSOCKETS, "platform": PLATFORM}
    if args.value not in members:
        raise SystemExit("Expected websockets or platform")
    present = registry(members[args.value], 30 if args.command == "await" else 1)
    if args.command == "await" and not present:
        raise SystemExit("Expected WebSockets release was not visible on crates.io.")
    print("true" if present else "false")

if __name__ == "__main__":
    main()
