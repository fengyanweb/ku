"""Check the published Ku API via a separate temporary path consumer."""
import argparse
import json
import math
from pathlib import Path
import random
import shutil
import statistics as stats
import subprocess
import tempfile

SOURCE = """import { cli } from "std"
import { Add, Scale, Dot, Norm, Describe, Percentile, Order } from "@stats/stats"
import { ParseDecimal } from "@stats/decimal"

fn main(): null! {
    args = cli.args()?
    a: [float] = []
    b: [float] = []
    for i in args.len() {
        x = ParseDecimal(args[i].clone())?
        if (i % 2 == 0) {
            a = a.push(x)
        } else {
            b = b.push(x)
        }
    }
    println(json.encode(Add(a, b)?)?)
    println(json.encode(Scale(a, -1.25)?)?)
    println(json.encode(Dot(a, b)?)?)
    println(json.encode(Norm(a)?)?)
    println(json.encode(Order(a, true)?)?)
    println(json.encode(Percentile(a, 12.5)?)?)
    println(json.encode(Describe(a, true)?)?)
    return ok(null)
}
"""


def check(got, expected, where):
    if isinstance(expected, list):
        if len(got) != len(expected):
            raise AssertionError(f"{where}: wrong length")
        for i, value in enumerate(expected):
            check(got[i], value, f"{where}[{i}]")
    elif isinstance(expected, dict):
        if set(got) != set(expected):
            raise AssertionError(f"{where}: wrong schema {set(got)}")
        for name, value in expected.items():
            check(got[name], value, f"{where}.{name}")
    elif isinstance(expected, float):
        if not math.isclose(got, expected, rel_tol=2e-12, abs_tol=1e-12):
            raise AssertionError(f"{where}: {got} != {expected}")
    elif got != expected:
        raise AssertionError(f"{where}: {got} != {expected}")


def verify(ku, base):
    library = Path(__file__).resolve().parent
    target = base / "vendor" / "stats"
    shutil.copytree(library / "src", target / "src")
    shutil.copyfile(library / "ku.mod", target / "ku.mod")
    (base / "ku.mod").write_text('name = "sample"\nversion = "0.1.0"\n'
                                 'dep.stats = "0.1.0"\ndep.stats.source = "path:vendor/stats"\n')
    (base / "src").mkdir()
    (base / "src/main.ku").write_text(SOURCE)
    program = base / "sample"

    def run(*args):
        return subprocess.check_output(args, cwd=base, timeout=30)

    run(ku, "check", "--deny-unused")
    run(ku, "build", "--locked", "--release", "-o", program)
    rng = random.Random(2026)
    vectors = [
        ([1e14, 0.001, -1e14], [1.0] * 3),
        ([1e12 + 0.25, 1e12 + 0.5, 1e12 + 0.75], [-3.0, 2.0, 1.0]),
        ([0.0, 0.0], [2.0, -2.0]),
        ([5.0, 4.0, 4.0, -1.0], [2.0, -2.0, 3.0, -3.0]),
    ]
    for size in (2, 3, 7, 16, 31, 64, 127):
        vectors.append(([rng.randint(-500, 500) / 8 for _ in range(size)],
                        [rng.randint(-500, 500) / 8 for _ in range(size)]))
    for i, (a, b) in enumerate(vectors):
        args = [format(x, ".15g") for pair in zip(a, b) for x in pair]
        native = run(program, *args)
        interpreted = run(ku, "run", "--offline", "--", *args)
        if native != interpreted:
            raise AssertionError(f"case {i} differs between interpreter and native")
        samples = dict(count=len(a), sum=math.fsum(a), min=min(a), max=max(a), mean=stats.fmean(a),
                       median=stats.median(a), p95=stats.quantiles(a, n=100, method="inclusive")[94],
                       variance=stats.variance(a), stddev=stats.stdev(a))
        expected = [[x + y for x, y in zip(a, b)], [-1.25*x for x in a],
                    math.fsum(x*y for x, y in zip(a, b)), math.hypot(*a),
                    sorted(range(len(a)), key=a.__getitem__, reverse=True),
                    stats.quantiles(a, n=8, method="inclusive")[0], samples]
        check([json.loads(line) for line in native.splitlines()], expected, f"case {i}")
    print(f"stats OK: independent path consumer, {len(vectors)} vector pairs, "
          "sample metrics, Python oracle, native/interpreter bytes identical")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ku", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        verify(args.ku.resolve(strict=True), Path(temp))
