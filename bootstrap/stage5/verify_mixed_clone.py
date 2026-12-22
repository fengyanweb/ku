#!/usr/bin/env python3
"""Check explicitly cloned records containing strings and integer arrays."""
import argparse
import json
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run
from verify_int_iteration import emit


RECORD = '''struct Entry {
    left:str
    args:[int]
    active:bool
    right:str
    body:[int]
    start:int
    other:[int]
}
'''
PROGRAM = RECORD + '''fn Snapshot(&row:Entry):Entry {
    return row.clone()
}
fn Pick(&rows:[Entry]):Entry {
    return rows[0].clone()
}
fn main():null! {
    args:[int] = [12, 13]
    body:[int] = [22]
    empty:[int] = []
    original = Entry { left:"oc" + "ean", args:args, active:true,
        right:"山", body:body, start:42, other:empty }
    independent = Snapshot(original)
    println(independent.left)
    println(original.args[1])
    println(independent.body[0])
    rows:[Entry] = []
    rows = rows.push(original)
    copy = Pick(rows)
    println(copy.args[0])
    println(copy.right)
    println(rows[0].start)
    println(copy.other.len())
    return ok(null)
}
'''
EXPECTED = 'ocean\n13\n22\n12\n山\n42\n0\n'.encode()

STABLE = '''struct Vector { data:[int], count:int, ready:bool }
struct Title { label:str }
struct Plain { size:int, valid:bool }
struct List { labels:[str], name:str }
fn Integers(&src:Vector):Vector { return src.clone() }
fn Text(&src:Title):Title { return src.clone() }
fn Scalars(&src:Plain):Plain { return src.clone() }
fn Strings(&src:List):List { return src.clone() }
'''

NEGATIVE = {
    'Unsupported': ('''struct Nested { tags:[str], indices:[int], title:str }
fn Unsupported(&row:Nested):Nested { return row.clone() }
''', 'linked_nested_array_clone'),
    'Consumed': (RECORD + '''fn Take(row:Entry):null! { println(row.start) return ok(null) }
fn Consumed(row:Entry):null! {
    Take(row)?
    bad = row.clone()
    println(bad.left)
    return ok(null)
}
''', 'unavailable_linked_binding'),
}

# Include the unchanged generated provider. Only instrument its allocation
# and deallocation. exit(EXIT_FAILURE) still runs the atexit accounting.
FAULTS = r'''
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
static size_t calls, deny, live, expected;
static void *owned[5];
static void *allocate(size_t n) {
    if (++calls == deny) return NULL;
    void *p = malloc(n);
    assert(p && live < 5);
    owned[live++] = p;
    return p;
}
static void release(void *p) {
    if (!p) return;
    size_t i = 0;
    while (i < live && owned[i] != p) ++i;
    assert(i < live);
    owned[i] = owned[--live];
    free(p);
}
#define malloc allocate
#define free release
#include "snapshot.c"
#undef malloc
#undef free

static uint8_t left[] = {65, 0, 66}, right[] = {67, 68};
static int64_t x[] = {12, 13}, y[] = {-3}, z[] = {44, 45};
static void verify(void) {
    assert(!live && expected == calls);
    assert(left[0] == 65 && left[1] == 0 && right[0] == 67);
    assert(x[0] == 12 && y[0] == -3 && z[1] == 45);
}
int main(int argc, char **argv) {
    assert(argc == 2);
    int mode = atoi(argv[1]);
    @TYPE@ row = {
        {left,3,3,KU_PROJECTION_STRING_OWNED}, {2,x,2}, true,
        {right,2,2,KU_PROJECTION_STRING_OWNED}, {1,y,1}, 42, {2,z,2}
    };
    if (mode > 0 && mode <= 5) deny = (size_t)mode;
    expected = deny ? deny : 5;
    if (mode == 6) { row.f6.capacity = 1; expected = 4; }
    if (mode == 7) { row.f3.ptr = NULL; expected = 2; }
    if (mode == 8) { row.f3.capacity = 1; expected = 2; }
    if (mode == 9) { row.f3.storage = 3; expected = 2; }
    if (mode == 10) {
        row.f0 = (KuProjectionString){left,3,0,KU_PROJECTION_STRING_STATIC};
        row.f1 = (KuArrayInt){0};
        row.f3 = (KuProjectionString){0};
        row.f4 = (KuArrayInt){0};
        row.f6 = (KuArrayInt){0};
        expected = 0;
    }
    assert(atexit(verify) == 0);
    @TYPE@ copy = @CALL@(&row);
    assert((mode == 0 || mode == 10) && live == expected);
    assert(copy.f2 && copy.f5 == 42 && copy.f0.len == 3);
    assert(memcmp(copy.f0.ptr,left,3) == 0);
    if (mode == 10) {
        assert(copy.f0.ptr == left && !copy.f3.ptr && !copy.f3.len);
        assert(!copy.f1.data && !copy.f4.data && !copy.f6.data);
    } else {
        assert(copy.f0.ptr != left && copy.f3.ptr != right);
        assert(copy.f1.data != x && copy.f4.data != y && copy.f6.data != z);
        assert(copy.f3.len == 2 && memcmp(copy.f3.ptr,right,2) == 0);
        assert(copy.f1.len == 2 && copy.f1.data[1] == 13);
        assert(copy.f4.len == 1 && copy.f4.data[0] == -3);
        assert(copy.f6.len == 2 && copy.f6.data[1] == 45);
        copy.f0.ptr[0] = 0;
        copy.f3.ptr[0] = 0;
        copy.f1.data[0] = copy.f4.data[0] = copy.f6.data[1] = 99;
    }
    ku_drop_@TYPE@(&copy);
    assert(!copy.f0.ptr && !copy.f1.data && !copy.f3.ptr && !copy.f4.data && !copy.f6.data);
    return 0;
}
'''


def faults(root, args, plan, code):
    export = json.loads(plan)['export']
    ty = export['signature']['result']['c_type']
    symbol = export['symbol']
    if not re.fullmatch('KuStruct_m[0-9]+_[0-9]+', ty) or not re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', symbol):
        raise AssertionError(('unexpected snapshot ABI', ty, symbol))
    (root / 'snapshot.c').write_bytes(code)
    source = root / 'trials.c'
    source.write_text(FAULTS.replace('@TYPE@', ty).replace('@CALL@', symbol))
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror']
    for mode in ('strict', 'asan') if args.sanitize else ('strict',):
        opts = [] if mode == 'strict' else ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
        binary = root / ('trials-' + mode)
        run(root, args.cc, *flags, *opts, source, '-o', binary)
        for site in range(11):
            error = None
            if 1 <= site <= 5:
                error = 'out of memory'
            elif site == 6:
                error = 'invalid struct array ownership'
            elif 7 <= site <= 9:
                error = 'invalid struct view'
            run(root, binary, str(site), rejected=error, seconds=8)


def driver_probe(root, args, tool):
    directory = root / 'actual-driver'
    directory.mkdir()
    shutil.copytree(args.driver / 'src', directory / 'src')
    for item in ('ku.mod', 'ku.lock'):
        shutil.copyfile(args.driver / item, directory / item)
    graph = run(directory, args.stage / 'bin/ku-graph', 'src/products.ku')
    (directory / 'modules.txt').write_bytes(graph)
    emit(directory, args.previous, 'lower', 'linked_nested_array_clone')
    emit(directory, tool, 'lower')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    p.add_argument('--driver', type=Path, help='also probe the exact stage5/driver sources')
    args = p.parse_args()
    for key in ('stage', 'ku', 'previous', 'driver'):
        if getattr(args, key):
            setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-mixed-clone-') as folder:
        root = Path(folder).resolve()
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src = root / 'main.ku'
        src.write_text(STABLE, encoding='utf-8')
        for name in ('Integers', 'Text', 'Scalars', 'Strings'):
            if emit(root, tool, name) != emit(root, args.previous, name):
                raise AssertionError((name, 'existing plan or C changed'))
        src.write_text(PROGRAM, encoding='utf-8')
        for name in ('Snapshot', 'Pick'):
            emit(root, args.previous, name, 'linked_nested_array_clone')
            plan, code = emit(root, tool, name)
            if code.count(b'if (!ku_linked_clone_string(') != 2 or code.count(b'= ku_linked_int_snapshot(') != 3:
                raise AssertionError((name, 'missing or repeated field snapshot'))
            if name == 'Snapshot':
                faults(root, args, plan, code)
        for name, (source, error) in NEGATIVE.items():
            src.write_text(source, encoding='utf-8')
            emit(root, tool, name, error)
        binaries(root, args, PROGRAM, EXPECTED)
        if args.driver:
            driver_probe(root, args, tool)
        print('mixed record snapshots, alias checks, exact stable plans and C, '
              '5 allocation failpoints, 4 malformed view rollbacks, ownership checks passed')


if __name__ == '__main__':
    main()
