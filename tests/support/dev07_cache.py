"""Check native incremental builds against clean builds in a scratch directory.

python3 -IB tests/support/dev07_cache.py /path/to/ku [--baseline /path/to/dev06/ku]
Also run dev06_cache.py on Apple CLT to test the separate linker receipt.
"""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile


def run(directory, *args, fail=False, **variables):
    env = {k: v for k, v in os.environ.items() if k != "KU_NATIVE_REUSE"}
    p = subprocess.run(args, cwd=directory, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=45, env={**env, **variables})
    assert (p.returncode != 0) == fail, (args, p.stdout[:500], p.stderr[:500])
    if fail:
        assert p.stderr, args
    return p.stdout


def check_binary(cwd, binary, expected):
    raw = run(cwd, binary)
    # Windows C text-mode stdout writes CRLF. Require exact bytes throughout,
    # including the final newline. Never normalize IR, generated C or caches.
    if os.name == "nt" and raw == expected.replace(b"\n", b"\r\n"):
        print("native stdout CRLF", repr(raw), flush=True)
        return
    assert raw == expected, (binary, raw, expected)


def intermediate(ku, cwd, entry, code):
    entry.write_text(code, encoding="utf8")
    ir = run(cwd, ku, "ir", entry)
    run(cwd, ku, "build", "--native", entry)
    return ir, entry.with_suffix(".c").read_bytes()


def diff(ku, cwd, baseline):
    entry = cwd / "unicode.ku"
    for expression, want in [
        ("s", "　AΣ AΣ.ß中文　"),
        ("s.trim()", "AΣ AΣ.ß中文"),
        ("s.lower()", "　aς aσ.ß中文　"),
        ("s.upper()", "　AΣ AΣ.SS中文　"),
        ("s.trim().upper().lower()", "aς aσ.ss中文"),
    ]:
        code = ('fn main() {\n    s = "　AΣ AΣ.ß中文　"\n    println(' + expression + ')\n'
                '    if (!(1 + 1 == 3)) { println(-(-4) * (5 - 3)) }\n}\n')
        current = intermediate(ku, cwd, entry, code)
        if baseline:
            assert current == intermediate(baseline, cwd, entry, code), expression
        expected = (want + "\n8\n").encode()
        assert run(cwd, ku, "run", entry) == expected
        binary = cwd / ("unicode.exe" if os.name == "nt" else "unicode")
        run(cwd, ku, "build", "-o", binary, entry)
        check_binary(cwd, binary, expected)
        print("PASS", expression, *[hashlib.sha256(x).hexdigest() for x in current], flush=True)


def stamp(file):
    info = file.stat()
    return info.st_ino, info.st_mtime_ns


def replace(file, value):
    old = file.stat()
    file.write_bytes(value)
    os.utime(file, ns=(old.st_atime_ns, old.st_mtime_ns))


def modules(ku, cwd):
    # Both imports refer to one declaration, even when the public layout changes.
    record = cwd / "shared.ku"
    left = cwd / "left.ku"
    right = cwd / "right.ku"
    entry = cwd / "app.ku"
    record.write_text("struct Count {\n    value: int\n}\n")
    left.write_text('import { Count } from "./shared"\n'
                    'fn Make(): Count { return Count { value: 8 } }\n')
    right.write_text('import { Count } from "./shared"\n'
                     'fn Read(n: Count): int { return n.value }\n')
    entry.write_text('import { Make } from "./left"\nimport { Read } from "./right"\n'
                     'fn main() { println(Read(Make())) }\n')
    binary = cwd / ("demo.exe" if os.name == "nt" else "demo")
    cmd = [ku, "build", "--verbose", "-o", binary, entry]

    def build(want, **env):
        stdout = run(cwd, *cmd, **env)
        path = Path(stdout.split(b"native c ok: ")[1].splitlines()[0].decode())
        # Windows can report a verbatim path (\\?\) for a normal absolute
        # workspace. Resolve junctions first, then check the real ancestor.
        assert path.is_absolute() and path.is_file(), path
        path = path.resolve(strict=True)
        assert any(parent.samefile(cwd) for parent in path.parents), path
        check_binary(cwd, binary, want)
        return path

    c = build(b"8\n")
    data = c.read_bytes()
    # Force an old timestamp so an unchanged mtime also means something on a
    # file system with only whole-second timestamps.
    os.utime(c, (1600000000, 1600000000))
    unchanged = stamp(c)
    assert build(b"8\n") == c and stamp(c) == unchanged
    replace(c, data[:-1] + b"!")
    build(b"8\n")
    assert c.read_bytes() == data
    replace(c, data + b"!")
    build(b"8\n")
    assert c.read_bytes() == data
    os.utime(c, (1600000000, 1600000000))
    build(b"8\n", KU_NATIVE_REUSE="0")
    assert stamp(c) != unchanged
    replace(left, left.read_bytes().replace(b"value: 8", b"value: 9"))
    build(b"9\n")
    assert c.read_bytes() != data
    stable = binary.read_bytes()
    replace(record, b"struct Count {\n    offset: int\n    value: int\n}\n")
    run(cwd, *cmd, fail=True)
    assert binary.read_bytes() == stable
    replace(left, left.read_bytes().replace(b"value: 9", b"offset: 2, value: 9"))
    replace(right, right.read_bytes().replace(b"n.value", b"n.offset + n.value"))
    build(b"11\n")
    clean = c.read_bytes()
    run(cwd, ku, "build", "--clean", "-o", binary, entry)
    assert c.read_bytes() == clean
    check_binary(cwd, binary, b"11\n")
    print("PASS diamond imports, same-time edit, layout change, failed build, C repair, clean equivalence")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ku", type=Path)
    parser.add_argument("--baseline", type=Path)
    options = parser.parse_args()
    tool = options.ku.resolve(strict=True)
    reference = options.baseline.resolve(strict=True) if options.baseline else None
    with tempfile.TemporaryDirectory(prefix="ku cache 中文 ") as temp:
        root = Path(temp).resolve()
        diff(tool, root, reference)
        modules(tool, root)
