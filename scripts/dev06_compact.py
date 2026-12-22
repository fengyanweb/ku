#!/usr/bin/env python3
"""Stage a smaller offline macOS ARM64 SDK without mutating an installation.

Use only trusted, same-generation build outputs and an unpublished staging tree.
Copy CLI, libku.rlib and all license files into STAGE first. Example:

  python3 -IB scripts/dev06_compact.py deps "$PROFILE" "$STAGE" deps.json
  # Create the usual runtime-bundle.py manifest with this dependency set.
  python3 -IB scripts/dev06_compact.py native "$PACKS" "$STAGE" native.json \
      --source-sums-sha256 "$TRUSTED_PACKS_SUMS_DIGEST"

PROFILE is a Cargo release profile directory, including .fingerprint and deps.
PACKS is the verified source SDK with native-* packs and SHA256SUMS. The digest
must come from independent acceptance of that source SDK. Only native-* is used.
The caller still performs bundle verification, offline Runner and native checks,
generates final checksums and publishes the staged directory atomically. Discard
the entire unpublished staging tree on failure. No cross-target stripping.
"""
import argparse
import collections
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile


TARGET = "aarch64-apple-darwin"
SUFFIXES = {".rlib", ".a", ".so", ".lib", ".dll", ".dylib"}
NATIVE = {"native-http", "native-calendar", "native-tls", "native-compression"}


def require(ok, reason):
    if not ok:
        raise ValueError(str(reason))


def digest(file):
    h = hashlib.sha256()
    with file.open("rb") as stream:
        for data in iter(lambda: stream.read(262144), b""):
            h.update(data)
    return h.hexdigest()


def copy(source, target):
    require(source.is_file() and not source.is_symlink(), source)
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("xb") as out, source.open("rb") as stream:
        shutil.copyfileobj(stream, out)
    shutil.copymode(source, target)
    require(digest(source) == digest(target), f"copy mismatch {target}")


def rust_toolchain():
    # The pack builder is offline. Do not ask rustup to install a toolchain.
    here = Path(__file__).resolve().parent
    release = json.loads((here / "release-toolchain.json").read_text())["toolchain"]
    rustup = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    tools = rustup.resolve() / "toolchains" / f"{release}-{TARGET}"
    version = subprocess.check_output([tools / "bin/rustc", "-vV"], text=True, timeout=10)
    lines = version.splitlines()
    require(f"release: {release}" in lines and f"host: {TARGET}" in lines, "toolchain mismatch")
    return tools


def dependencies(profile):
    """Resolve the exact Cargo target graph by fingerprint, not crate name.

    Build scripts are not executed when linking a Runner. Keep every proc macro
    referenced by the library, but do not descend into its own host build graph.
    Cargo fingerprints are compiler-specific: reject unsupported shapes. Verify
    the result separately with rustc before ever accepting a staged SDK.
    """
    graph = {}
    roots = []
    lib_hash = digest(profile / "libku.rlib")
    for file in sorted((profile / ".fingerprint").glob("*/lib-*.json")):
        crate = file.stem[4:]
        stem = f"lib{crate}-{file.parent.name.split('-')[-1]}"
        libs = [p for p in (profile / "deps").glob(stem + ".*") if p.suffix in (".rlib", ".dylib")]
        if not libs:
            continue
        encoded = file.with_suffix("").read_text().strip()
        require(re.fullmatch("[0-9a-f]{16}", encoded), file)
        key = int.from_bytes(bytes.fromhex(encoded), "little")
        require(len(libs) == 1 and key not in graph, f"ambiguous Cargo fingerprint {file}")
        graph[key] = libs[0], json.loads(file.read_text())["deps"]
        if crate == "ku" and digest(libs[0]) == lib_hash:
            roots.append(key)
    require(len(roots) == 1, "exact libku fingerprint missing or ambiguous")
    pending = roots.copy()
    seen = set()
    paths = {}
    while pending:
        key = pending.pop()
        if key in seen:
            continue
        seen.add(key)
        artifact, refs = graph[key]
        if key != roots[0]:
            paths[artifact.name] = artifact
        if artifact.suffix == ".dylib":
            continue
        for _, name, _, ref in refs:
            if name == "build_script_build":
                continue
            require(ref in graph, f"{artifact} missing Cargo fingerprint for {name}")
            pending.append(ref)
    return paths


def probe(libdir, tools, scratch):
    """Compare rustc's actual link inputs and transitive metadata reads."""
    with tempfile.TemporaryDirectory(dir=scratch) as name:
        wd = Path(name)
        source = wd / "identity.rs"
        exe = wd / "probe"
        source.write_text('fn main() { print!("{}", ku::runner_bundle::build_identity()); }\n')
        deps = libdir / "deps"
        command = [
            tools / "bin/rustc", "--edition=2021", source, "--extern", f"ku={libdir / 'libku.rlib'}",
            "--target", TARGET, "-L", f"dependency={deps}", "-L", f"native={deps}",
            "-o", exe, "--print", "link-args", "-C", "codegen-units=1",
        ]
        env = dict(HOME=name, TMPDIR=name, PATH="/usr/bin:/bin:/usr/sbin:/sbin",
                   RUSTC_LOG="rustc_metadata::creader=info")
        result = subprocess.run(command, timeout=90, cwd=wd, env=env, capture_output=True, text=True)
        require(result.returncode == 0, result.stderr[-700:])
        require("resolving dep " in result.stderr and "libku.rlib" in result.stdout,
                "missing rustc dependency evidence")
        identity = subprocess.check_output([exe], cwd=wd, env=env, timeout=15, text=True)
        return identity, result.stdout, result.stderr


def stage_deps(profile, stage, tools):
    runtime = stage / "libku.rlib"
    require(not (stage / "ku-runtime.json").exists(), "stage deps before bundle creation")
    require(runtime.is_file() and digest(runtime) == digest(profile / "libku.rlib"),
            "mixed Runner and profile")
    dest = stage / "deps"
    dest.mkdir(exist_ok=True)
    require(not dest.is_symlink() and not list(dest.iterdir()), "deps must be empty")
    wanted = dependencies(profile)
    original = {
        f.name: f for f in (profile / "deps").iterdir()
        if f.is_file() and not f.name.startswith("libku-") and f.suffix in SUFFIXES
    }
    require(wanted and wanted.keys() <= original.keys(), "not all dependencies mapped")
    for name, file in sorted(wanted.items()):
        copy(file, dest / name)
    before, args, metadata = probe(profile, tools, stage.parent)
    after, new_args, new_metadata = probe(stage, tools, stage.parent)
    require(before == after and re.fullmatch("[a-f0-9]{64}", before), "compiler identity mismatch")
    removed = []
    for name, file in sorted(original.items()):
        if name in wanted:
            require((name in args) == (name in new_args), f"different linker input {name}")
            continue
        require(file.suffix == ".rlib" and re.fullmatch("[a-zA-Z0-9_]+-[0-9a-f]{16}", file.stem),
                f"unrecognized artifact {name}")
        marker = file.stem[-16:]
        require(all(marker not in text for text in (args, metadata, new_args, new_metadata)),
                f"rustc requires {name}")
        removed.append(dict(name=name, bytes=file.stat().st_size, sha256=digest(file),
                            reason="absent from libku target graph, rustc hashes and linker inputs"))
    return dict(graph=len(wanted), linker=sum(n in new_args for n in wanted), removed=removed,
                saved_bytes=sum(d["bytes"] for d in removed), offline_identity=before,
                rlib_sha256=digest(runtime))


def cstr(data):
    return data.split(b"\x00", 1)[0].decode()


def members(path):
    """Read BSD extended names and skip only the rebuilt archive symbol index."""
    with path.open("rb") as stream:
        require(stream.read(8) == b"!<arch>\n", "archive magic")
        while header := stream.read(60):
            require(header[:3] == b"#1/" and header[58:] == b"`\n", "unexpected archive header")
            namesize, size = int(header[3:16]), int(header[48:58])
            require(0 < namesize < size <= 128 * 1024 * 1024, "unexpected archive size")
            name = cstr(stream.read(namesize))
            buf = stream.read(size - namesize)
            require(len(buf) == size - namesize, "truncated archive")
            if size % 2:
                stream.read(1)
            if name not in ("__.SYMDEF", "__.SYMDEF SORTED"):
                yield name, buf


def examine(data):
    """Check non-DWARF payloads AND their references, not just instruction bytes."""
    magic, arch, sub, kind, commands, size, flags, reserved = struct.unpack_from("<8I", data)
    require(magic == 0xFEEDFACF and arch == 0x100000C and kind == 1, "expected Mach-O arm64 .o")
    header = arch, sub, kind, flags, reserved
    sections = []
    names = {}
    symbols = []
    symtab = None
    pos = 32
    for _ in range(commands):
        cmd, length = struct.unpack_from("<II", data, pos)
        require(length >= 8 and pos + length <= len(data), "invalid load command")
        if cmd == 0x19:  # LC_SEGMENT_64
            for index in range(struct.unpack_from("<I", data, pos + 64)[0]):
                offset = pos + 72 + 80 * index
                section, seg, _, count, start, align, rel, nrel, bits, *_ = struct.unpack_from(
                    "<16s16sQQ8I", data, offset)
                key = cstr(seg), cstr(section)
                names[len(names) + 1] = key
                require(not start or start + count <= len(data), "truncated section")
                payload = hashlib.sha256(data[start:start+count]).digest() if start else None
                sections.append((key, align, bits, count, payload, rel, nrel))
        elif cmd == 2:  # LC_SYMTAB
            symtab = struct.unpack_from("<4I", data, pos + 8)
        pos += length
    require(pos == size + 32, "invalid load command block")
    if symtab:
        loc, count, strings, slen = symtab
        for i in range(count):
            idx, bits, sec, desc, value = struct.unpack_from("<IBBHQ", data, loc + i * 16)
            require(idx < slen, "bad symbol index")
            end = data.index(0, strings + idx, strings + slen)
            symbols.append((data[strings+idx:end], bits, names.get(sec, ("", "")), desc, value))
    kept = []
    debug = 0
    for key, align, bits, length, payload, rel, nrel in sections:
        if key[0] == "__DWARF":
            debug += length
            continue
        reloc = []
        for index in range(nrel):
            at, tag = struct.unpack_from("<II", data, rel + index * 8)
            # Strip may renumber symbol or section indices. Compare their targets.
            # ARM64_RELOC_ADDEND stores literal addend bits instead of an index.
            num = tag & 0xFFFFFF
            if tag >> 28 == 10:
                target = num
            elif tag & (1 << 27):
                target = symbols[num]
            else:
                target = names.get(num, num)
            reloc.append((at, tag >> 24, target))
        kept.append((key, align, bits, length, payload, reloc))
    public = sorted(s for s in symbols if s[1] & 1 and not s[1] & 0xE0)
    return header, kept, public, debug


def compare(original, compact):
    counts = collections.Counter()
    for a, b in itertools.zip_longest(members(original), members(compact)):
        require(a and b and a[0] == b[0], "archive membership or ordering differs")
        x, y = examine(a[1]), examine(b[1])
        require(x[:3] == y[:3], f"{a[0]} non-debug content, public symbols or relocations differ")
        require(y[3] == 0, f"{a[0]} DWARF remained")
        counts["members"] += 1
        counts["nondebug_sections"] += len(x[1])
        counts["external_symbols"] += len(x[2])
        counts["dwarf_bytes"] += x[3]
        counts["relocations"] += sum(len(s[5]) for s in x[1])
    require(counts["members"] and counts["nondebug_sections"] and counts["dwarf_bytes"],
            "empty or already stripped archive")
    return dict(counts)


def update_manifest(path, row):
    # Manifests belong solely to the NEW packs. Retain the ABI and all build,
    # source, header, license and link contract fields from the verified originals.
    root = path.parent.parent
    if root.parents[1].name == "native-tls":
        manifest = root / "manifest.kutls"
        text = manifest.read_text()
        for field in ("size", "sha256"):
            key = f"archive_{field}="
            original = f"{key}{row['original_' + field]}\n"
            require(text.count(original) == 1, "bad TLS input manifest")
            text = text.replace(original, f"{key}{row[field]}\n")
        manifest.write_text(text)
    else:
        manifest = root / "manifest.json"
        doc = json.loads(manifest.read_text())
        item = doc["archive"]
        require(item["name"] == path.name and item["size"] == row["original_size"]
                and item["sha256"] == row["original_sha256"], "bad native input manifest")
        item.update(size=row["size"], sha256=row["sha256"])
        manifest.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n")


def stage_native(source, stage, tools, expected):
    sums = source / "SHA256SUMS"
    require(expected and digest(sums) == expected, "expected trusted source SHA256SUMS digest")
    files = {r[66:]: r[:64] for r in sums.read_text().splitlines() if r[66:].startswith("native-")}
    require({Path(name).parts[0] for name in files} == NATIVE, "unknown or missing pack")
    for name in NATIVE:
        require(not (stage / name).exists() and not (stage / name).is_symlink(), "pack already exists")
    for name, original in files.items():
        require(Path(name).parts[:3] == (Path(name).parts[0], "v1", TARGET)
                and ".." not in Path(name).parts and digest(source / name) == original, name)
    objcopy = tools / "lib/rustlib" / TARGET / "bin/rust-objcopy"
    archives = {}
    for name in sorted(files):
        dest = stage / name
        if dest.name.startswith("libku_native_") and dest.suffix == ".a":
            dest.parent.mkdir(exist_ok=True, parents=True)
            subprocess.run([objcopy, "--strip-debug", source / name, dest], check=True, timeout=60,
                           env=dict(PATH="/usr/bin:/bin", DYLD_LIBRARY_PATH=str(tools / "lib")))
            row = dict(original_size=(source / name).stat().st_size, size=dest.stat().st_size,
                       original_sha256=files[name], sha256=digest(dest),
                       **compare(source / name, dest))
            require(row["original_size"] > row["size"], name)
            archives[name] = row
        else:
            copy(source / name, dest)
    require(len(archives) == 3, "expected three Rust archives")
    for name, row in archives.items():
        update_manifest(stage / name, row)
    return dict(source_sha256sums=expected, objcopy_sha256=digest(objcopy), archives=archives,
                saved_bytes=sum((source / name).stat().st_size - (stage / name).stat().st_size
                                for name in files),
                checksums={name: digest(stage / name) for name in files})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["deps", "native"])
    parser.add_argument("source", type=Path)
    parser.add_argument("stage", type=Path)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--source-sums-sha256")
    args = parser.parse_args()
    require(args.source.is_dir() and args.stage.is_dir() and not args.stage.is_symlink(),
            "missing or invalid staging root")
    require(not args.receipt.exists(), "select a new receipt")
    source = args.source.resolve()
    stage = args.stage.resolve()
    require(stage != source and not (stage / "SHA256SUMS").exists(), "use an unpublished stage")
    tools = rust_toolchain()
    if args.mode == "deps":
        result = stage_deps(source, stage, tools)
    else:
        result = stage_native(source, stage, tools, args.source_sums_sha256)
    with args.receipt.open("x") as fd:
        json.dump(result, fd, indent=2)
    print(args.mode, result["saved_bytes"], "bytes saved")


if __name__ == "__main__":
    main()
