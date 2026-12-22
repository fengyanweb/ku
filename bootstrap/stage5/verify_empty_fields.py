#!/usr/bin/env python3
"""Check owned scalar-array resets and tracked record member transfers."""
import argparse
import json
from pathlib import Path
import re
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True

HEADER = '''struct Row { args:[int], flags:[bool], count:int, kept:int }
'''
INIT = '''    first=Row{args:[3,4], flags:[true,false], count:1, kept:19}
    other=Row{args:[72], flags:[true], count:2, kept:81}
    rows:[Row]=[]
    rows=rows.push(first)
    rows=rows.push(other)
'''
SIMPLE = HEADER + '''fn main():null! {
''' + INIT + '''    rows[0].args=[]
    println(rows[0].args.len())
    return ok(null)
}
'''
PROGRAM = HEADER + '''fn Where(i:int):int {
    println("index")
    return i
}
fn main():null! {
''' + INIT + '''    rows[Where(0)].args=[]
    if (rows[0].flags[0]) println(rows[0].args.len())
    rows[0].flags=[]
    println(rows[0].flags.len())
    println(rows[1].args[0])
    if (rows[1].flags[0]) println(rows[1].kept)
    for i in 2 {
        if (rows[i].count>0) {
            rows[i].args=[]
            rows[i].flags=[]
            rows[i].count=rows[i].count+1
        }
        println(rows[i].count)
        println(rows[i].args.len())
        println(rows[i].flags.len())
    }
    println(rows[0].kept)
    return ok(null)
}
'''
EXPECTED = b'index\n0\n0\n72\n81\n2\n0\n0\n3\n0\n0\n19\n'
TEXT = '''struct Message { text:str, kept:str }
'''
PAIR = '''    source=Message{text:"red"+"wood",kept:"left"}
    dest=Message{text:"old"+"tree",kept:"right"}
'''
TRANSFER = TEXT + '''fn main():null! {
''' + PAIR + '''    dest.text=source.text
    println(dest.text)
    println(source.kept)
    println(dest.kept)
    return ok(null)
}
'''
STABLE = HEADER + '''fn main():null! {
''' + INIT + '''    rows[0].count=rows[1].count
    println(rows[0].count)
    return ok(null)
}
'''


def local(line):
    return HEADER + 'fn main():null! {\n' + INIT + '    ' + line + '\n    return ok(null)\n}\n'


BAD = {
    'wrong-field': (local('rows[0].kept=[]'), 'linked_member_empty_array'),
    'wrong-index': (local('rows[false].args=[]'), 'linked_index_type'),
    'not-owner': (HEADER + 'fn main(&rows:[Row]):null! { rows[0].args=[] return ok(null) }\n', 'linked_member_target'),
    'moved': (local('gone=rows\n    rows[0].args=[]'), 'unavailable_linked_binding'),
    'reader': (local('fn pick(i:int):Row { return rows[i].clone() }\n    rows[0].args=[]'), 'linked_local_reader_capture_move'),
    'immutable': (local('rows[0].args=[]').replace('rows:[Row]=[]\n    rows=rows.push(first)\n    rows=rows.push(other)',
                                            'rows:[Row]=[first,other]').replace('rows', 'FIXED'), 'linked_immutable_binding'),
    'alias': (local('rows[0].args=rows[1].args'), 'linked_member_target'),
    'alias-text': (TEXT + 'fn main():null! {\n' + PAIR + '    dest.text=dest.kept\n    return ok(null)\n}\n',
                   'linked_member_rebind_type'),
    'borrowed-text': (TEXT + '''fn main(&source:Message):null! {
    dest=Message{text:"",kept:"value"}
    dest.text=source.text
    return ok(null)
}
''', 'linked_member_rebind_type'),
    'indexed-text': (TEXT + 'fn main():null! {\n' + PAIR + '''    rows:[Message]=[]
    rows=rows.push(source)
    dest.text=rows[0].text
    return ok(null)
}
''', 'linked_member_rebind_type'),
    'double-move': (TRANSFER.replace('println(source.kept)', 'println(source.text)'), 'linked_moved_member'),
}


def verify_launcher(args, root, tool, run, emit, require, sha, strict):
    entry = 'src/products_imports.ku'
    path = root / 'launcher'
    path.mkdir()
    shutil.copytree(args.driver / 'src', path / 'src')
    for file in ('ku.mod', 'ku.lock'):
        shutil.copyfile(args.driver / file, path / file)
    body = (path / entry).read_text()
    require(re.search(r'tree\[i\]\.args\s*=\s*\[\]', body), 'missing real assignment')
    (path / 'modules.txt').write_bytes(run(path, args.stage / 'bin/ku-graph', entry))
    plan, code = emit(path, tool, 'ImportProducts')
    require(json.loads(plan)['export']['source_name'] == 'ImportProducts', 'wrong export')
    require(b'ku_linked_view_int_array_drop((&(' in code, 'missing reset on actual tree element')
    (path / 'imports.c').write_bytes(code)
    run(path, args.cc, *strict, '-I', args.stage/'bootstrap/stage5/runtime', '-c', 'imports.c', '-o', 'imports.o')
    require(sha(path / entry) == sha(args.driver / entry), 'driver input changed')
    print('ImportProducts', sha(path / entry), sha(path / 'imports.o'))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', required=True, type=Path)
    p.add_argument('--ku', required=True, type=Path)
    p.add_argument('--tests', type=Path, default=Path(__file__).resolve().parent)
    p.add_argument('--driver', type=Path)
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    args = p.parse_args()
    for key in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(args, key):
            setattr(args, key, getattr(args, key).resolve(strict=True))
    sys.path.insert(0, str(args.tests))
    from verify_bool_arrays import bounds
    from verify_bool_fields import STRICT, require, sha
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    from verify_index_fields import PROGRAM as OLD
    tool = args.stage / 'bin/ku-bootstrap'
    require(sha(tool) != sha(args.previous), 'same producer')
    print('Stage0', sha(args.ku), 'new', sha(tool), 'previous', sha(args.previous), flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-empty-fields-') as td:
        root = Path(td).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for prior in (STABLE, OLD):
            source.write_text(prior)
            require(emit(root, tool, 'main') == emit(root, args.previous, 'main'), 'old C or plan changed')
        source.write_text(SIMPLE)
        emit(root, args.previous, 'main', 'unsupported_linked_operand')
        _, code = emit(root, tool, 'main')
        require(code.count(b'ku_linked_view_int_array_drop((&(') == 1, 'missing or repeated field reset')
        source.write_text(TRANSFER)
        emit(root, args.previous, 'main', 'linked_member_rebind_type')
        _, code = emit(root, tool, 'main')
        require(re.search(rb'    (l\d+\.f0) = (l\d+\.f0);\n    \2 = \(KuProjectionString\)\{0\};', code),
                'missing source clear after transfer')
        for name, (body, reason) in BAD.items():
            source.write_text(body)
            try:
                emit(root, tool, 'main', reason)
            except Exception as error:
                raise AssertionError(name) from error
        for name, body, expected in [('reset', PROGRAM, EXPECTED), ('transfer', TRANSFER, b'redwood\nleft\nright\n')]:
            folder = root / name
            folder.mkdir()
            binaries(folder, args, body, expected)
        for idx, line in enumerate(('rows[2].args=[]', 'rows[0-1].flags=[]')):
            bounds(args, root / ('bounds-' + str(idx)), local(line))
        print('owners, borrows, moved members, bounds, evaluation count and old units checked', flush=True)
        if args.driver:
            verify_launcher(args, root, tool, run, emit, require, sha, STRICT)


if __name__ == '__main__':
    main()
