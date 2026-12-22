#!/usr/bin/env python3
"""Check independent snapshots of records containing mixed rows and array-bearing children."""
from pathlib import Path
import argparse
import json
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
REJECTION = 'linked_nested_array_clone'

DEFS = '''struct Item { name:str, ids:[int], tags:[str] }
struct Frame { flags:[bool], index:int }
struct Region { rows:[Item], branch:Frame, total:int }
fn Snapshot(&original:Region):Region { return original.clone() }
'''
PROGRAM = DEFS + '''fn main():null! {
    tags:[str]=["tag-"+"雪"]
    data:[int]=[13,21]
    rows:[Item]=[]
    rows=rows.push(Item { name:"i"+"tem", ids:data, tags:tags })
    flags:[bool]=[false,true]
    original=Region {rows:rows, branch:Frame {flags:flags,index:3}, total:8}
    copy=Snapshot(original)
    println(copy.rows[0].name)
    println(copy.rows[0].ids[1])
    println(copy.rows[0].tags[0])
    if (copy.branch.flags[1]) println(copy.branch.index)
    println(original.rows[0].ids[0])
    println(original.total)
    return ok(null)
}
'''
EXPECTED = 'item\n21\ntag-雪\n3\n13\n8\n'.encode()
# A field below a row below another row is beyond this one-level extension.
DEEP = '''struct Leaf { values:[int] }
struct Row { children:[Leaf] }
struct Group { rows:[Row] }
fn Deep(&src:Group):Group { return src.clone() }
'''
MOVED = DEFS + '''fn Moved(state:Region):Region {
    taken=state
    return state.clone()
}
'''

# Two nonempty rows. The top-level array allocates once, each row needs
# four allocations, then the child flags consume one. Source values are
# deliberately shared between rows and may never be freed by the snapshot.
HARNESS = r'''
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
static size_t calls, deny, live, expected;
static void *tracked[10];
static void *allocate(size_t n) {
    if (++calls==deny) return NULL;
    void *p=malloc(n);
    assert(p && live<10);
    tracked[live++]=p;
    return p;
}
static void release(void *p) {
    if (!p) return;
    size_t i=0;
    while (i<live && tracked[i]!=p) ++i;
    assert(i<live);
    tracked[i]=tracked[--live];
    free(p);
}
#define malloc allocate
#define free release
#include "snapshot.c"
#undef malloc
#undef free
static @TYPE@ source;
static void *backing;
static uint8_t name[]={65,0,66}, word[]={67};
static int64_t ids[]={13,21}, flags[]={0,1};
static KuProjectionString tags[]={{word,1,1,KU_PROJECTION_STRING_OWNED}};
static void verify(void) {
    assert(!live && calls==expected);
    assert(name[0]==65 && name[2]==66 && word[0]==67 && ids[1]==21 && flags[1]==1);
    free(backing);
}
int main(int argc,char **argv) {
    assert(argc==2);
    int mode=atoi(argv[1]);
    source.f0.data=calloc(2,sizeof(*source.f0.data));
    assert(source.f0.data);
    backing=source.f0.data;
    source.f0.len=source.f0.capacity=2;
    for (size_t i=0; i<2; ++i) {
        source.f0.data[i].f0=(KuProjectionString){name,3,3,KU_PROJECTION_STRING_OWNED};
        source.f0.data[i].f1=(KuArrayInt){2,ids,2};
        source.f0.data[i].f2=(KuGuardStringArray){1,tags,1};
    }
    source.f1.f0=(KuArrayInt){2,flags,2};
    source.f1.f1=3;
    source.f2=8;
    if (mode>=1 && mode<=10) deny=(size_t)mode;
    expected=deny?deny:10;
    if (mode==11) { source.f0.capacity=1; expected=0; }
    if (mode==12) { source.f0.data=NULL; expected=0; }
    if (mode==13) { source.f0.capacity=SIZE_MAX; expected=0; }
    if (mode==14) { source.f0.data[1].f0.capacity=1; expected=5; }
    if (mode==15) { source.f0.data[1].f1.capacity=1; expected=6; }
    if (mode==16) { source.f0.data[1].f2.data=NULL; expected=7; }
    if (mode==17) { source.f1.f0.capacity=1; expected=9; }
    if (mode==18) source.f0.capacity=0;
    if (mode==19) { source.f0.len=0; expected=1; }
    if (mode==20) { tags[0].storage=3; expected=3; }
    assert(!atexit(verify));
    @TYPE@ copy=@CALL@(&source);
    assert(live==expected && copy.f2==8 && copy.f1.f1==3);
    assert(copy.f1.f0.data!=flags && copy.f1.f0.data[1]==1);
    copy.f1.f0.data[1]=9;
    if (mode==19) assert(!copy.f0.len && !copy.f0.data);
    else {
        assert(copy.f0.len==2 && copy.f0.capacity>=2 && copy.f0.data!=source.f0.data);
        assert(copy.f0.data[0].f0.ptr!=name && copy.f0.data[0].f0.len==3);
        assert(!memcmp(copy.f0.data[0].f0.ptr,name,3));
        assert(copy.f0.data[0].f1.data!=ids && copy.f0.data[0].f1.data[1]==21);
        assert(copy.f0.data[0].f2.data!=tags && copy.f0.data[0].f2.data[0].ptr!=word);
        copy.f0.data[0].f0.ptr[0]=42;
        copy.f0.data[0].f1.data[1]=42;
        copy.f0.data[0].f2.data[0].ptr[0]=42;
        assert(copy.f0.data[1].f0.ptr[0]==65 && copy.f0.data[1].f1.data[1]==21);
        assert(copy.f0.data[1].f2.data[0].ptr[0]==67);
    }
    ku_drop_@TYPE@(&copy);
    assert(!copy.f0.data && !copy.f1.f0.data && !live);
    return 0;
}
'''


def faults(root, opts, meta, code, run, require, strict, san):
    public = json.loads(meta)['export']
    ty = public['signature']['result']['c_type']
    symbol = public['symbol']
    require(re.fullmatch(r'KuStruct_m\d+_\d+', ty) and re.fullmatch(r'[A-Za-z_]\w*', symbol), public)
    (root / 'snapshot.c').write_bytes(code)
    (root / 'trial.c').write_text(HARNESS.replace('@TYPE@', ty).replace('@CALL@', symbol))
    for label, flags in [('strict', [])] + ([('sanitize', san)] if opts.sanitize else []):
        binary = root / label
        run(root, opts.cc, *strict, *flags, 'trial.c', '-o', binary)
        for mode in range(21):
            message = b''
            if 1 <= mode <= 10:
                message = b'out of memory\n'
            elif mode == 14:
                message = b'invalid struct view\n'
            elif mode in (11, 12, 13, 15, 16, 17, 20):
                message = b'invalid array view\n'
            proc = subprocess.run([binary, str(mode)], cwd=root, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=8)
            require((proc.returncode, proc.stdout, proc.stderr) == (int(bool(message)), b'', message),
                    (label, mode, proc.returncode, proc.stdout, proc.stderr[:512]))
        print(label, '21 snapshot ownership and invalid-input cases', flush=True)


def driver(root, opts, tool, run, emit, require, sha):
    src = opts.driver
    real = (src / 'src/products_values.ku').read_text()
    layouts = real[real.index('struct Product {'):real.index('fn Blank()')]
    module = root / 'main.ku'
    module.write_text(layouts + '\nfn CopyState(&s:Lowering):Lowering { return s.clone() }\n')
    emit(root, opts.previous, 'CopyState', REJECTION)
    _, code = emit(root, tool, 'CopyState')
    require(code.count(b'const size_t clone_index =') == 2, 'expected two independent record arrays')
    print('Actual Product/Place/Scope/Lowering layout snapshot emitted', flush=True)
    project, work = root / 'driver', root / 'work'
    work.mkdir()
    shutil.copytree(src / 'src', project / 'src')
    for name in ('ku.mod', 'ku.lock'):
        shutil.copyfile(src / name, project / name)
    paths = run(project, opts.stage / 'bin/ku-graph', 'src/main.ku', '--stage-interop', work).decode().splitlines()
    target = 'src/products_statements.ku'
    require(0 < len(paths) == len(set(paths)) <= 64 and target in paths and paths[0] == 'src/main.ku', paths)
    for name in paths:
        require(name.startswith('src/') and '..' not in Path(name).parts and
                sha(src / name) == sha(work / name), ('changed staged module', name))
    (work / 'modules.txt').write_text(''.join(path + '\n' for path in [target, *[x for x in paths if x != target]]))
    emit(work, opts.previous, 'regionBody', REJECTION)
    plan, emitted = emit(work, tool, 'regionBody')
    require(json.loads(plan)['export']['source_name'] == 'regionBody' and
            b'const size_t clone_index =' in emitted, 'missing regionBody snapshot')
    print('Real regionBody plan and C emitted', sha(src / target), flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--tests', type=Path, default=HERE)
    p.add_argument('--driver', type=Path, help='stage5/driver project, strict real-source unit probe')
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    opts = p.parse_args()
    for name in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(opts, name):
            setattr(opts, name, getattr(opts, name).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    from verify_product_clone import OTHER, STRICT, SAN, require, sha
    from verify_mixed_clone import STABLE, PROGRAM as OLD
    tool = opts.stage / 'bin/ku-bootstrap'
    require(__debug__ and sha(opts.previous) != sha(tool), 'expected distinct producers and enabled assertions')
    print('stage0', sha(opts.ku), 'previous', sha(opts.previous), 'new', sha(tool), flush=True)
    with TemporaryDirectory(prefix='ku-regions-') as tmp:
        root = Path(tmp).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for body, names in ((STABLE, ('Integers', 'Text', 'Scalars', 'Strings')), (OLD, ('Snapshot', 'Pick'))):
            source.write_text(body)
            for name in names:
                require(emit(root, opts.previous, name) == emit(root, tool, name), ('changed plan or C', name))
        for body, name, why in ((OTHER, 'StillNested', REJECTION), (DEEP, 'Deep', REJECTION),
                                (MOVED, 'Moved', 'unavailable_linked_binding')):
            source.write_text(body)
            for compiler in (opts.previous, tool):
                emit(root, compiler, name, why)
        source.write_text(DEFS)
        emit(root, opts.previous, 'Snapshot', REJECTION)
        plan, code = emit(root, tool, 'Snapshot')
        require(code.count(b'const size_t clone_index =') == 1, 'missing row loop')
        faults(root, opts, plan, code, run, require, STRICT, SAN)
        app = root / 'application'
        app.mkdir()
        binaries(app, opts, PROGRAM, EXPECTED)
        print('Single-import stage0 and stage5 consumer outputs agree', flush=True)
        if opts.driver:
            driver(root, opts, tool, run, emit, require, sha)


if __name__ == '__main__':
    main()
