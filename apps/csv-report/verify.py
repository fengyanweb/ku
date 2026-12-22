"""Independent CSV, JSON and statistics oracle for a built csv-report."""
import argparse
import csv
import io
import json
import math
from pathlib import Path
import random
import statistics as stats
import subprocess
import tempfile


def check(actual, expected, label):
    if isinstance(expected, float):
        if type(actual) in (float, int) and math.isclose(actual, expected, rel_tol=2e-12, abs_tol=1e-12):
            return
    elif actual == expected:
        return
    raise AssertionError(f"{label}: got {actual!r}, expected {expected!r}")


def check_summary(result, records, *, raw_csv=False):
    groups = {}
    for group, amount, *_ in records:
        groups.setdefault(group, []).append(amount)
    check([x["group"] for x in result], list(groups), "group order")
    for row in result:
        entries = groups[row["group"]]
        numbers = [float(v) for v in entries if v.strip()]
        metrics = dict(count=len(numbers), missing=len(entries)-len(numbers), sum=math.fsum(numbers),
                       mean=None, min=None, max=None, median=None, p95=None, variance=None, stddev=None)
        if numbers:
            q95 = numbers[0] if len(numbers) == 1 else stats.quantiles(numbers, n=100, method="inclusive")[94]
            metrics.update(mean=stats.fmean(numbers), min=min(numbers), max=max(numbers),
                           median=stats.median(numbers), p95=q95, variance=stats.pvariance(numbers),
                           stddev=stats.pstdev(numbers))
        check(set(row), {"group", *metrics}, "summary schema")
        for key, expected in metrics.items():
            actual = row[key]
            if raw_csv:
                actual = float(actual) if actual else None
            check(actual, expected, f"{row['group']}/{key}")


def verify(program, base, n):
    source = base / "带 空格.csv"
    header = ["地区", "数量", "标签", '备注,"字"']
    checks = 0

    def run(*args, error=None):
        nonlocal checks
        p = subprocess.run([program, source.name, *args], cwd=base, capture_output=True, timeout=20)
        if error is None:
            if p.returncode:
                raise AssertionError((args, p.returncode, p.stderr[:1000]))
        elif p.returncode <= 0 or error not in p.stderr.decode() or p.stdout:
            raise AssertionError((args, p.returncode, p.stdout[:200], p.stderr[:1000]))
        checks += 1
        return p.stdout.decode()

    def write(records):
        with source.open("w", encoding="utf-8", newline="") as out:
            writer = csv.writer(out)
            writer.writerow(header)
            writer.writerows(records)

    small = [
        ["甲", "10.50", "保留", '双引号"和英文,逗号'],
        ["甲", "2", "保留", "分行\r\n换行"],
        ["乙", "-2.5e0", "跳过", "中文🙂"],
        ["", "10.5", "保留", ""],
        ["空", "  ", "保留", "  "],
        ["甲", "", "保留", "="],
        ["消去", "1e14", "", "1"], ["消去", ".001", "", "2"], ["消去", "-1e14", "", "3"],
    ]
    write(small)
    check(list(csv.reader(io.StringIO(run(), newline=""))), [header, *small], "CSV lossless")
    check(json.loads(run("--format", "json")), [dict(zip(header, r)) for r in small], "JSON lossless")
    projected = run("--select", header[3], "--select", "数量", "--where", "标签", "保留",
                    "--min", "数量", "2", "--max", "数量", "10.5", "--sort", "数量", "--desc")
    check(list(csv.reader(io.StringIO(projected, newline=""))),
          [[header[3], header[1]], *[[small[i][3], small[i][1]] for i in [0, 3, 1]]], "projection")
    flags = ("--group", "地区", "--value", "数量")
    check_summary(json.loads(run(*flags, "--format", "json")), small)
    check_summary(list(csv.DictReader(io.StringIO(run(*flags), newline=""))), small, raw_csv=True)
    ranked = json.loads(run(*flags, "--format", "json", "--sort", "mean", "--desc"))
    check([r["group"] for r in ranked], ["", "甲", "消去", "乙", "空"], "sorted group labels")
    check(json.loads(run("--where", "标签", "无", "--format", "json")), [], "empty selection")
    dest = base / "导出 文件.json"
    text = run(*flags, "--format", "json", "-o", dest.name)
    check(text, "", "no mixed output")
    original = dest.read_bytes()
    check_summary(json.loads(original), small)
    run("-o", dest.name, error="")
    check(dest.read_bytes(), original, "existing target unchanged")
    saved = source.read_bytes()
    run("-o", source.name, error="")
    check(source.read_bytes(), saved, "input unchanged")
    for text, reason in [
        ("", "header"), ("x,x", "duplicate"), ("x, ", "blank"), ('x\n"open', "unterminated"),
        ('x\n"abcd"a', "closing quote"), ('x\na"b', "quote"), ("x\n1\n2,3", "record 3"),
        ("x\n1\nNaN", "record 3"), ("x\n1e999", "record 2"), ("x\n1e-400", "record 2"),
        ("x\n1234567890123456", "record 2"), ("x\n" + "," * 65536, "65536"),
        ("x\n" + "a" * 999999, ""),
    ]:
        source.write_text(text, encoding="utf-8")
        run("--value", "x", "-o", "should-not-exist", error=reason)
        check((base / "should-not-exist").exists(), False, "failed export created a file")
    rng = random.Random(52025)
    records = [[f"组{i % 53}", "" if i % 47 == 0 else str(rng.randint(-50000, 50000) / 8),
                str(i), f'项目,{i}\n"终"'] for i in range(n)]
    write(records)
    check_summary(json.loads(run(*flags, "--format", "json")), records)
    projected = run("--select", "标签", "--sort", "数量", "--desc")
    order = sorted(records, key=lambda r: -float(r[1]) if r[1] else math.inf)
    actual = list(csv.reader(io.StringIO(projected, newline="")))
    if actual != [["标签"], *[[row[2]] for row in order]]:
        raise AssertionError("large stable sort differs from Python")
    print(f"csv-report OK: {checks} processes, {n} detail rows, {len(header)*(n+1)} fields, "
          f"{source.stat().st_size} bytes, {len(set(r[0] for r in records))} groups")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    parser.add_argument("--rows", type=int, default=15000)
    ns = parser.parse_args()
    if not 1 <= ns.rows <= 16383:
        parser.error("expected 1..16383 rows")
    with tempfile.TemporaryDirectory() as directory:
        verify(ns.executable.resolve(strict=True), Path(directory), ns.rows)
