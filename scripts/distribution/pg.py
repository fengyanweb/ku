"""Run existing private loopback PG cases on a verified SDK, without moving a checkout."""
import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
pack = runpy.run_path(str(HERE / "pack.py"))
builder = runpy.run_path(str(HERE / "build.py"))
require = pack["require"]


def fixture(lane):
    if lane.startswith("tasks-"):
        return pack["REPO"] / "examples/http_pg_async.ku"
    return pack["REPO"] / "tests/fixtures" / {
        "async-example": "pg_async_installed_wait.ku", "pool-wait": "pg_async_pool_wait.ku",
        "typed": "pg_sync_installed_typed.ku", "sync": "http_pg_installed_contract.ku",
        "async": "http_pg_installed_contract_async.ku",
    }[lane]


def check_reports(report, required, cli):
    result = json.loads(report.read_bytes())
    require(result["status"] == "passed" and set(result["lanes"]) == required, report.name)
    for name, row in result["lanes"].items():
        path = report.with_suffix(f".{name}.json")
        proof = row["report"]
        sample = fixture(name)
        require(row["status"] == proof["status"] == "passed" and proof["lane"] == name
                and proof["cli_sha256"] == cli and proof["fixture"] == sample.name
                and proof["fixture_sha256"] == pack["digest"](sample)
                and proof["cleanup_errors"] == [] and Path(row["report_file"]) == path
                and not path.is_symlink() and row["report_sha256"] == pack["digest"](path)
                and proof == json.loads(path.read_bytes()), "invalid PG receipt " + name)


def windows_provider(target, provider, builders, work, env):
    provider = provider.resolve(strict=True)
    tools = provider / "bin"
    for name in ("pg_config.exe", "initdb.exe", "pg_ctl.exe", "psql.exe", "postgres.exe", "libpq.dll"):
        require((tools / name).is_file(), f"missing PostgreSQL provider file {name}")
    private = work / "link"
    env.update(KU_PG_LIB=str(private), KU_PG_TOOL_DIR=str(tools))
    if target.endswith("-gnu"):
        require(str(private).isascii(), "use an ASCII temporary directory for MinGW dlltool")
        require(builders, "provide --builders with the pinned Windows GNU PG helpers")
        for name, expected in builder["pg_helpers"].items():
            require(pack["digest"](builders / name) == expected, "PG helper mismatch")
        helper = builders / "prepare-windows-gnu-pg.py"
        subprocess.run([sys.executable, "-IB", helper, "--compiler", os.environ["KU_INTEROP_GO_CC"],
                        "--postgres-root", provider, "--output", private],
                       cwd=work, env=env, check=True, timeout=180, stdout=sys.stderr)
        require(all((private / name).is_file() for name in ("libpq.dll.a", "manifest.json", "runtime/libpq.dll")),
                "missing private MinGW PG files")
        env.update(KU_PG_RUNTIME_DIR=str(private / "runtime"), KU_PG_PRIVATE_MANIFEST=str(private / "manifest.json"))
    else:
        private.mkdir()
        shutil.copyfile(provider / "lib/libpq.lib", private / "libpq.lib")
        env.pop("KU_PG_PRIVATE_MANIFEST", None)
        env["KU_PG_RUNTIME_DIR"] = str(tools)


def verify(root, receipt, output, provider=None, builders=None):
    info = pack["load"](receipt)
    target = info["target"]
    builder["host"](target, packaging=False)
    sdk = pack["bundle"]["verify"](root, info["version"], info["source_commit"], target)
    require(sdk["bundle_id"] == info["bundle_id"] and pack["files"](root) == info["files"],
            "installed files do not match verified archive")
    ku = root / sdk["cli"]["path"]
    output.mkdir(parents=True, exist_ok=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PG", "DATABASE_", "KU_"))
           or k in ("KU_CC", "KU_PG_LIB", "KU_PG_RUNTIME_DIR", "KU_PG_PRIVATE_MANIFEST", "KU_PG_TOOL_DIR")}
    env.update(CARGO_NET_OFFLINE="true", RUSTUP_AUTO_INSTALL="0", RUSTUP_TOOLCHAIN=sdk["rustc"]["toolchain"])
    # The fixture securely creates and owns its own directory. A long inherited
    # TMPDIR can exceed sockaddr_un.sun_path before PostgreSQL starts listening.
    if os.name == "posix" and len(os.fsencode(tempfile.gettempdir())) + len(
            "/ku-http-pg-acceptance-xxxxxxxx/.s.PGSQL.65535") >= 104:
        env["TMPDIR"] = "/tmp"
    if "windows" not in target:
        require(provider is None, "--postgres-root is for Windows only")
        env.pop("KU_PG_TOOL_DIR", None)
        env.pop("KU_PG_PRIVATE_MANIFEST", None)
    if provider is not None:
        with tempfile.TemporaryDirectory(prefix="ku-pg-link-") as stage:
            windows_provider(target, provider, builders, Path(stage).resolve(), env)
            run_cases(ku, output, env)
    else:
        if target.endswith("windows-gnu"):
            require(all(env.get(k) for k in ("KU_PG_PRIVATE_MANIFEST", "KU_PG_TOOL_DIR", "KU_PG_LIB",
                                             "KU_PG_RUNTIME_DIR")), "provide --postgres-root and --builders")
        run_cases(ku, output, env)


def run_cases(ku, output, env):
    expected = {
        "async": {"async-example"}, "wait": {"pool-wait"}, "typed": {"typed"},
        "reset": {"sync", "async"}, "tasks": {"tasks-native", "tasks-runner", "tasks-run"},
    }
    for group in expected.values():
        for name in group:
            require(fixture(name).is_file(), f"missing installation fixture for {name}")
    cli = pack["digest"](ku)
    for lane, options in [
        ("async", ["--async-example"]), ("wait", ["--pool-wait-example"]),
        ("typed", ["--typed-example"]), ("reset", ["--installed-contracts", "--profile", "release"]),
        ("tasks", ["--tasks-example", "--tasks-async", "--tasks-backend", "all"]),
    ]:
        report = output / (lane + ".json")
        subprocess.run([sys.executable, "-B", pack["REPO"] / "tests/acceptance/http_pg_lifecycle.py",
                        "--ku", ku, "--output", report, *options], cwd=output, env=env, check=True,
                       timeout=600)
        check_reports(report, expected[lane], cli)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    p.add_argument("receipt", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--postgres-root", type=Path, help="Windows PostgreSQL provider, never a data directory")
    p.add_argument("--builders", type=Path, help="pinned Windows GNU provider helpers")
    a = p.parse_args()
    verify(a.root.resolve(strict=True), a.receipt.resolve(strict=True), a.output.absolute(),
           a.postgres_root, a.builders.resolve(strict=True) if a.builders else None)
