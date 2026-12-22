"""Combine four pack.py directories into a new private, offline rehearsal.

Run assemble.py OUTPUT MAC LINUX MSVC GNU --version VERSION --commit FULL_SHA.
The four directories may be supplied in any order. Only OUTPUT/attachments
follows the mirror layout. This tool never publishes or attests to OS tests.
"""
import argparse
import os
from pathlib import Path
import re
import runpy
import shutil
import tarfile
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
verify = runpy.run_path(str(HERE / "verify.py"))
pack = verify["tools"]
require, load, digest = (pack[k] for k in ("require", "load", "digest"))
MARKER = "PRIVATE-PREFLIGHT.json"
META_LIMIT = 4 * 1024 * 1024


def inspect_payload(archive, info, work):
    """Reuse the installer inventory check. Never run a target executable."""
    target = info["target"]
    root = work / target
    files = info["files"]
    cli = "ku.exe" if "windows" in target else "ku"
    required = {cli, "libku.rlib", "ku-runtime.json", "ku-runtime-deps.json", "RELEASE.json",
                "INSTALL.md", "LICENSE", "NOTICE", "THIRD_PARTY.json",
                "docs/interop-python.md", "docs/interop-rust-go-js.md"}
    require(required <= files.keys(), "incomplete SDK: " + target)
    require(type(info["entry_count"]) is int and info["entry_count"] == len(files), "entry count")
    for path, row in files.items():
        require(type(row["size"]) is int and row["size"] >= 0
                and re.fullmatch("[a-f0-9]{64}", row["sha256"]), "invalid file record: " + path)
    require(files[cli]["sha256"] == info["cli_sha256"] and files[cli]["size"] > 0
            and files["libku.rlib"]["sha256"] == info["sdk_library_sha256"]
            and files["libku.rlib"]["size"] > 0, "CLI or SDK hash mismatch")
    verify["unpack"](archive, root, info)
    keys = ("version", "source_commit", "target", "bundle_id", "cli_sha256", "sdk_library_sha256",
            "rust_toolchain", "default_backend", "foreign_application_companions")
    require(load(root / "RELEASE.json") == {k: info[k] for k in keys}, "embedded release mismatch")
    sdk = load(root / "ku-runtime.json")
    deps = load(root / "ku-runtime-deps.json")
    require(sdk["host"] == sdk["runtime_target"] == target and sdk["profile"] == "release"
            and sdk["source_commit"] == info["source_commit"] and sdk["ku_version"] == info["version"]
            and sdk["bundle_id"] == deps["bundle_id"] == info["bundle_id"]
            and sdk["rustc"]["toolchain"] == info["rust_toolchain"]
            and sdk["cli"] == {"path": cli, "bytes": files[cli]["size"], "sha256": info["cli_sha256"]}
            and sdk["runtime_rlib"] == "libku.rlib" and sdk["dependency_manifest"] == "ku-runtime-deps.json"
            and sdk["dependency_manifest_sha256"] == files["ku-runtime-deps.json"]["sha256"],
            "embedded SDK mismatch")
    expected = {"libku.rlib"} | {k for k in files if k.startswith("deps/")}
    for dep in deps["files"]:
        path = dep["path"]
        require(path in expected and files[path] == {"size": dep["bytes"], "sha256": dep["sha256"]},
                "dependency mismatch: " + path)
        expected.remove(path)
    require(not expected, "missing dependency records")
    # check_native may normalize builder paths, so only call it on a disposable copy.
    pack["check_native"](root, target)


def collect(folder, dest, version, commit, names):
    require(folder.is_dir() and not folder.is_symlink(), "invalid input directory")
    entries = {p.name for p in folder.iterdir()}
    matched = entries.intersection(names)
    require(len(matched) == 1, "missing or unexpected target in " + str(folder))
    name = matched.pop()
    target = names[name]
    meta = name + ".manifest.json"
    pair = {name, meta}
    require(entries - {MARKER} == pair | {"SHA256SUMS"}, "unexpected or missing files: " + name)
    for key in entries:
        path = folder / key
        limit = 512 * 1024 * 1024 if key == name else META_LIMIT
        require(pack["bundle"]["plain"](path) and 0 < path.stat().st_size <= limit, "invalid input: " + key)
    if MARKER in entries:
        require(load(folder / MARKER)["publishable"] is False, "invalid private marker")
    sums = {}
    for line in (folder / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        value, sep, key = line.partition("  ")
        require(sep and key in pair and key not in sums and re.fullmatch("[a-f0-9]{64}", value),
                "invalid or duplicate checksum")
        sums[key] = value
    require(sums.keys() == pair, "missing checksum")
    for key in sorted(pair):
        require(not (dest / key).exists(), "duplicate target: " + target)
        shutil.copyfile(folder / key, dest / key)
        require(digest(dest / key) == sums[key], "checksum mismatch: " + key)
    info = load(dest / meta)
    require(info["format"] == "ku-full-sdk-distribution-v1" and info["target"] == target
            and info["source_commit"] == commit and info["version"] == version
            and info["archive"] == name and info["sha256"] == sums[name]
            and type(info["size"]) is int and info["size"] == (dest / name).stat().st_size
            and re.fullmatch("[a-f0-9]{64}", info["bundle_id"])
            and info["default_backend"] == "native" and info["foreign_application_companions"] == "ku-runtime.d",
            "distribution mismatch: " + name)
    with tempfile.TemporaryDirectory(dir=dest.parent) as work:
        inspect_payload(dest / name, info, Path(work))
    return target, info["bundle_id"], MARKER in entries, sums


def assemble(output, inputs, version, commit):
    require(re.fullmatch("[0-9a-f]{40}", commit), "full commit required")
    names = {pack["pack_names"](t, version): t for t in pack["TARGETS"].values()}
    require(len(inputs) == len(names), "expected four input directories")
    require(not output.exists() and not output.is_symlink(), "use a fresh output directory")
    for folder in inputs:
        require(folder.resolve() not in output.resolve().parents, "output inside an input directory")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        root = Path(tmp) / "private"
        dest = root / "attachments"
        dest.mkdir(parents=True)
        bundles, hashes, marked = {}, {}, []
        for folder in inputs:
            target, bundle_id, private, sums = collect(folder, dest, version, commit, names)
            require(target not in bundles, "duplicate target: " + target)
            bundles[target] = bundle_id
            if private:
                marked.append(target)
            hashes.update(sums)
        require(set(bundles) == set(names.values()), "incomplete target set")
        require(len(set(bundles.values())) == len(names), "duplicate SDK identity")
        sums = "".join(f"{value}  {key}\n" for key, value in sorted(hashes.items()))
        (dest / "SHA256SUMS").write_bytes(sums.encode("ascii"))
        hashes["SHA256SUMS"] = digest(dest / "SHA256SUMS")
        assets = {k: ((dest / k).stat().st_size, h) for k, h in hashes.items()}
        if os.name == "posix":
            # Only the local checker. The mirror script uses fcntl on its Unix host.
            mirror = runpy.run_path(str(HERE.parent / "ku_mirror.py"))
            mirror["verify"](dest, version, commit, assets)
        pack["write"](root / MARKER, dict(publishable=False, version=version, source_commit=commit,
                                         bundles=bundles, private_inputs=marked, assets=assets))
        require(not output.exists() and not output.is_symlink(), "destination changed")
        root.rename(output)
    return assets


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("inputs", type=Path, nargs=4)
    parser.add_argument("--version", required=True)
    parser.add_argument("--commit", required=True)
    options = parser.parse_args()
    try:
        result = assemble(**vars(options))
    except (OSError, ValueError, KeyError, TypeError, EOFError, tarfile.TarError, zipfile.BadZipFile) as exc:
        parser.error(str(exc))
    print("Private rehearsal only.", len(result), "verified assets in", options.output / "attachments")
