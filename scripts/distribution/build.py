"""Build a preflight SDK in an isolated native checkout. No upload, no rustup changes.

Export the pinned builders on the source host with --export-builders. Run
--build on each matching test OS, with the pinned dependencies already cached.
"""
import argparse
import importlib.util
import os
from pathlib import Path
import platform
import runpy
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
pack = runpy.run_path(str(HERE / "pack.py"))
repo = pack["REPO"]
require = pack["require"]
old = "768cad6bc96c81b6384731e5caf3663038e1937e"
compression = "cd367a0145b77cb0dad0aa0a8c9789ffdd669afd"
sources = {
    "build-native-calendar.py": old + ":delivery/build-native-calendar.py",
    "build-native-http-client.py": old + ":delivery/build-native-http-client.py",
    "build-native-compression.py": compression + ":.github/scripts/build-native-compression.py",
}
digests = {
    "build-native-calendar.py": "d91a307576839f98d3703e3e2d24e59da2450ef3269546274e34947225ac86e1",
    "build-native-http-client.py": "9c2a614765ee6fa5208880c52be585d932503c342b744cf37561d3ed999a91c1",
    "build-native-compression.py": "a4a2584f30ea0aaf2f1b0cc108a6d5962b4d517080d7cc833b4c35498e89c635"
}


pg_recipe = "2563bad5c5f57cbcdbfae068b2b046b6309ac507"
pg_helpers = {
    "prepare-windows-gnu-pg.py": "ff819d289d555b5853ff0f95e77028a90ba9572e7b33937567bf653034924563",
    "verify-native-three-os.py": "f93065384465abb37607094d1f98bc4ef3830fce9016567e094ad9887b0b5092",
}


def run(*args, capture=False, timeout=1200):
    return subprocess.run(list(map(str, args)), cwd=repo, check=True, timeout=timeout,
                          stdout=subprocess.PIPE if capture else None).stdout


def text(*args):
    return run(*args, capture=True, timeout=60).decode("utf-8").strip()


def export(dest):
    dest.mkdir(parents=True)
    pg = {n: pg_recipe + ":.github/scripts/" + n for n in pg_helpers}
    for name, ref in {**sources, **pg}.items():
        path = dest / name
        path.write_bytes(run("git", "show", ref, capture=True))
        require(pack["digest"](path) == {**digests, **pg_helpers}[name], "historical recipe mismatch")


def module(file):
    spec = importlib.util.spec_from_file_location("dist_helper", file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def compiler_command(path):
    # KU_CC is parsed as a command. KU_INTEROP_* values are executable paths.
    return f'"{path}"' if any(c.isspace() for c in path) else path


def host(target, packaging=True):
    expected = "Windows" if "windows" in target else "Linux" if "linux" in target else "Darwin"
    arches = ("arm64", "aarch64") if expected == "Darwin" else ("amd64", "x86_64")
    require(platform.system() == expected and platform.machine().lower() in arches,
            "run on the matching native host")
    if expected == "Linux":
        glibc = os.confstr("CS_GNU_LIBC_VERSION")
        require(glibc and glibc.startswith("glibc "), "GNU/Linux required")
        if packaging:
            require(glibc == "glibc 2.31", "use the pinned Bullseye image for the SDK build")
    if expected == "Windows":
        if packaging:
            require(shutil.which("cmake"), "CMake required for compression packs")
        gcc = shutil.which("gcc.exe")
        require(gcc and text(gcc, "-dumpmachine").startswith("x86_64-w64-mingw32"), "x64 MinGW-w64 for Go")
        os.environ["KU_INTEROP_GO_CC"] = gcc
        if target.endswith("msvc"):
            clang = shutil.which("clang.exe")
            require(clang and text(clang, "-dumpmachine").startswith("x86_64")
                    and "windows-msvc" in text(clang, "-dumpmachine")
                    and all(shutil.which(x) for x in ("cl", "link", "dumpbin"))
                    and os.environ.get("VSCMD_ARG_TGT_ARCH") == "x64"
                    and os.environ.get("WindowsSdkDir"), "use the x64 VS Developer shell and Windows SDK")
            os.environ.update(KU_CC=compiler_command(clang), KU_INTEROP_CC=clang)
        else:
            cxx = shutil.which("g++.exe")
            require(cxx and Path(cxx).parent == Path(gcc).parent
                    and text(cxx, "-dumpmachine").startswith("x86_64-w64-mingw32")
                    and (not packaging or shutil.which("ninja")), "matching MinGW-w64 C/C++ pair and Ninja required")
            os.environ.update(KU_CC=compiler_command(gcc), KU_INTEROP_CC=gcc, KU_INTEROP_CXX=cxx)


def check_source(source, commit):
    require(text("git", "-C", source, "rev-parse", "HEAD") == commit
            and not text("git", "-C", source, "status", "--porcelain"),
            "use a clean, pinned checkout")
    if source != repo:
        # Packaging scripts may follow the accepted compiler. The comparison
        # includes Cargo inputs, native sources, tests, examples and licenses.
        require(not text("git", "status", "--porcelain"), "use a clean tools tree")
        require(not text("git", "diff", "--name-only", commit, "HEAD", "--", ".",
                         ":(exclude)docs/release/**", ":(exclude)editors/vscode-ku/**",
                         ":(exclude)scripts/distribution/**", ":(exclude)scripts/build-native-tls-pack.ps1",
                         ":(exclude)tests/support/dev07_cache.py",
                         ":(exclude)tests/acceptance/http_pg_lifecycle.py",
                         ":(exclude)tests/fixtures/http_pg_installed_contract.ku",
                         ":(exclude)tests/fixtures/http_pg_installed_contract_async.ku")
                and pack["bundle"]["source_digest"](source) == pack["bundle"]["source_digest"](repo),
                "compiler and packaging inputs differ")


def build(base, builders, target, commit, version, source=repo):
    check_source(source, commit)
    host(target)
    require(not base.exists() and not any(base.is_relative_to(d) for d in (repo, source)),
            "use a fresh output outside checkout")
    rust = pack["bundle"]["toolchain_config"](repo)
    selector = rust + "-" + target
    os.environ.update(RUSTUP_AUTO_INSTALL="0", RUSTUP_TOOLCHAIN=selector,
                      CARGO_NET_OFFLINE="true", CARGO_BUILD_JOBS="1")
    require("host: " + target in text("rustc", "+" + selector, "-vV"), "missing host rustc")
    for name in sources:
        require(pack["digest"](builders / name) == digests[name], "builder hash mismatch")
    base.mkdir(parents=True)
    sdk = base / "sdk"
    python = sys.executable
    # Only the distribution build opts out of the development directory fallback.
    os.environ["KU_DISTRIBUTION_BUILD"] = "1"
    darwin = target == "aarch64-apple-darwin"
    packs = sdk
    if darwin:
        mac = module(HERE / "macos.py")
        home = str(Path.home())
        require(not any(c.isspace() for c in home), "use a build account without whitespace in HOME")
        os.environ.update(
            CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS=(
                f"--remap-path-prefix={home}=/ku --remap-path-prefix=/private/var/folders=/ku/tmp"),
            CFLAGS_aarch64_apple_darwin=(
                f"-ffile-prefix-map={home}=/ku -ffile-prefix-map=/private/var/folders=/ku/tmp"),
            CARGO_PROFILE_RELEASE_CODEGEN_UNITS="128",
            CARGO_PROFILE_RELEASE_INCREMENTAL="true",
            CARGO_PROFILE_RELEASE_DEBUG="0",
        )
        helpers = module(repo / "scripts/dev06_compact.py")
        mac.prepare_sdk(dict(pack, REPO=source), helpers, run, base, sdk, commit, version)
        for key in ("CODEGEN_UNITS", "INCREMENTAL", "DEBUG"):
            del os.environ["CARGO_PROFILE_RELEASE_" + key]
        packs = base / "native-raw"
    else:
        run(python, "-B", source / "scripts/install-runtime-from-source.py", "--prefix", sdk,
            "--jobs", "1", "--rust-host", target)
    # The historical builders resolve their source root from the script path.
    # Copy them to an isolated facade, never write to the source checkout.
    with tempfile.TemporaryDirectory(dir=base) as tmp:
        tools = Path(tmp) / ".github/scripts"
        tools.mkdir(parents=True)
        shutil.copyfile(repo / ".github/scripts/verify-native-three-os.py", tools / "verify-native-three-os.py")
        for name in sources:
            shutil.copyfile(builders / name, tools / name)
        for name, kind in (("build-native-calendar.py", "calendar"), ("build-native-http-client.py", "http")):
            script = tools / name
            # Substitute only the location, after verifying the original digest.
            code = script.read_text(encoding="utf-8")
            expr = "Path(__file__).resolve().parents[2]"
            require(code.count(expr) == 1, "review changed source locator")
            script.write_text(code.replace(expr, "Path(" + repr(str(source)) + ")"), encoding="utf-8")
            run(python, "-B", script, "--target", target, "--output", packs / ("native-" + kind) / "v1" / target,
                "--target-dir", base / "pack-cargo")
        run(python, "-B", tools / "build-native-compression.py", "--root", base / "packs", "--target", target,
            "--zlib-source", builders / "zlib-1.4.tar.gz", "--zstd-source", builders / "zstd-1.5.7.tar.gz")
        shutil.copytree(base / "packs/native-compression", packs / "native-compression")
    run("pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-File", repo / "scripts/build-native-tls-pack.ps1",
        "-Target", target, "-NativeHost", "-OutputRoot", packs / "native-tls/v1")
    if darwin:
        mac.compact_packs(pack, helpers, base, packs, sdk)
    metadata = base / "metadata.json"
    metadata.write_bytes(run("cargo", "+" + selector, "metadata", "--locked", "--offline",
                             "--format-version=1", "--filter-platform", target, capture=True))
    exporter = module(repo / ".github/scripts/export-release.py")
    notices = base / "notices"
    notices.mkdir()
    data = exporter.collect_licenses(exporter.Stager(notices), metadata, repo,
                                     Path(text("rustc", "+" + selector, "--print", "sysroot")), rust)
    for name in ("LICENSE", "NOTICE"):
        require(pack["digest"](sdk / name) == pack["digest"](notices / name), "license mismatch")
    shutil.copytree(notices / "THIRD_PARTY", sdk / "THIRD_PARTY")
    if target.endswith("windows-gnu"):
        shutil.copyfile(repo / "src/interop/gnu-runtime-notices.txt", sdk / "THIRD_PARTY/windows-gnu.txt")
    pack["write"](sdk / "THIRD_PARTY.json", data)
    pack["make"](sdk, base / "private", commit, target, version, private=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    action = p.add_mutually_exclusive_group(required=True)
    action.add_argument("--export-builders", type=Path)
    action.add_argument("--build", type=Path)
    p.add_argument("--builders", type=Path)
    p.add_argument("--source", type=Path, default=repo, help="clean compiler worktree at --commit")
    p.add_argument("--target", choices=pack["TARGETS"].values())
    p.add_argument("--commit")
    p.add_argument("--version")
    args = p.parse_args()
    if args.export_builders:
        export(args.export_builders)
    elif all((args.builders, args.target, args.commit, args.version)):
        build(args.build.resolve(), args.builders.resolve(), args.target, args.commit, args.version,
              args.source.resolve(strict=True))
    else:
        p.error("--build requires --builders, --target, --commit and --version")
