#!/usr/bin/env python3
"""Install the local library in a fresh consumer and compare with Python's standard codecs."""
import argparse
import base64
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from urllib.parse import quote_from_bytes

LIBRARY = Path(__file__).resolve().parents[1]


def verify(ku, root):
    env = dict(os.environ, TMPDIR=str(root), TEMP=str(root), TMP=str(root))
    source = root / "src"
    source.mkdir()
    shutil.copyfile(LIBRARY / "tests" / "main.ku", source / "main.ku")
    shutil.copytree(LIBRARY / "src", root / "codec" / "src")
    shutil.copyfile(LIBRARY / "ku.mod", root / "codec" / "ku.mod")
    (root / "ku.mod").write_text('name = "sample"\nversion = "0.1.0"\nroot = "src"\nmain = "main.ku"\n')
    binary = source / ("sample.exe" if os.name == "nt" else "sample")

    def run(*args, check=True):
        return subprocess.run(args, cwd=root, env=env, timeout=60, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=check)

    run(ku, "i", "./codec")
    run(ku, "check", "--locked")
    run(ku, "build", "--locked", "--backend", "c", "--release", "-o", binary)
    print("local package install, locked check and native release build passed", flush=True)
    (source / "action").write_text("base64")
    (source / "input").write_bytes(b"Ku")
    result = run(ku, "run", "--locked", check=False)
    if result.returncode == 1 and b"std.bytes currently requires native C" in result.stderr:
        print("interpreter unsupported by std.bytes (verified)", flush=True)
    elif result.returncode or result.stdout != b"S3U=":
        raise RuntimeError(f"unexpected interpreter result {result.stderr[:200]}")

    count = 0

    def case(action, text, expected=None, reason=b""):
        nonlocal count
        (source / "action").write_text(action)
        (source / "input").write_bytes(text)
        output = run(binary, check=False)
        if expected is None:
            passed = (output.returncode == 1 and not output.stdout and output.stderr
                      and reason in output.stderr)
        else:
            passed = output.returncode == 0 and output.stdout == expected and not output.stderr
        if not passed:
            raise AssertionError((action, len(text), text[:24], output.returncode,
                                  output.stdout[:64], output.stderr[:160]))
        count += 1

    sample = "读书🙂\0 e\u0301\n &?#+/=~:,_-".encode()
    vectors = [b"", b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", sample,
               bytes(range(128)), b"|" * 65536]
    for raw in vectors:
        encoded = {"base64": base64.b64encode(raw), "hex": raw.hex().upper().encode(),
                   "percent": quote_from_bytes(raw, safe="").encode()}
        for action, wire in encoded.items():
            case(action, raw, wire)
            case("un" + action, wire, raw)
    case("unhex", b"e4b8ad", "中".encode())
    case("unpercent", b"%e4%b8%ad+%252f", "中+%2f".encode())
    case("unpercent", "原样%20".encode(), "原样 ".encode())
    for wire in (b"A", b"abc", b"====", b"AA=A", b"=AAA", b"AAA!", b"Zh==",
                 b"Zm9=", b"Zg==Zg==", b"Z g=", b"__8=", b"Zm8=\n"):
        case("unbase64", wire)
    for wire in (b"A", b"gg", b"00 F", b"-A", b"0x42"):
        case("unhex", wire)
    for wire in (b"%", b"%0", b"%GG", b"a%4z", b"ok%41%"):
        case("unpercent", wire)
    for raw in (b"\xff", b"\xc0\xaf", b"\xed\xa0\x80", b"\xe2\x82", b"\xf4\x90\x80\x80"):
        case("unbase64", base64.b64encode(raw), reason=b"UTF-8")
        case("unhex", raw.hex().encode(), reason=b"UTF-8")
        case("unpercent", quote_from_bytes(raw).encode(), reason=b"UTF-8")
    large = b"a" * 65537
    for action in ("base64", "hex", "percent"):
        case(action, large)
    case("unbase64", base64.b64encode(large))
    case("unbase64", b"A" * 87388)
    case("unhex", large.hex().encode())
    case("unpercent", large)
    case("unpercent", b"%41" * 65537)
    print(f"PASS: {count} native cases, including UTF-8 errors, strict padding and size limits")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ku", type=Path, required=True)
    parser.add_argument("--scratch", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=args.scratch, prefix="codec-") as folder:
        verify(args.ku.resolve(strict=True), Path(folder).resolve())
