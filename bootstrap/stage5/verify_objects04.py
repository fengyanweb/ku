#!/usr/bin/env python3
"""Differential verification for dynamic integer objects in the Ku driver.

Run verify_objects04.py STAGE5_ROOT --ku RUST_BOOTSTRAP_CLI [--sanitizers].
All programs, profiling-free test builds and fault injection stay in a
temporary directory.  No hooks are compiled into the shipped runtime.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

# Keep the body of each minimized production repro unchanged.
RUNTIME = '''import {cli} from "std"
fn main():null!{
    a=cli.args()?
    key=a[0].clone()
    ids={}
    ids[key]=9
    println(ids.get_or(key,0).as_int()?)
    return ok(null)
}
'''
EMPTY = 'fn main():null!{ids={} key="n" ids[key]=9 println(ids.get_or(key,0).as_int()?) return ok(null)}\n'
CLOSED = 'fn main(){ids={n:1} key="n" ids[key]=9 println(ids.n)}\n'
HISTOGRAM = '''import "std.cli"
fn main():null!{
    a=cli.args()?
    counters={}
    for i in a.len(){
        key=a[i].clone()
        counters[key]=counters.get_or(key,0).as_int()?+1
    }
    copy=counters.clone()
    copy["alpha"]=500
    println(counters["alpha"]?.as_int()?)
    println(copy.get_or("alpha",0))
    println(counters.get_or("missing",0))
    return ok(null)
}
'''
FOR_KEYS = '''import {cli} from "std"
fn main():null!{
    a=cli.args()?
    obj={}
    idx=1
    for key in a {
        obj[key]=idx
        if (obj.get_or(key,0).as_int()? > 0) {
            println(key)
        } else { fail "missing" }
        idx+=1
    }
    println(obj.get_or("a",-5).as_int()?)
    return ok(null)
}
'''


def entry(body, cli=False):
    return ('import {cli} from "std"\n' if cli else '') + 'fn main():null!{m={} ' + body + ' return ok(null)}\n'


NAMES = '''import {cli} from "std"
fn main():null!{
    a=cli.args()?
    names={}
    for i in a.len(){
        key=a[i].clone()
        names[key]=a[i].clone()
    }
    saved=names.clone()
    val=names["a"]?
    names["a"]="changed"
    names["saved"]=val
    println(saved.get_or("a","").as_str()?)
    println(names.get_or("a","").as_str()?)
    println(names["saved"]?)
    println(names["空 格"]?.as_str()?)
    println(names.get_or("missing","fallback")=="fallback")
    return ok(null)
}
'''


def samples():
    # Empty and UTF-8 keys, duplicate keys, collisions and resizes.
    keys = ["alpha", "", "空 格", "alpha", "a", "i", "q", "y"]
    keys.extend(f"k{i}" for i in range(96))
    return {
        "runtime": (RUNTIME, ["空 格"], "9\n", ""),
        "empty": (EMPTY, [], "9\n", ""),
        "closed": (CLOSED, [], "9\n", ""),
        "histogram": (HISTOGRAM, keys, "2\n500\n0\n", ""),
        "foreach": (FOR_KEYS, ["a", "b", "a"], "a\nb\na\n3\n", ""),
        "unchecked": ('fn main(){o={} o["a"]=1 println(o.get_or("b",0)==0)}', [], "true\n", ""),
        "move": (entry('m["a"]=1 x=m println(x.get_or("a",0))'), [], "1\n", ""),
        "names": (NAMES, keys, "a\nchanged\na\n空 格\ntrue\n", ""),
        "text_move": (entry('v="abc" m["k"]=v println(m["k"]?.as_str()?)'), [], "abc\n", ""),
        "text_copy": (entry('s="x" m["k"]=s.clone() println(s) println(m.get_or("missing","none"))'),
                      [], "x\nnone\n", ""),
        "text_get": (entry('k="k" m[k]="hello" v=m[k]? k=v.as_str()? println(k)'), [], "hello\n", ""),
        "text_clone": (entry('k="k" m[k]="hello" v=m[k]? m["d"]=v.clone() println(v)'), [], "hello\n", ""),
        "text_default": (entry('s="x" v=m.get_or(s,s).as_str()? println(v)'), [], "x\n", ""),
        "bad_as_int": (entry('m["k"]="hello" println(m.get_or("k","").as_int()?)'), [], "", "expected int value\n"),
        "bad_as_str": (entry('m["k"]=45 println(m.get_or("k",0).as_str()?)'), [], "", "expected str value\n"),
        "tag": (entry('v=m.get_or("a",4) m["v"]=v println(m["v"]?.as_int()?)'), [], "4\n", ""),
        "tag_clone": (entry('v=m.get_or("a",5) println(v.clone().as_int()?) println(v)'), [], "5\n5\n", ""),
        "bounds": (RUNTIME, [], "", "array/index_out_of_bounds: index 0 out of bounds for length 0\n"),
        "missing": (entry('k="missing" println(m[k]?.as_int()?)'), [], "", "missing object key: missing\n"),
        "overflow": (entry('m["n"]=9223372036854775807 v=m["n"]?.as_int()?+1 println(v)'), [], "", "integer overflow\n"),
    }


BAD = {
    "moved_text": entry('v="v" m["a"]=v println(v)'),
    "text_alias": entry('k="k" m[k]=k'),
    "consumed_default": entry('s="fallback" v=m.get_or("x",s).as_str()? println(s)'),
    "consumed_text": entry('m["x"]="v" v=m["x"]? println(v.as_str()?) println(v)'),
    "moved": entry('x=m println(m.get_or("k",0))'),
    "moved_key": entry('k="key" z=k m[k]=2'),
    "moved_payload": entry('v=m.get_or("e",0) m["k"]=v println(v)'),
    "consumed": entry('v=m.get_or("n",0) println(v.as_int()?) println(v)'),
    "double": entry('v=m.get_or("n",0) println(v.as_int()?+v.as_int()?)'),
    "conditional": entry('m["k"]=1 if(true){x=m println(x.get_or("k",1))} println(m.get_or("k",1))'),
    "borrow": entry('a=cli.args()? key=a[0] m[key]=1', cli=True),
    "key_type": entry('k=1 m[k]=2'),
    "unknown": entry('v=missing m["a"]=v'),
    "shadow_print": entry('println=2 m["k"]=2 println(2)'),
    "shadow_cli": entry('cli=2 a=cli.args()? m["a"]=a.len()', cli=True),
    "import": entry('a=cli.args()? m["a"]=a.len()'),
    "redeclared": entry('k:str="1" k:int=1 m["a"]=k'),
    "immutable": entry('V=1 V=2 m["a"]=V'),
}

# Include the exact header emitted by the driver. Test each failure site of
# key ownership transfer, table growth, and copying into a populated owner.
FAULT = r'''
#include <assert.h>
#include <stdlib.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
static size_t fail_at, attempts, live;
static void arm(size_t nth) { fail_at=nth; attempts=0; }
static void *alloc(size_t n, size_t s) {
    if (++attempts == fail_at) return NULL;
    void *p=calloc(n,s);
    assert(p);
    ++live;
    return p;
}
static void release(void *p) {
    if (p) { assert(live); --live; }
    free(p);
}
#define malloc(n) alloc(1,n)
#define calloc(n,s) alloc(n,s)
#define free(p) release(p)
#include "objects.h"
#undef malloc
#undef calloc
#undef free
int main(void) {
    KuObMap src={0}, dest={0};
    uint8_t bytes[3] = {'a', 0, 'z'};
    KuProjectionString key={bytes, sizeof(bytes), sizeof(bytes), KU_PROJECTION_STRING_OWNED};
    for (size_t n=1;n<=2;++n) {
        arm(n);
        assert(!ku_ob_put(&src,key,1));
        assert(!live && !src.length && !src.capacity);
    }
    arm(0);
    for (int i=0;i<5;++i) {
        bytes[0]=(uint8_t)('a'+8*i);
        assert(ku_ob_put(&src,key,i));
    }
    assert(live==6 && src.length==5 && src.capacity==8);
    int64_t value=0;
    for (int i=0;i<5;++i) {
        bytes[0]=(uint8_t)('a'+8*i);
        assert(ku_ob_get(&src,key,&value) && value==i);
    }
    arm(1);
    assert(ku_ob_put(&src,key,42) && !attempts);
    assert(ku_ob_get(&src,key,&value) && value==42);
    bytes[0]='x';
    arm(2);
    assert(!ku_ob_put(&src,key,5));
    assert(live==6 && src.length==5 && src.capacity==8);
    assert(!ku_ob_get(&src,key,&value));
    arm(0);
    assert(ku_ob_put(&dest,key,99));
    for (size_t n=1;n<=6;++n) {
        arm(n);
        assert(!ku_ob_clone(&src,&dest));
        assert(live==8 && dest.length==1 && src.length==5);
        assert(ku_ob_get(&dest,key,&value) && value==99);
    }
    arm(0);
    assert(ku_ob_clone(&src,&dest));
    assert(live==12 && dest.length==5);
    bytes[0]='a';
    assert(ku_ob_put(&dest,key,22));
    assert(ku_ob_get(&src,key,&value) && value==0);
    assert(ku_ob_get(&dest,key,&value) && value==22);
    assert(ku_ob_put(&src,ku_ob_static(""),-1));
    assert(ku_ob_get(&src,ku_ob_static(""),&value) && value==-1);
    assert(ku_ob_clone(&src,&src));
    assert(ku_ob_get(&src,key,&value) && value==0);
    ku_ob_drop(&dest);
    ku_ob_drop(&src);
    assert(!live);
    return 0;
}
'''


# Use the same allocator injection, with owned string values.
TEXT_FAULT = '#define KU_OB_TEXT 1\n' + FAULT.split('int main(void)')[0] + r'''
int main(void) {
    KuObMap src={0}, dest={0};
    uint8_t bytes[3] = {'a', 0, 'z'};
    KuProjectionString key={bytes, sizeof(bytes), sizeof(bytes), KU_PROJECTION_STRING_OWNED};
    for (size_t n=1;n<=3;++n) {
        arm(n);
        assert(!ku_ob_put(&src,key,key));
        assert(!live && !src.capacity);
    }
    arm(0);
    KuProjectionString saved={0};
    assert(ku_ob_copy(key,&saved));
    for (size_t n=1;n<=2;++n) {
        arm(n);
        assert(!ku_ob_take(&src,key,&saved));
        assert(live==1 && saved.ptr && !src.capacity);
    }
    arm(0);
    uint8_t *before=saved.ptr;
    assert(ku_ob_take(&src,key,&saved));
    assert(!saved.ptr && live==3);
    KuProjectionString view={0};
    assert(ku_ob_get(&src,key,&view) && view.ptr==before);
    for (size_t n=1;n<=3;++n) {
        arm(n);
        assert(!ku_ob_clone(&src,&dest));
        assert(!dest.capacity && live==3);
    }
    arm(0);
    assert(ku_ob_clone(&src,&dest));
    assert(ku_ob_get(&dest,key,&view) && view.ptr!=before && ku_ob_same(view,key));
    arm(1);
    assert(!ku_ob_put(&src,key,key));
    assert(ku_ob_get(&src,key,&view) && view.ptr==before);
    assert(ku_ob_put(&src,key,ku_ob_static("new")));
    assert(ku_ob_get(&dest,key,&view) && ku_ob_same(view,key));
    ku_ob_drop(&dest);
    ku_ob_drop(&src);
    assert(!live);
    return 0;
}
'''


def run(cwd, *cmd, status=0):
    p = subprocess.run(cmd, cwd=cwd, timeout=90, stdin=subprocess.DEVNULL,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if p.returncode != status:
        raise RuntimeError(f"{cmd} returned {p.returncode}, expected {status}: {p.stdout[-600:]!r} {p.stderr[-1000:]!r}")
    return p.stdout, p.stderr


def compile_c(cwd, cc, include, units, output, sanitize):
    flags = ["-O2"]
    if sanitize:
        flags = ["-O1", "-g", "-fno-sanitize-recover=all", "-fsanitize=address,undefined"]
    run(cwd, cc, "-std=c11", "-pedantic-errors", "-Wall", "-Wextra", "-Werror",
        *flags, "-I", include, *units, "-o", output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage5", type=Path)
    parser.add_argument("--ku", type=Path, required=True)
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--sanitizers", action="store_true")
    args = parser.parse_args()
    stage = args.stage5.resolve() / "bin" / "ku-stage5"
    ku = args.ku.resolve()
    with tempfile.TemporaryDirectory(prefix="ku-objects-") as tmp:
        root = Path(tmp)
        for name, (source, argv, out, err) in samples().items():
            cwd = root / name
            cwd.mkdir()
            file = cwd / "main.ku"
            file.write_text(source, encoding="utf-8")
            run(cwd, ku, "build", "--offline", "--release", file, "-o", cwd / "reference")
            run(cwd, stage, "build", file, "--cc", args.cc, "-o", cwd / "program")
            programs = ["reference", "program"]
            probe = name in ("runtime", "empty", "closed")
            if probe:
                ir = json.loads(run(cwd, stage, "ir", file)[0])
                if ("object_types" in ir) != (name != "closed"):
                    raise RuntimeError(f"{name}: wrong lowering")
            if probe or args.sanitizers:
                emit = cwd / "emit"
                run(cwd, stage, "emit-c", file, "-o", emit)
                if (emit / "include/objects.h").exists() != (name != "closed"):
                    raise RuntimeError(f"{name}: unexpected runtime dependency")
                if probe and (emit / "include/c_cli_args.c").exists() != (name == "runtime"):
                    raise RuntimeError(f"{name}: unexpected CLI dependency")
                if args.sanitizers:
                    compile_c(cwd, args.cc, emit / "include", sorted(emit.glob("provider-*/unit.c")),
                              cwd / "sanitized", True)
                    programs.append("sanitized")
            for program in programs:
                actual = run(root, cwd / program, *argv, status=int(bool(err)))
                if actual != (out.encode(), err.encode()):
                    raise RuntimeError(f"{name}: {program}: {actual!r}")
            print(f"match {name} ({', '.join(programs)})", flush=True)
        for name, source in BAD.items():
            cwd = root / name
            cwd.mkdir()
            file = cwd / "main.ku"
            file.write_text(source, encoding="utf-8")
            for compiler in (ku, stage):
                _, err = run(cwd, compiler, "check", file, status=1)
                if not err:
                    raise RuntimeError(f"{name}: missing rejection diagnostic from {compiler}")
            print(f"reject {name}", flush=True)
        for name, code in (("int", FAULT), ("text", TEXT_FAULT)):
            fault = root / f"fault_{name}.c"
            fault.write_text(code, encoding="utf-8")
            for sanitize in ([False, True] if args.sanitizers else [False]):
                output = root / (name + ("asan" if sanitize else "opt"))
                compile_c(root, args.cc, root / "runtime/emit/include", [fault], output, sanitize)
                run(root, output)
        print(f"passed {len(samples())} differential, {len(BAD)} rejection and allocation rollback")


if __name__ == "__main__":
    main()
