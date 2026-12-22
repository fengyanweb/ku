#!/usr/bin/env python3
"""Compare old and new producers, detached Stage0 + Stage5, and the unmodified driver graph."""
import argparse
import json
import re
import shutil
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
REFUSAL = 'linked_control_move'

LITERAL = '''fn Filter(n:int):[str] {
    names:[str] = []
    for word in ["one", "two"] {
        for i in n {
            if (i == 1) {
                names = names.push(word)
                break
            }
        }
    }
    return names
}
'''
DYNAMIC = '''fn Pick(n:int):[str] {
    words:[str] = []
    words = words.push("fi" + "rst")
    words = words.push("sk" + "ip")
    words = words.push("ne" + "xt")
    names:[str] = []
    for word in words {
        for i in n {
            if (i == 1 && word != "skip") {
                names = names.push(word)
                break
            }
        }
    }
    return names
}
'''
MAIN = '''fn main():null! {
    a = Filter(3)
    println(a.len())
    println(a[0])
    println(a[1])
    b = Pick(0)
    println(b.len())
    c = Pick(1)
    println(c.len())
    d = Pick(4)
    println(d.len())
    println(d[0])
    println(d[1])
    return ok(null)
}
'''
EXPECTED = b'2\none\ntwo\n0\n0\n2\nfirst\nnext\n'
STABLE = LITERAL.replace('push(word)', 'push(word.clone())')
# A second owner still has to survive, even when the iteration item expires.
TWO = LITERAL.replace('    for word', '    outside = "keep" + "me"\n    for word').replace(
    '                break', '                names = names.push(outside)\n                break')
NEGATIVE = {
    'continue': LITERAL.replace('break', 'continue'),
    'later read': LITERAL.replace('        }\n    }\n', '        }\n        println(word)\n    }\n'),
    'unrelated owner': TWO,
    'while boundary': LITERAL.replace('for i in n {', 'active = true\n        while (active) {').replace(
        'if (i == 1)', 'if (active)'),
    'grandparent item': LITERAL.replace('        for i in n {', '        for j in n {\n        for i in n {').replace(
        '        }\n    }\n', '        }\n        }\n    }\n'),
    'read after transfer': LITERAL.replace('                break', '                println(word)\n                break'),
}


def check_emission(name, outputs, require):
    plan, code = outputs
    require(json.loads(plan)['export']['source_name'] == name, ('wrong unit', name))
    # The actual iteration binding reaches the move helper directly.
    app = re.search(rb'_append_move\(&[^,\n]+, &t\d+_strings\);', code)
    require(app and b'break;' in code[app.end():], ('missing item transfer and break', name))


def driver(root, opts, producer, run, emit, require, sha):
    src = opts.driver
    project, work = root / 'driver', root / 'work'
    work.mkdir()
    shutil.copytree(src / 'src', project / 'src')
    for name in ('ku.mod', 'ku.lock'):
        shutil.copyfile(src / name, project / name)
    paths = run(project, opts.stage / 'bin/ku-graph', 'src/main.ku', '--stage-interop', work).decode().splitlines()
    target = 'src/core.ku'
    require(0 < len(paths) == len(set(paths)) <= 64 and target in paths and paths[0] == 'src/main.ku', paths)
    for name in paths:
        require(name.startswith('src/') and '..' not in Path(name).parts and sha(src / name) == sha(work / name),
                ('changed staged module', name))
    order = [target, *[name for name in paths if name != target]]
    (work / 'modules.txt').write_text(''.join(name + '\n' for name in order))
    emit(work, opts.previous, 'builtinLabels', REFUSAL)
    check_emission('builtinLabels', emit(work, producer, 'builtinLabels'), require)
    print('Original driver builtinLabels plan and C emitted', sha(src / target), flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', type=Path)
    cli.add_argument('--previous', type=Path, required=True)
    cli.add_argument('--ku', type=Path, required=True)
    cli.add_argument('--tests', type=Path, default=HERE)
    cli.add_argument('--driver', type=Path, help='unmodified Stage5 driver project')
    cli.add_argument('--cc', default='clang')
    cli.add_argument('--sanitize', action='store_true')
    opts = cli.parse_args()
    for field in ('stage', 'previous', 'ku', 'tests', 'driver'):
        if getattr(opts, field):
            setattr(opts, field, getattr(opts, field).resolve(strict=True))
    sys.path.insert(0, str(opts.tests))
    from verify_finally_call import binaries, run
    from verify_int_iteration import emit
    from verify_owned_guard import REFUSED, VALID
    from verify_product_clone import require, sha
    from verify_while_checked import PROGRAM as WHILE

    producer = opts.stage / 'bin/ku-bootstrap'
    require(__debug__ and sha(opts.previous) != sha(producer), 'expected distinct producers and enabled assertions')
    print('stage0', sha(opts.ku), 'previous', sha(opts.previous), 'new', sha(producer), flush=True)
    with TemporaryDirectory(prefix='ku-flowmove-') as tmp:
        root = Path(tmp).resolve()
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for name, body in [('Filter', STABLE), ('Walk', WHILE), ('main', VALID['mixed']), ('main', VALID['counted'])]:
            src.write_text(body)
            require(emit(root, opts.previous, name) == emit(root, producer, name), ('changed existing plan or C', name))
        for label, body in NEGATIVE.items():
            src.write_text(body)
            reason = 'unavailable_linked_binding' if label == 'read after transfer' else REFUSAL
            for tool in (opts.previous, producer):
                emit(root, tool, 'Filter', reason)
        for key in ('outer-move', 'inner-unproved', 'unproved-while'):
            body, reason = REFUSED[key]
            src.write_text(body)
            for tool in (opts.previous, producer):
                emit(root, tool, 'main', reason)
        for name, body in [('Filter', LITERAL), ('Pick', DYNAMIC)]:
            src.write_text(body)
            emit(root, opts.previous, name, REFUSAL)
            check_emission(name, emit(root, producer, name), require)
        print('Ownership, progress and existing emission checks passed', flush=True)
        if opts.driver:
            driver(root, opts, producer, run, emit, require, sha)
        app = root / 'application'
        app.mkdir()
        binaries(app, opts, LITERAL + DYNAMIC + MAIN, EXPECTED)
        print('Detached Stage0 and Stage5 outputs agree, sanitizer requested:', opts.sanitize, flush=True)


if __name__ == '__main__':
    main()
