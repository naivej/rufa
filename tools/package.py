"""Package a native build from an extracted source release with its notices."""

import csv
import lzma
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tomllib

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
    library, binary = install_names(sys.platform)
    version = tomllib.loads((product / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if subprocess.check_output([release / binary, "--version"], text=True).strip() != f"rufa {version}":
        raise ValueError("Unexpected executable version")

    stage = source.parent / "stage"
    stage.mkdir()
    for path in (release / binary, release / library, product / "pyfa_adapter/launcher.py",
                 product / "LICENSE", product / "README.md"):
        shutil.copy2(path, stage)
    # Keep the tagged README and its relative setup links together after extraction.
    shutil.copytree(product / "docs", stage / "docs")
    docs = sorted(path.relative_to(stage).as_posix() for path in (stage / "docs").rglob("*") if path.is_file())

    write_notices(source, stage / "THIRD_PARTY_NOTICES.txt")
    # One 16 MiB dictionary lets the executable and Pyfa library share
    # repeated code. Normalize x86 branch addresses only on x86 targets.
    filters = [] if sys.platform == "darwin" else [{"id": lzma.FILTER_X86}]
    filters.append({"id": lzma.FILTER_LZMA2, "preset": 7})
    output = source.parent / f"{asset}.tar.xz"
    with lzma.open(output, "wb", filters=filters) as stream, tarfile.open(fileobj=stream, mode="w|") as archive:
        for name in (binary, library, "launcher.py", "LICENSE", "THIRD_PARTY_NOTICES.txt", "README.md", *docs):
            with (stage / name).open("rb") as data:
                member = tarfile.TarInfo(name)
                member.size = (stage / name).stat().st_size
                member.mode = 0o755 if name == binary else 0o644
                archive.addfile(member, data)


if __name__ == "__main__":
    package(sys.argv[1])
