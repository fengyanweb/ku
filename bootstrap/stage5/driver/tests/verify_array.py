#!/usr/bin/env python3
"""Check standard array views against Stage 0 and the unedited Ku CLI template."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile


def run(args, cwd):
    return subprocess.run(args, cwd=cwd, capture_output=True, timeout=75, stdin=subprocess.DEVNULL)


def cases(root):
    start = '"cli" => {\n            r#"'
    cli = (root / "src/cli.rs").read_text(encoding="utf-8")
    if cli.count(start) != 1:
        raise ValueError("ambiguous CLI template")
    yield "template", cli.split(start, 1)[1].split('"#', 1)[0], [
        ((), b"Ku CLI tool: ku run -- one two\n"),
        (("文 字", "", "--", "x"), "文 字\n\n--\nx\n".encode()),
    ]
    yield "query", '''import { cli } from "std"
fn main(): null! {
    a = cli.args()?
    println(array.is_empty(a))
    println(array.len(a))
    println(a.len())
    return ok(null)
}
''', [((), b"true\n0\n0\n"), (("x", "y"), b"false\n2\n2\n")]
    for name, body, expected in [
        ("standard", 'import {array} from "std"\nfn main(){a=[1] println(array.len(a))}', b"1\n"),
        ("shorthand", 'import "std.array"\nfn main(){a=[1] println(array.is_empty(a))}', b"false\n"),
        ("pair", "v=[1,2] if (!array.is_empty(v)) {println(array.len(v))} println(v[0])", b"2\n1\n"),
        ("view", "fn f(&a:[int]):bool{return array.is_empty(a)} fn main(){v=[2,3] println(f(v)) println(v[1])}", b"false\n3\n"),
        ("size", "fn f(&a:[int]):int{return array.len(a)} fn main(){v=[6] println(f(v))}", b"1\n"),
        ("owner", "a=[1,2] count=array.len(a) b=a println(count) println(b[0])", b"2\n1\n"),
        ("empty", "a:[int]=[] println(array.is_empty(a)) println(array.len(a))", b"true\n0\n"),
        ("short", "a=[1,2] if (array.is_empty(a)||array.len(a)>1){println(a[1])}", b"2\n"),
        ("mutable", "a=[1] if (!array.is_empty(a)) {a=a.push(2)} println(array.len(a))", b"2\n"),
        ("boolean", "a=[1] b=array.is_empty(a) println(b)", b"false\n"),
        ("string", 'a="bad" println(array.is_empty(a))', None),
        ("int", "a=7 println(array.len(a))", None),
        ("arity", "a=[1,2] println(array.len(a,a))", None),
        ("moved", "v=[1,2] w=v println(array.len(v))", None),
        ("moved_query", "a=[1,2] b=a println(array.is_empty(a))", None),
        ("captured_reader", 'struct Row { n:int }\nfn main(){\n  rows:[Row]=[]\n  rows=rows.push(Row{n:7})\n  fn array(i:int):Row { return rows[i].clone() }\n  println(array.len(rows))\n}\n', None),
        ("shadow", 'a=[1,2] array="str" println(array.len(a))', None),
        ("invalid_view", 'fn f(&a:[int]):int{return array.len(a)} fn main(){println(f("s"))}', None),
        ("invalid_guard", 's="abc" if(array.is_empty(s)) println(3)', None),
    ]:
        source = body if body.startswith(("fn ", "struct ", "import ")) else "fn main(){" + body + "}"
        yield name, source, None if expected is None else [((), expected)]


def verify(directory, compiler, name, expected):
    output = directory / name
    for action, options in (("check", []), ("build", ["-o", output])):
        result = run([compiler, action, "main.ku", *options], directory)
        if expected is None:
            if result.returncode != 1 or not result.stderr or output.exists():
                raise ValueError(f"expected rejection at {action}: {result}")
        elif result.returncode or result.stderr:
            raise ValueError(f"failed {action}: {result}")
    if expected is not None:
        for argv, answer in expected:
            result = run([output, *argv], directory)
            if (result.returncode, result.stdout, result.stderr) != (0, answer, b""):
                raise ValueError(f"wrong result: {result}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", type=Path)
    parser.add_argument("--ku", type=Path, required=True)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[4])
    args = parser.parse_args()
    tools = [args.ku.resolve(strict=True), (args.stage / "bin/ku-stage5").resolve(strict=True)]
    for name, source, expected in cases(args.root):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            path = directory / "main.ku"
            path.write_bytes(source.encode())
            for index, tool in enumerate(tools):
                verify(directory, tool, f"app{index}", expected)
                if path.read_bytes() != source.encode():
                    raise ValueError(f"source changed in {name}")
            print(name, hashlib.sha256(path.read_bytes()).hexdigest(), flush=True)


if __name__ == "__main__":
    main()
