"""Check the shipped archive using native binaries and generated notice layouts."""

import csv
from itertools import product
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
import tomllib
import unittest

PRODUCT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PRODUCT))
from pyfa_adapter.launcher import install_names
from tools import prepare


class PackageProperties(unittest.TestCase):
    def test_matching_source_is_relocatable_and_independent_of_checkout_times(self):
        files = {"rufa/.cargo/config.toml": b"[source.vendored-sources]\ndirectory='vendor'\n",
                 "rufa/vendor/crate-1.0/src/lib.rs": b"pub fn build() {}\n",
                 "rufa/vendor/crate-1.0/.cargo-checksum.json": b'{"files":{}}\n',
                 "refine/LICENSE": b"preserve the original line endings\r\n",
                 "notices/credits.txt": b"\x00NOTICE\n",
                 "tools/" + "release/" * 14 + "目录.rs": bytes(range(256)) * 9,
                 "BUILD.md": b""}
        with TemporaryDirectory(prefix="rufa-src-") as temp:
            expected = None
            for i, timestamp in enumerate((0, 946684800, 1700000000)):
                root = Path(temp) / str(i)
                source = root / "new checkout"
                for name in list(files)[::1 if i % 2 else -1]:
                    path = source / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(files[name])
                    os.utime(path, (timestamp, timestamp))
                archive = prepare.archive_source(source, "12345678" + "a" * 32)
                self.assertEqual(archive, root / "rufa-12345678-source.tar.xz")
                payload = archive.read_bytes()
                if expected is not None:
                    self.assertEqual(payload, expected)
                expected = payload
                with tarfile.open(archive, "r:xz") as bundle:
                    for member in bundle:
                        self.assertEqual((member.uid, member.gid, member.mtime), (0, 0, 0))
                    bundle.extractall(root / "offline", filter="data")
                tree = root / "offline/source"
                self.assertEqual({p.relative_to(tree).as_posix(): p.read_bytes()
                                  for p in tree.rglob("*") if p.is_file()}, files)

    def test_install_tree_and_attribution_survive_relocation_and_shared_licenses(self):
        release = Path(os.environ.get("RUFA_NATIVE_BUILD", PRODUCT / "target/release")).resolve()
        library, binary = install_names(sys.platform)
        version = tomllib.loads((PRODUCT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        for timestamp, newline in ((0, "\r\n"), (946684800, "\n")):
            with self.subTest(timestamp=timestamp), TemporaryDirectory(prefix="rufa-package-") as temp:
                root = Path(temp)
                source = root / "source"
                app = source / "rufa"
                build = app / "target/release"
                build.mkdir(parents=True)
                files = {binary: release / binary, library: release / library,
                         "launcher.py": PRODUCT / "pyfa_adapter/launcher.py",
                         "README.md": PRODUCT / "README.md", "LICENSE": PRODUCT / "LICENSE"}
                shutil.copyfile(PRODUCT / "Cargo.toml", app / "Cargo.toml")
                for name, path in files.items():
                    dest = (build / name if name in (library, binary)
                            else app / path.relative_to(PRODUCT))
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(path, dest)
                    os.utime(dest, (timestamp, timestamp))
                for folder in ("skills/use-rufa", "examples"):
                    shutil.copytree(PRODUCT / folder, app / folder)
                    files.update({p.relative_to(PRODUCT).as_posix(): p
                                  for p in (PRODUCT / folder).rglob("*") if p.is_file()})
                (build / "unrelated-file").write_bytes(b"development only")
                (app / "eve.db").write_bytes(b"never distribute the game database")
                notices = source / "notices"
                notices.mkdir()
                (notices / "sources.json").write_bytes(b"{}")
                (notices / "additional").write_bytes(b"independent notice")
                shared = f"shared license{newline}second line".encode()
                labels = []
                with (notices / "cargo-packages.tsv").open("w", encoding="utf-8", newline="") as index:
                    rows = csv.writer(index, delimiter="\t")
                    rows.writerow(("package", "version", "license", "windows", "linux", "macos",
                                   "vendor_notice_paths", "supplemental_paths"))
                    platforms = ("windows", "linux", "macos")
                    for i, flags in enumerate(product(("yes", "no"), repeat=3)):
                        package = f"package-{i}"
                        vendor = app / "vendor" / f"{package}-1.0"
                        vendor.mkdir(parents=True)
                        (vendor / "LICENSE").write_bytes(shared)
                        rows.writerow((package, "1.0", "MIT", *flags, "LICENSE", "additional"))
                        targets = ", ".join(p for p, flag in zip(platforms, flags) if flag == "yes")
                        labels.append(f"{package}-1.0 (MIT) [{targets or 'source only'}]")

                subprocess.run([sys.executable, "-B", PRODUCT / "tools/package.py", "asset"], cwd=app,
                               timeout=60, check=True)
                install = root / "Rufa 合规 1"
                archive = root / ("asset.zip" if sys.platform == "win32" else "asset.tar.gz")
                shutil.unpack_archive(archive, install)
                actual = {p.relative_to(install).as_posix() for p in install.rglob("*") if p.is_file()}
                self.assertEqual(files.keys() | {"THIRD_PARTY_NOTICES.txt"}, actual)
                for name, path in files.items():
                    self.assertEqual(path.read_bytes(), (install / name).read_bytes(), name)
                text = (install / "THIRD_PARTY_NOTICES.txt").read_bytes()
                self.assertEqual(1, text.count(shared))
                self.assertEqual(1, text.count(b"independent notice"))
                for label, path in product(labels, ("LICENSE", "additional")):
                    self.assertEqual(1, text.count(f"{label}  {path}\n".encode()))
                self.assertEqual(f"rufa {version}", subprocess.check_output(
                    [install / binary, "--version"], cwd=root, text=True, timeout=10).strip())


if __name__ == "__main__":
    unittest.main()
