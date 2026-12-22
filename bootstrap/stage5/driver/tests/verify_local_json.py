"""Exercise checked JSON string extraction in the independent Ku compiler."""
import argparse
import json
from pathlib import Path
import tempfile
from verify_slice import run, source


def program(raw, tail='println(s)', before='', module=''):
    return source(before + ' data=json.parse(' + json.dumps(raw) + ')? s=data.as_str()? ' + tail, module)


GOOD = {
    'plain': (program('"123"'), '123\n', ''),
    'empty': (program('""', 'println(s.byte_len())'), '0\n', ''),
    'contains-nul': (program(r'"\u0000"', 'println(s.byte_len()) println("abc".contains(s))'), '1\nfalse\n', ''),
    'embedded-nul': (program(r'"ab\u0000cd"', 'println(s.byte_len()) println(s.contains("cd"))'), '5\ntrue\n', ''),
    'upper': (program(r'"\u0041\u0042"', before='label="prefix" println(label)', module='import "std.json"'),
              'prefix\nAB\n', ''),
    'edge': (program('"' + 'x' * 64 + '"'), 'x' * 64 + '\n', ''),
    'move': (program('"a"', 'other=s println(other)'), 'a\n', ''),
    'failure': (program('"err"', 'fail s').replace('fail s return ok(null)', 'fail s'), '', 'err\n'),
}
BAD = {
    'after-move': program('"text"', 'next=s println(s) println(next)'),
    'value-after-use': program('"text"', 'println(data.as_str()?)'),
    'not-json': program('"abc"', before='json=7'),
    'plain-function': 'fn main():null{v=json.parse("\\"x\\"")? s=v.as_str()? println(s) return null}\n',
}


def check(work, tools, ku, cc):
    stage = tools / 'ku-stage5'
    for name, text in BAD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        run(root, ku, 'check', app, reject=True)
        run(root, stage, 'build', app, '-o', root / 'invalid', reject=True)
        if (root / 'invalid').exists():
            raise AssertionError(name)
        print('rejected', name, flush=True)
    for name, (text, output, error) in GOOD.items():
        root = work / name
        root.mkdir()
        app = root / 'main.ku'
        app.write_text(text, encoding='utf-8')
        portable = root / 'c'
        print('case', name, flush=True)
        run(root, ku, 'build', app, '--offline', '--release', '-o', root / 'reference')
        run(root, stage, 'build', app, '-o', root / 'independent')
        run(root, stage, 'emit-c', app, '-o', portable)
        run(root, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', portable / 'include',
            *sorted(portable.glob('provider-*/unit.c')), '-o', root / 'sanitized')
        app.unlink()
        for target in ('reference', 'independent', 'sanitized'):
            run(work, root / target, output=output, error=error)
        print('matched', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-json-') as tmp:
        check(Path(tmp).resolve(), args.stage.resolve() / 'bin', args.ku.resolve(), args.cc)
