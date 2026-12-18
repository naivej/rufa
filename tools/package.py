"""Package a native build from an extracted source release with its notices."""

import csv
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile


def package(asset):
    product = Path.cwd()
    source = product.parent
    release = product / "target/release"
    windows = sys.platform == "win32"
    binary = "rufa.exe" if windows else "rufa"
    version = tomllib.loads((product / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if subprocess.check_output([release / binary, "--version"], text=True).strip() != f"rufa {version}":
        raise ValueError("Unexpected executable version")

    stage = source.parent / "stage"
    stage.mkdir()
    for path in (release / binary, product / "LICENSE", product / "README.md"):
        shutil.copy2(path, stage)
    shutil.copytree(product / "skills", stage / "skills")
    if windows:
        shutil.copy2(release / "rufa.dll", stage)
        shutil.copytree(product / "pyfa_adapter", stage / "pyfa_adapter")

    notices = stage / "notices"
    shutil.copytree(source / "notices", notices)
    with (notices / "cargo-packages.tsv").open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            crate = f"{row['package']}-{row['version']}"
            for path in filter(None, row["vendor_notice_paths"].split("; ")):
                target = notices / "vendor" / crate / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(product / "vendor" / crate / path, target)
    if windows:
        # Source tar entries use the Unix epoch. ZIP dates start in 1980.
        with ZipFile(source.parent / f"{asset}.zip", "w", ZIP_DEFLATED, strict_timestamps=False) as archive:
            for path in sorted(stage.rglob("*")):
                if path.is_file():
                    archive.write(path, path.relative_to(stage))
    else:
        shutil.make_archive(str(source.parent / asset), "gztar", stage)


if __name__ == "__main__":
    package(sys.argv[1])
