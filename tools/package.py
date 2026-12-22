"""Package a native build from an extracted source release with its notices."""

import csv
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from pyfa_adapter.launcher import install_names


def write_notices(source, destination):
    """Group identical texts while crediting every package and original file."""
    notices = source / "notices"
    index = notices / "cargo-packages.tsv"
    groups = {}

    def add(path, label):
        # Preserve original line endings and fail on non-UTF-8 notices.
        text = path.read_bytes().decode("utf-8")
        groups.setdefault(text, []).append(label)

    # The package index and provenance manifest stay in the source download.
    for path in sorted(notices.rglob("*"), key=Path.as_posix):
        if path.is_file() and path not in (index, notices / "sources.json"):
            add(path, path.relative_to(notices).as_posix())

    with index.open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            crate = f"{row['package']}-{row['version']}"
            targets = ", ".join(key for key in ("windows", "linux", "macos") if row[key] == "yes")
            label = f"{crate} ({row['license']}) [{targets or 'source only'}]"
            vendor = source / "rufa/vendor" / crate
            for base, column in ((vendor, "vendor_notice_paths"), (notices, "supplemental_paths")):
                for path in filter(None, row[column].split("; ")):
                    add(base / path, f"{label}  {path}")

    with destination.open("w", encoding="utf-8", newline="\n") as output:
        output.write("Rufa third-party notices\n\n"
                     "Each text applies to all files listed above it. The matching source\n"
                     "download contains the original files and notices/cargo-packages.tsv.\n"
                     "Brackets identify each platform's resolved Cargo graph, including build dependencies.\n")
        for text, labels in groups.items():
            output.write("\n" + "=" * 72 + "\n")
            output.write("\n".join(labels) + "\n\n")
            output.write(text)
            output.write("\n")


def package(asset):
    product = Path.cwd()
    source = product.parent
    release = product / "target/release"
    windows = sys.platform == "win32"
    library, binary = install_names(sys.platform)
    version = tomllib.loads((product / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if subprocess.check_output([release / binary, "--version"], text=True).strip() != f"rufa {version}":
        raise ValueError("Unexpected executable version")

    stage = source.parent / "stage"
    stage.mkdir()
    for path in (release / binary, release / library, product / "pyfa_adapter/launcher.py", product / "LICENSE"):
        shutil.copy2(path, stage)

    if (product / "README.zh-CN.md").is_file():
        shutil.copy2(product / "README.md", stage)
        guide = (product / "README.zh-CN.md").read_text(encoding="utf-8")
        (stage / "README.zh-CN.md").write_text(
            guide.replace("](pyfa_adapter/launcher.py)", "](launcher.py)"), encoding="utf-8")
        shutil.copytree(product / "skills/use-rufa", stage / "skills/use-rufa")
        shutil.copytree(product / "examples", stage / "examples")
    write_notices(source, stage / "THIRD_PARTY_NOTICES.txt")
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
