#!/usr/bin/env python3
"""Check ku-graph lexical pages and staged C metadata without invoking a compiler."""
import argparse
import json
from pathlib import Path
import re
import runpy
import subprocess
import tempfile


PAGE = 4095  # One of the 4096 slots is reserved for the page sentinel.
IMPORT = 'import { Value as Read } from "./dep.ku"\n'
MAIN = IMPORT + 'fn main() { println(Read()) }\n'
DEP = 'fn Value():int { return 1 }\n'


def padding(count):
    # Six tokens for fn pad() {}, three per assignment, four per print.
    prints = (count - 6) % 3
    assignments = (count - 6 - prints * 4) // 3
    if assignments < 1:
        raise ValueError("padding must include at least one assignment")
    return ('/* 分页 */\r\nfn pad() {\n' + 'n=0\n' * assignments
            + 'println(0)\n' * prints + '}\n')


def snapshot(root):
    return {p.relative_to(root).as_posix(): p.read_bytes()
            for p in root.rglob('*') if p.is_file()}


def scan(graph, root, modules, error=None):
    stage = root.parent / (root.name + '-stage')
    stage.mkdir()
    before = snapshot(root)
    result = subprocess.run([graph, modules[0], '--stage', stage], cwd=root,
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
    if snapshot(root) != before:
        raise ValueError(f'{root.name}: modified input')
    if error is not None:
        if (result.returncode != 1 or result.stdout or result.stderr != (error + '\n').encode()
                or any(stage.iterdir())):
            raise ValueError(f'{root.name}: expected clean rejection {error!r}, got {result}')
        return
    expected = ''.join(name + '\n' for name in modules).encode()
    if result.returncode or result.stderr or result.stdout != expected:
        raise ValueError(f'{root.name}: expected {expected!r}, got {result}')
    for name in modules:
        if (stage / name).read_bytes() != before[name]:
            raise ValueError(f'{root.name}: staged bytes changed for {name}')
    return stage


def check_modules(graph, tmp):
    def case(name, source, error=None):
        root = tmp / name
        root.mkdir()
        (root / 'main.ku').write_bytes(source.encode())
        (root / 'dep.ku').write_bytes(DEP.encode())
        scan(graph, root, ['main.ku', 'dep.ku'], 'main.ku: ' + error if error else None)

    # Import, LBrace and Value fit. The alias and path must come from page two.
    case('split-import', padding(PAGE - 3) + MAIN)
    # Keep the opening brace on page one, well outside the import lookahead.
    case('depth', padding(PAGE + 1)[:-2] + IMPORT + '}\n', 'imports must be top-level')
    prefix = padding(PAGE).rstrip('\n') + '/*雪🙂*/ '
    line = 1 + prefix.count('\n')
    column = 1 + len(prefix.rsplit('\n', 1)[1])
    case('utf8', prefix + '@', f"{line}:{column}@{len(prefix.encode())}: unexpected character '@'")
    case('literal', padding(PAGE) + '"' + 'x' * 4097 + '"',
         'stage-1 string literals accept at most 4096 decoded characters')
    # A large comment exercises the module size guard independently of token count.
    large = '//' + '雪' * 33000 + '\n' + MAIN
    case('large', large)
    exact = large + ' ' * (131072 - len(large.encode()))
    case('exact-bytes', exact)
    case('over-bytes', exact + ' ', 'graph lexer accepts at most 131072 UTF-8 bytes')


def check_adapters(graph, tmp, fixtures):
    def case(name, fixture, host, error=None):
        root = tmp / name
        fixtures['prepare'](root, {**fixture, 'host.ku': host})
        stage = scan(graph, root, ['src/main.ku', 'src/host.ku'], error)
        if error is not None:
            return
        for item in ('host.h', 'host.c'):
            if (stage / '.ku-interop' / item).read_bytes() != fixture[item].encode():
                raise ValueError(f'{name}: changed native input {item}')
        record = json.loads((stage / '.ku-interop.json').read_bytes())
        # Independent byte oracle. Consume the comma before an operand, never
        # the operand itself or the closing parenthesis of a nullary call.
        pattern = rb'(__ku_interop_\w+)\("self","(\w+)",?'
        edits = [dict(primitive=m[1].decode(), api=m[2].decode(), start=m.start(), end=m.end())
                 for m in re.finditer(pattern, host.encode())]
        if (not edits or record['edits'] != edits or record['module'] != 'src/host.ku'
                or record['header'] != 'host.h' or record['files'] != ['host.c']
                or [op['api'] for op in record['ops']] != [edit['api'] for edit in edits]
                or record['helper'] != 'ku_boot_c_1_'):
            raise ValueError(f'{name}: wrong C binding metadata {record}')

    # BASE has nine tokens before the primitive. End page one at "self".
    base = fixtures['BASE']
    host = padding(PAGE - 9 - 3) + base['host.ku'] + 'fn ku_boot_c_Value() {}\n'
    case('route', base, host)
    case('bad-export', base, host.replace('"Value"', '"Missing"'),
         'undeclared local C export Missing')
    # ABI starts with twelve tokens before Small's primitive. Put its final
    # comma at token 4095 so the sixth lookahead token is on page two.
    abi = fixtures['ABI']
    host = padding(PAGE - 12 - 6) + abi['host.ku'] + 'fn ku_boot_c_Small() {}\n'
    case('operand', abi, host)
    case('empty-operand', abi, host.replace('"Small",n)', '"Small",)'),
         'empty C operation argument')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--graph', type=Path, required=True, help='ku-graph executable')
    parser.add_argument('--stage5', type=Path, default=Path(__file__).resolve().parent,
                        help='bootstrap/stage5 source directory containing driver/tests')
    args = parser.parse_args()
    graph = args.graph.resolve(strict=True)
    fixtures = runpy.run_path(str(args.stage5 / 'driver/tests/verify_interop.py'))
    with tempfile.TemporaryDirectory(prefix='ku-graph-pages-') as scratch:
        tmp = Path(scratch).resolve()
        check_modules(graph, tmp)
        check_adapters(graph, tmp, fixtures)
    print('verified 7 graph page cases and 4 staged C adapter cases')


if __name__ == '__main__':
    main()
