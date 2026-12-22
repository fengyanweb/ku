#!/usr/bin/env python3
"""Check immediate length consumption of a returned owner in readonly expressions."""
import argparse
import json
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run
from verify_int_iteration import emit


PROGRAM = '''fn Make(n:int):[int] {
    println(n)
    items:[int] = []
    for j in n { items = items.push(j) }
    return items
}
fn Probe(skip:bool, n:int):bool {
    return skip || Make(n).len() != 0
}
fn Mirror(&rows:[int], key:int):[int] {
    println(key)
    return rows.clone()
}
fn Count(&rows:[int]):null! {
    if (rows.len() == 0 || Mirror(rows, 7).len() != 2) fail "rows"
    println(rows[1])
    return ok(null)
}
fn Empty():[int] {
    a:[int] = []
    return a
}
fn main():null! {
    if (Probe(true, 9)) println("skip")
    if (!Probe(false, 0)) println("empty")
    if (Probe(false, 2)) println("two")
    src:[int] = [10, 22]
    Count(src)?
    println(src.len())
    println(Empty().len())
    for i in 3 {
        if (i != 1 && Make(i).len() == i) println("hit")
    }
    return ok(null)
}
'''
EXPECTED = b'skip\n0\nempty\n2\ntwo\n7\n22\n2\n0\n0\nhit\n2\nhit\n'
STABLE = '''fn Plain(n:int):int { return n + 1 }
fn Check(n:int):bool { return n < 0 || Plain(n) == 2 }
fn Length(&xs:[int]):int { return xs.len() }
fn Text(&name:str):int { return name.clone().len() }
'''
BAD = {
    'Move': ('''fn Take(items:[int]):[int] { return items }
fn Move(items:[int]):bool { return Take(items).len() == 0 }
''', 'linked_readonly_call'),
    'Loan': ('''fn Take(items:[int]):[int] { return items }
fn Loan(&items:[int]):bool { return Take(items).len() == 0 }
''', 'linked_readonly_call'),
    'Outer': ('''fn Take(word:str):[int] { xs:[int] = [] return xs }
fn Outer(word:str, skip:bool):bool { return skip || Take(word).len() == 0 }
''', 'linked_view_move'),
    'Scalar': ('''fn Value(n:int):int { return n }
fn Scalar(i:int):int { return Value(i).len() }
''', 'linked_readonly_call'),
    'Arity': ('''fn Take(i:int):[int] { xs:[int] = [i] return xs }
fn Arity():int { return Take().len() }
''', 'bootstrap.semantics.names|call_arity'),
    'WrongUse': ('''fn Take(i:int):[int] { xs:[int] = [i] return xs }
fn WrongUse(i:int):bool { return Take(i) == 1 }
''', 'linked_readonly_call'),
}

# Exercise the actual generated predicate against a controlled array provider.
# Every executed call must release its header, even with an invalid count.
HARNESS = r'''
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
static size_t calls, drops;
static int64_t *pending;
static void counted_free(void *p) {
    if (p) {
        assert(p == pending);
        ++drops;
        pending = NULL;
    }
    free(p);
}
#define free counted_free
#include "probe.c"
#undef free
KuArrayInt @MAKE@(int64_t n) {
    ++calls;
    assert(!pending);
    pending = malloc(2 * sizeof(*pending));
    assert(pending);
    return (KuArrayInt){(size_t)n, pending, 2};
}
static void final_check(void) {
    assert(!pending && calls == drops);
}
int main(int argc, char **argv) {
    (void)argv;
    assert(atexit(final_check) == 0);
    assert(@PROBE@(true, 99) && calls == 0 && !pending);
    assert(!@PROBE@(false, 0) && calls == 1 && !pending);
    assert(@PROBE@(false, 2) && calls == 2 && !pending);
    if (argc > 1) {
        (void)@PROBE@(false, 3);
        abort();
    }
    return 0;
}
'''


def measure(root, args, plan, code):
    doc = json.loads(plan)
    dep, = doc['dependencies']
    name = dep['symbol']
    probe = doc['export']['symbol']
    if dep['source_name'] != 'Make' or not all(re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', v) for v in (name, probe)):
        raise AssertionError(doc)
    (root / 'probe.c').write_bytes(code)
    harness = root / 'calls.c'
    harness.write_text(HARNESS.replace('@MAKE@', name).replace('@PROBE@', probe))
    flags = ['-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors']
    for mode in ('strict', 'asan') if args.sanitize else ('strict',):
        opts = [] if mode == 'strict' else ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
        exe = root / ('calls-' + mode)
        run(root, args.cc, *flags, *opts, harness, '-o', exe)
        run(root, exe, seconds=8)
        run(root, exe, 'bad', rejected='invalid struct array ownership', seconds=8)


def driver_probe(root, args, tool):
    target = root / 'driver'
    target.mkdir()
    shutil.copytree(args.driver / 'src', target / 'src')
    for item in ('ku.mod', 'ku.lock'):
        shutil.copyfile(args.driver / item, target / item)
    graph = run(target, args.stage / 'bin/ku-graph', 'src/products.ku')
    (target / 'modules.txt').write_bytes(graph)
    emit(target, args.previous, 'lower', 'linked_readonly_call')
    plan, _ = emit(target, tool, 'lower')
    deps = [d for d in json.loads(plan)['dependencies'] if d['source_name'] == 'ParamIds']
    if len(deps) != 1:
        raise AssertionError(('expected one length dependency', deps))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', type=Path)
    cli.add_argument('--previous', type=Path, required=True)
    cli.add_argument('--ku', type=Path, required=True)
    cli.add_argument('--driver', type=Path)
    cli.add_argument('--cc', default='clang')
    cli.add_argument('--sanitize', action='store_true')
    args = cli.parse_args()
    for key in ('stage', 'previous', 'ku', 'driver'):
        if getattr(args, key):
            setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-returned-length-') as folder:
        root = Path(folder).resolve()
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src = root / 'main.ku'
        src.write_text(STABLE, encoding='utf-8')
        for name in ('Check', 'Length', 'Text'):
            if emit(root, args.previous, name) != emit(root, tool, name):
                raise AssertionError((name, 'old plan or C changed'))
        src.write_text(PROGRAM, encoding='utf-8')
        for name in ('Probe', 'Count'):
            emit(root, args.previous, name, 'linked_readonly_call')
            plan, code = emit(root, tool, name)
            if name == 'Probe':
                measure(root, args, plan, code)
        for name, (source, reason) in BAD.items():
            src.write_text(source, encoding='utf-8')
            emit(root, tool, name, reason)
        binaries(root, args, PROGRAM, EXPECTED)
        if args.driver:
            driver_probe(root, args, tool)
        print('ordinary reads unchanged, direct length, borrowed arguments, lazy arms, '
              'empty and malformed arrays, exact call/drop counts, six rejected uses')


if __name__ == '__main__':
    main()
