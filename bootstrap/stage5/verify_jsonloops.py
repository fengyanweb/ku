#!/usr/bin/env python3
"""Prove progress on inclusive prefix scans, including the actual JsonSource provider."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True

PROGRAM = '''fn Scan(&items:[str], &ends:[int]):int {
    count=0
    cursor=0
    for end in ends.clone() {
        seen=false
        while (cursor<=end) {
            value=items[cursor].clone()
            cursor+=1
            if (value=="skip") continue
            if (value=="next") {
                held=value.clone()
                if (held=="next") continue
            }
            seen=true
            count+=1
        }
        if (seen) count+=10
    }
    return count
}
fn main():null! {
    items:[str]=["sk"+"ip","n"+"ext","one","skip","two"]
    ends:[int]=[0,1,1,4]
    println(Scan(items,ends))
    println(items[1])
    println(ends[3])
    return ok(null)
}
'''
EXPECTED = b'12\nnext\n4\n'
OVERFLOW = '''fn main():null! {
    limit=9223372036854775807
    i=limit
    while (i<=limit) {
        i+=1
        if (i==0) continue
        println(i)
    }
    return ok(null)
}
'''
EXCLUSIVE = '''fn Existing(n:int):int {
    i=0
    count=0
    while (i<n) {
        if (i==1) { i+=1 continue }
        i+=1
        count+=1
    }
    return count
}
'''
# Never execute these unproved loops even when an admission bug occurs.
BAD = {
    'early-continue': 'if (i==0) continue\n i+=1\n println(i)',
    'wrong-arm': 'if (i==0) { i+=1 } else { continue }\n println(i)',
    'conditional': 'if (i==0) i+=1\n println(i)',
    'rewind': 'i+=1\n if (i==1) i=0\n println(i)',
    'second-write': 'i+=1\n if (i==2) i+=1\n println(i)',
    'bound': 'i+=1\n if (i==1) limit+=1\n println(i)',
    'zero': 'i+=0\n if (i==1) continue\n println(i)',
    'reverse': 'i-=1\n if (i==1) continue\n println(i)',
    'dynamic': 'i=i+n\n if (i==1) continue\n println(i)',
    'contract': 'if (i==1) { limit=limit-1 } else { i=i+1 }',
}

# Postorder JSON module nodes. One harmless parameter, one matching
# import, and a function containing an actual json.decode selector.
# Link the compiler's own JsonAlias provider instead of stubbing it.
HARNESS = r'''
#include <assert.h>
#include "source.c"
#define TEXT(s) ((KuProjectionString){(uint8_t *)(s),sizeof(s)-1,0,KU_PROJECTION_STRING_STATIC})
int main(void) {
    int64_t receiver[] = {2}, member[] = {3}, roots[] = {0,5};
    @ROW@ tree[7] = {0};
    @ARRAY@ rows = {7,tree,7};
    tree[0].f0 = TEXT("Import");    tree[0].f1 = TEXT("std.json");
    tree[1].f0 = TEXT("Parameter"); tree[1].f1 = TEXT("value");
    tree[2].f0 = TEXT("Variable");  tree[2].f1 = TEXT("json");
    tree[3].f0 = TEXT("Field");     tree[3].f1 = TEXT("decode");
    tree[3].f3 = (KuArrayInt){1,receiver,1};
    tree[4].f0 = TEXT("Call");      tree[4].f1 = TEXT("");
    tree[4].f3 = (KuArrayInt){1,member,1};
    tree[5].f0 = TEXT("Function");  tree[5].f1 = TEXT("main");
    tree[6].f0 = TEXT("Module");    tree[6].f1 = TEXT("");
    tree[6].f3 = (KuArrayInt){2,roots,2};
    assert(@CALL@(&rows));
    tree[1].f1 = TEXT("json");
    assert(!@CALL@(&rows));
    tree[1].f1 = TEXT("value");
    tree[3].f1 = TEXT("other");
    assert(!@CALL@(&rows));
    tree[3].f1 = TEXT("stringify");
    assert(@CALL@(&rows));
    roots[1] = 4;
    assert(!@CALL@(&rows));
    roots[1] = 5;
    assert(@CALL@(&rows));
    assert(rows.len == 7 && tree[3].f3.data[0] == 2 && tree[4].f3.data[0] == 3);
    return 0;
}
'''


def driver_probe(root, args, tool):
    from verify_bool_fields import require, sha, STRICT, SAN
    from verify_finally_call import run
    from verify_int_iteration import emit
    work = root / 'actual-driver'
    work.mkdir()
    shutil.copytree(args.driver/'src', work/'src')
    for name in ('ku.lock', 'ku.mod'):
        shutil.copyfile(args.driver/name, work/name)
    entry = 'src/products_json.ku'
    graph = run(work, args.stage/'bin/ku-graph', entry)
    (work/'modules.txt').write_bytes(graph)
    emit(work, args.previous, 'JsonSource', 'unsupported_linked_loop')
    plan, code = emit(work, tool, 'JsonSource')
    origin = json.loads(plan)
    alias_plan, alias_code = emit(work, tool, 'JsonAlias')
    require((alias_plan, alias_code) == emit(work, args.previous, 'JsonAlias'), 'JsonAlias drift')
    alias = json.loads(alias_plan)
    linked, = origin['dependencies']
    require(linked['source_name'] == 'JsonAlias' and linked['signature'] == alias['export']['signature'], linked)
    symbol = origin['export']['symbol']
    alias_symbol = alias['export']['symbol']
    target = linked['symbol']
    for name in (symbol, alias_symbol, target):
        require(re.fullmatch(r'[A-Za-z_]\w*', name), name)
    param, = origin['export']['signature']['parameters']
    match = re.fullmatch(r'const\s+(KuArray_(KuStruct_m\d+_\d+))\s*\*', param['c_type'])
    require(match, param)
    require(b'ku_guard_try_add(' in code and code.count(b'continue;') >= 2, 'expected checked prefix and jumps')
    (work/'source.c').write_bytes(code)
    (work/'alias.c').write_bytes(alias_code)
    (work/'harness.c').write_text(HARNESS.replace('@CALL@', symbol).replace('@ROW@', match[2]).replace('@ARRAY@', match[1]))
    define = [] if alias_symbol == target else ['-D' + alias_symbol + '=' + target]
    run(work, args.cc, *STRICT, '-c', 'source.c', '-o', 'source.o')
    for flags in ([[], SAN] if args.sanitize else [[]]):
        run(work, args.cc, *STRICT, *flags, *define, '-c', 'alias.c', '-o', 'alias.o')
        run(work, args.cc, *STRICT, *flags, 'harness.c', 'alias.o', '-o', 'probe')
        run(work, './probe', seconds=8)
    for file in (args.driver/'src').rglob('*.ku'):
        require(sha(file) == sha(work/file.relative_to(args.driver)), file)
    print('actual JsonSource + JsonAlias', sha(work/entry), sha(work/'source.o'), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--tests', type=Path, default=Path(__file__).resolve().parent)
    parser.add_argument('--driver', type=Path)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(args, key):
            setattr(args, key, getattr(args, key).resolve(strict=True))
    sys.path.insert(0, str(args.tests))
    from verify_bool_fields import require, sha
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    from verify_array_stride import STOP
    tool = args.stage/'bin/ku-bootstrap'
    require(sha(tool) != sha(args.previous), 'same producer')
    print('Stage0', sha(args.ku), 'new', sha(tool), 'previous', sha(args.previous), flush=True)
    with TemporaryDirectory(prefix='json-loops-') as folder:
        root = Path(folder).resolve()
        source = root/'main.ku'
        (root/'modules.txt').write_bytes(b'main.ku\n')
        for old, name in ((EXCLUSIVE, 'Existing'), (STOP, 'Stop')):
            source.write_text(old)
            require(emit(root, tool, name) == emit(root, args.previous, name), name + ' changed')
        for label, statements in BAD.items():
            text = 'fn Trial(n:int):null! {\n limit=n\n i=0\n while (i<=limit) {\n ' + statements + '\n }\n return ok(null)\n}\n'
            source.write_text(text)
            try:
                emit(root, tool, 'Trial', 'unsupported_linked_loop')
            except Exception as error:
                raise AssertionError(label) from error
        source.write_text(PROGRAM)
        emit(root, args.previous, 'Scan', 'unsupported_linked_loop')
        _, code = emit(root, tool, 'Scan')
        require(b'ku_guard_try_add(' in code and code.count(b'continue;') >= 2, 'unchecked step')
        binaries(root, args, PROGRAM, EXPECTED)
        print('inclusive prefix, nested skips, original counted loops and 10 rejection cases passed', flush=True)
        edge = root/'overflow'
        edge.mkdir()
        (edge/'main.ku').write_text(OVERFLOW)
        run(edge, args.ku, 'build', '--offline', '--release', 'main.ku', '-o', edge/'reference')
        run(edge, args.stage/'bin/ku-stage5', 'build', 'main.ku', '--cc', args.cc, '-o', edge/'linked')
        for name in ('reference', 'linked'):
            p = subprocess.run([edge/name], cwd=edge, stdin=subprocess.DEVNULL, capture_output=True, timeout=8)
            require((p.returncode, p.stdout, p.stderr) == (1, b'', b'integer overflow\n'), (name, p.returncode, p.stderr[:160]))
        if args.driver:
            driver_probe(root, args, tool)


if __name__ == '__main__':
    main()
