"""Offline four-target fixtures. No platform-dependent programs are executed."""
from pathlib import Path
import hashlib
import os
import runpy
import tempfile
import unittest
from unittest.mock import patch

here = Path(__file__).resolve().parent
module = runpy.run_path(str(here / "assemble.py"))
pack = module["pack"]
assemble = module["assemble"]
load, write, digest = (pack[k] for k in ("load", "write", "digest"))
VERSION, COMMIT = "1.2.3", "1" * 40


def fixture(base, target):
    # Real ZIP / XZ containers with small non-executable payloads.
    source = base / "payload" / target
    source.mkdir(parents=True)
    folder = base / target
    folder.mkdir()
    cli = "ku.exe" if "windows" in target else "ku"
    bundle = hashlib.sha256(target.encode()).hexdigest()
    toolchain = "1.99.1-" + target

    def item(path):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(path.name.encode())
        return dict(name=path.name, sha256=digest(path), size=path.stat().st_size)

    for name in ("libku.rlib", "LICENSE", "NOTICE", "INSTALL.md", "docs/interop-python.md",
                 "docs/interop-rust-go-js.md", cli):
        item(source / name)
    write(source / "THIRD_PARTY.json", {})
    for kind in ("calendar", "http", "tls", "compression"):
        dest = source / ("native-" + kind) / "v1" / target
        for d in ([dest / "zlib", dest / "zstd"] if kind == "compression" else [dest]):
            lib, hdr = item(d / "lib/lib.a"), item(d / "include/lib.h")
            if kind == "tls":
                (d / "manifest.kutls").write_text(
                    f"target={target}\narchive_sha256={lib['sha256']}\narchive_size={lib['size']}\n"
                    f"header_sha256={hdr['sha256']}\nheader_size={hdr['size']}\n")
                continue
            license_row = item(d / "LICENSE")
            fields = (dict(headers=[hdr], license=license_row) if kind == "compression"
                      else dict(header=hdr, licenses=[license_row]))
            write(d / "manifest.json", dict(archive=lib, target=target, build={}, **fields))
    sdk = source / "libku.rlib"
    deps = source / "ku-runtime-deps.json"
    write(deps, dict(bundle_id=bundle, files=[
        dict(path=sdk.name, bytes=sdk.stat().st_size, sha256=digest(sdk))]))
    write(source / "ku-runtime.json", dict(
        host=target, runtime_target=target, profile="release", source_commit=COMMIT,
        ku_version=VERSION, bundle_id=bundle, rustc={"toolchain": toolchain},
        cli=dict(path=cli, bytes=(source / cli).stat().st_size, sha256=digest(source / cli)),
        runtime_rlib=sdk.name, dependency_manifest=deps.name, dependency_manifest_sha256=digest(deps)))
    release = dict(version=VERSION, source_commit=COMMIT, target=target, bundle_id=bundle,
                   cli_sha256=digest(source / cli), sdk_library_sha256=digest(sdk), rust_toolchain=toolchain,
                   default_backend="native", foreign_application_companions="ku-runtime.d")
    write(source / "RELEASE.json", release)
    write(folder / module["MARKER"], dict(publishable=False, binary_path_markers=[]))
    return folder


def reseal(folder):
    target = folder.name
    root = folder.parent / "payload" / target
    name = pack["pack_names"](target, VERSION)
    archive = folder / name
    if archive.exists():
        archive.unlink()
    files = pack["files"](root)
    pack["archive"](root, files, archive)
    write(folder / (name + ".manifest.json"), dict(
        format="ku-full-sdk-distribution-v1", **load(root / "RELEASE.json"),
        archive=name, sha256=digest(archive), size=archive.stat().st_size, entry_count=len(files), files=files))
    checksum(folder)


def checksum(folder):
    rows = [f"{digest(p)}  {p.name}\n" for p in sorted(folder.glob("ku-*"))]
    (folder / "SHA256SUMS").write_bytes("".join(rows).encode())


class AssembleTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.output = self.base / "private"
        self.inputs = [fixture(self.base, t) for t in pack["TARGETS"].values()]
        for folder in self.inputs:
            reseal(folder)
        self.first = self.inputs[0]
        self.meta = next(self.first.glob("*.manifest.json"))
        self.pkg = next(self.first.glob("*.xz"))

    def reject(self, reason, inputs=None, commit=COMMIT, version=VERSION):
        with self.assertRaisesRegex(ValueError, reason):
            assemble(self.output, inputs or self.inputs, version, commit)
        self.assertFalse(self.output.exists())

    def test_offline_mirror_layout(self):
        before = pack["files"](self.base)
        with patch("socket.socket.connect", side_effect=AssertionError("network")):
            assets = assemble(self.output, self.inputs[::-1], VERSION, COMMIT)
        dest = self.output / "attachments"
        self.assertEqual(len(assets), 9)
        self.assertEqual({p.name for p in dest.iterdir()}, set(assets))
        self.assertEqual(len((dest / "SHA256SUMS").read_bytes().splitlines()), 8)
        self.assertFalse(load(self.output / module["MARKER"])["publishable"])
        self.assertTrue(all(digest(self.base / k) == row["sha256"] for k, row in before.items()))
        if os.name == "posix":
            runpy.run_path(str(here.parent / "ku_mirror.py"))["verify"](dest, VERSION, COMMIT, assets)
        with self.assertRaisesRegex(ValueError, "fresh output"):
            assemble(self.output, self.inputs, VERSION, COMMIT)

    def test_bad_set_and_pins(self):
        self.reject("four", self.inputs[:-1])
        self.reject("duplicate target", [self.first] * 4)
        self.reject("commit", commit=COMMIT[:12])
        self.reject("version", version="1.2.3-dev")
        self.reject("distribution mismatch", commit="2"*40)
        self.reject("unexpected target", version="1.2.4")
        self.pkg.unlink()
        self.reject("missing")

    def test_no_extra_artifacts(self):
        (self.first / "developer.vsix").write_bytes(b"x")
        self.reject("unexpected")

    def test_reject_checksum_errors(self):
        sums = self.first / "SHA256SUMS"
        content = sums.read_bytes()
        sums.write_bytes(content + content)
        self.reject("duplicate checksum")
        sums.write_bytes(content.splitlines(keepends=True)[0])
        self.reject("missing checksum")
        sums.write_bytes(content)
        self.pkg.write_bytes(b"truncated")
        self.reject("checksum mismatch")

    def test_reject_manifest_even_when_checksum_changed(self):
        data = load(self.meta)
        for key, value in (("target", self.inputs[1].name), ("version", "1.2.4"),
                           ("source_commit", "2"*40), ("sha256", "a"*64),
                           ("size", 1), ("entry_count", 0), ("cli_sha256", "b"*64),
                           ("sdk_library_sha256", "c"*64), ("bundle_id", "d"*64)):
            with self.subTest(key=key):
                write(self.meta, {**data, key: value})
                checksum(self.first)
                self.reject("mismatch|entry count")
        self.meta.write_text('{"format":"wrong","format":"duplicate"}')
        checksum(self.first)
        self.reject("duplicate")

    def test_embedded_sdk_and_missing_component(self):
        root = self.base / "payload" / self.first.name
        sdk = root / "ku-runtime.json"
        original = load(sdk)
        write(sdk, {**original, "source_commit": "e"*40})
        reseal(self.first)
        self.reject("embedded SDK mismatch")
        write(sdk, original)
        (root / "LICENSE").unlink()
        reseal(self.first)
        self.reject("incomplete SDK")

    def test_missing_internal_file(self):
        fields = load(self.meta)
        fields["files"]["NOTICE"]["sha256"] = "e"*64
        write(self.meta, fields)
        checksum(self.first)
        self.reject("file hash mismatch")

    def test_reject_nested_destination(self):
        self.output = self.first / "unexpected"
        self.reject("inside an input")


if __name__ == "__main__":
    unittest.main()
