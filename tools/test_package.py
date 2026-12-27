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
from tools import check_native, prepare


class PackageProperties(unittest.TestCase):
    def test_local_source_codec_is_limited_to_the_prepared_release_graph(self):
        def direct_dependencies(*options):
            tree = subprocess.check_output(
                ["cargo", "tree", "--offline", "--locked", "--edges", "normal,build", "--depth", "1",
                 "--prefix", "none", "--format", "{p}", *options], cwd=PRODUCT, text=True)
            return {line.split()[0] for line in tree.splitlines()}

        for options in ((), ("--no-default-features", "--features", "refine-engine")):
            with self.subTest(options=options):
                self.assertNotIn("postcard", direct_dependencies(*options))
        self.assertIn("postcard", direct_dependencies("--features", "prepared-local"))

    def test_prepared_local_source_tracks_dogma_and_dependency_changes_across_checkouts(self):
        inputs = ["Cargo.lock", "Cargo.toml", "build.rs", "pyfa_adapter/launcher.py",
                  "src/refine_data.rs", "src/refine_data/fleet_bursts.rs", "src/catalog_dogma.json"]
        with TemporaryDirectory(prefix="rufa-inputs-") as root:
            expected = None
            for i, order in enumerate((inputs, reversed(inputs))):
                product = Path(root) / str(i)
                for name in order:
                    path = product / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(name.encode())
                (product / "target").mkdir()
                (product / "target/rufa").write_text(str(i), encoding="utf-8")
                key = check_native.local_source_key(product)
                if expected is None:
                    expected = key
                self.assertEqual(expected, key)
                for name in inputs:
                    with self.subTest(file=name):
                        path = product / name
                        path.write_bytes(b"updated")
                        self.assertNotEqual(key, check_native.local_source_key(product))
                        path.write_bytes(name.encode())

    def test_large_offline_inputs_are_not_duplicated_verbatim_in_native_artifacts(self):
        release = Path(os.environ.get("RUFA_NATIVE_BUILD", PRODUCT / "target/release")).resolve()
        inputs = [PRODUCT / "pyfa_adapter/launcher.py", PRODUCT / "pyfa_adapter/runtime.json",
                  PRODUCT / "src/preview/pyfa_port_aliases.tsv",
                  *(PRODUCT / "src").glob("catalog*dogma.json"),
                  *(PRODUCT / "src").glob("pyfa_builtin*.json"),
                  *(PRODUCT / "src/preview").glob("pyfa*.json")]
        for name in install_names(sys.platform):
            data = (release / name).read_bytes()
            for path in inputs:
                if path.stat().st_size >= 16 * 1024:
                    with self.subTest(artifact=name, asset=path.name):
                        self.assertEqual(data.find(path.read_bytes()), -1)

    def test_matching_source_is_relocatable_and_independent_of_checkout_times(self):
        files = {"rufa/.cargo/config.toml": b"[source.vendored-sources]\ndirectory='vendor'\n",
                 "refine/LICENSE": b"preserve the original line endings\r\n",
                 "notices/credits.txt": b"\x00NOTICE\n",
                 "tools/" + "release/" * 14 + "目录.rs": bytes(range(256)) * 9,
                 "BUILD.md": b""}
        for crate, member in product(("a-1", "b-2", "c-3"), ("src/lib.rs", "src/io.rs", ".cargo-checksum.json", "LICENSE")):
            files[f"rufa/vendor/{crate}/{member}"] = f"{crate}/{member}".encode()
        with TemporaryDirectory(prefix="rufa-src-") as temp:
            expected = None
            for i, timestamp in enumerate((0, 946684800, 1700000000)):
                root = Path(temp) / str(i)
                source = root / "new checkout"
                (source / "empty").mkdir(parents=True)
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
                    names = bundle.getnames()
                    self.assertEqual(len(names), len(set(names)))
                    self.assertTrue(bundle.getmember("source/empty").isdir())
                    for suffix in ("src/lib.rs", "src/io.rs", ".cargo-checksum.json"):
                        rows = [i for i, name in enumerate(names) if name.endswith("/" + suffix)]
                        self.assertEqual(rows, list(range(rows[0], rows[0] + 3)))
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
        extract = ["tar", "-xf"]
        if sys.platform == "win32":
            # Some Windows tar builds delegate XZ to an external filter that
            # can stall. Exercise the documented alternate extractor there.
            version_info = (subprocess.check_output(["tar", "--version"], timeout=10)
                            if shutil.which("tar") else b"tar unavailable")
            if b"liblzma" not in version_info.lower():
                extract = [sys.executable, "-m", "tarfile", "--filter", "data", "-e"]
            print(version_info.decode(errors="replace").strip(), "using", extract, flush=True)
        for timestamp, newline in ((0, "\r\n"), (946684800, "\n")):
            with self.subTest(timestamp=timestamp), TemporaryDirectory(prefix="rufa-package-") as temp:
                root = Path(temp)
                source = root / "source"
                app = source / "rufa"
                build = app / "target/release"
                build.mkdir(parents=True)
                files = {binary: release / binary, library: release / library,
                         "launcher.py": PRODUCT / "pyfa_adapter/launcher.py",
                         "LICENSE": PRODUCT / "LICENSE", "README.md": PRODUCT / "README.md"}
                files.update({p.relative_to(PRODUCT).as_posix(): p for p in (PRODUCT / "docs").rglob("*")
                              if p.is_file()})
                shutil.copyfile(PRODUCT / "Cargo.toml", app / "Cargo.toml")
                for name, path in files.items():
                    dest = (build / name if name in (library, binary)
                            else app / path.relative_to(PRODUCT))
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(path, dest)
                    os.utime(dest, (timestamp, timestamp))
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
                archive = root / "asset.tar.xz"
                install.mkdir()
                # Use the same extraction command as the installation guide.
                subprocess.run([*extract, Path("..") / archive.name], cwd=install, check=True, timeout=30)
                with tarfile.open(archive, "r:xz") as bundle:
                    self.assertCountEqual(bundle.getnames(), files.keys() | {"THIRD_PARTY_NOTICES.txt"})
                    for member in bundle:
                        self.assertTrue(member.isfile())
                        self.assertEqual((member.uid, member.gid, member.mtime), (0, 0, 0))
                        self.assertEqual(member.mode, 0o755 if member.name == binary else 0o644)
                actual = {p.relative_to(install).as_posix() for p in install.rglob("*") if p.is_file()}
                self.assertEqual(files.keys() | {"THIRD_PARTY_NOTICES.txt"}, actual)
                for name, path in files.items():
                    self.assertEqual(path.read_bytes(), (install / name).read_bytes(), name)
                readme = (install / "README.md").read_text(encoding="utf-8")
                for guide in ("docs/managed-pyfa.md", "docs/esi-setup.md"):
                    self.assertIn(f"]({guide})", readme)
                    self.assertIn("](../README.md#setup)", (install / guide).read_text(encoding="utf-8"))
                text = (install / "THIRD_PARTY_NOTICES.txt").read_bytes()
                self.assertEqual(1, text.count(shared))
                self.assertEqual(1, text.count(b"independent notice"))
                for label, path in product(labels, ("LICENSE", "additional")):
                    self.assertEqual(1, text.count(f"{label}  {path}\n".encode()))
                self.assertEqual(f"rufa {version}", subprocess.check_output(
                    [install / binary, "--version"], cwd=root, text=True, timeout=10).strip())


if __name__ == "__main__":
    unittest.main()
