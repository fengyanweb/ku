"""Cross-check ordered, lazy object patterns against the installed Stage0 CLI."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_object_growth import run


def source(body, helper=''):
    return (helper + '\nfn main(){' + body + '}\n').encode()


MARK = 'fn mark(n:int):int { println(n) return n+1 }'


def cases(fixtures):
    yield 'object', (fixtures / 'examples/object.ku').read_bytes(), b'Ku\nKu\nnull\nKu\n1\nfallback\nHangzhou\n'
    yield 'order', source('o={a:1,z:9} {a:head,b=mark(head),c=mark(b),...tail}=o '
                          'println(c) println(tail.z)', MARK), b'1\n2\n3\n9\n'
    yield 'presence', source('o={a:false,b:null,z:0} {a=true,b=42,z=5}=o '
                             'println(a) println(b) println(z)'), b'false\nnull\n0\n'
    yield 'skip-owner', source('s="keep" o={x:"found"} {x=s}=o println(x) println(s)'), b'found\nkeep\n'
    yield 'discard', source('o={a:1,b:2} {a:_,c:_=mark(4),..._}=o println(6)', MARK), b'4\n6\n'
    yield 'skip-error', source('zero=0 o={x:7,y:3} {x=6%zero,...rest}=o '
                               'println(x) println(rest.y)'), b'7\n3\n'
    yield 'get-or', source('o={x:2} {x=mark(5)}=o.clone() println(x) '
                           'println(str(o.get_or("x",mark(7))))', MARK), b'2\n7\n2\n'
    yield 'take-source', source('o={x:4} {x,y=2}=o println(o.x)'), None
    yield 'take-default', source('s="gone" o={x:1} {other=s}=o println(s)'), None
    yield 'discard-move', source('s="gone" o={x:1} {other:_=s}=o println(s)'), None
    yield 'required', source('o={x:1} {x,y,z=2}=o println(x)'), None
    yield 'duplicate', source('o={x:1} {a=3,a:b=4}=o println(b)'), None
    yield 'out-of-order', source('o={x:1} {a=b,b=3}=o println(a)'), None


def verify(root, stage, ku, cc, name, code, expected):
    entry = root / 'main.ku'
    entry.write_bytes(code)
    app = root / 'program'
    if expected is None:
        run(root, ku, 'check', entry, expected=1)
        run(root, stage, 'check', entry, expected=1)
        run(root, stage, 'build', entry, '-o', app, expected=1)
        if app.exists():
            raise AssertionError((name, 'rejected program was published'))
        return
    reference = run(root, ku, 'run', entry)
    if reference != expected:
        raise AssertionError((name, 'unexpected reference', reference, expected))
    run(root, stage, 'check', entry)
    run(root, stage, 'build', entry, '--cc', cc, '-o', app)
    out = root / 'out'
    run(root, stage, 'emit-c', entry, '-o', out)
    plan = json.loads((out / 'link-plan.json').read_text(encoding='utf-8'))
    if name == 'object' and not plan.get('product_types'):
        raise AssertionError('the original example did not exercise product lowering')
    if (out / 'include/objects.h').exists():
        raise AssertionError((name, 'unexpected dynamic dictionary storage'))
    sanitized = root / 'sanitized'
    run(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
        *sorted(out.glob('provider-*/unit.c')), '-o', sanitized)
    entry.unlink()
    detached = root / '搬移 目录'
    detached.mkdir()
    for program in (app, sanitized):
        if run(detached, program.rename(detached / program.name)) != reference:
            raise AssertionError((name, program.name, 'result differs'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--fixtures', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    for label, text, answer in cases(args.fixtures.resolve()):
        with tempfile.TemporaryDirectory() as tmp:
            verify(Path(tmp), args.stage.resolve() / 'bin/ku-stage5',
                   args.ku.resolve(), args.cc, label, text, answer)
        print('matched' if answer is not None else 'rejected', label, flush=True)
