"""Black-box checks for verified local host output reuse on Apple CLT (offline).

    python3 -IB tests/support/dev06_cache.py /path/to/ku

Uses a scratch project only. Two concurrent clients use the same output lock.
No program read from a cache file is ever executed by this test.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile


HIT = b"native reuse: verified existing output"
ENV = {k: v for k, v in os.environ.items() if k not in ("KU_CC", "KU_NATIVE_REUSE")}
ENV.update(CARGO_NET_OFFLINE="true")


def run(d, *args, fail=False, **changes):
    r = sp.run(args, cwd=d, env={**ENV, **changes}, stdin=sp.DEVNULL,
               capture_output=True, timeout=45)
    if fail:
        assert r.returncode and r.stderr and HIT not in r.stdout, (args, r)
    elif r.returncode:
        raise AssertionError((args, r.stdout[:800], r.stderr[:800]))
    return r.stdout


def check_build(d, ku, val, hit=False, extra=(), out="result", source=None, **changes):
    cmd = [ku, "build", "--verbose", *extra, "-o", out]
    if source:
        cmd.append(source)
    binary = d/out
    previous = binary.stat() if binary.exists() else None
    data = run(d, *cmd, **changes)
    assert (HIT in data) == hit, (d, cmd, data[:2000])
    assert binary.is_file() and not binary.is_symlink()
    if hit:
        assert (binary.stat().st_ino, binary.stat().st_mtime_ns) == (previous.st_ino, previous.st_mtime_ns)
    assert run(d, binary) == (str(val) + "\n").encode()
    return data


def compare_clean(d, ku, val):
    # The opt-out compiles the same source at the same path without tracking flags.
    before = run(d, d/"result")
    check_build(d, ku, val, KU_NATIVE_REUSE="0")
    assert before == run(d, d/"result")


def changed_timestamp(p, old, new):
    st = p.stat()
    s = p.read_text()
    assert s.count(old) == 1
    p.write_text(s.replace(old, new))
    os.utime(p, ns=(st.st_atime_ns, st.st_mtime_ns))


def suite(ku, base):
    d = base/"first"
    d.mkdir()
    run(d, ku, "init")
    src = d/"src/main.ku"
    src.write_text("fn main() { println(1) }\n")
    check_build(d, ku, 1)
    check_build(d, ku, 1, hit=True)
    check_build(d, ku, 1, extra=("--clean",))
    check_build(d, ku, 1, extra=("--release",))
    check_build(d, ku, 1, hit=True, extra=("--release",))
    check_build(d, ku, 1)
    check_build(d, ku, 1, hit=True)
    check_build(d, ku, 1, extra=("--target", "aarch64-darwin"))
    compare_clean(d, ku, 1)
    print("PASS verified hits, output identity, explicit clean, profile, target, opt-out", flush=True)

    changed_timestamp(src, "println(1)", "println(2)")
    check_build(d, ku, 2)
    check_build(d, ku, 2, hit=True)
    (d/"result").write_bytes(b"not an executable")
    check_build(d, ku, 2)
    check_build(d, ku, 2, hit=True)
    (d/"result").chmod(0o644)
    check_build(d, ku, 2)
    (d/"result").unlink()
    check_build(d, ku, 2)
    check_build(d, ku, 2, hit=True)
    previous = (d/"result").read_bytes()
    driver = base/"driver"
    driver.write_text('#!/bin/sh\nprintf bad > failed-driver\nexit 42\n')
    driver.chmod(0o700)
    run(d, ku, "build", "--verbose", "-o", "result", KU_CC="./../driver", fail=True)
    assert (d/"failed-driver").read_text() == "bad"
    assert (d/"result").read_bytes() == previous
    check_build(d, ku, 2, hit=True)
    # Interrupt only our own driver after writing a partial staged output.
    driver.write_text("""#!/bin/sh
while [ "$#" -gt 1 ]; do
    if [ "$1" = -o ]; then
        printf partial > "$2" || exit 43
        printf interrupted > stopped-driver
        kill -TERM "$$"
        exit 44
    fi
    shift
done
exit 45
""")
    changed_timestamp(src, "println(2)", "println(3)")
    run(d, ku, "build", "--verbose", "-o", "result", KU_CC="./../driver", fail=True)
    assert (d/"stopped-driver").read_text() == "interrupted"
    assert (d/"result").read_bytes() == previous
    check_build(d, ku, 3)
    changed_timestamp(src, "println(3)", "println(2)")
    check_build(d, ku, 2)
    print("PASS interrupted driver cannot publish partial bytes or a stale receipt", flush=True)
    # Same wrapper name, different contents. Both must run.
    driver.write_text('#!/bin/sh\nprintf ran > called-driver\nexec /usr/bin/clang "$@"\n')
    check_build(d, ku, 2, KU_CC="./../driver")
    assert (d/"called-driver").read_text() == "ran"
    path = d/"headers"
    path.mkdir()
    check_build(d, ku, 2, CPATH=str(path))
    (path/"stdio.h").write_text('#error must re-run compiler\n')
    run(d, ku, "build", "--verbose", "-o", "result", CPATH=str(path), fail=True)
    assert run(d, d/"result") == b"2\n"
    print("PASS unchanged timestamps, failed driver, modified wrapper, custom headers, damaged and missing output", flush=True)

    module = d/"src/amount.ku"
    module.write_text("fn Amount(): int { return 3 }\n")
    src.write_text('import { Amount } from "amount"\nfn main() { println(Amount()) }\n')
    check_build(d, ku, 3)
    check_build(d, ku, 3, hit=True)
    changed_timestamp(module, "3", "4")
    check_build(d, ku, 4)
    compare_clean(d, ku, 4)
    module.rename(d/"src/change.ku")
    run(d, ku, "build", "--verbose", "-o", "result", fail=True)
    assert run(d, d/"result") == b"4\n"
    src.write_text(src.read_text().replace('"amount"', '"change"'))
    check_build(d, ku, 4)
    check_build(d, ku, 4, hit=True)
    moved = base/"新 位置"
    d.rename(moved)
    d = moved
    src = d/"src/main.ku"
    check_build(d, ku, 4)
    check_build(d, ku, 4, hit=True)
    (d/"src/change.ku").unlink()
    run(d, ku, "build", "--verbose", "-o", "result", fail=True)
    print("PASS imported module update, same mtime, rename, deletion, project move", flush=True)

    lib = d/"vendor/cost"
    (lib/"src").mkdir(parents=True)
    (lib/"ku.mod").write_text('name = "cost"\nversion = "0.1.0"\nroot = "src"\ntype = "lib"\n')
    impl = lib/"src/price.ku"
    impl.write_text("fn Price(): int { return 5 }\n")
    src.write_text('import { Price } from "@cost/price"\nfn main() { println(Price()) }\n')
    run(d, ku, "i", "./vendor/cost")
    lock = (d/"ku.lock").read_bytes()
    check_build(d, ku, 5, extra=("--offline",))
    check_build(d, ku, 5, extra=("--offline",), hit=True)
    changed_timestamp(impl, "5", "6")
    run(d, ku, "i", "--locked", fail=True)
    run(d, ku, "i")
    assert (d/"ku.lock").read_bytes() != lock
    check_build(d, ku, 6, extra=("--offline",))
    check_build(d, ku, 6, extra=("--offline",), hit=True)
    (d/"ku.lock").write_text("broken lock")
    run(d, ku, "build", "--offline", "--verbose", "-o", "result", fail=True)
    print("PASS local dependency and lock update, offline rejection of invalid lock", flush=True)

    # Same filename and output but different entry. No existing project files are changed.
    d = base/"standalone"
    for folder, n in (("first", 7), ("second", 8)):
        src = d/folder/"main.ku"
        src.parent.mkdir(parents=True)
        src.write_text("fn main() { println(" + str(n) + ") }\n")
        check_build(d, ku, n, source=src)
        check_build(d, ku, n, hit=True, source=src)
    alternate = base/"compiler"
    alternate.mkdir()
    copied = alternate/"ku"
    shutil.copy2(ku, copied)
    check_build(d, copied, 8, source=src)
    check_build(d, copied, 8, source=src, hit=True)
    mod = alternate/"ku-runtime.json"
    for k in (1, 2):
        mod.write_text(json.dumps({"test": k}))
        check_build(d, copied, 8, source=src)
        check_build(d, copied, 8, source=src, hit=True)
    replacement = alternate/"next"
    shutil.copy2(ku, replacement)
    replacement.replace(copied)
    check_build(d, copied, 8, source=src)
    print("PASS same file names, executable relocation and replacement, SDK manifest change", flush=True)

    # Two build clients, one locked output. Only one may actually compile.
    cmd = [ku, "build", "--verbose", "-o", "result", src]
    src.write_text("fn main() { println(9) }\n")
    clients = [sp.Popen(cmd, cwd=d, env=ENV, stdin=sp.DEVNULL, stdout=sp.PIPE,
                        stderr=sp.PIPE) for _ in range(2)]
    try:
        out = [p.communicate(timeout=45) for p in clients]
        assert all(p.returncode == 0 for p in clients), out
        assert sum(HIT in stdout for stdout, _ in out) == 1, out
    finally:
        for p in clients:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=5)
    assert run(d, d/"result") == b"9\n"
    print("PASS concurrent clients serialize and verify one completed output", flush=True)


if __name__ == "__main__":
    if sys.platform != "darwin":
        raise SystemExit("Requires macOS with default Apple Command Line Tools")
    with tempfile.TemporaryDirectory(prefix="ku reuse ") as tmp:
        exe = Path(sys.argv[1]).resolve(strict=True)
        print("CLI", exe, hashlib.sha256(exe.read_bytes()).hexdigest(), flush=True)
        suite(exe, Path(tmp).resolve())
