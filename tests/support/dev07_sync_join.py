"""Borrowed dynamic array joins after object-key lookup, including failures."""

import argparse
from pathlib import Path
import runpy
import subprocess
import tempfile


def sync_case(name):
    source, output = runpy.run_path(str(Path(__file__).with_name("dev07_map_edges.py")))["CASES"][name]
    return source.replace("async fn main", "fn main"), output


CASES = {
    "obj_lookup": sync_case("obj_lookup"),
    "obj_mixed_fields": sync_case("obj_mixed_fields"),
    "both_abis": ('''import {array} from "std"
fn main():null! {
    xs=[{t:"A"},{t:"🙂"}]
    ys=xs.map(fn(x){return x["t"]})
    println(array.join(ys, "中"))
    println(ys.join(""))
    println(["x","y"].join("/"))
    println(xs[0].t)
    return ok(null)
}
''', "A中🙂\nA🙂\nx/y\nA"),
    "empty_text": ('''fn main():null! {
    xs=[{t:""},{t:""}]
    println(xs.map(fn(x){return x["t"]}).join(""))
    println(xs.map(fn(x){return x["t"]}).join("分"))
    return ok(null)
}
''', "\n分"),
    "static": ('fn main() { println(["x","y"].join("/")) }', "x/y"),
}

ERRORS = {
    "int": ('k="u"', "type error: expected str but got int"),
    "missing": ('k="none"', "object has no key"),
}


def rejection(cli, root, setup, expected, emit_only):
    source = Path(root, "main.ku")
    source.write_text('fn main():null! { xs=[{u:1,v:"甲"},{u:2,v:"乙"}] '
                      + setup + ' ys=xs.map(fn(x){return x[k]}) '
                      + 'println(ys.join("|")) return ok(null) }', encoding="utf-8")

    def call(*args):
        return subprocess.run(args, cwd=root, timeout=60, capture_output=True)

    runs = [call(cli, "run", source.name)]
    if emit_only:
        cmd = call(cli, "build", "--native", source.name)
    else:
        cmd = call(cli, "build", "--release", "--offline", source.name, "-o", "app")
        assert cmd.returncode == 0 and b"native c ok:" in cmd.stdout, cmd
        runs.append(call(Path(root, "app")))
    assert cmd.returncode == 0, cmd
    for run in runs:
        assert run.returncode == 1 and not run.stdout and expected.encode() in run.stderr, run


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ku", type=Path)
    parser.add_argument("--native-only", action="store_true")
    parser.add_argument("--emit-only", action="store_true")
    options = parser.parse_args()
    ku = options.ku.resolve(strict=True)
    harness = runpy.run_path(str(Path(__file__).with_name("dev06_text.py")))
    with tempfile.TemporaryDirectory() as directory:
        results = [harness["exercise"](ku, directory, name, *case, options)
                   for name, case in CASES.items()]
        for name, (setup, expected) in ERRORS.items():
            rejection(ku, directory, setup, expected, options.emit_only)
            print("PASS", name)
        if not all(results):
            raise SystemExit(1)
