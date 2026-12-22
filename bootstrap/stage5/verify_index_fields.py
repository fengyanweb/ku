#!/usr/bin/env python3
"""Optional index assignment checks. The reference runs the same unedited source."""
import argparse
import json
from pathlib import Path
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
from verify_bool_fields import STRICT, require, sha

HEADER = '''struct State { checked:[bool], ids:[int] }
'''
PROGRAM = HEADER + '''fn Where(i:int):int {
    println("index")
    return i
}
fn Right(value:bool):bool {
    println("right")
    return value
}
fn Blocked():bool! {
    println("blocked")
    fail "stop"
}
fn main():null! {
    s=State{checked:[false,true],ids:[8,13]}
    s.checked[Where(0)]=Right(s.checked[1])
    s.ids[Where(1)]=s.ids[0]+5
    s.ids[0]=s.ids[1]
    if (s.checked[0]) println(s.ids[0])
    try {
        s.checked[Where(0)]=Blocked()?
    } catch (issue) {
        println(issue.message)
    }
    if (s.checked[0]) println("retained")
    copy=s.clone()
    copy.checked[0]=false
    if (!copy.checked[0] && s.checked[0]) println("distinct")
    return ok(null)
}
'''
EXPECTED = b'right\nindex\nindex\n13\nblocked\nstop\nretained\ndistinct\n'
PREVIOUS = '''struct Numbers { ids:[int] }
fn Set():null! {
    row=Numbers{ids:[1,2]}
    row.ids[1]=row.ids[0]
    println(row.ids[1])
    return ok(null)
}
'''
BAD = {
    'wrong-bool': ('s.checked[0]=1', 'linked_index_value'),
    'wrong-int': ('s.ids[0]=true', 'linked_index_value'),
    'bad-index': ('s.checked[false]=true', 'linked_index_type'),
    'moved-field': ('old=s.checked\n    s.checked[0]=false', 'linked_moved_member'),
    'moved-owner': ('s.checked[0]=Consume(s)', 'unavailable_linked_binding'),
    'rhs-moves-field': ('s.ids[0]=Take(s.ids)', 'linked_moved_member'),
    'index-moves-owner': ('s.checked[Position(s)]=true', 'linked_readonly_call'),
    'borrowed-item': ('rows:[State]=[]\n    rows=rows.push(s)\n    rows[0].checked[0]=true', 'linked_index_target'),
}
INIT = 's=State{checked:[false,true],ids:[3,4]}'
BOUNDS = ('s.checked[2]=true', 's.ids[0-1]=0', 's.checked[0]=s.checked[2]')


def case(statement):
    return HEADER + 'fn main():null! {\n    ' + INIT + '\n    ' + statement + '\n    return ok(null)\n}\n'


def launcher(root, opts, tool, emit, run):
    # Compile the exact launcher provider. No new entry, stubs, or edited operations.
    work = root / 'driver'
    work.mkdir()
    shutil.copytree(opts.driver / 'src', work / 'src')
    for item in ['ku.mod', 'ku.lock']:
        shutil.copyfile(opts.driver / item, work / item)
    entry = 'src/products_loops.ku'
    require('s.checked[main]=true' in (work / entry).read_text(), 'unexpected source')
    graph = run(work, opts.stage / 'bin/ku-graph', entry)
    (work / 'modules.txt').write_bytes(graph)
    plan, code = emit(work, tool, 'ScalarLoops')
    manifest = json.loads(plan)
    require(manifest['export']['source_name'] == 'ScalarLoops', 'real provider')
    require({'blocks', 'Fresh', 'Leaf'} <= {d['source_name'] for d in manifest['dependencies']}, 'missing calls')
    (work / 'scalar.c').write_bytes(code)
    run(work, opts.cc, *STRICT, '-c', 'scalar.c', '-o', 'scalar.o')
    require(sha(work / entry) == sha(opts.driver / entry), 'launcher source changed')
    print('actual ScalarLoops provider', sha(work / entry), sha(work / 'scalar.o'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', required=True, type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--tests', type=Path, default=Path(__file__).resolve().parent)
    parser.add_argument('--driver', type=Path)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    opts = parser.parse_args()
    for key in ['stage', 'previous', 'ku', 'tests', 'driver']:
        if getattr(opts, key):
            setattr(opts, key, getattr(opts, key).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_bool_arrays import STABLE, PROGRAM as LOCAL, bounds
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    tool = opts.stage / 'bin/ku-bootstrap'
    require(sha(tool) != sha(opts.previous), 'same producer')
    print('Stage0', sha(opts.ku), 'new', sha(tool), 'previous', sha(opts.previous), flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-member-index-') as td:
        root = Path(td).resolve()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for body in [STABLE, LOCAL]:
            source.write_text(body)
            require(emit(root, tool, 'main') == emit(root, opts.previous, 'main'), 'direct indexed assignment changed')
        source.write_text(PREVIOUS)
        emit(root, opts.previous, 'Set', 'linked_index_target')
        emit(root, tool, 'Set')
        consumer = '''fn Consume(value:State):bool { return value.checked[1] }
fn Take(items:[int]):int { return items[0] }
fn Position(value:State):int { return value.ids[0] }
'''
        for name, (statement, reason) in BAD.items():
            source.write_text(case(statement) + consumer)
            emit(root, tool, 'main', reason)
        for prefix in ['&', '']:
            source.write_text(HEADER + 'fn Illegal(' + prefix + 's:State):null! { s.checked[0]=false return ok(null) }\n')
            emit(root, tool, 'Illegal', 'linked_index_target')
        source.write_text(HEADER + '''fn main():null! {
    FIXED=State{checked:[false],ids:[2]}
    FIXED.checked[0]=true
    return ok(null)
}
''')
        emit(root, tool, 'main', 'linked_immutable_binding')
        binaries(root, opts, PROGRAM, EXPECTED)
        for n, statement in enumerate(BOUNDS):
            bounds(opts, root / ('bounds-' + str(n)), case(statement))
        print('RHS order, single evaluation, failed RHS, exclusive owners and bounds passed', flush=True)
        if opts.driver:
            launcher(root, opts, tool, emit, run)


if __name__ == '__main__':
    main()
