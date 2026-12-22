"""Fresh private install and smoke tests. Trust only an independently pinned archive digest."""
import argparse
import json
import os
from pathlib import Path, PurePosixPath
import platform
import runpy
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

tools = runpy.run_path(str(Path(__file__).with_name("pack.py")))
require, load, digest = (tools[k] for k in ("require", "load", "digest"))
repo = tools["REPO"]


def unpack(archive, root, info):
    expected = {root.name + "/" + n for n in info["files"]}
    for entry in expected:
        p = PurePosixPath(entry)
        require(str(p) == entry and ".." not in p.parts and not p.is_absolute()
                and "\\" not in entry and ":" not in entry, "invalid member")
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as z:
            require(len(expected) == len(z.namelist()) and set(z.namelist()) == expected, "ZIP inventory")
            z.extractall(root.parent)
    else:
        with tarfile.open(archive, "r:xz") as tar:
            members = tar.getmembers()
            require(len(members) == len(expected) and {v.name for v in members} == expected
                    and all(v.isreg() for v in members), "tar inventory")
            for entry in members:
                path = root.parent / entry.name
                path.parent.mkdir(exist_ok=True, parents=True)
                with tar.extractfile(entry) as raw, path.open("xb") as f:
                    shutil.copyfileobj(raw, f)
                path.chmod(entry.mode & 0o755)
    require(tools["files"](root) == info["files"], "unpacked file hash mismatch")


def check_glibc(text):
    versions = re.findall(r"GLIBC_([0-9]+)\.([0-9]+)", text)
    require(versions and max((int(a), int(b)) for a, b in versions) <= (2, 31),
            "CLI requires newer glibc than the SDK baseline")


def imports(target, raw):
    # dumpbin may use the local OEM code page for the image's path.
    pattern = (rb"(?im)^\s*([a-z0-9_.+-]+\.dll)\s*$" if target.endswith("-msvc")
               else rb"(?im)^\s*DLL Name:\s*([a-z0-9_.+-]+\.dll)\s*$")
    dlls = sorted({item.decode("ascii").lower() for item in re.findall(pattern, raw)})
    require(dlls, "missing Windows import table")
    require(not any(re.fullmatch(r"(?:ucrtbased|msvc[pr]\d+(?:_\d+)?d(?:_[a-z0-9_]+)?|vcruntime\d+(?:_\d+)?d(?:_[a-z0-9_]+)?)\.dll", name)
                    for name in dlls), "debug CRT dependency")
    if target.endswith("-msvc"):
        require(not any(name.startswith(("libgcc_", "libwinpthread", "libstdc++")) for name in dlls),
                "GNU runtime found in MSVC executable")
    return dlls


def windows_imports(target, path, env):
    # MinGW objdump may narrow an absolute Unicode path to the active code page.
    # Let CreateProcessW set the real working directory and pass the filename.
    cmd = ["dumpbin", "/NOLOGO", "/DEPENDENTS"] if target.endswith("-msvc") else ["objdump", "-p"]
    raw = subprocess.check_output([*cmd, path.name], cwd=path.parent, env=env, timeout=30)
    return imports(target, raw)


def verify_projects(ku, scratch, env):
    """Exercise real checked-in consumers, using only the installed compiler."""
    suffix = ".exe" if os.name == "nt" else ""
    results = {}
    for name, deps in [("file-organizer", ("kit",)), ("csv-report", ("kit", "stats")),
                       ("devtools", ())]:
        work = scratch / name
        shutil.copytree(repo / "apps" / name, work,
                        ignore=shutil.ignore_patterns(".ku", "vendor", "target", "__pycache__"))
        for dep in deps:
            package = repo / "apps" / dep
            vendor = work / "vendor" / dep
            vendor.mkdir(parents=True)
            shutil.copyfile(package / "ku.mod", vendor / "ku.mod")
            shutil.copytree(package / "src", vendor / "src")
        lock = work / "ku.lock"
        original = digest(lock)
        child_env = dict(env)

        def run(*cmd, cwd=work, success=True, stderr=False):
            call = subprocess.run(cmd, env=child_env, cwd=cwd, capture_output=True,
                                  stdin=subprocess.DEVNULL, encoding="utf-8", timeout=120)
            require(call.returncode == (0 if success else 1),
                    f"{cmd}: {call.returncode} {call.stderr[-600:]} {call.stdout[-300:]}")
            return call.stderr if stderr or not success else call.stdout

        run(ku, "i", "--locked")
        run(ku, "check", "--offline")
        if name == "file-organizer":
            # Creates a temporary tree, forces a collision after planning and checks rollback.
            proof = run(ku, "test", "--locked", stderr=True)
            require("operations_test.ku" in proof, "missing file operation test")
            result = "temporary directory and collision rollback passed"
        elif name == "csv-report":
            app = scratch / ("report" + suffix)
            run(ku, "build", "--release", "--offline", "-o", app)
            args = [work / "samples/销售.csv", "--value", "收入", "--group", "城市",
                    "--sort", "mean", "--desc", "--format", "json"]
            baseline = json.loads(run(ku, "run", "--offline", "--", *args))
            rows = json.loads(run(app, *args, cwd=scratch))
            require(rows == baseline and [v["group"] for v in rows] == ["北京", "上海", "西安"]
                    and rows[0]["mean"] == 8.5 and rows[1]["median"] == 10.5
                    and rows[2]["mean"] is None and rows[2]["missing"] == 1,
                    "CSV/JSON grouped statistics mismatch")
            result = "CSV, JSON and statistics matched"
        else:
            child, parent = [scratch / (s + suffix) for s in ("child", "parent")]
            run(ku, "build", "--offline", "--release", "src/child.ku", "-o", child)
            run(ku, "build", "--offline", "--release", "-o", parent)
            text = "本地 示例😀"
            child_env.update(KU_DEV_CHILD=str(child), KU_DEV_TEXT=text)
            if os.name == "nt":
                err = run(parent, cwd=scratch, success=False)
                require("this adapter needs Unix process groups" in err, "unexpected process error")
                result = "unsupported on Windows, Unix-only adapter diagnostic checked"
            else:
                lines = run(parent, cwd=scratch).splitlines()
                require(lines[0] == "exit=0" and lines[1].startswith("stdout=")
                        and json.loads(lines[1][7:]) == [text, "", "a b", "--"]
                        and lines[2:] == ["", "stderr="], "subprocess status or arguments mismatch")
                result = "Unicode, empty and spaced subprocess arguments passed"
        require(digest(lock) == original, f"{name}: lock changed")
        results[name] = {"result": result, "lock_sha256": original}
    return results


def install(archive, prefix, commit, sha256, target, version, external):
    builder = runpy.run_path(str(Path(__file__).with_name("build.py")))
    builder["host"](target, packaging=False)
    require(not prefix.exists() and not prefix.is_symlink(), "refusing to replace installation")
    require(archive.name == tools["pack_names"](target, version), "archive target mismatch")
    require(digest(archive) == sha256, "archive digest mismatch")
    m = load(archive.with_name(archive.name + ".manifest.json"))
    require((m["format"], m["version"], m["target"], m["source_commit"], m["sha256"],
             m["size"], m["archive"], m["entry_count"]) ==
            ("ku-full-sdk-distribution-v1", version, target, commit, sha256,
             archive.stat().st_size, archive.name, len(m["files"])), "distribution mismatch")
    prefix.parent.mkdir(parents=True, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("KU_") or k in (
        "KU_CC", "KU_INTEROP_CC", "KU_INTEROP_CXX", "KU_INTEROP_GO", "KU_INTEROP_GO_CC")}
    env.update(CARGO_NET_OFFLINE="true", RUSTUP_AUTO_INSTALL="0",
               RUSTUP_TOOLCHAIN=tools["bundle"]["toolchain_config"](repo) + "-" + target)
    if external:
        require(shutil.which("go"), "Go required for interop")
        env["KU_INTEROP_GO"] = shutil.which("go")
    results = []
    exe = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="Ku 中文 ", dir=prefix.parent) as scratch:
        tmp = Path(scratch)
        root = tmp / target
        unpack(archive, root, m)
        release = load(root / "RELEASE.json")
        require(all(m.get(k) == v for k, v in release.items()), "embedded release mismatch")
        sdk = tools["bundle"]["verify"](root, version, commit, target)
        require(m["cli_sha256"] == sdk["cli"]["sha256"] and m["bundle_id"] == sdk["bundle_id"]
                and m["sdk_library_sha256"] == digest(root / "libku.rlib"), "CLI/SDK mismatch")
        work = tmp / "测试 项目"
        work.mkdir()
        ku = root / ("ku" + exe)

        check_arch = runpy.run_path(str(repo / ".github/scripts/verify-installed-pg.py"))["check_executable_architecture"]
        check_arch(ku, target)
        dependencies = {}

        def run(*args, stdin="", cwd=work, ok=True):
            r = subprocess.run([str(x) for x in args], cwd=cwd, env=env, timeout=120, input=stdin,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
            require((r.returncode == 0) == ok, f"{args}: {r.stdout[-700:]} {r.stderr[-700:]}")
            results.append([Path(args[0]).name, *map(str, args[1:]), r.returncode])
            return r.stdout.replace("\r\n", "\n")

        def doctor():
            r = json.loads(run(ku, "doctor", "--backend", "runner", "--json"))
            require(r["ready"] and r["bundle_id"] == m["bundle_id"] and r["runtime_source_commit"] == commit
                    and r["installation_mode"] == "release-bundle" and r["runtime_target"] == target, "doctor mismatch")

        require(run(ku, "--version").strip() == "ku " + version, "CLI version")
        doctor()
        relocated = tmp / "安装 路径"
        root.rename(relocated)
        ku = relocated / ku.name
        doctor()
        run(ku, "doctor")
        if os.name == "nt":
            env_min = dict(env, PATH=str(Path(os.environ["SystemRoot"]) / "System32"))
            subprocess.run([ku, "--version"], cwd=work, env=env_min, check=True,
                           stdout=subprocess.PIPE, timeout=30)
        def inspect_binary(path):
            check_arch(path, target)
            if os.name == "nt":
                libs = windows_imports(target, path, env)
            elif target.endswith("darwin"):
                libs = run("otool", "-L", path)
            else:
                libs = run("readelf", "-d", path)
                if path == ku:
                    check_glibc(run("readelf", "--version-info", path))
            require(libs, "missing binary inspection")
            dependencies[path.name] = libs
        inspect_binary(ku)
        run(ku, "init", "-t", "cli")
        require(not (work / "ku.lock").exists(), "unexpected init lock")
        run(ku, "i", "--offline", ok=False)
        run(ku, "i")
        run(ku, "i", "--locked")
        run(ku, "i", "--offline")
        run(ku, "fmt")
        run(ku, "fmt", "--check")
        run(ku, "check", "src/main.ku")
        output = run(ku, "run", "src/main.ku")
        require(output.strip(), "empty sample")
        for kind, flags in [("native", []), ("release", ["--release"]),
                            ("runner", ["--release", "--backend", "runner"])]:
            app = kind + exe
            msg = run(ku, "build", "--offline", *flags, "src/main.ku", "-o", app)
            if kind != "runner":
                require("native c ok:" in msg, "expected native backend")
            (work / app).rename(tmp / app)
            inspect_binary(tmp / app)
            require(run(tmp / app, cwd=tmp) == output, kind + " output")
        lib = tmp / "统计 库"
        shutil.copytree(repo / "apps/stats", lib, ignore=shutil.ignore_patterns(".ku", ".git"))
        run(ku, "test", "--offline", cwd=lib)
        sample = tmp / "操作 参数.ku"
        sample.write_text('import {cli} from "std"\nfn main():null! { a=cli.args()? s=input("")? '
                          'println(a[0]+s.trim()) return ok(null) }\n', encoding="utf-8")
        require(run(ku, "run", sample.name, "--", "甲 ", stdin=" 乙 \n", cwd=tmp) == "甲 乙\n", "stdin/run")
        run(ku, "build", sample.name, "-o", "args" + exe, cwd=tmp)
        require(run(tmp / ("args" + exe), "甲 ", stdin=" 乙 \n", cwd=tmp) == "甲 乙\n", "stdin/build")
        text, expected = runpy.run_path(str(repo / "tests/support/dev07_map.py"))["CASES"]["unicode"]
        sample.write_text(text, encoding="utf-8")
        run(ku, "build", "--release", sample.name, "-o", "task" + exe, cwd=tmp)
        require(run(tmp / ("task" + exe), cwd=tmp).strip() == expected.strip(), "async map")
        projects = verify_projects(ku, tmp, env) if external else {}
        if external:
            node = shutil.which("node")
            require(node, "Node.js required")
            for script in ("packages_interop.py", "python_interop.py"):
                subprocess.run([sys.executable, "-B", repo / "tests/acceptance" / script, "--ku", ku],
                               cwd=work, check=True, env=env, timeout=600, stdout=sys.stderr)
            subprocess.run([sys.executable, "-B", repo / "tests/acceptance/foreign_interop.py",
                            "--ku", ku, "--node", node, "--target", target, "--commit", commit],
                           cwd=work, check=True, env=env, timeout=600, stdout=sys.stderr)
        require(tools["files"](relocated) == m["files"], "installation was modified by execution")
        require(not prefix.exists() and not prefix.is_symlink(), "destination changed")
        relocated.rename(prefix)
        ku = prefix / ku.name
        doctor()
        require(run(ku, "run", "src/main.ku") == output, "final prefix")
        return dict(target=target, os=platform.platform(), commit=commit, sha256=sha256, sdk=m["bundle_id"],
                    cli=m["cli_sha256"], entries=m["entry_count"], foreign_interop=external, projects=projects,
                    commands=results, dependencies=dependencies)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("prefix", type=lambda a: Path(a).absolute())
    parser.add_argument("--commit", required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--external", action="store_true")
    print(json.dumps(install(**vars(parser.parse_args())), ensure_ascii=False, indent=2))
