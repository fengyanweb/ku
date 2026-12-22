#!/usr/bin/env python3
"""Compile closed objects with the independent Ku core and check their results."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile


def examples():
    wanted = {"nested_clone", "nested_alias", "deep_snapshot", "nested_dynamic",
              "nested_write", "nested_assign", "closed", "objrec", "nested_dynamic_ok"}
    fixtures = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "dev02"
    for file in ("boundaries.tsv", "combinations.tsv"):
        for line in (fixtures / file).read_text(encoding="utf-8").splitlines():
            name, expected, source = line.split("\t")
            if name in wanted:
                wanted.remove(name)
                yield name, source, expected.replace("\\n", "\n")
    if wanted:
        raise ValueError(f"missing original cases: {wanted}")
    yield "key_retained", 'fn main(){o={n:7} k="n" o[k]=8 println(k) println(o.n)}', "n\n8"
    yield "index_chain", 'fn main(){o={p:{n:7}} o["p"]["n"]=8 println(o.p.n)}', "8"
    yield "single_bool_leaf", (
        'fn main(){o={x:{y:{z:false}}} a=o.clone() o["x"]={y:{z:true}} '
        'println(o.x.y.z) println(a.x.y.z)}'), "true\nfalse"


    yield "checked_chain", (
        'fn main():null!{o={p:{n:7}} println(o["p"]?["n"]?.as_int()?) return ok(null)}'), "7"
    yield "checked_snapshot", (
        'fn main():null!{o={p:{n:7}} k="p" child=o[k]? o["p"]={n:8} '
        'println(child["n"]?.as_int()?) println(o.p.n) return ok(null)}'), "7\n8"
    yield "checked_then_fail", (
        'fn main():null!{o={n:9} println(o["n"]?.as_int()?) '
        'fail {domain:"demo",code:"problem",message:"expected"}}'), "9"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("compiler", type=Path, help="ku-bootstrap core exposing emit-unit")
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    options = parser.parse_args()
    compiler = options.compiler.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="ku-shape-") as tmp:
        root = Path(tmp)
        (root / "modules.txt").write_text("module.ku\n", encoding="utf-8")

        def emit(source):
            (root / "module.ku").write_text(source, encoding="utf-8")
            return subprocess.run([compiler, "emit-unit", root / "modules.txt", "main"],
                                  cwd=root, timeout=30, capture_output=True)

        for name, source, expected in examples():
            generated = emit(source)
            symbol = re.search(rb"(uint8_t|KuBootstrapResultNull) (ku_linked_null_\d+)\(void\) \{",
                               generated.stdout)
            if generated.returncode or generated.stderr or not symbol:
                raise ValueError(f"{name}: failed to emit main {generated.stderr!r}")
            call = symbol[2] + b"()"
            if name == "checked_then_fail":
                body = b"KuBootstrapResultNull r = " + call + b";"
                body += (b'return r.ok || r.error.domain.len != 4 || r.error.code.len != 7 || '
                         b'r.error.message.len != 8 || memcmp(r.error.domain.ptr,"demo",4) || '
                         b'memcmp(r.error.code.ptr,"problem",7) || memcmp(r.error.message.ptr,"expected",8);')
            elif symbol[1] == b"KuBootstrapResultNull":
                body = b"return !" + call + b".ok;"
            else:
                body = b"return " + call + b";"
            wrapper = b"\n#include <string.h>\nint main(void) { " + body + b" }\n"
            (root / "test.c").write_bytes(generated.stdout + wrapper)
            subprocess.run([options.cc, "-std=c11", "-O2", "test.c", "-o", name],
                           cwd=root, timeout=30, check=True)
            result = subprocess.run([root / name], cwd=root, timeout=5,
                                    capture_output=True, text=True)
            if result.returncode or result.stderr or result.stdout != expected + "\n":
                raise ValueError(f"{name}: {result}")
            print("ok", name)

        rejected = {
            "moved_object": ('o={n:1} b=o println(o.n)', b"use of moved object"),
            "moved_key": ('o={n:1} k="n" z=k o[k]=2', b"proven literal key"),
            "missing_key": ('o={n:1} o["s"]=2', b"unknown closed object field"),
            "layout_change": ('o={n:1} o["n"]="a"', b"must preserve the field layout"),
            "lookup": ('o={n:1} println(o["n"])', b"checked dynamic semantics"),
            "unchecked": ('o={n:1} println(o["n"]?.as_int()?)', b"requires a result function"),
            "missing_read": ('o={n:1} println(o["bad"]?.as_int()?)', b"unknown closed object field"),
            "wrong_tag": ('o={n:true} println(o["n"]?.as_int()?)', b"proven checked int conversion"),
            "view_field": ('o={p:{n:7}} child=o["p"]? println(child.n)', b"another checked lookup"),
        }
        for name, (body, reason) in rejected.items():
            if name in {"missing_read", "wrong_tag", "view_field"}:
                result = emit("fn main():null!{" + body + " return ok(null)}")
            else:
                result = emit("fn main(){" + body + "}")
            if result.returncode not in (1, 2) or reason not in result.stderr or result.stdout:
                raise ValueError(f"{name}: expected explicit rejection {result}")
            print("rejected", name)


if __name__ == "__main__":
    main()
