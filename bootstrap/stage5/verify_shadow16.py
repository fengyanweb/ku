#!/usr/bin/env python3
"""Verify fresh array push transfers, real shadowing, and optionally the staged RustLink unit."""
import argparse
import json
from pathlib import Path
import re
import shutil
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
SHADOW = 'shadowed_linked_dependency'

STABLE = '''fn main():null! {
    values:[str]=[]
    values=values.push("unchanged")
    println(values.len())
    return ok(null)
}
'''

PROGRAM = '''struct Row { name:str }
fn Extend(input:[str],extra:str,tail:bool):[str]! {
    output=input.push(extra)
    if (tail) {
        output=output.push("tail")
    }
    return ok(output)
}
fn Mark(stop:bool):str! {
    println("once")
    if (stop) fail "stopped"
    return ok("checked-"+"雪")
}
fn Attempt(stop:bool):null! {
    source:[str]=["old-"+"value"]
    result=source.push(Mark(stop)?)
    println(result[1])
    return ok(null)
}
fn main():null! {
    initial:[str]=["first"]
    extra="second-"+"雪"
    argv:[str]=Extend(initial,extra,true)?
    println(argv.len())
    println(argv[0])
    println(argv[1])
    println(argv[2])
    empty:[str]=[]
    one:[str]=Extend(empty,"only",false)?
    println(one[0])
    bits:[bool]=[true]
    flags=bits.push(false)
    if (flags[0] && !flags[1]) println("flags")
    nums:[int]=[17]
    sizes=nums.push(nums[0])
    println(sizes[1])
    rows:[Row]=[]
    row=Row { name:"record-"+"雪" }
    grown=rows.push(row)
    println(grown[0].name)
    Attempt(false)?
    try { Attempt(true)? } catch (issue) { println(issue.message) }
    return ok(null)
}
'''
EXPECTED = ('3\nfirst\nsecond-雪\ntail\nonly\nflags\n17\nrecord-雪\n'
            'once\nchecked-雪\nonce\nstopped\n').encode()

# Every entry here must still fail under both producers.
UNCHANGED = [
    ('fn Bad(json:int,&items:[str]):str! { return json.encode(items) }', SHADOW),
    ('fn Bad(items:int):null! { out=items.push(1) return ok(null) }', SHADOW),
    ('fn Bad(&items:[str]):null! { out=items.push("x") return ok(null) }', SHADOW),
    ('fn Bad(items:[str]):null! { out=items.push() return ok(null) }', SHADOW),
    ('fn Bad(items:[str]):null! { items=items.push("x") return ok(null) }', 'immutable_parameter'),
    ('fn Bad(items:[str]):null! { dst:[str]=[] dst=items.push("x") return ok(null) }',
     'linked_move_append'),
]

BAD = [
    ('fn Bad(items:[int]):null! { out=items.push(true) return ok(null) }', 'linked_move_append'),
    ('fn Bad(items:[bool]):null! { out=items.push(0) return ok(null) }', 'linked_move_append'),
    ('fn Bad(items:[str]):null! { out=items.push("x") println(items.len()) return ok(null) }',
     'unavailable_linked_binding'),
    ('fn Bad(items:[str],item:str):null! { out=items.push(item) println(item) return ok(null) }',
     'unavailable_linked_binding'),
    ('fn Bad(items:[str]):null! { out=items.push("x") next=items.push("y") return ok(null) }',
     'linked_move_append'),
    ('struct Entry { name:str }\n'
     'fn Bad(items:[Entry],item:Entry):null! {\n'
     '    fn Read(i:int):Entry { return items[i].clone() }\n'
     '    out=items.push(item)\n'
     '    return ok(null)\n'
     '}', 'linked_local_reader_capture_move'),
    ('fn Take(xs:[str]):str { return "taken" }\n'
     'fn Bad(items:[str]):null! { out=items.push(Take(items)) return ok(null) }',
     'linked_move_append'),
]


def transfer(name, plan, code, param_index, extras, require):
    unit = json.loads(plan)
    export = unit['export']
    sig = export['signature']
    require(unit['mode'] == 'linked-null' and export['source_name'] == name and
            sig['returns_result'] is True, export)
    for ty, carrier in ((sig['parameters'][param_index], 'KuGuardStringArray'),
                        (sig['result'], 'KuBootstrapResultStringArray')):
        require((ty['kind'], ty['source_name'], ty['passing'], ty['c_type']) ==
                ('BuiltinArray', 'str', 'value', carrier), ty)
    # The original and transferred headers must never be live together
    # across a fallible edge. Further appends must use the new local.
    src = f'a{param_index}'.encode()
    prefix = b'append_status = ku_linked_view_str_array_append_move(&'
    first = prefix + src + b', &'
    require(code.count(first) == 1, (name, 'source append count'))
    moved = re.search(rb'^    (?P<dest>l[0-9]+) = ' + src +
                      rb';\n    ' + src + rb' = \(KuGuardStringArray\)\{0\};$', code, re.M)
    require(moved and code.index(first) < moved.start(), (name, 'missing move and clear'))
    require(code[moved.end():].count(prefix + moved['dest'] + b', &') == extras,
            (name, 'subsequent append destination'))
    require(b'if (append_status != KU_STRUCT_ARRAY_OK) goto cleanup;' in
            code[code.index(first):moved.start()], (name, 'missing failure edge'))


def driver_unit(root, opts, tool, run, emit, sha, require):
    src = opts.driver
    project = root / 'driver'
    staged = root / 'staged'
    staged.mkdir()
    shutil.copytree(src / 'src', project / 'src')
    for entry in ('ku.mod', 'ku.lock'):
        shutil.copyfile(src / entry, project / entry)
    graph = opts.stage / 'bin/ku-graph'
    paths = run(project, graph, 'src/main.ku', '--stage-interop', staged).decode().splitlines()
    target = 'src/interop_rust.ku'
    require(0 < len(paths) == len(set(paths)) <= 64 and paths[0] == 'src/main.ku'
            and target in paths, paths)
    files = {}
    for path in paths:
        require(path.startswith('src/') and '..' not in Path(path).parts, path)
        files[path] = sha(staged / path)
        require(files[path] == sha(src / path), ('staged source changed', path))
    if opts.walk:
        receipt = json.loads((opts.walk / 'inputs.json').read_bytes())
        require(receipt['files'] == files and receipt['tools']['ku-bootstrap'] == sha(opts.previous),
                'previous walk input mismatch')
    ordered = [target] + [path for path in paths if path != target]
    (staged / 'modules.txt').write_text(''.join(path + '\n' for path in ordered))
    emit(staged, opts.previous, 'RustLink', SHADOW)
    plan, code = emit(staged, tool, 'RustLink')
    transfer('RustLink', plan, code, 1, 3, require)
    print('RustLink plan and C verified', files[target], 'graph', sha(graph), flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--cc', default='clang')
    p.add_argument('--tests', type=Path, default=HERE)
    p.add_argument('--sanitize', action='store_true')
    p.add_argument('--driver', type=Path, help='stage5/driver source project for RustLink plan and C only')
    p.add_argument('--walk', type=Path, help='previous walk directory containing inputs.json')
    opts = p.parse_args()
    if opts.walk and not opts.driver:
        p.error('--walk requires --driver')
    for key in ('stage', 'previous', 'ku', 'tests', 'driver', 'walk'):
        if getattr(opts, key):
            setattr(opts, key, getattr(opts, key).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_bool_fields import require, sha
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    tool = opts.stage / 'bin/ku-bootstrap'
    require(__debug__, 'verification requires assertions enabled')
    require(sha(tool) != sha(opts.previous), 'same producer')
    print('Stage0', sha(opts.ku), 'new', sha(tool), 'previous', sha(opts.previous), flush=True)
    with TemporaryDirectory(prefix='ku-shadow-') as tmp:
        root = Path(tmp).resolve()
        app = root / 'app'
        app.mkdir()
        source = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        source.write_text(STABLE)
        require(emit(root, tool, 'main') == emit(root, opts.previous, 'main'),
                'in-place push changed')
        source.write_text(PROGRAM)
        emit(root, opts.previous, 'Extend', SHADOW)
        plan, code = emit(root, tool, 'Extend')
        transfer('Extend', plan, code, 0, 1, require)
        if opts.driver:
            driver_unit(root, opts, tool, run, emit, sha, require)
        for body, reason in UNCHANGED:
            source.write_text(body + '\n')
            for producer in [opts.previous, tool]:
                emit(root, producer, 'Bad', reason)
        for body, reason in BAD:
            source.write_text(body + '\n')
            emit(root, tool, 'Bad', reason)
        binaries(app, opts, PROGRAM, EXPECTED)
        print('Fresh push, checked argument, ownership, array types, and shadowing verified')


if __name__ == '__main__':
    main()
