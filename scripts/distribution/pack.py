"""Offline SDK assembly. Reuses the full SDK format from delivery/pack.py at 768cad6b.

The source SDK is read-only. Each invocation creates one new directory, never a
public upload. A commit pin is required even for a private rehearsal.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import runpy
import shutil
import tarfile
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
bundle = runpy.run_path(str(REPO / ".github/scripts/runtime-bundle.py"))
TARGETS = {
    "macos-arm64": "aarch64-apple-darwin",
    "linux-x64-gnu": "x86_64-unknown-linux-gnu",
    "windows-x64-msvc": "x86_64-pc-windows-msvc",
    "windows-x64-gnu": "x86_64-pc-windows-gnu",
}
digest = bundle["digest"]
load = bundle["read_json"]


LOCAL_PATH = re.compile(rb"/Users/|/private/var/folders/|[A-Za-z]:[\\/]+Users[\\/]+|/home/[^/]+/")
# SHA-256 of complete x86_64 NASM objects in ring 0.17.14/pregenerated,
# from the crate pinned in Cargo.lock. These objects contain the upstream
# builder's source paths. Never exempt a filename or a matching path string.
RING_OBJECTS = {
    "78b04a1cdf412d3f288e743df2d8a1d42b4d61ba1c62ccf31642614de2b46ae4",  # aes-gcm-avx2-x86_64-nasm.o
    "b0567127aa4fad7752ddaa5efc35ce3ebd5fc00a9dd5a6cfe851b30d917839b5",  # aesni-gcm-x86_64-nasm.o
    "7a0f5946072b1bd43712460f83f32c693d5998eff88c95a18d73101bf86ae598",  # aesni-x86_64-nasm.o
    "8bda22cae2f0d116ad54ca30395a4d19db9702f800cc97f7f6c9dbe0e36f03e5",  # chacha-x86_64-nasm.o
    "19d76b32b14bb5c91391f52dffd80e32a9c3e8f33295353cbdec00971aee73c8",  # chacha20_poly1305_x86_64-nasm.o
    "297a912601488fa8453ab538119f7be27212a02024c7ca6fc5a37575e4c276a3",  # ghash-x86_64-nasm.o
    "89bff078176c99f3fe22292d08b0be2c16434c37a7a059ebcbf7901bc37ddd3b",  # p256-x86_64-asm-nasm.o
    "da82affac410c37d36ca92b9639b09198331d2e3bb5ed24a3312b1ea428ed913",  # sha256-x86_64-nasm.o
    "8c86c34b61f998ca12715d2c0bcf0c08c23151eb5b16bb8d3c9eaa176f9a94db",  # sha512-x86_64-nasm.o
    "c818c028e4b9c9504b67be3979f5eaa35dd39aa7c26549352d77ce26f8967bde",  # vpaes-x86_64-nasm.o
    "4bad2df173975ec987f2e932e4239bc7de02be4cc8b22f7e343d066bfae59787",  # x86_64-mont-nasm.o
    "704a8637afb3536feaa3c9318d0be653e7f266c38e027e7a29ed7f3096b90103",  # x86_64-mont5-nasm.o
}


def is_local_path(data):
    """Only a byte-identical upstream ar member can account for a path."""
    if not any(part in data for part in (b"Users", b"/private/var/folders/", b"/home/")):
        return False
    offset = 8
    for match in LOCAL_PATH.finditer(data):
        if not data.startswith(b"!<arch>\n"):
            return True
        while offset <= match.start():
            start = offset + 60
            size = data[offset + 48:offset + 58].rstrip(b" ")
            if not size.isdigit() or data[start - 2:start] != b"`\n":
                return True
            end = start + int(size)
            if end > len(data):
                return True
            offset = end + (end % 2)
        if match.start() < start or match.end() > end:
            return True
        if hashlib.sha256(memoryview(data)[start:end]).hexdigest() not in RING_OBJECTS:
            return True
    return False


def require(condition, message):
    if not condition:
        raise ValueError(message)


def write(path, data):
    path.write_bytes((json.dumps(data, indent=2, ensure_ascii=False) + "\n").encode())


def files(root):
    result = {}
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink(), "symlink in distribution")
        if path.is_dir():
            continue
        name = path.relative_to(root).as_posix()
        require(bundle["plain"](path) and not any(c in name for c in "\n\r:\\"),
                "invalid distribution entry")
        result[name] = {"size": path.stat().st_size, "sha256": digest(path)}
    return result


def pack_names(target, version):
    require(re.fullmatch(r"(?:0|[1-9][0-9]{0,5})(?:\.(?:0|[1-9][0-9]{0,5})){2}", version),
            "expected a stable version")
    system, = [s for s, t in TARGETS.items() if t == target]
    ext = "zip" if system.startswith("windows") else "tar.xz"
    return f"ku-{version}-{system}.{ext}"


def portable_build_metadata(build):
    command = build.get("command", [])
    for flag, rel in (("--manifest-path", "Cargo.toml"), ("--target-dir", "target")):
        if flag in command:
            command[command.index(flag) + 1] = rel
    for tool in build.get("gnu_toolchain", {}).values():
        tool["path"] = PureWindowsPath(tool["path"]).name
    return command or build.get("gnu_toolchain")


def check_native(root, target):
    for kind in ("calendar", "http", "tls", "compression"):
        base = root / ("native-" + kind) / "v1" / target
        if kind == "tls":
            meta = dict(line.split("=", 1) for line in (base / "manifest.kutls").read_text().splitlines())
            require(meta["target"] == target, "TLS target")
            for key, folder in (("archive", "lib"), ("header", "include")):
                item, = (base / folder).iterdir()
                require(digest(item) == meta[key + "_sha256"]
                        and item.stat().st_size == int(meta[key + "_size"]), "TLS " + key)
            require(set(files(base)) == {"manifest.kutls", "lib/" + next((base / "lib").iterdir()).name,
                                         "include/" + next((base / "include").iterdir()).name}, "TLS inventory")
            continue
        if kind == "compression":
            require({p.name for p in base.iterdir()} == {"zlib", "zstd"}, "compression inventory")
        for pack in ([base / "zstd", base / "zlib"] if kind == "compression" else [base]):
            path = pack / "manifest.json"
            meta = load(path)
            require(meta["target"] == target, kind + " target")
            headers = meta["headers"] if kind == "compression" else [meta["header"]]
            licenses = [meta["license"]] if kind == "compression" else meta["licenses"]
            checked = {"manifest.json"}
            for sub, rows in (("lib", [meta["archive"]]), ("include", headers), ("", licenses)):
                for row in rows:
                    require(Path(row["name"]).name == row["name"], "invalid member name")
                    p = pack / sub / row["name"]
                    checked.add(p.relative_to(pack).as_posix())
                    require(digest(p) == row["sha256"] and p.stat().st_size == row["size"], kind + " " + p.name)
            require(set(files(pack)) == checked, "unexpected native pack content")
            # Remove only local command-line paths, keeping all real binary digests.
            if portable_build_metadata(meta["build"]):
                write(path, meta)


def stage(source, root, commit, target, version):
    info = bundle["verify"](source, version, commit, target)
    require(info["build_source_sha256"] == bundle["source_digest"](REPO)
            and info["cargo_lock_sha256"] == digest(REPO / "Cargo.lock"), "source mismatch")
    deps = load(source / info["dependency_manifest"])["files"]
    members = [info["cli"]["path"], "ku-runtime.json", info["dependency_manifest"],
               "LICENSE", "NOTICE", "THIRD_PARTY.json"] + [r["path"] for r in deps]
    root.mkdir()
    for name in members:
        path = bundle["relative_file"](source, name)
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(path, root / name)
    for name in ("LICENSE", "NOTICE"):
        require(digest(root / name) == digest(REPO / name), name + " mismatch")
    for name in ("THIRD_PARTY", *("native-" + k + "/v1/" + target for k in
                                  ("http", "calendar", "tls", "compression"))):
        require(not (source / name).is_symlink(), "invalid source directory")
        shutil.copytree(source / name, root / name, symlinks=True)
    rows = files(root)
    third = load(root / "THIRD_PARTY.json")
    notices = set(third["rust"]["materials"]).union(*(r["materials"] for r in third["cargo"]))
    require(third["rust"]["required_toolchain"] == info["rustc"]["release"], "wrong Rust notices")
    if target.endswith("-windows-gnu"):
        notices.add("THIRD_PARTY/windows-gnu.txt")
    require(notices == {name for name in rows if name.startswith("THIRD_PARTY/")}, "license inventory")
    check_native(root, target)
    shutil.copyfile(HERE / "INSTALL.md", root / "INSTALL.md")
    (root / "docs").mkdir()
    for name in ("interop-python.md", "interop-rust-go-js.md"):
        shutil.copyfile(REPO / "docs" / name, root / "docs" / name)
    release = dict(version=version, source_commit=commit, target=target,
                   bundle_id=info["bundle_id"], cli_sha256=info["cli"]["sha256"],
                   sdk_library_sha256=digest(root / "libku.rlib"), rust_toolchain=info["rustc"]["toolchain"],
                   default_backend="native", foreign_application_companions="ku-runtime.d")
    write(root / "RELEASE.json", release)
    bundle["verify"](root, version, commit, target)
    return release


def archive(root, index, dest):
    if dest.suffix == ".zip":
        with zipfile.ZipFile(dest, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
            for name in index:
                header = zipfile.ZipInfo(root.name + "/" + name)
                header.compress_type = zipfile.ZIP_DEFLATED
                header.create_system = 0
                header.external_attr = 0x20
                with (root / name).open("rb") as f, z.open(header, "w") as out:
                    shutil.copyfileobj(f, out)
    else:
        with tarfile.open(dest, "x:xz", preset=3) as tar:
            for name in index:
                header = tar.gettarinfo(str(root / name), arcname=root.name + "/" + name)
                header.uid = header.gid = header.mtime = 0
                header.uname = header.gname = ""
                header.mode = 0o755 if os.access(root / name, os.X_OK) else 0o644
                with (root / name).open("rb") as stream:
                    tar.addfile(header, stream)


def make(source, output, commit, target, version, private=False):
    require(not output.exists() and not output.is_symlink(), "use a fresh output directory")
    require(re.fullmatch("[0-9a-f]{40}", commit), "full commit required")
    name = pack_names(target, version)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        root = Path(tmp) / target
        release = stage(source, root, commit, target, version)
        rows = files(root)
        marked = []
        for key in rows:
            path = root / key
            data = path.read_bytes()
            if is_local_path(data):
                require(private and path.suffix.lower() in ("", ".rlib", ".a", ".so", ".lib", ".dll", ".exe", ".dylib"),
                        "local build path in " + key)
                marked.append(key)
        result = Path(tmp) / "collected"
        result.mkdir()
        dest = result / name
        archive(root, rows, dest)
        write(result / (name + ".manifest.json"), dict(format="ku-full-sdk-distribution-v1",
              **release, archive=name, sha256=digest(dest), size=dest.stat().st_size,
              entry_count=len(rows), files=rows))
        (result / "SHA256SUMS").write_bytes("".join(f"{digest(p)}  {p.name}\n" for p in sorted(result.iterdir())).encode())
        if private:
            write(result / "PRIVATE-PREFLIGHT.json", dict(publishable=False, binary_path_markers=marked))
        require(not output.exists() and not output.is_symlink(), "destination changed")
        result.rename(output)
    print(name, len(rows), "files,", len(marked), "binaries with build paths")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--target", choices=TARGETS.values(), required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--private", action="store_true", help="retain frozen binaries with build paths for local checks only")
    make(**vars(parser.parse_args()))
