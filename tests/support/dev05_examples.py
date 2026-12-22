#!/usr/bin/env python3
"""Compare ten real DEV04/05 Ku operations against an independent TSV report.

From the repository root:
    python3 -IB tests/support/dev05_examples.py --before-ku /old/ku --after-ku /new/ku
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

SOURCE = Path(__file__).resolve().parents[2] / "examples" / "dev05"
CASES = {
    "mixed-newlines": (
        "A1\t教研🙂::上午::读书\t35\t教案, 语文 ,,复习\t\r\n"
        "A2\t交接\t-12\t\t林老师\n"
        "A3\t备课\t0\t周二\t\r\n"
    ),
    "no-marker-or-newline": "B1\t独立任务\t-8\t\tAlex",
    "leading-marker": "C1\t::总结\t1440\t   ,\t\nC2\t调整\t-1440\t\t\n",
}
BAD = {
    "short-row": "X1\t缺列\t30\tno-owner-column",
    "invalid-minutes": "X2\t缺时长\t12m\t\t",
    "noncanonical-minutes": "X3\t前导零\t01\t\t",
    "out-of-range": "X4\t时长过大\t1441\t\t",
}


def expected(path):
    rows = [line.split("\t") for line in path.read_bytes().decode().splitlines()]
    _, title, minutes, tags, _ = rows[0]
    return {
        "bytes": path.stat().st_size,
        "modified": path.stat().st_mtime_ns // 1_000_000_000,
        "records": len(rows),
        "columns": len(rows[0]),
        "section": title.find("::"),
        "minutes": int(minutes),
        "tags": " / ".join(tag.strip() for tag in tags.split(",") if tag.strip()),
        "unassigned": ",".join(row[0] for row in rows if not row[4]),
        "net": sum(int(row[2]) for row in rows),
        "title": title.split("::")[-1],
    }


def execute(args, cwd, env, reject=False):
    result = subprocess.run(args, cwd=cwd, env=env, timeout=60, capture_output=True,
                            stdin=subprocess.DEVNULL)
    if reject:
        if result.returncode != 1:
            raise AssertionError(f"invalid input returned {result.returncode}, wanted exit 1")
        return
    if result.returncode:
        raise RuntimeError(f"{args} exited {result.returncode}: {result.stderr.decode(errors='replace')[:1200]}")
    return result.stdout.decode("utf-8").replace("\r\n", "\n")


def verify(opts):
    with tempfile.TemporaryDirectory(prefix="dev05-", dir=opts.scratch) as temp:
        root = Path(temp).resolve()
        env = dict(os.environ, TMPDIR=str(root), TEMP=str(root), TMP=str(root))
        runners = []
        for variant, cli in (("before", opts.before_ku), ("after", opts.after_ku)):
            folder = root / variant
            folder.mkdir()
            src = variant + ".ku"
            shutil.copyfile(SOURCE / src, folder / src)
            output = folder / ("report.exe" if os.name == "nt" else "report")
            version = execute([cli, "--version"], folder, env).strip()
            identity = hashlib.sha256(cli.read_bytes()).hexdigest()
            print(variant, version, "CLI SHA-256", identity, flush=True)
            execute([cli, "check", src], folder, env)
            execute([cli, "build", "--backend", "c", "--release", src, "-o", output], folder, env)
            runners.append((variant, folder, [cli, "run", src], [output]))
        for name, data in {**CASES, **BAD}.items():
            original = root / "tasks.tsv"
            original.write_bytes(data.encode())
            reject = name in BAD
            if not reject:
                report = expected(original)
                wanted = "".join(f"{key}={value}\n" for key, value in report.items())
            for variant, folder, interpreter, native in runners:
                path = folder / original.name
                shutil.copy2(original, path)
                # DEV04 has no Ku mtime API. Its launcher supplies an actual stat,
                # without a hard-coded timestamp or sidecar on the DEV05 path.
                if variant == "before":
                    timestamp = path.stat().st_mtime_ns // 1_000_000_000
                    (folder / "tasks.tsv.mtime").write_text(str(timestamp), encoding="ascii")
                for backend, args in (("interpreter", interpreter), ("native", native)):
                    observed = execute(args, folder, env, reject)
                    if not reject and observed != wanted:
                        raise AssertionError((variant, backend, name, wanted, observed))
            print(name, "all four paths rejected" if reject else "10 fields × 4 paths matched", flush=True)
        print("PASS: both interpreters and native release builds agree with the independent report")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before-ku", type=Path, required=True)
    parser.add_argument("--after-ku", type=Path, required=True)
    parser.add_argument("--scratch", type=Path)
    options = parser.parse_args()
    options.before_ku = options.before_ku.resolve(strict=True)
    options.after_ku = options.after_ku.resolve(strict=True)
    verify(options)
