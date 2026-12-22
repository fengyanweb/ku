"""Check the typed linked path, without counting object specialization as linked lowering."""
import argparse
from pathlib import Path
import tempfile

from verify_object_growth import run


def main(body):
    return 'fn main():null! { ' + body + ' return ok(null) }\n'


def small():
    return main('m={} k="键" n=7 m[k]=n if(m.get_or(k,0)==7){println(k)} '
                'm[k]=8 if(m.get_or(k,0)!=7){println(8)} '
                'if(m.get_or("absent",3)==3){println(3)}')


LIB = '''fn Visit(items:[str]):null! {
    seen={}
    for word in items {
        if (seen.get_or(word,0)==0) {
            seen[word]=1
            println(word)
        }
    }
    return ok(null)
}
'''
ENTRY = 'import {Visit} from "./lib.ku"\n' + main('Visit(["a","b","a","c","b"])?')
CASES = {
    'scalar': (small(), None, '键\n8\n3\n'.encode()),
    'ordinary': (main('println(2)'), None, b'2\n'),
    'growth': (main('m={} ' + ' '.join(f'm["k{i}"]={i}' for i in range(24))
                    + ' if(m.get_or("k1",0)==1){println(1)} if(m.get_or("k23",0)==23){println(23)}'),
               None, b'1\n23\n'),
    'explicit-copy': ('fn See(&key:str):null! {m={} m[key.clone()]=2 if(m.get_or(key.clone(),0)==2){println(key)} '
               'return ok(null)}\n' + main('k="held" See(k)? println(k)'), None, b'held\nheld\n'),
    'direct-module': (ENTRY, LIB, b'a\nb\nc\n'),
    'early-return': (main('m={} m["key"]=4 if(m.get_or("key",0)==4){println(1) return ok(null)} '
                          'println(2)'), None, b'1\n'),
}
NEGATIVE = {
    'borrow': 'fn See(&key:str):null! {m={} m[key]=2 if(m.get_or(key,0)==2){println(key)} '
               'return ok(null)}\n' + main('k="held" See(k)? println(k)'),
    'borrow-put': ('fn See(&key:str):null! {m={} m[key]=2 if(m.get_or(key,0)==2){println(key)} '
               'return ok(null)}\n' + main('k="held" See(k)? println(k)')).replace('get_or(key,', 'get_or("held",'),
    'borrow-read': ('fn See(&key:str):null! {m={} m[key]=2 if(m.get_or(key,0)==2){println(key)} '
               'return ok(null)}\n' + main('k="held" See(k)? println(k)')).replace('m[key]', 'm["held"]'),
    'constant': main('M={} M["x"]=2 if(M.get_or("x",0)==2){println(1)}'),
    'moved-key': main('m={} k="k" saved=k m[k]=1 if(m.get_or(saved,0)==1){println(saved)}'),
    'moved-owner': main('m={} m["k"]=1 next=m if(m.get_or("k",0)==1){println(next)}'),
    'bad-key': main('m={} n=1 m[n]=1 if(m.get_or("k",0)==1){println(1)}'),
}


def compile_units(root, cc, emit, output):
    run(root, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emit / 'include',
        *sorted(emit.glob('provider-*/unit.c')), '-o', output)


def fail_allocations(root, emit, cc):
    # Affect only the dictionary helpers and never the compiler, libc or CLI.
    # 1 = first key copy, 2 = first table, 8 = second table at 3/4 occupancy.
    header = emit / 'include/objects.h'
    previous = header.read_bytes()
    for selected in [1, 2, 8]:
        prefix = f'''#include <stddef.h>
#include <stdlib.h>
static unsigned allocations;
#define malloc(s) (++allocations == {selected}u ? NULL : malloc(s))
#define calloc(n,s) (++allocations == {selected}u ? NULL : calloc(n,s))
'''
        target = root / f'failure-{selected}'
        header.write_bytes(prefix.encode() + previous + b'\n#undef malloc\n#undef calloc\n')
        compile_units(root, cc, emit, target)
        run(root, target, expected=1, error=b'out of memory\n')
    header.write_bytes(previous)


def check(root, driver, ku, cc, name, entry, library, expected):
    project = root / '中文 项目'
    project.mkdir()
    (project / 'main.ku').write_text(entry)
    if library:
        (project / 'lib.ku').write_text(library)
    binary, emit = root / 'program', root / 'units'
    if expected is None:
        run(project, ku, 'run', 'main.ku', expected=1)
        run(project, driver, 'check', 'main.ku', expected=1)
        run(project, driver, 'build', 'main.ku', '-o', binary, expected=1)
        if binary.exists():
            raise AssertionError((name, 'invalid program linked'))
        return
    if run(project, ku, 'run', 'main.ku') != expected:
        raise AssertionError((name, 'reference output'))
    run(project, driver, 'check', 'main.ku')
    run(project, driver, 'emit-c', 'main.ku', '-o', emit)
    run(project, driver, 'build', 'main.ku', '--cc', cc, '-o', binary)
    bodies = [p.read_bytes() for p in emit.glob('provider-*/emitted.c')]
    maps = [s for s in bodies if b'#define KU_OB_LINKED 1\n' in s]
    if len(maps) != (0 if name == 'ordinary' else 1):
        raise AssertionError((name, 'expected the ordinary linked provider'))
    if (emit / 'include/objects.h').exists() != bool(maps):
        raise AssertionError((name, 'wrong runtime dependencies'))
    for body in maps:
        for expected_call in (b'ku_ob_get(&', b'ku_ob_put(&', b'ku_ob_drop(&'):
            if expected_call not in body:
                raise AssertionError((name, 'missing', expected_call))
    instrumented = root / 'instrumented'
    compile_units(root, cc, emit, instrumented)
    project.rename(root / 'unavailable')
    for path in [binary, instrumented]:
        if run(root, path) != expected:
            raise AssertionError((name, path))
    if name == 'growth':
        fail_allocations(root, emit, cc)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--array-continue', action='store_true')
    args = parser.parse_args()
    if args.array_continue:
        CASES['continue'] = (ENTRY, LIB.replace('if (seen.get_or(word,0)==0) {',
                                                'if (seen.get_or(word,0)!=0) continue')
                            .replace('            println(word)\n        }', '            println(word)'),
                            b'a\nb\nc\n')
    for label, fixture in [*CASES.items(), *((key, (src, None, None)) for key, src in NEGATIVE.items())]:
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(),
                  args.cc, label, *fixture)
        print('passed', label, flush=True)
