"""Exercise the native CLI only in a new temporary file tree."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def check(ok, message):
    if not ok:
        raise AssertionError(message)


def verify(program, base):
    calls = 0

    def run(*args, error=""):
        nonlocal calls
        p = subprocess.run([program, *args], cwd=base, capture_output=True, timeout=12)
        if error:
            check(p.returncode > 0 and error in p.stderr.decode(), (args, p.returncode, p.stderr))
        else:
            check(p.returncode == 0, (args, p.returncode, p.stderr))
        calls += 1
        return [json.loads(line) for line in p.stdout.splitlines()]

    def snapshot():
        return {str(p.relative_to(base)): p.read_bytes() for p in base.rglob("*")
                if not p.is_symlink() and p.is_file()}

    root = base / "资料 源"
    out = base / "out"
    child = root / "子目录"
    child.mkdir(parents=True)
    out.mkdir()
    first = root / "报价.TXT"
    second = child / "text.txt"
    binary = child / "data.BIN"
    first.write_text("中文", encoding="utf-8")
    second.write_bytes(b"line 1\r\n")
    binary.write_bytes(bytes(range(256)) * 4)
    (root / ".hidden").write_bytes(b"hidden")
    (root / "README").write_bytes(b"plain")
    (root / "多点.tar.gz").write_bytes(b"")
    (child / 'line\nbreak.txt').write_bytes(b"new line")
    outside = base / "other"
    outside.mkdir()
    (outside / "leave.txt").write_bytes(b"untouched")
    (child / "link.txt").symlink_to(outside / "leave.txt")
    (root / "loop").symlink_to(root, target_is_directory=True)
    (base / "alias").symlink_to(root, target_is_directory=True)
    initial = snapshot()

    report = run("scan", root.name)
    summary = report[-1]
    check(summary["scanned"] == summary["matched"] == 7, summary)
    regular = [p for p in root.rglob("*") if not p.is_symlink() and p.is_file()]
    check(sum(p.stat().st_size for p in regular) == summary["bytes"], summary)
    totals = {r["extension"]: r for r in report if "count" in r}
    check(set(totals) == {"txt", "bin", "gz", ""}, totals)
    for ext, totals_row in totals.items():
        matches = [p for p in regular if p.suffix.lower().lstrip(".") == ext]
        check(len(matches) == totals_row["count"], totals_row)
        check(sum(p.stat().st_size for p in matches) == totals_row["bytes"], totals_row)
    for row in report:
        if "source" in row:
            info = Path(row["source"]).stat()
            check(row["modifiedUnix"] == info.st_mtime_ns // 10**9, row)
            check(row["bytes"] == info.st_size, row)

    check(run("scan", root.name, "--type", "-")[-1]["matched"] == 2, "no extension")
    copy = ["copy", root.name, out.name, "--type", "TXT,bin", "--prefix", "份-"]
    rename = ["rename", root.name, "--type", "txt", "--prefix", "档案-"]
    for args in [copy, rename]:
        plan = run(*args)
        check(plan[-1]["preview"] and not plan[-1]["conflicts"], plan)
        check(snapshot() == initial, "preview changed files")

    run("scan", "alias", error="without links")
    run("copy", root.name, root.name, "--apply", error="outside")
    run("copy", root.name, child, "--apply", error="outside")
    if os.name == "posix":
        for src, dst in [("/" + str(root), child), (root, "/" + str(child))]:
            for flags in [(), ("--apply",)]:
                run("copy", src, dst, "--prefix", "alias-", *flags, error="ambiguous POSIX //")
                check(snapshot() == initial, "ambiguous path changed files")
        run("rename", "/" + str(root), "--prefix", "alias-", "--apply", error="ambiguous POSIX //")
        check(run("scan", "//" + str(root))[-1] == summary, "ordinary triple slash path")
    run("rename", root.name, "--apply", error="prefix")
    run("rename", root.name, "--prefix", "../bad", "--apply", error="invalid")
    run("scan", root.name, "--apply", error="invalid")
    check(snapshot() == initial, "bad arguments changed files")

    collision = root / "text.txt"
    collision.write_bytes(b"collision")
    held = snapshot()
    check(run(*copy)[-1]["conflicts"] == 1, "duplicate target not reported")
    run(*copy, "--apply", error="conflicts")
    check(snapshot() == held, "collision caused a partial batch")
    collision.unlink()

    oversized = root / "large.bin"
    oversized.write_bytes(b"x" * 1000001)
    held = snapshot()
    run(*copy, "--apply", error="conflicts")
    check(snapshot() == held, "copy limit caused a partial batch")
    oversized.unlink()

    check(run(*copy, "--apply")[-1] == {"completed": 4}, "copy count")
    for path in [first, second, binary, child / "line\nbreak.txt"]:
        check((out / ("份-" + path.name)).read_bytes() == path.read_bytes(), path)
    held = snapshot()
    run(*copy, "--apply", error="conflicts")
    check(snapshot() == held, "existing destination overwritten")

    protected = child / ("档案-" + second.name)
    protected.write_bytes(b"protected")
    held = snapshot()
    run(*rename, "--apply", error="conflicts")
    check(snapshot() == held, "rename overwrote an existing file")
    protected.unlink()
    check(run(*rename, "--apply")[-1] == {"completed": 3}, "rename count")
    for path in [first, second, child / "line\nbreak.txt"]:
        check(not path.exists(), path)
        check(path.with_name("档案-" + path.name).read_bytes() == initial[str(path.relative_to(base))], path)
    held = snapshot()
    check(run(*rename, "--apply")[-1] == {"completed": 0}, "prefix repeated")
    check(snapshot() == held, "second rename changed files")
    check((outside / "leave.txt").read_bytes() == b"untouched", "followed symbolic link")
    check(binary.read_bytes() == bytes(range(256)) * 4, "wrong type renamed")
    print(f"file-organizer OK: {calls} processes; nested scan, metadata, preview, links, "
          "conflicts, copy cap, binary copy, rename")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        verify(args.executable.resolve(strict=True), Path(temp).resolve())
