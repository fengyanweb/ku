"""Cold path installation and independent collection callback checks."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

EXAMPLE = '''import { Filter, Any, All, FindIndex, Reduce, Take, Skip, Zip, ZipWith, GroupBy } from "@collections/array"
import { SortIndices, SortSubset, Find, Enumerate } from "@collections/order"

struct Item {
    owner: str
    amounts: [int]
}

fn owner(&item: Item): str { return item.owner.clone() }
fn count(total: int, &item: Item): int { return total + item.amounts.len() }
fn label(&item: Item, &id: int): str { return item.owner + str(id) }

fn fewer(&a: Item, &b: Item): bool { return a.amounts.len() < b.amounts.len() }
fn describe(i: int, &item: Item): str { return str(i) + item.owner }
fn ascending(&a: int, &b: int): bool { return a < b }

fn main(): null! {
    rows = [
        Item { owner: "甲", amounts: [2] },
        Item { owner: "", amounts: [1, 9] },
        Item { owner: "甲", amounts: [5, 3, 7] }
    ]
    threshold = 2
    many = (&item: Item): bool => item.amounts.len() >= threshold
    println(json.encode(Filter(rows, many))?)
    println(FindIndex(rows, many))
    println(Any(rows, many))
    println(All(rows, many))
    println(Reduce(rows, 0, count))
    println(json.encode(Take(rows, 1)?)?)
    println(json.encode(Skip(rows, 2)?)?)
    println(json.encode(Zip(["x", "y"], ["1", "2"])?)?)
    println(json.encode(ZipWith(rows, [7, 8, 9], label)?)?)
    println(json.encode(GroupBy(rows, owner)?)?)
    println(json.encode(SortIndices(rows, fewer))?)
    println(json.encode(SortSubset(rows, [2, 0, 1], fewer)?)?)
    println(json.encode(Enumerate(rows, describe))?)
    selected = Find(rows, many)
    if (selected == null) fail "expected one match"
    println(json.encode(selected.amounts)?)
    println(json.encode(rows)?)
    scores: [int] = []
    for i in 129 scores = scores.push((i * 31 + 7) % 19 - 9)
    println(json.encode(SortIndices(scores, ascending))?)
    return ok(null)
}
'''

BAD = '''import { Filter } from "@collections/array"
fn consumes(x: str): bool { return x.len() > 0 }
fn main() { println(Filter(["a"], consumes).len()) }
'''


def verify(ku, base):
    root = Path(__file__).resolve().parent
    library = base / "vendor" / "collections"
    shutil.copytree(root / "src", library / "src")
    shutil.copyfile(root / "ku.mod", library / "ku.mod")
    shutil.copyfile(root / "ku.lock", library / "ku.lock")
    for command in (("fmt", "--check"), ("test", "--locked")):
        subprocess.run([ku, *command], cwd=library, timeout=30, check=True)
    for case in sorted((library / "src" / "tests").glob("*_test.ku")):
        file = case.relative_to(library)
        executable = base / case.stem
        subprocess.run([ku, "check", "--locked", "--deny-unused", file], cwd=library,
                       timeout=30, check=True)
        subprocess.run([ku, "build", "--release", "--locked", file, "-o", executable],
                       cwd=library, timeout=30, check=True)
        subprocess.run([executable], cwd=base, timeout=10, check=True)
    (base / "ku.mod").write_text('name = "caller"\nversion = "0.1.0"\n')
    (base / "src").mkdir()
    source = base / "src" / "main.ku"
    source.write_text(EXAMPLE, encoding="utf-8")
    program = base / "consumer"

    def run(*args):
        return subprocess.check_output(args, cwd=base, timeout=30)

    run(ku, "i", "./vendor/collections")
    run(ku, "check", "--locked", "--deny-unused")
    run(ku, "build", "--locked", "--release", "-o", program)
    native = run(program)
    interpreted = run(ku, "run", "--offline")
    rows = [dict(owner="甲", amounts=[2]), dict(owner="", amounts=[1, 9]), dict(owner="甲", amounts=[5, 3, 7])]
    scores = [(i * 31 + 7) % 19 - 9 for i in range(129)]
    expected = [rows[1:], 1, True, False, 6, rows[:1], rows[2:], [["x", "1"], ["y", "2"]],
                ["甲7", "8", "甲9"], [dict(key="甲", indices=[0, 2]), dict(key="", indices=[1])],
                [0, 1, 2], [0, 1, 2], ["0甲", "1", "2甲"], [1, 9], rows,
                sorted(range(len(scores)), key=scores.__getitem__)]
    if native != interpreted or [json.loads(line) for line in native.splitlines()] != expected:
        raise AssertionError((native, interpreted, expected))
    source.write_text(BAD)
    failure = subprocess.run([ku, "check", "--offline"], cwd=base, capture_output=True, timeout=10)
    if failure.returncode <= 0 or b"error[E0914]" not in failure.stderr:
        raise AssertionError(("owning callback check", failure.returncode, failure.stderr))
    print("collections OK: path install, closure, stable sort, nested records, native/interpreter bytes, callback rejection")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ku", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        verify(args.ku.resolve(strict=True), Path(temp))
