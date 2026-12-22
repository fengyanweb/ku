#!/usr/bin/env python3
"""Compare named record iteration and view snapshots with Stage0 and the previous producer."""
import argparse
import json
from pathlib import Path
import re
import shutil
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True

HEADER = '''struct Row { name:str, ids:[int], flags:[bool], start:int }
'''
PROGRAM = HEADER + '''fn Snapshot(&rows:[Row]):[Row] { return rows.clone() }
fn main():null! {
    rows:[Row]=[]
    rows=rows.push(Row{name:"fo"+"ur",ids:[13,21],flags:[false,true],start:5})
    rows=rows.push(Row{name:"empty",ids:[],flags:[],start:7})
    copy=Snapshot(rows)
    copy[0].ids=[]
    copy[0].flags=[]
    println(copy[0].ids.len())
    println(copy[0].flags.len())
    moved:[Row]=[]
    for item in rows {
        moved=moved.push(item)
    }
    println(moved[0].name)
    println(moved[0].ids[1])
    moved[0].ids=[]
    if (moved[0].flags[1]) println(moved[0].start)
    println(moved[1].ids.len())
    println(rows[0].ids[0])
    if (!rows[0].flags[0]) println(rows[0].name)
    println(rows.len())
    return ok(null)
}
'''
EXPECTED = b'0\n0\nfour\n21\n5\n0\n13\nfour\n2\n'
NEGATIVE = {
    'Nested': ('''struct Part { name:str }
struct Mixed { part:Part, ids:[int] }
fn Nested(&rows:[Mixed]):[Mixed] { return rows.clone() }
''', 'unsupported_linked_array_clone'),
    'Consumed': (HEADER + '''fn Consumed(rows:[Row]):[Row] {
    gone=rows
    return rows.clone()
}
''', 'unavailable_linked_binding'),
    'Borrowed': (HEADER + '''fn Borrowed(&rows:[Row]):null! {
    for row in rows { println(row.start) }
    return ok(null)
}
''', 'linked_record_for_source'),
}

# The outer buffer and each leaf of both rows must unwind on failure.
# Verify the original stack-backed source was neither freed nor changed.
TRIALS = r'''
#include <assert.h>
#include <stdlib.h>
#include <string.h>
static size_t calls, deny, live, expected;
static void *owned[7];
static void *allocate(size_t n) {
    if (++calls == deny) return NULL;
    void *p = malloc(n);
    assert(p && live < 7);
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
static uint8_t label[] = {65,0,66};
static int64_t values[] = {-8,11}, bits[] = {0,1};
static void verify(void) {
    assert(calls == expected && !live);
    assert(label[0] == 65 && label[2] == 66 && values[0] == -8 && bits[1] == 1);
}
int main(int argc, char **argv) {
    assert(argc == 2);
    int mode = atoi(argv[1]);
    @TYPE@ row = {{label,3,3,KU_PROJECTION_STRING_OWNED},{2,values,2},{2,bits,2},42};
    @TYPE@ item[] = {row, row};
    @ARRAY@ src = {2,item,2};
    if (mode > 0 && mode <= 7) deny = (size_t)mode;
    expected = deny ? deny : 7;
    if (mode == 8)  { item[1].f2.capacity = 1; expected = 6; }
    if (mode == 9)  { item[1].f0.ptr = NULL; expected = 4; }
    if (mode == 10) { item[1].f0.capacity = 2; expected = 4; }
    if (mode == 11) { item[1].f1.data = NULL; expected = 5; }
    if (mode == 12) { item[1].f1.capacity = SIZE_MAX; expected = 5; }
    if (mode == 13) {
        item[0].f0 = (KuProjectionString){label,3,0,KU_PROJECTION_STRING_STATIC};
        item[0].f1 = item[0].f2 = (KuArrayInt){0};
        item[1] = item[0];
        expected = 1;
    }
    if (mode == 14) { src.capacity = 1; expected = 0; }
    if (mode == 15) { item[1].f0.storage = 3; expected = 4; }
    if (mode == 16) { src = (@ARRAY@){0}; expected = 0; }
    assert(atexit(verify) == 0);
    @ARRAY@ copy = @CALL@(&src);
    assert((mode == 0 || mode == 13 || mode == 16) && live == expected);
    assert(copy.len == src.len && copy.data != item);
    if (!mode) {
        assert(copy.data[0].f0.ptr != label && copy.data[0].f1.data != values && copy.data[1].f2.data != bits);
        assert(copy.data[0].f0.len == 3 && !memcmp(copy.data[0].f0.ptr,label,3));
        assert(copy.data[1].f1.len == 2 && copy.data[1].f1.data[0] == -8 && copy.data[1].f1.data[1] == 11);
        assert(copy.data[0].f2.len == 2 && copy.data[0].f2.data[1] == 1 && copy.data[1].f3 == 42);
        copy.data[0].f0.ptr[0] = 0;
        copy.data[0].f1.data[0] = copy.data[0].f2.data[1] = 77;
        assert(copy.data[1].f0.ptr[0] == 65 && copy.data[1].f1.data[0] == -8 && copy.data[1].f2.data[1] == 1);
    }
    if (mode == 13) assert(copy.data[0].f0.ptr == label && !copy.data[1].f1.data && !copy.data[0].f2.data);
    ku_linked_view_@TYPE@_drop(&copy);
    assert(!copy.len && !copy.data);
    return 0;
}
'''


def trials(root, args, plan, code):
    from verify_bool_fields import STRICT, SAN, require
    from verify_finally_call import run
    export = json.loads(plan)['export']
    array = export['signature']['result']['c_type']
    symbol = export['symbol']
    match = re.fullmatch(r'KuArray_(KuStruct_m\d+_\d+)', array)
    require(match and re.fullmatch(r'[A-Za-z_][A-Za-z0-9_]*', symbol), 'unexpected snapshot ABI')
    (root/'snapshot.c').write_bytes(code)
    source = TRIALS.replace('@TYPE@', match[1]).replace('@ARRAY@', array).replace('@CALL@', symbol)
    (root/'faults.c').write_text(source)
    for opts in ([[], SAN] if args.sanitize else [[]]):
        output = root / ('faults-san' if opts else 'faults')
        run(root, args.cc, *STRICT, *opts, 'faults.c', '-o', output)
        for site in range(17):
            rejected = None
            if 1 <= site <= 7:
                rejected = 'out of memory'
            elif site not in (0, 13, 16):
                rejected = 'invalid struct array ownership'
            run(root, output, str(site), rejected=rejected, seconds=8)


def launcher(root, args, tool):
    from verify_bool_fields import STRICT, require, sha
    from verify_finally_call import run
    from verify_int_iteration import emit
    entry = 'src/products_imports.ku'
    path = root / 'launcher'
    path.mkdir()
    shutil.copytree(args.driver/'src', path/'src')
    for file in ('ku.mod', 'ku.lock'):
        shutil.copyfile(args.driver/file, path/file)
    require('for n in dep {' in (path/entry).read_text(), 'missing original iteration')
    (path/'modules.txt').write_bytes(run(path, args.stage/'bin/ku-graph', entry))
    emit(path, args.previous, 'ImportProducts', 'unsupported_linked_array_clone')
    plan, code = emit(path, tool, 'ImportProducts')
    require(json.loads(plan)['export']['source_name'] == 'ImportProducts', 'wrong launcher export')
    require(len(re.findall(rb'static bool ku_linked_element_\d+_clone_records_\d+\(const KuArrayInt \*source', code)) == 3,
            'expected separate args/body/other scalar-buffer snapshots')
    (path/'imports.c').write_bytes(code)
    run(path, args.cc, *STRICT, '-I', args.stage/'bootstrap/stage5/runtime', '-c', 'imports.c', '-o', 'imports.o')
    for src in (args.driver/'src').rglob('*.ku'):
        require(sha(src) == sha(path/src.relative_to(args.driver)), 'driver source changed')
    print('ImportProducts', sha(path/entry), sha(path/'imports.o'), flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--ku', required=True, type=Path)
    p.add_argument('--previous', required=True, type=Path)
    p.add_argument('--tests', type=Path, default=Path(__file__).resolve().parent)
    p.add_argument('--driver', type=Path)
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    args = p.parse_args()
    for key in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(args, key):
            setattr(args, key, getattr(args, key).resolve(strict=True))
    sys.path.insert(0, str(args.tests))
    from verify_bool_fields import require, sha
    from verify_finally_call import binaries
    from verify_int_iteration import emit
    from verify_nested_clone import PROGRAM as OLD_NESTED
    from verify_owned_guard import RECORDS
    from verify_mixed_clone import PROGRAM as OLD_MIXED
    tool = args.stage / 'bin/ku-bootstrap'
    require(sha(tool) != sha(args.previous), 'same producer')
    print('Stage0', sha(args.ku), 'new', sha(tool), 'previous', sha(args.previous), flush=True)
    with TemporaryDirectory(prefix='ku-projclone-') as folder:
        root = Path(folder).resolve()
        src = root / 'main.ku'
        (root/'modules.txt').write_bytes(b'main.ku\n')
        for prior, fn in ((OLD_NESTED, 'Snapshot'), (OLD_MIXED, 'Snapshot'), (RECORDS, 'main')):
            src.write_text(prior)
            require(emit(root, args.previous, fn) == emit(root, tool, fn), 'old C or plan changed')
        for name, (bad, reason) in NEGATIVE.items():
            src.write_text(bad)
            emit(root, tool, name, reason)
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Snapshot', 'unsupported_linked_array_clone')
        plan, code = emit(root, tool, 'Snapshot')
        require(code.count(b'_clone_element(') == 2, 'expected single element clone and call')
        trials(root, args, plan, code)
        binaries(root, args, PROGRAM, EXPECTED)
        print('owned and borrowed inputs, negative cases, old C and plan, all allocation failures checked', flush=True)
        if args.driver:
            launcher(root, args, tool)


if __name__ == '__main__':
    main()
