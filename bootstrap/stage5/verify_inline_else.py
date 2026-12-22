"""Verify inline then / compound else with ku-bootstrap and optionally ku-flow.

Use verify_inline_else.py CORE [--flow KU_FLOW] or verify_inline_else.py STAGE5_DIR.
This is a parser/IR check. It does not execute or link the submitted programs.
"""
from argparse import ArgumentParser
import json
from pathlib import Path
from subprocess import DEVNULL, run
from tempfile import TemporaryDirectory


# Unchanged branch from driver/src/interop.ku, inside a small standalone loop.
ARM = """        if (!skipping) rewritten += ch
        else if (offset==ends[j]) {
            j += 1
            skipping = false
        }"""
INTEROP = """fn main() {
    ends: [int] = [1]
    rewritten = ""
    offset = 0
    j = 0
    skipping = true
    for ch in "xy".chars() {
        offset += ch.byte_len()
""" + ARM + """
    }
    println(rewritten)
}
"""
CHAINS = {
    'compound': 'if (false) println(1)\nelse if (true) {println(2)} else {println(3)}',
    'single': 'if (false) println(1); else if (true) println(2) else println(3);',
    'mixed': 'if (false) {println(1)} else if (true) println(2) else {println(3)}',
    'block': 'if (false) println(1)\nelse {println(2) println(3)}',
}
VALID = {
    'interop': INTEROP,
    'empty': 'fn main(){ if (true) println(1) else {} println(2) }',
    'simple': 'fn main(){ if (true) println(1) else println(2) }',
    'return': ('fn Choose(n:int):int { if (n>0) return 1\nelse if(n<0){return 2} else return 3 }'
               '\nfn main(){println(Choose(0))}'),
}
INVALID = {
    'orphan': 'else if (true) {println(1)}',
    'orphan-block': 'else {println(1)}',
    'duplicate': 'if (true) println(1) else {} else println(2)',
    'duplicate-nested': 'if (true) println(1) else if (true) {} else {} else {}',
    'separated': 'if (true) println(1)\nprintln(2)\nelse {}',
    'missing-then': 'if (true) else {}',
    'missing-alternate': 'if (false) println(1) else',
    'missing-inner-arm': 'if (false) println(1) else if (true) else {}',
    'bad-control': 'if (true) println(1) else while (false) {}',
    'dangling': 'if (true) if (false) println(1) else {}',
    'while': 'while (false) println(1) else if (true) {}',
    'for': 'for n in 2 println(n) else {}',
}


def main_source(body):
    return 'fn main() {\n// 分支\n' + body + '\n}\n'


def cases():
    for name, source in VALID.items():
        yield name, source, None
    for name, chain in CHAINS.items():
        yield name, main_source(chain + '\nprintln(4)'), None
    for name, body in INVALID.items():
        yield name, main_source(body), 'parser'
    for n in (32, 33):
        chain = ' else '.join(['if (false) println(0)'] * n) + ' else {println(1)}'
        yield f'depth-{n}', main_source(chain), 'statement_depth_exceeded' if n > 32 else None
    for n in (128, 129):
        # The chained If contains five statements. The sibling is the sixth.
        # Counting only one arm of the inner If would accept 129 statements.
        body = 'x = 0\n' * (n - 6) + CHAINS['single'] + '\nprintln(4)'
        yield f'count-{n}', main_source(body), 'statement_limit' if n > 128 else None


def invoke(root, name, error, *argv, message=b''):
    result = run(argv, cwd=root, stdin=DEVNULL, capture_output=True, timeout=60)
    valid = result.returncode == 0 and not result.stderr
    if error:
        prefix = b'error|bootstrap.parser.stage3|'
        if error != 'parser':
            prefix += error.encode('ascii') + b'|'
        valid = (result.returncode == 1 and prefix in result.stderr and
                 message in result.stderr and not result.stdout)
    if not valid:
        raise RuntimeError((name, argv, error, result.returncode, result.stderr[:500], result.stdout[:160]))
    return result.stdout


def check_regions(name, source, mode, rows):
    # Regions contain statement roots. Inspect both the nested arm and the
    # following sibling, including byte offsets after a multibyte comment.
    branches = sorted((r for r in rows if r['op'] == 'branch'), key=lambda r: r['span'][0])
    function, = (r for r in rows if r['op'] == 'function')
    a, b, c, d = (r['id'] for r in rows if r['op'] == 'discard')
    outer = branches[0]
    if function['regions'] != [[outer['id'], d]]:
        raise ValueError((name, mode, 'sibling escaped or swallowed', function))
    if name == 'block':
        if len(branches) != 1 or outer['regions'] != [[a], [b, c]]:
            raise ValueError((name, mode, 'wrong block', branches))
    else:
        _, inner = branches
        if outer['regions'] != [[a], [inner['id']]] or inner['regions'] != [[b], [c]]:
            raise ValueError((name, mode, 'wrong branch ownership', branches))
    data = source.encode('utf8')
    end = data.index(b'\nprintln(4)')
    # Only the declared reader synthesizes a brace at the final semicolon.
    if mode == 'linked' and data[end-1:end] == b';':
        end -= 1
    for row, guard in zip(branches, (b'if (false)', b'if (true)')):
        if row['span'] != [data.index(guard), end]:
            raise ValueError((name, mode, 'wrong branch span', row, end))


def verify(core, flow=None, previous=None, interop=None):
    if interop and interop.read_bytes().count(ARM.encode('utf8')) != 1:
        raise ValueError('interop fixture no longer matches the original arm')
    with TemporaryDirectory() as td:
        root = Path(td).resolve()
        (root / 'modules.txt').write_bytes(b'module.ku\n')
        for name, source, error in cases():
            (root / 'module.ku').write_bytes(source.encode('utf8'))
            if name == 'interop' and previous:
                invoke(root, name, 'unsupported_statement', previous, 'check-project', 'modules.txt',
                       message=b'|expected one simple statement after else|')
            invoke(root, name, error, core, 'check-project', 'modules.txt')
            if flow:
                # Declared mode may insert synthetic braces. Always check the
                # unmodified linked stream first, including the rejection cases.
                for mode in (('linked',) if error else ('linked', 'declared')):
                    (root / 'mode').write_bytes(mode.encode('ascii'))
                    output = invoke(root, name + '/' + mode, error, flow)
                    if name in CHAINS:
                        check_regions(name, source, mode, [json.loads(line) for line in output.splitlines()])
            print('verified', name, error or 'accepted', flush=True)


def verify_reader(directory):
    verify(directory / 'ku-bootstrap', directory / 'ku-flow')


if __name__ == '__main__':
    p = ArgumentParser(description=__doc__)
    p.add_argument('core', type=Path, help='ku-bootstrap executable or stage5 directory')
    p.add_argument('--flow', type=Path)
    p.add_argument('--previous', type=Path, help='previous ku-bootstrap for the original rejection')
    p.add_argument('--interop', type=Path, help='original driver/src/interop.ku for byte comparison')
    args = p.parse_args()
    reader = args.core.resolve(strict=True)
    flow = args.flow
    if reader.is_dir():
        flow = flow or reader / 'bin/ku-flow'
        reader = reader / 'bin/ku-bootstrap'
    verify(reader, flow and flow.resolve(strict=True),
           args.previous and args.previous.resolve(strict=True), args.interop)
