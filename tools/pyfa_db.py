"""Extract only the pinned game database for standalone CI and MCP tests."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from zipfile import ZipFile


def check(path, expected):
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
            raise ValueError(f"SHA-256 mismatch for {path}")


def main(directory):
    launcher = Path(__file__).resolve().parents[1] / "pyfa_adapter/launcher.py"
    pin, _ = json.JSONDecoder().raw_decode(launcher.read_text(encoding="utf-8").split("\nPYFA_PIN = ", 1)[1])
    tag = pin["release"]
    archive = directory / f"pyfa-{tag}-win.zip"
    if not archive.exists():
        url = f"https://github.com/pyfa-org/Pyfa/releases/download/{tag}/{archive.name}"
        subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", archive, url], check=True)
    check(archive, pin["windows_zip_sha256"])
    with ZipFile(archive) as package:
        database = Path(package.extract("app/eve.db", directory))
    check(database, pin["db_sha256"])
    print(database)


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
