"""Regenerate private live setup inputs from the verified Pyfa distribution."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from pyfa_adapter.launcher import PYFA_PIN

# GitHub release assets for wxWidgets/Phoenix, tag wxPython-4.3.1. Pyfa's
# flat index locks the URLs but omits hashes. Never resolve them at setup.
LINUX_WHEELS = {
    "cp312": "d31c9f0f50d62184bdd97e0f6d5597aefa07f4d04518549bfa95ea953a546ec7",
    "cp313": "d2317a0ab53dc5afcda390f5ae58ffd3c3ff0af8adf0a7d3c9c68f7f24560085",
    "cp314": "a03da03874bb8882e04a8b0b4e9c5f1e51e12db5af5e453398d4f955d679ea1f",
}


def archive(parent, name):
    path = parent / f"{name}.zip"
    with path.open("rb") as handle:
        if hashlib.file_digest(handle, "sha256").hexdigest() != PYFA_PIN[name + "_zip_sha256"]:
            raise ValueError(f"Wrong {name} archive")
    return zipfile.ZipFile(path)


def export(project, group):
    output = subprocess.check_output([
        "uv", "export", "--offline", "--no-python-downloads", "--no-config", "--frozen",
        "--no-default-groups", "--group", group, "--no-emit-project", "--no-header", "--no-annotate",
    ], cwd=project, text=True)
    lines = [" ".join(line.split()) for line in output.replace("\\\n", "").splitlines()]
    for line in lines:
        if "--hash=sha256:" not in line and not line.startswith("wxpython==4.3.1+ubuntu2204 "):
            raise ValueError(f"Unhashed requirement in {group}: {line}")
    return [s for s in lines if not s.startswith("wxpython==")], [s for s in lines if s.startswith("wxpython==")]


def generate(parent):
    prefix = f"Pyfa-{PYFA_PIN['commit']}/"
    digest = hashlib.sha256()
    with archive(parent, "source") as src, TemporaryDirectory() as tmp:
        paths = sorted(e.filename for e in src.infolist() if not e.is_dir())
        if len(paths) != PYFA_PIN["source_zip_files"]:
            raise ValueError("Unexpected source size")
        for name in paths:
            relative = name.removeprefix(prefix)
            digest.update(relative.encode() + b"\0" + hashlib.sha256(src.read(name)).digest())
        for name in ("pyproject.toml", "uv.lock"):
            (Path(tmp) / name).write_bytes(src.read(prefix + name))
        packages = tomllib.loads(src.read(prefix + "uv.lock").decode())["package"]
        requirements, binary = export(tmp, "wx-binary")
        common, source = export(tmp, "wx-source")
        if (requirements != common or len(binary) != 2 or len(source) != 1
                or not source[0].startswith("wxpython==4.3.1 ")):
            raise ValueError("Review the pinned wx groups")
    with archive(parent, "windows") as windows:
        catalogs = {name.split("/")[2]: hashlib.sha256(windows.read(name)).hexdigest()
                    for name in windows.namelist() if re.fullmatch(r"app/locale/[a-z]{2}_[A-Z]{2}/LC_MESSAGES/lang.mo", name)}
    wx = {p["version"]: p for p in packages if p["name"] == "wxpython"}
    linux = {}
    for wheel in wx["4.3.1+ubuntu2204"]["wheels"]:
        url = wheel["url"]
        abi = url.rsplit("-", 3)[1]
        expected = ("https://github.com/wxWidgets/Phoenix/releases/download/wxPython-4.3.1/"
                    f"wxpython-4.3.1+ubuntu2204-{abi}-{abi}-linux_x86_64.whl")
        if url != expected:
            raise ValueError(url)
        linux[abi] = f"wxpython @ {url} --hash=sha256:{LINUX_WHEELS[abi]}"
    if linux.keys() != LINUX_WHEELS.keys():
        raise ValueError("Incomplete Linux matrix")
    sdist = wx["4.3.1"]["sdist"]
    return dict(commit=PYFA_PIN["commit"], tree=digest.hexdigest(), catalogs=catalogs,
                requirements=requirements, wx=source[0], linux=linux,
                # wxPython 4.3.1 sdist pyproject.toml. requests and packaging
                # are in the runtime export. Hashes are from PyPI wheel metadata.
                build=[
                    "setuptools==83.0.0 --hash=sha256:29b23c360f22f414dc7336bb39178cc7bcbf6021ed2733cde173f09dba19abb3",
                    "sip==6.12.0 --hash=sha256:3f9b5d1dcd7f02d72e425fdae57299b6df31d6fb321be43ca4d0ba3ed3cd88c3",
                    "cython==3.2.4 --hash=sha256:55b6c44cd30821f0b25220ceba6fe636ede48981d2a41b9bbfe3c7902ce44ea7 "
                    "--hash=sha256:f81eda419b5ada7b197bbc3c5f4494090e3884521ffd75a3876c93fbf66c9ca8 "
                    "--hash=sha256:90f43be4eaa6afd58ce20d970bb1657a3627c44e1760630b82aa256ba74b4acb",
                ],
                sdist=f"wxpython @ {sdist['url']} --hash={sdist['hash']}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="Pinned source.zip and windows.zip directory")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    target = ROOT / "pyfa_adapter/runtime.json"
    data = json.dumps(generate(args.reference), indent=2, sort_keys=True) + "\n"
    if args.check:
        if target.read_text(encoding="utf-8") != data:
            raise SystemExit("Stale live setup inputs")
    else:
        target.write_text(data, encoding="utf-8", newline="\n")
