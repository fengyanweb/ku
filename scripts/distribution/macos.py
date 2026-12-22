"""Make Mach-O proc macro IDs relocatable in a new, unpublished SDK before sealing."""
import hashlib
import subprocess


def run(*cmd):
    return subprocess.check_output(cmd, timeout=60)


def text_digest(file):
    # The first otool output line is the filename. Preserve addresses and instruction bytes.
    lines = run("otool", "-s", "__TEXT", "__text", file).splitlines()[1:]
    if len(lines) < 2:
        raise ValueError(f"Empty text section in {file}")
    return hashlib.sha256(b"\n".join(lines)).hexdigest()


def relocate(staged, source):
    result = {}
    for file in sorted((staged / "deps").glob("*.dylib")):
        original = source / "deps" / file.name
        if (file.is_symlink() or file.stat().st_nlink != 1 or file.samefile(original)
                or file.read_bytes() != original.read_bytes()):
            raise ValueError(f"Expected isolated copy of {file.name}")
        identity = run("otool", "-D", file).decode().splitlines()[1:]
        if identity != [str(original.resolve())]:
            raise ValueError(f"Unexpected install name for {file.name}")
        before = text_digest(file)
        name = "@rpath/" + file.name
        run("install_name_tool", "-id", name, file)
        run("codesign", "--force", "--sign", "-", "--timestamp=none", file)
        run("codesign", "--verify", "--strict", file)
        if run("otool", "-D", file).decode().splitlines()[1:] != [name] or text_digest(file) != before:
            raise ValueError(f"Unexpected change in {file.name}")
        result[file.name] = before
    return result


def prepare_sdk(pack, helpers, execute, base, sdk, commit, version):
    """Build just the host profile. Target-pack Cargo output must use a different directory."""
    import json
    import shutil
    repo = pack["REPO"]
    bundle = pack["bundle"]
    rust = bundle["toolchain_config"](repo)
    tools = helpers.rust_toolchain()
    target = helpers.TARGET
    cargo = base / "cli-cargo"
    profile = cargo / "release"
    execute("cargo", "+" + rust, "build", "--manifest-path", repo / "Cargo.toml",
                 "--locked", "--release", "--offline",
                 "-j1", "--lib", "--bin", "ku", "--target-dir", cargo)
    sdk.mkdir()
    for name in ("LICENSE", "NOTICE", "ku", "libku.rlib"):
        shutil.copy2((repo if name in ("LICENSE", "NOTICE") else profile) / name, sdk / name)
    report = json.loads(run(profile / "ku", "doctor", "--build-identity"))
    provenance = bundle["build_provenance"](report, repo, version, commit)
    receipt = helpers.stage_deps(profile, sdk, tools)
    receipt["proc_macro_text"] = relocate(sdk, profile)
    observed = helpers.probe(sdk, tools, base)[0]
    if observed != report["build_identity_sha256"] or observed != receipt["offline_identity"]:
        raise ValueError("relocated Runner has a different build identity")
    pack["write"](base / "compact-deps.json", receipt)
    bundle["create"](sdk, version, commit, target, run(tools / "bin/rustc", "-vV").decode(),
                     rust, provenance=provenance)
    status = json.loads(run(sdk / "ku", "doctor", "--backend", "runner", "--json"))
    if not status["ready"] or status["runtime_source_commit"] != commit:
        raise ValueError("Runner cannot use the assembled SDK")


def compact_packs(pack, helpers, base, source, sdk):
    """Verify every pack and its hashes before removing verified debug sections."""
    pack["check_native"](source, helpers.TARGET)
    sums = source / "SHA256SUMS"
    inventory = pack["files"](source)
    with sums.open("x", encoding="utf-8", newline="\n") as out:
        for name, record in sorted(inventory.items()):
            out.write(f"{record['sha256']}  {name}\n")
    proof = helpers.stage_native(source, sdk, helpers.rust_toolchain(), helpers.digest(sums))
    pack["write"](base / "compact-native.json", proof)
