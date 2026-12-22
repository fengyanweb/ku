#!/usr/bin/env python3
"""Probe the linked producer directly. With --stage and --ku also run detached native oracles."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile


def entry(body):
    return 'fn main():null! {\n' + body + '\n    return ok(null)\n}\n'


def strings(body, source='headers.clone()', before=''):
    return 'import { cli } from "std"\n' + entry(
        '    headers = cli.args()?\n' + before + '    for header in ' + source
        + ' {\n' + body + '\n    }\n    println(headers.len())')


SKIP = '''        saved = header.clone()
        if (saved == "skip") continue
        println(saved)'''
VECTORS = [(), ('skip',), ('skip', 'a', 'skip', '雪', '', 'skip', 'b'), ('skip',) * 64]
RECORDS = '''struct Row { name: str }
''' + entry('''    rows: [Row] = [Row {name:"skip"}, Row {name:"ok"}]
    for row in rows {
        saved = row.name.clone()
        if (saved == "skip") { continue }
        println(saved)
    }
    println(rows.len())''')
VALID = {
    'clone': strings(SKIP),
    'named': strings(SKIP, 'headers'),
    'moved': strings(SKIP.replace('header.clone()', 'header')),
    'records': RECORDS,
    'counted': entry('    for i in 3 { if (i == 1) continue\n        println(i) }'),
}
# These positive fixtures also exercise full and partial scope exit, with
# the original source still usable after the loop.
VALID.update({
    'break': strings('        if (header == "skip") break'),
    'unconditional': strings('        continue'),
    'compound': strings('        if (true) { println(header) continue }'),
    'nested': strings('        if (true) { if (true) continue }'),
    'else': strings('        if (true) { continue } else { println(header) }'),
    'int-array': entry('    xs: [int] = [1, 2]\n    for i in xs { if (i == 1) continue }'),
    'mixed': strings('        held = header.clone()\n        if (held == "skip") continue\n'
                     '        if (held == "雪") break\n        println(held)'),
})
UNSUPPORTED = 'unsupported_linked_statement'
REFUSED = {
    'not-bool': (strings('        if (1) continue'), 'linked_guard_type'),
    'outer-move': (strings('        taken = outside\n        if (true) continue\n        println(taken)',
                           before='    outside = "live".clone()\n'), 'linked_control_move'),
    'unproved-while': (entry('    active = true\n    while (active) { if (active) continue }'),
                       'linked_loop_jump'),
    'outside': (entry('    continue'), UNSUPPORTED),
    'inner-unproved': (strings('        active = true\n        while (active) { if (active) continue }'),
                       'linked_loop_jump'),
}


def run(cwd, *cmd, error=None, timeout=60):
    result = subprocess.run(cmd, cwd=cwd, capture_output=True, stdin=subprocess.DEVNULL, timeout=timeout)
    if error is None:
        accepted = result.returncode == 0 and not result.stderr
    else:
        accepted = result.returncode == 1 and not result.stdout and error.encode() in result.stderr
    if not accepted:
        raise RuntimeError((cmd, error, result.returncode, result.stdout[:250], result.stderr[:500]))
    return result.stdout


def check_c(name, code):
    # A skip must enter the native for increment, never the tail of the loop.
    if name in ('break', 'unconditional', 'compound', 'nested', 'else', 'int-array', 'mixed'):
        for jump in (['break;', 'continue;'] if name == 'mixed' else
                     ['break;' if name == 'break' else 'continue;']):
            if jump not in code or 'for (size_t ' not in code:
                raise ValueError((name, 'missing terminating loop edge', jump))
        return
    if name == 'counted':
        if 'continue;' not in code:
            raise ValueError('lost integer count continue')
        return
    match = re.search(r'for \(size_t i(\d+_(?:strings|records)) = 0; i\1 < (\w+)\.len; \+\+i\1\) \{', code)
    if not match:
        raise ValueError(f'{name}: missing private snapshot and C increment')
    tag, owner = match.groups()
    current = 't' + tag
    slot = f'{owner}.data[i{tag}]'
    body = code[match.end():]
    head, jump, tail = body.partition('continue;')
    if (not jump or f'{current} = {slot};' not in head
            or not re.search(re.escape(slot) + r' = \(\w+\)\{0\};', head)):
        raise ValueError(f'{name}: missing element transfer and clearing')
    guard = head.rsplit('if ((bool)(', 1)
    if len(guard) != 2 or f'&{owner})' in guard[1]:
        raise ValueError(f'{name}: private snapshot released before back edge')
    drops = re.findall(r'ku_projection_string_drop\(&([\w.]+)\);', guard[1])
    if not drops or not re.fullmatch(r'l\d+', drops[0]):
        raise ValueError(f'{name}: missing inner owner drop on skip')
    if name != 'records':
        expected = drops[:1] if name == 'moved' else [drops[0], current]
        if drops != expected or f'ku_managed_source_drop(&{owner});' not in tail:
            raise ValueError(f'{name}: wrong string ownership on skip {drops}')
    elif current not in guard[1]:
        raise ValueError('record element missing from guard drops')


def native(root, name, stage, ku, cc):
    entrypoint = root / 'main.ku'
    run(root, ku, 'build', '--release', '--offline', entrypoint, '-o', root / 'reference', timeout=120)
    emitted = root / 'emitted'
    run(root, stage / 'bin/ku-stage5', 'emit-c', entrypoint, '-o', emitted, timeout=120)
    plan = json.loads((emitted / 'link-plan.json').read_bytes())
    if plan['providers'][0]['unit']['mode'] != 'linked-null':
        raise ValueError(f'{name}: unexpected provider path')
    run(root, cc, '-std=c11', '-O1', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emitted / 'include',
        *sorted(emitted.glob('provider-*/unit.c')), '-o', root / 'checked', timeout=120)
    entrypoint.unlink()
    fixed = {'int-array': b'', 'records': b'ok\n2\n', 'counted': b'0\n2\n'}
    for args in [()] if name in fixed else VECTORS:
        lines = []
        for item in args:
            if name == 'break' and item == 'skip' or name == 'mixed' and item == '雪':
                break
            if name == 'compound' or name == 'mixed' and item != 'skip':
                lines.append(item)
            if name in ('clone', 'moved', 'named') and item != 'skip':
                lines.append(item)
        lines.append(str(len(args)))
        expected = fixed.get(name, ('\n'.join(lines) + '\n').encode())
        for product in ('reference', 'checked'):
            if run(root.parent, root / product, *args, timeout=10) != expected:
                raise ValueError((name, product, args, expected))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('core', type=Path, help='candidate ku-bootstrap executable')
    parser.add_argument('--previous', type=Path, help='verify the original rejection on the clone case')
    parser.add_argument('--stage', type=Path, help='installed Stage5 root for sanitizer execution')
    parser.add_argument('--ku', type=Path, help='Stage0 native reference, required with --stage')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--only', choices=tuple(VALID) + tuple(REFUSED))
    args = parser.parse_args()
    core = args.core.resolve(strict=True)
    if bool(args.stage) != bool(args.ku):
        parser.error('--stage and --ku must be specified together')
    if args.stage:
        stage = args.stage.resolve(strict=True)
        if (stage / 'bin/ku-bootstrap').read_bytes() != core.read_bytes():
            parser.error('the requested Stage5 installation has a different core')
    with tempfile.TemporaryDirectory(prefix='ku-owned-guard-') as temp:
        for name in [args.only] if args.only else [*VALID, *REFUSED]:
            source, error = REFUSED[name] if name in REFUSED else (VALID[name], None)
            root = Path(temp).resolve() / name
            root.mkdir()
            (root / 'modules.txt').write_bytes(b'main.ku\n')
            (root / 'main.ku').write_bytes(source.encode())
            if args.previous and name == 'clone':
                run(root, args.previous.resolve(strict=True), 'emit-unit-plan',
                    'modules.txt', 'main', error=UNSUPPORTED)
            plan = run(root, core, 'emit-unit-plan', 'modules.txt', 'main', error=error)
            code = run(root, core, 'emit-unit', 'modules.txt', 'main', error=error)
            if not error:
                if json.loads(plan)['mode'] != 'linked-null':
                    raise ValueError(f'{name}: wrong export mode')
                check_c(name, code.decode())
                if args.stage:
                    native(root, name, stage, args.ku.resolve(strict=True), args.cc)
            print(name, error or ('native sanitizers' if args.stage else 'plan and C'), flush=True)


if __name__ == '__main__':
    main()
