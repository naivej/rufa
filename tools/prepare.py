"""Assemble verified source from development pins or a standalone Rufa tag.

Edit in rufa_dev/tools/release/source and refresh Rufa's copy with freeze.py.
"""

import argparse
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib
from urllib.request import urlopen
from zipfile import ZipFile


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
TARGETS = {
    "windows": "x86_64-pc-windows-msvc",
    "linux": "x86_64-unknown-linux-gnu",
    "macos": "aarch64-apple-darwin",
}
GENERATOR_INPUTS = (
    "tools/pyfa/builtin_combat_profiles.py", "tools/pyfa/catalog_bundle.py",
    "tools/pyfa/fixture_oracle.py", "tools/pyfa/legacy_eft_oracle.py", "tools/pyfa/market_item_attributes.py",
    "tools/pyfa/pin.py", "tools/pyfa/tengu_dogma.py",
    "tools/mcp/market_inspect.py", "tools/mcp/market_replacements.py", "tools/mcp/market_search.py",
    "tools/mcp/preview.py",
)
ITEM_EFFECTS_GENERATOR = "tools/pyfa/item_effects.py"
SELECTION_INPUTS = ("tools/pyfa/release_selections.py", "tools/pyfa/release_dogma_selections.json")
BUILD_FILES = {"BUILD.md": "tools/release/source/README.md", "regenerate.py": "tools/release/source/regenerate.py"}
RECIPE_INPUTS = (*SELECTION_INPUTS, "tools/release/source/prepare.py", *BUILD_FILES.values(),
                 "tools/release/source/notices.json")
NOTICE_NAME = re.compile(r"^(unlicense|licen[cs]e|copying|copyright|notice|authors|patents|third[-_ ]party)($|[._ -])", re.I)
UNBUNDLED = re.compile(r"(^|/)(\.git|\.pyfa-fixture-work|\.env|eve\.db|saveddata\.db|registration\.json|credentials\.json)(/|$)", re.I)


def run(*args, cwd=ROOT, env=None):
    return subprocess.check_output(args, cwd=cwd, env=env)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def file_digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def submodule(development, name):
    entry = run("git", "ls-tree", development, "--", name).decode().strip()
    mode, kind, revision, path = entry.split()
    if (mode, kind, path) != ("160000", "commit", name):
        raise ValueError(f"Expected a pinned {name} submodule")
    return revision


def commit(ref):
    return run("git", "rev-parse", "--verify", f"{ref}^{{commit}}").decode().strip()


def read_recipe(ref):
    revision = commit(ref) if ref else None
    files = {path: run("git", "show", f"{revision}:{path}") if revision else (ROOT / path).read_bytes()
             for path in RECIPE_INPUTS}
    recipe_script = files["tools/release/source/prepare.py"].replace(b"\r\n", b"\n")
    running_script = Path(__file__).read_bytes().replace(b"\r\n", b"\n")
    if recipe_script != running_script:
        raise ValueError("Run the packaging script from the selected recipe revision")
    return revision, files


def extract_tree(source, checkout, revision, prefix="", paths=()):
    args = ("--", *paths) if paths else ()
    data = run("git", "-c", "core.autocrlf=false", "archive", "--format=tar", f"--prefix={prefix}",
               revision, *args, cwd=checkout)
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for entry in archive.getmembers():
            if UNBUNDLED.search(entry.name):
                raise ValueError(f"Unexpected release source member {entry.name}")
        archive.extractall(source, filter="data")


def read_pyfa_pin(product):
    launcher = (product / "pyfa_adapter/launcher.py").read_text(encoding="utf-8")
    return json.JSONDecoder().raw_decode(launcher.split("\nPYFA_PIN = ", 1)[1])[0]


def download_notice(path, expected, marker="", header_lines=None):
    url = "https://raw.githubusercontent.com/" + path
    with urlopen(url, timeout=30) as response:
        if header_lines is None:
            data = response.read(1_000_001)
        else:
            data = b"".join(response.readline() for _ in range(header_lines)).replace(b"\r\n", b"\n")
    if marker:
        data = data[data.index(marker.encode("utf-8")):]
    if digest(data) != expected:
        raise ValueError(f"Notice SHA-256 differs at {url}")
    return data


def pack_notices(source, manifest):
    output = source / "notices"
    output.mkdir()
    for name, fields in manifest["upstream_files"].items():
        (output / name).write_bytes(download_notice(*fields))

    effects = has_item_effects(source / "rufa")
    if effects:
        for name, fields in manifest["item_effects_notices"].items():
            (output / name).write_bytes(download_notice(*fields))

    vendor = source / "rufa/vendor"
    for crate, expected in manifest["vendor_revisions"].items():
        revision = json.loads((vendor / crate / ".cargo_vcs_info.json").read_bytes())["git"]["sha1"]
        if revision != expected:
            raise ValueError(f"Notice source revision differs for {crate}")
    notice = manifest["vendor_notice"]
    data = (vendor / notice["source"]).read_bytes()
    if digest(data) != notice["sha256"]:
        raise ValueError("Vendored Wasmtime license differs from the pinned notice")
    (output / notice["filename"]).write_bytes(data)

    (output / "CCP-GAME-DATA-NOTICE.md").write_text(
        '# EVE Online game data and trademarks\n\n© 2014 CCP hf. All rights reserved. "EVE", "EVE Online", "CCP", '
        'and all related logos and images are trademarks or registered trademarks of CCP hf.\n\n'
        'EVE data and marks remain subject to CCP\'s rights and terms. '
        '[CCP Developer License Agreement](https://developers.eveonline.com/license-agreement)\n',
        encoding="utf-8", newline="\n")
    pyfa = "https://github.com/pyfa-org/Pyfa"
    revision = manifest["pyfa_commit"]
    attributions = (
        ("Damage presets", 2010, "Diego Duclos", "service/damagePattern.py"),
        ("Target presets", 2014, "Ryan Holmes", "service/targetProfile.py"),
        ("Market and replacement overrides", 2010, "Diego Duclos", "service/market.py"),
        ("Market search and default jargon", 2018, "Filip Sufitchi", "service/jargon/resources.py"),
        ("Synchronizer constants", 2019, "Ryan Holmes", "eos/const.py"),
        ("EFT behavior", 2014, "Ryan Holmes", "service/port/eft.py"),
        ("Dogma effect handler metadata" if effects else "Effect labels", 2010, "Diego Duclos", "eos/effects.py"),
        ("Omega computation", 2012, "Diego Duclos", "db_update.py"),
    )
    lines = ["# Pinned Pyfa attribution", "", f"Pyfa {manifest['pyfa_release']} supplies the following inputs.",
             "Preserve the license and notices of the referenced files, including their distinct LGPL headers.", ""]
    lines.extend(f"- {subject}. Copyright (C) {year} {owner}. "
                 f"[{path}]({pyfa}/blob/{revision}/{path})" for subject, year, owner, path in attributions)
    if effects:
        lines.extend(("", "## Item Stats Effects", "",
                      "Effect membership and names come from the CCP game database supplied with Pyfa. "
                      "Keep the [CCP game-data notice](CCP-GAME-DATA-NOTICE.md) with that projection.",
                      f"The Active defaults and ordered type tags use the [Effect model]({pyfa}/blob/{revision}/eos/gamedata.py) "
                      f"and the [effect declarations]({pyfa}/blob/{revision}/eos/effects.py). "
                      "The original file notices accompany this archive as "
                      f"[gamedata.py](Pyfa-{manifest['pyfa_release']}-eos-gamedata-NOTICE.txt) and "
                      f"[effects.py](Pyfa-{manifest['pyfa_release']}-eos-effects-NOTICE.txt)."))
    lines.extend(("", f"Default Market jargon comes from [defaults.yaml]({pyfa}/blob/{revision}/service/jargon/defaults.yaml). "
                  "The Pyfa jargon package is licensed under GPL-3.0-or-later.",
                  f"The original import alias tables are in [service/conversions]({pyfa}/tree/{revision}/service/conversions).",
                  "The managed launcher uses the operator's separately obtained pinned Pyfa source and runtime.", ""))
    (output / "PYFA-ATTRIBUTION.md").write_text("\n".join(lines), encoding="utf-8", newline="\n")


def verify_vendored_packages(product, clean_home):
    """Resolve each release graph using only the extracted source and an empty cache."""
    vendor = product / "vendor"
    # The release executable embeds game data. Include its serializer in
    # dependency verification and credits even though normal builds omit it.
    with (product / "Cargo.toml").open("rb") as manifest:
        features = tomllib.load(manifest).get("features", {})
    release = ("--features", "prepared-local") if "prepared-local" in features else ()
    graphs = {}
    env = {**os.environ, "CARGO_HOME": str(clean_home)}
    for platform, target in TARGETS.items():
        metadata = json.loads(run("cargo", "metadata", "--offline", "--locked", "--format-version", "1",
                                  "--filter-platform", target, *release, cwd=product, env=env))
        verified = {}
        for row in metadata["packages"]:
            path = Path(row["manifest_path"]).resolve()
            if path == product / "Cargo.toml":
                verified[(row["name"], row["version"])] = None
                continue
            name = f"{row['name']}-{row['version']}"
            if path != vendor / name / "Cargo.toml":
                raise ValueError(f"{target} resolved {name} outside the vendored sources")
            verified[(row["name"], row["version"])] = name

        # Metadata can unify optional features from other targets (e.g. both
        # reqwest TLS backends). Use the native build graph for attribution.
        tree = run("cargo", "tree", "--offline", "--locked", "--target", target, "--edges", "normal,build",
                   "--prefix", "none", "--format", "{p}", *release, cwd=product, env=env).decode()
        packages = set()
        for line in tree.splitlines():
            crate, version, *_ = line.split()
            key = (crate, version.removeprefix("v"))
            if key not in verified:
                raise ValueError(f"{target} builds an unverified dependency: {line}")
            if crate in {"openssl", "openssl-sys", "openssl-src"}:
                raise ValueError(f"{target} must not require OpenSSL: {line}")
            if verified[key]:
                packages.add(verified[key])
        if not packages:
            raise ValueError(f"Empty dependency tree for {target}")
        graphs[platform] = packages
    return graphs


def write_notice_index(source, locked, graphs, manifest):
    vendor = source / "rufa/vendor"
    expected = {f"{row['name']}-{row['version']}": row for row in locked if "source" in row}
    actual = {path.name for path in vendor.iterdir() if path.is_dir()}
    if expected.keys() != actual:
        raise ValueError("Vendor contents differ from Cargo.lock")
    output = source / "notices"
    with (output / "cargo-packages.tsv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(("package", "version", *TARGETS, "license", "vendor_notice_paths", "supplemental_paths"))
        for name, locked_crate in sorted(expected.items()):
            crate = vendor / name
            package = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8"))["package"]
            records = json.loads((crate / ".cargo-checksum.json").read_bytes())
            if records["package"] != locked_crate.get("checksum"):
                raise ValueError(f"Package checksum differs from Cargo.lock for {name}")
            supplement_checksum = manifest["locked_checksums"].get(name)
            if supplement_checksum and supplement_checksum != records["package"]:
                raise ValueError(f"Notice pin checksum differs for {name}")
            notices = {path for path in records["files"] if NOTICE_NAME.match(Path(path).name)}
            if license_file := package.get("license-file"):
                notices.add(license_file)
            for path in notices:
                if records["files"].get(path) != file_digest(crate / path):
                    raise ValueError(f"Changed notice in {name}: {path}")
            supplements = manifest["supplements"].get(name, ())
            if not notices and not supplements:
                raise ValueError(f"No original or supplemental notice recorded for {name}")
            for path in supplements:
                if not (output / path).is_file():
                    raise ValueError(f"Missing supplemental notice for {name}: {path}")
            targets = ["yes" if name in graphs[platform] else "no" for platform in TARGETS]
            writer.writerow((package["name"], package["version"], *targets,
                             package.get("license", ""), "; ".join(sorted(notices)), "; ".join(supplements)))


def verify_refine(source, locked, revision):
    refine = next(row for row in locked if row["name"] == "refine-core")
    if refine["source"].split("#")[-1] != revision:
        raise ValueError("The development Refine gitlink differs from the product lockfile")
    refine_repo = source / "refine"
    vendor = source / f"rufa/vendor/refine-core-{refine['version']}"
    for file in (refine_repo / "refine-core/src").rglob("*"):
        if file.is_file() and file_digest(file) != file_digest(vendor / file.relative_to(refine_repo / "refine-core")):
            raise ValueError(f"Vendored Refine source differs at {file.name}")
    if file_digest(refine_repo / "LICENSE") != file_digest(source / "rufa/LICENSE"):
        raise ValueError("Rufa and Refine license copies differ")


def normalize(entry):
    entry.uid = entry.gid = entry.mtime = 0
    entry.uname = entry.gname = ""
    return entry


def archive_source(source, product_revision):
    """Keep the full offline dependency tree in one deterministic XZ stream."""
    archive = source.parent / f"rufa-{product_revision[:8]}-source.tar.xz"
    # Keep related inputs near each other in the 16 MiB dictionary. In
    # particular, different crate versions often contain the same source
    # paths. Preserve every directory, checksum, license and platform file.
    directories = [Path()]
    files = []
    for directory in directories:
        with os.scandir(source / directory) as entries:
            for entry in entries:
                path = directory / entry.name
                if entry.is_dir(follow_symlinks=False):
                    directories.append(path)
                else:
                    files.append(path)

    def order(path):
        within_crate = "/".join(path.parts[3:]) if path.parts[:2] == ("rufa", "vendor") else path.name
        return path.suffix.lower(), within_crate, path.as_posix()

    with tarfile.open(archive, "w:xz", preset=7) as contents:
        for path in sorted(directories, key=Path.as_posix) + sorted(files, key=order):
            contents.add(source / path, arcname=Path("source") / path, recursive=False, filter=normalize)
    return archive


def source_manifest(source, vendor, revisions, recipe_files):
    product = source / "rufa"
    catalog = sorted((product / "src").glob("catalog*dogma.json"))
    tables = ("src/pyfa_builtin_combat_profiles.json", "src/preview/eft_cfg_charge_aliases.txt",
              "src/preview/pyfa_market.json", "src/preview/pyfa_market_item_attributes.json",
              "src/preview/pyfa_market_search.json", "src/preview/pyfa_port_aliases.tsv",
              "src/preview/pyfa_replacements.json")
    # The current recipe can package a development pin from before this projection.
    if (product / "src/preview/pyfa_market_damage_weights.json").is_file():
        tables += ("src/preview/pyfa_market_damage_weights.json",)
    if (product / "src/pyfa_db_blocks.json").is_file():
        tables += ("src/pyfa_db_blocks.json",)
    if (product / "pyfa_adapter/runtime.json").is_file():
        tables += ("pyfa_adapter/runtime.json", "tools/managed_runtime.py")
    if has_item_effects(product):
        tables += ("src/preview/pyfa_item_effects.json",)
    build = ("Cargo.lock", "Cargo.toml", "LICENSE", "README.md", "build.rs", "rust-toolchain.toml", ".cargo/config.toml",
             "pyfa_adapter/launcher.py", "tools/package.py", *tables)
    for tool in ("tools/check_native.py", "tools/test_vault.py", "tools/test_launcher.py",
                 "tools/test_package.py", "tools/pyfa_db.py"):
        if (product / tool).is_file():
            build += (tool,)
    # The offline native checks depend on the saved-data schema, synthetic
    # characters, fitting examples and recorded provider replies.
    fixtures = sorted(path for path in (product / "tests/fixtures").glob("*") if path.is_file())
    docs = sorted(path for path in (product / "docs").rglob("*") if path.is_file())
    assets = [*(product / path for path in build), *catalog, *fixtures, *docs, *sorted(vendor.glob("*/.cargo-checksum.json")),
              *(source / path for path in (*generator_inputs(product), *SELECTION_INPUTS)),
              *sorted((source / "notices").iterdir()), source / "refine/LICENSE",
              *(source / path for path in BUILD_FILES)]
    return {**revisions, "recipe_material": {path: digest(data) for path, data in recipe_files.items()},
            "build_assets": {path.relative_to(source).as_posix(): file_digest(path) for path in assets}}


def has_item_effects(product):
    return (product / "src/preview/item_effects.rs").is_file()


def generator_inputs(product):
    if has_item_effects(product):
        return (*GENERATOR_INPUTS, ITEM_EFFECTS_GENERATOR)
    return GENERATOR_INPUTS


def development_source(source, args):
    revision = commit(args.development_ref)
    recipe_revision, recipe_files = read_recipe(args.recipe_ref)
    product_revision, refine_revision = (submodule(revision, name) for name in ("rufa", "refine"))
    extract_tree(source, ROOT / "rufa", product_revision, "rufa/")
    extract_tree(source, ROOT / "refine", refine_revision, "refine/")
    product = source / "rufa"
    extract_tree(source, ROOT, revision, paths=generator_inputs(product))
    for path in SELECTION_INPUTS:
        (source / path).write_bytes(recipe_files[path])
    return revision, recipe_revision, product_revision, refine_revision, recipe_files


def standalone_source(source):
    checkout = HERE.parent
    revision = run("git", "rev-parse", "HEAD", cwd=checkout).decode().strip()
    extract_tree(source, checkout, revision, "rufa/")
    product = source / "rufa"
    manifest = tomllib.loads((product / "Cargo.toml").read_text(encoding="utf-8"))
    refine = manifest["dependencies"]["refine-core"]
    upstream = "https://github.com/naivej/refine"
    if refine["git"] != upstream or not re.fullmatch("[0-9a-f]{40}", refine["rev"]):
        raise ValueError("Expected a pinned Refine commit")
    repo = source.parent / "refine-checkout"
    run("git", "init", "--quiet", str(repo), cwd=checkout)
    run("git", "fetch", "--depth=1", upstream, refine["rev"], cwd=repo)
    extract_tree(source, repo, refine["rev"], "refine/")

    recipe_files = {"tools/release/source/prepare.py": (product / "tools/prepare.py").read_bytes()}
    with ZipFile(product / "tools/source-inputs.zip") as inputs:
        for path in (*generator_inputs(product), *SELECTION_INPUTS):
            inputs.extract(path, source)
        for path in RECIPE_INPUTS:
            if path not in recipe_files:
                recipe_files[path] = inputs.read(path)
    # The product commit fixes both the recipe and the exported generator inputs.
    return None, revision, revision, refine["rev"], recipe_files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--development-ref", default="HEAD", help="development commit pinning Rufa and Refine")
    parser.add_argument("--recipe-ref", help="commit supplying the packaging recipe, or omit to hash a working copy")
    parser.add_argument("--standalone", action="store_true", help="use the tagged Rufa checkout and its frozen inputs")
    parser.add_argument("--output", required=True, type=Path, help="a new staging and archive directory")
    args = parser.parse_args()
    output = args.output.resolve()
    source = output / "source"
    output.mkdir(parents=True, exist_ok=False)
    source.mkdir()
    revision, recipe_revision, product_revision, refine_revision, recipe_files = (
        standalone_source(source) if args.standalone else development_source(source, args))
    product = source / "rufa"

    pin = read_pyfa_pin(product)
    notice_manifest = recipe_files["tools/release/source/notices.json"]
    manifest = json.loads(notice_manifest)
    if (pin["commit"], pin["release"]) != (manifest["pyfa_commit"], manifest["pyfa_release"]):
        raise ValueError("Pyfa notice references need updating for the new source pin")
    locked = tomllib.loads((product / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    config = run("cargo", "vendor", "--locked", "--versioned-dirs", "vendor", cwd=product)
    if tomllib.loads(config.decode())["source"]["vendored-sources"]["directory"] != "vendor":
        raise ValueError("Cargo generated a non-portable vendor configuration")
    (product / ".cargo").mkdir(exist_ok=True)
    (product / ".cargo/config.toml").write_bytes(config)
    clean_home = output / "verify-cargo-home"
    clean_home.mkdir()
    vendor = product / "vendor"
    graphs = verify_vendored_packages(product, clean_home)
    verify_refine(source, locked, refine_revision)
    pack_notices(source, manifest)
    write_notice_index(source, locked, graphs, manifest)
    (source / "notices/sources.json").write_bytes(notice_manifest)
    for name, path in BUILD_FILES.items():
        (source / name).write_bytes(recipe_files[path])
    revisions = {"development": revision, "recipe": recipe_revision, "rufa": product_revision,
                 "refine": refine_revision, "pyfa": pin["commit"]}
    sources = source / "SOURCE-MANIFEST.json"
    sources.write_text(json.dumps(source_manifest(source, vendor, revisions, recipe_files), indent=2) + "\n",
                       encoding="utf-8", newline="\n")

    archive = archive_source(source, product_revision)
    receipt = {**revisions, "archive": archive.name, "sha256": file_digest(archive),
               "source_manifest_sha256": file_digest(sources),
               **{f"{platform}_packages": len(packages) + 1 for platform, packages in graphs.items()}}
    (output / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print(f"{archive} SHA-256 {receipt['sha256']}")


if __name__ == "__main__":
    main()
