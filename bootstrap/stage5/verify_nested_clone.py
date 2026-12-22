#!/usr/bin/env python3
"""Verify explicit clones of shared nested array layouts and initialized prefixes."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import re

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''struct Leaf { text:str }
struct Section { title:str, leaves:[Leaf] }
struct Entry { labels:[str], parts:[Section] }
struct Catalog { chapters:[Entry], rest:[Entry] }
fn Snapshot(&doc:Catalog):Catalog {
    return doc.clone()
}
fn main():null! {
    raw:[Leaf] = []
    raw = raw.push(Leaf { text:"inner" + "-item" })
    sections:[Section] = []
    sections = sections.push(Section { title:"sec" + "tion", leaves:raw })
    labels:[str] = []
    labels = labels.push("outer" + "-item")
    items:[Entry] = []
    items = items.push(Entry { labels:labels, parts:sections })
    empty:[Entry] = []
    original = Catalog { chapters:items, rest:empty }
    copy = Snapshot(original)
    println(copy.chapters[0].labels[0])
    println(copy.chapters[0].parts[0].leaves[0].text)
    println(original.chapters[0].parts[0].title)
    println(copy.rest.len())
    return ok(null)
}
'''
COUNT = '''fn Count():int { return 3 }
fn main():null! {
    for i in Count() { println(i) }
    return ok(null)
}
'''


FAULT = r"""
#include <assert.h>
#include <stdlib.h>
static size_t trial, calls, live;
static void *allocate(size_t n) {
    if (++calls == trial) return NULL;
    void *ptr = malloc(n);
    assert(ptr);
    ++live;
    return ptr;
}
static void release(void *ptr) {
    if (ptr) { assert(live); --live; }
    free(ptr);
}
#define malloc allocate
#define free release
#include "snapshot.c"
#undef malloc
#undef free
int main(void) {
    uint8_t original[] = {65, 66};
    KuProjectionString str = {original,2,2,KU_PROJECTION_STRING_OWNED};
    Leaf leaf[] = {{str}, {str}};
    Section part = {str,{2,leaf,2}};
    Entry entries[] = {{{1,&str,1},{1,&part,1}},{{1,&str,1},{1,&part,1}}};
    Catalog source = {{2,entries,2},{0}};
    Catalog out = {0};
    bool invalid = false;
    assert(CLONE(&source,&out,&invalid));
    assert(!invalid && calls > 10);
    size_t n = calls;
    out.f0.data[1].f1.data[0].f1.data[0].f0.ptr[0] = 67;
    assert(original[0] == 65 && out.f0.data[0].f1.data[0].f1.data[0].f0.ptr[0] == 65);
    DROP(&out);
    assert(live == 0);
    for (trial = 1; trial <= n; ++trial) {
        calls = 0;
        assert(!CLONE(&source,&out,&invalid));
        assert(!invalid && !out.f0.data && calls == trial && live == 0);
    }
    trial = calls = 0;
    part.f1.capacity = 1;
    assert(!CLONE(&source,&out,&invalid) && invalid);
    assert(!out.f0.data && !live && original[0] == 65);
    return 0;
}
"""


def faults(root, code, args):
    from verify_finally_call import run
    (root / 'snapshot.c').write_bytes(code)
    names = re.findall(rb'^} (KuStruct_m\d+_\d+);$', code, re.M)
    assert len(names) == 4
    harness = FAULT
    for name, ty in zip(('Leaf', 'Section', 'Entry', 'Catalog'), names):
        harness = harness.replace(name, ty.decode())
    clone, = re.findall(rb'static bool (ku_linked_element_\d+_clone_element)\(const ' + names[-1] + rb' \*source', code)
    harness = harness.replace('CLONE', clone.decode()).replace('DROP', 'ku_drop_' + names[-1].decode())
    (root / 'fault.c').write_text(harness)
    run(root, args.cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', 'fault.c', '-o', 'fault')
    run(root, './fault', seconds=8)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-nested-clone-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Snapshot', 'linked_nested_array_clone')
        _, code = emit(root, tool, 'Snapshot')
        children = re.findall(rb'static bool (ku_linked_element_\d+_clone_element)\(', code)
        if len(children) != 3 or len(set(children)) != 3:
            raise AssertionError(('one helper per nonflat record', children))
        if args.sanitize:
            faults(root, code, args)
        binaries(root, args, PROGRAM, b'outer-item\ninner-item\nsection\n0\n')
        print('passed three nested record arrays with shared layout, strings and empty siblings')


if __name__ == '__main__':
    main()
