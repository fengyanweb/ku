"""Assemble platform installers from a same-commit, complete SDK and verify the exact archive."""
from __future__ import annotations

import argparse
from hashlib import sha256
import importlib.util
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

COMMIT = "249dbaac7c057cfd22ebf2f9b23f6e9681d44592"
VERSION = "0.0.21"
NAMES = {
    "aarch64-apple-darwin": "ku-0.0.21-macos-arm64.tar.gz",
    "x86_64-unknown-linux-gnu": "ku-0.0.21-linux-x64-gnu.tar.gz",
    "x86_64-pc-windows-msvc": "ku-0.0.21-windows-x64-msvc.zip",
    "x86_64-pc-windows-gnu": "ku-0.0.21-windows-x64-gnu.zip",
}


def run(args, cwd):
    return subprocess.check_output([str(arg) for arg in args], cwd=cwd, timeout=120, text=True, encoding="utf-8")


def digest(path):
    h = sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1048576), b""):
            h.update(block)
    return h.hexdigest()


def write(path, obj):
    path.write_text(json.dumps(obj, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def load_helper(path):
    spec = importlib.util.spec_from_file_location("ku_release_export", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def entries(root):
    files = {}
    for path in sorted(root.rglob("*")):
        if path.is_symlink():
            raise ValueError(f"unexpected symlink in release: {path}")
        if path.is_file():
            files[path.relative_to(root).as_posix()] = {"size": path.stat().st_size, "sha256": digest(path)}
    return files


def pack(repo, target, source, out):
    assert run(["git", "rev-parse", "HEAD"], repo).strip() == COMMIT
    out.mkdir(parents=True, exist_ok=True)
    archive = out / NAMES[target]
    with tempfile.TemporaryDirectory(dir=out.parent) as staging:
        root = Path(staging) / target
        shutil.copytree(source, root, symlinks=True)
        sdk = json.loads((root / "ku-runtime.json").read_bytes())
        assert (sdk["source_commit"], sdk["runtime_target"], sdk["ku_version"]) == (COMMIT, target, VERSION)
        tools = sdk["rustc"]["toolchain"]
        run([sys.executable, "-B", repo / ".github/scripts/runtime-bundle.py", "verify", "--bundle", root, "--version", VERSION, "--commit", COMMIT, "--target", target], repo)
        for name in ("native-http", "native-tls", "native-calendar"):
            assert (root / name / "v1" / target / "lib").is_dir(), name
        for name in ("LICENSE", "NOTICE"):
            assert (root / name).read_bytes() == (repo / name).read_bytes()
            (root / name).unlink()
        export = load_helper(repo / ".github/scripts/export-release.py")
        metadata = Path(staging) / "metadata.json"
        metadata.write_text(run(["cargo", "+" + tools, "metadata", "--locked", "--format-version=1", "--filter-platform", target], repo), encoding="utf-8")
        sysroot = Path(run(["rustc", "+" + tools, "--print", "sysroot"], repo).strip())
        stage = export.Stager(root)
        licenses = export.collect_licenses(stage, metadata, repo, sysroot, tools)
        write(root / "THIRD_PARTY.json", licenses)
        for name, notes in (("README.md", "v0.0.21.md"), ("README.en.md", "v0.0.21.en.md")):
            (root / name).write_text((repo / "docs" / notes).read_text(encoding="utf-8").replace("(interop-rust-go-js.md)", "(docs/interop-rust-go-js.md)") + "\n[Installation / 安装](INSTALL.md)\n", encoding="utf-8")
        shutil.copytree(repo / "examples", root / "examples", dirs_exist_ok=True, ignore=shutil.ignore_patterns("__pycache__"))
        docs = root / "docs"
        docs.mkdir(exist_ok=True)
        for name in ("interop-rust-go-js.md", "v0.0.21.md", "v0.0.21.en.md"):
            shutil.copyfile(repo / "docs" / name, docs / name)
        if target == "x86_64-pc-windows-gnu":
            (root / "THIRD_PARTY" / "windows-gnu.txt").write_text(
                (repo / "src" / "interop" / "gnu-runtime-notices.txt").read_text(encoding="utf-8"), encoding="utf-8")
        release = {"version": VERSION, "source_commit": COMMIT, "target": target,
                   "bundle_id": sdk["bundle_id"], "cli_sha256": sdk["cli"]["sha256"],
                   "sdk_library_sha256": digest(root / "libku.rlib"), "rust_toolchain": tools,
                   "default_backend": "native", "foreign_application_companions": "ku-runtime.d"}
        write(root / "RELEASE.json", release)
        shutil.copyfile(Path(__file__).with_name("INSTALL.md"), root / "INSTALL.md")
        row = entries(root)
        if archive.suffix == ".zip":
            with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
                for name in row:
                    z.write(root / name, f"{target}/{name}")
        else:
            with tarfile.open(archive, "x:gz", compresslevel=6) as tar:
                for name in row:
                    tar.add(root / name, arcname=f"{target}/{name}", recursive=False)
        write(out / (archive.name + ".manifest.json"), {
            "format": "ku-full-sdk-distribution-v1", **release, "archive": archive.name,
            "sha256": digest(archive), "size": archive.stat().st_size, "entry_count": len(row), "files": row})


def verify(repo, target, out, unpack, external):
    name = NAMES[target]
    archive = out / name
    m = json.loads((out / (name + ".manifest.json")).read_bytes())
    assert (m["source_commit"], m["target"], m["archive"]) == (COMMIT, target, name)
    assert m["sha256"] == digest(archive)
    unpack.mkdir(exist_ok=False, parents=True)
    expected = {target + "/" + path for path in m["files"]}
    for path in expected:
        assert not PurePosixPath(path).is_absolute() and ".." not in PurePosixPath(path).parts and "\\" not in path and ":" not in path
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as z:
            assert len(expected) == len(z.namelist()) and expected == set(z.namelist())
            z.extractall(unpack)
    else:
        with tarfile.open(archive, "r:gz") as tar:
            members = tar.getmembers()
            assert len(members) == len(expected) and {v.name for v in members} == expected and all(v.isreg() for v in members)
            for member in members:
                dest = unpack / member.name
                dest.parent.mkdir(parents=True, exist_ok=True)
                with tar.extractfile(member) as raw, dest.open("xb") as f:
                    shutil.copyfileobj(raw, f)
                dest.chmod(member.mode & 0o755)
    root = unpack / target
    assert entries(root) == m["files"]
    ku = root / ("ku.exe" if os.name == "nt" else "ku")
    with tempfile.TemporaryDirectory(prefix="Ku 安装 ", dir=unpack.parent) as working:
        work = Path(working)
        sdk = json.loads(run([ku, "doctor", "--backend", "runner", "--json"], work))
        assert sdk["ready"] and sdk["runtime_source_commit"] == COMMIT and sdk["bundle_id"] == m["bundle_id"], sdk
        (work / "verify.ku").write_text('fn main() { println("Ku 安装成功") }\n', encoding="utf-8")
        source = run([ku, "run", "verify.ku"], work).strip()
        assert source == "Ku 安装成功", source
        outputs = {"run": source}
        if os.name == "nt":
            env = dict(os.environ, PATH=str(Path(os.environ["SystemRoot"]) / "System32"))
            clean = subprocess.check_output([str(ku),"run","verify.ku"],cwd=work,env=env,encoding="utf-8",timeout=30)
            assert clean.strip() == source, clean
        for label, args in [("native", []), ("runner", ["--backend", "runner"])]:
            output = work / (label + (".exe" if os.name == "nt" else ""))
            msg = run([ku, "build", "--release", *args, "verify.ku", "-o", output], work)
            if label == "native":
                assert "native c ok:" in msg, msg
            outputs[label] = run([output], work).strip()
            assert outputs[label] == source, outputs
        if external:
            node = shutil.which("node")
            assert node
            subprocess.run([sys.executable, "-B", str(repo / "tests/acceptance/foreign_interop.py"), "--ku", str(ku), "--node", node, "--target", target, "--commit", COMMIT], cwd=work, check=True, timeout=600)
    receipt = {k:m[k] for k in ("archive","sha256","size","source_commit","bundle_id","target","cli_sha256","sdk_library_sha256")}
    receipt.update(three_engines=outputs,verified_entries=m["entry_count"],foreign_interop=external)
    if target == "x86_64-unknown-linux-gnu":
        import re
        elf = run(["readelf", "--version-info", ku], repo)
        values = sorted(set(re.findall(r"GLIBC_([0-9]+\.[0-9]+)",elf)), key=lambda v:tuple(map(int,v.split("."))))
        receipt["cli_highest_glibc_symbol"] = values[-1]
        assert tuple(map(int,values[-1].split("."))) <= (2,32)
    write(out / (name + ".install.json"), receipt)
    print(json.dumps(receipt, ensure_ascii=False))


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("mode", choices=["pack","verify"])
    p.add_argument("repo", type=Path)
    p.add_argument("target", choices=NAMES)
    p.add_argument("source", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--external", action="store_true")
    opts = p.parse_args()
    if opts.mode == "pack":
        pack(opts.repo.resolve(),opts.target,opts.source.resolve(),opts.output.resolve())
    else:
        verify(opts.repo.resolve(),opts.target,opts.output.resolve(),opts.source.resolve(),opts.external)
