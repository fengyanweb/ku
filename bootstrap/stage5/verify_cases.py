#!/usr/bin/env python3
"""Exercise a moved Stage5 installation with fresh multi-file projects."""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


MAIN = '''import { Count as Total } from "../lib/计算 例子"
fn main() {
    println(Total(6))
    println(Total(1))
    println(Total(9))
}
'''
FLOW = '''import { Even } from "./predicate.ku"
fn Count(n: int): int {
    i = 0
    total = 0
    while (i < n) {
        if (Even(i)) { total = total + i }
        i = i + 1
    }
    return total
}
'''
EVEN = '''fn Even(n: int): bool { return n % 2 == 0 }
fn privateFunction(n: int): int { return n }
'''


def run(arguments, cwd, *, failure=None, stdout=None, stdin=None):
    result = subprocess.run(arguments, cwd=cwd, input=stdin, capture_output=True, timeout=90)
    message = result.stderr.decode('utf-8', 'replace')
    if failure is None:
        accepted = result.returncode == 0 and not message
    elif failure in ('division by zero', 'integer overflow'):
        # A sanitizer diagnostic containing the words "integer overflow"
        # must never count as a checked Ku error.
        accepted = result.returncode == 1 and message == failure + '\n'
    else:
        accepted = result.returncode in (1, 2) and failure in message
    if not accepted or (stdout is not None and stdout != result.stdout):
        raise ValueError(f'{arguments}: exit {result.returncode} stderr={message[:500]!r} '
                         f'stdout={result.stdout[:300]!r}')
    return result.stdout


def exercise(bin_dir, directory, cc, sanitize):
    launcher = bin_dir / 'ku-stage5'
    project = directory / '多文件 项目'
    source, lib = project / 'src', project / 'lib'
    source.mkdir(parents=True)
    lib.mkdir()
    entry = source / 'main.ku'
    flow = lib / '计算 例子.ku'
    even = lib / 'predicate.ku'
    entry.write_text(MAIN, encoding='utf-8')
    flow.write_text(FLOW, encoding='utf-8')
    even.write_text(EVEN, encoding='utf-8')

    def invoke(mode, *extra, **kwargs):
        return run([launcher, mode, entry, '--root', project, *extra], directory, **kwargs)

    def checked_build(name, output, error=None):
        binary = directory / name
        invoke('build', '-o', binary, '--cc', cc, stdout=b'')
        run([binary], directory, stdout=output, failure=error)
        return binary

    expected = b'6\n0\n20\n'
    invoke('check', stdout=b'')
    plan = json.loads(invoke('ir'))
    names = {r['unit']['export']['source_name'] for r in plan['providers']}
    if names != {'main', 'Count', 'Even'}:
        raise ValueError(f'expected exactly three reachable providers, got {names}')
    arithmetic = plan['operations']['lib/predicate.ku']
    if not any(item['op'] == 'binary' and item['text'] == '%' for item in arithmetic):
        raise ValueError('missing remainder instruction')
    statements = plan['operations']['lib/计算 例子.ku']
    loop, = (item for item in statements if item['op'] == 'loop.while')
    branch, = (item for item in statements if item['op'] == 'branch')
    if (loop['args'] or len(loop['regions']) != 2 or len(loop['regions'][0]) != 1 or
            branch['id'] not in loop['regions'][1] or len(branch['args']) != 1 or
            len(branch['regions']) != 2 or not branch['regions'][0] or branch['regions'][1]):
        raise ValueError('lost loop condition or branch regions')
    app = checked_build('统计', expected)
    invoke('build', '-o', app, failure='output already exists')
    run([app], directory, stdout=expected)

    def compile_emitted(name, stdout, error=None, stdin=None):
        out = directory / name
        invoke('emit-c', '-o', out, stdout=b'')
        if json.loads((out / 'link-plan.json').read_bytes()) != json.loads(invoke('ir')):
            raise ValueError('IR differs from the exact emitted units')
        flags = ['-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors']
        if sanitize:
            flags += ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
        program = out / 'program'
        run([cc, *flags, '-I', out / 'include', *sorted(out.glob('provider-*/unit.c')),
             '-o', program], directory)
        run([program], directory, stdout=stdout, failure=error, stdin=stdin)

    compile_emitted('emitted', expected)
    entry.write_text('fn main() { if (true || 1 % 0 == 0) { println(8) } else { println(99) } }\n',
                     encoding='utf-8')
    ir = json.loads(invoke('ir'))['operations']['src/main.ku']
    lazy, = (row for row in ir if row['op'] == 'short.circuit')
    if len(lazy['args']) != 1 or len(lazy['regions']) != 1 or len(lazy['regions'][0]) != 1:
        raise ValueError('short-circuit RHS was evaluated eagerly')
    checked_build('lazy', b'8\n')
    (lib / 'tags.ku').write_text("""enum Mode { Open
    Closed }
fn Select(flag: int): Mode {
    if (flag == 1) { return Mode.Open }
    return Mode.Closed
}
""", encoding='utf-8')
    entry.write_text("""import tags from "../lib/tags"
fn Decide(flag: int): int {
    found = tags.Select(flag)
    return match found {
        tags.Mode.Open => 11
        tags.Mode.Closed => 23
    }
}
fn main() {
    println(Decide(1))
    println(Decide(0))
}
""", encoding='utf-8')
    ir = json.loads(invoke('ir'))['operations']['src/main.ku']
    match, = (row for row in ir if row['op'] == 'match')
    if len(match['args']) != 1 or len(match['regions']) != 2:
        raise ValueError('invalid match regions')
    checked_build('enum-select', b'11\n23\n')
    entry.write_text('fn main() { println((0 - 7) % 3) println(7 % (0 - 3)) '
                     'println((0 - 7) / 3) }\n', encoding='utf-8')
    checked_build('signed', b'-1\n1\n-2\n')
    entry.write_text("""fn Word(found: bool): str! {
    if (!found) { fail "缺项" }
    return ok("有" + "值")
}
fn Fetch(found: bool): str! {
    try { value = Word(found)?; return ok(value) }
    catch (issue) { println(issue.message); return ok("默认") }
    finally { println("清理") }
}
fn main(): null! {
    println(Fetch(true)?)
    println(Fetch(false)?)
    return ok(null)
}
""", encoding='utf-8')
    ir = json.loads(invoke('ir'))['operations']['src/main.ku']
    protected, = (row for row in ir if row['op'] == 'try')
    if [ir[region[0] - 1]['op'] for region in protected['regions']] != ['block', 'catch', 'finally']:
        raise ValueError('incorrect protected/catch/finally regions')
    if not any(row['op'] == 'checked.unwrap' for row in ir):
        raise ValueError('lost error propagation')
    output = '清理\n有值\n缺项\n清理\n默认\n'.encode()
    checked_build('error-paths', output)
    if sanitize:
        compile_emitted('sanitized-cleanup', output)
    for op, name in (('%', 'rem'), ('/', 'div')):
        for left, right, case, message in (
            ('7', '0', 'zero', 'division by zero'),
            ('0 - 9223372036854775807 - 1', '0 - 1', 'min', 'integer overflow'),
        ):
            entry.write_text('fn main() { x = ' + left + ' y = ' + right + ' println(x ' +
                             op + ' y) }\n', encoding='utf-8')
            checked_build(f'{name}-{case}', b'', message)
            if sanitize:
                compile_emitted(f'sanitized-{name}-{case}', b'', message)
    for bad, diagnostic in (
        (MAIN.replace('Total(6)', 'Total()'), 'call_arity'),
        (MAIN.replace('Total(6)', 'Total("6")'), 'call_argument_type'),
        ('import p from "../lib/predicate"\nfn main() { println(p.privateFunction(1)) }', 'missing_export'),
        ('import "../../outside"\nfn main() {}', 'inside the project root'),
        ('import "../lib/link"\nfn main() {}', 'regular module file'),
    ):
        entry.write_text(bad, encoding='utf-8')
        if 'link' in bad:
            (lib / 'link.ku').symlink_to(even)
        invoke('check', failure=diagnostic, stdout=b'')
    entry.write_text('fn main() { println(1 % "x") }\n', encoding='utf-8')
    target = directory / 'invalid-remainder'
    invoke('build', '-o', target, failure='src/main.ku: error|bootstrap.semantics.structs|linked_binary_type',
           stdout=b'')
    if target.exists():
        raise ValueError('a rejected program left behind an output')
    entry.write_text(MAIN, encoding='utf-8')
    even.write_text('import "../src/main"\n' + EVEN, encoding='utf-8')
    invoke('check', failure='circular import', stdout=b'')
    even.write_text(EVEN, encoding='utf-8')
    invoke('check', stdout=b'')
    # These exact historical examples are also fixtures in the independent
    # generation oracle. Exercise the portable C output, including fs.read.
    examples = bin_dir.parent / 'bootstrap/stage5/core/examples'
    entry.write_bytes((examples / 'result.ku').read_bytes())
    checked_build('cleanup', b'cleanup\ncaught: name missing\n')
    entry.write_bytes((examples / 'try_read.ku').read_bytes())
    compile_emitted('read-config', b'using default config\n')
    (directory / 'missing-config.ku').write_text('已读', encoding='utf-8')
    run([directory / 'read-config/program'], directory, stdout='已读\n'.encode())
    entry.write_text("""fn main(): null! {
    prompt = input("甲：")?
    value = input()?
    answer = input(prompt)?
    println(value)
    println(answer)
    return ok(null)
}
""", encoding='utf-8')
    providers = [record['unit'].get('builtin') for record in json.loads(invoke('ir'))['providers']]
    inputs = sorted(node for path, node in filter(None, providers) if path == 'std/input.ku')
    if inputs != [6, 7]:
        raise ValueError(f'unexpected input providers: {inputs}')
    payload = '乙：\r\n\n测试\n'.encode()
    response = '甲：乙：\n测试\n'.encode()
    compile_emitted('stdin-linked', response, stdin=payload)
    invoke('build', '-o', directory / 'stdin-app', '--cc', cc, stdout=b'')
    run([directory / 'stdin-app'], directory, stdin=payload, stdout=response)
    run([directory / 'stdin-app'], directory, stdin=b'', stdout='甲：'.encode(), failure='input ended')
    entry.write_text('fn main(): null! { x = input(123)? println(x) return ok(null) }\n', encoding='utf-8')
    invoke('build', '-o', directory / 'bad-input', failure='linked_argument_type')
    return {'status': 'passed', 'linked': sorted(names), 'stdout': expected.decode(),
            'sanitized_emitted': sanitize, 'regions': ['if', 'while', 'short.circuit', 'match', 'try.catch.finally'],
            'rejected': ['arity', 'type', 'private', 'escape', 'link', 'cycle', 'invalid-remainder'],
            'arithmetic': ['signed', 'modulo zero', 'modulo overflow', 'division zero', 'division overflow']}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('install', type=Path)
    parser.add_argument('--cc', default=os.environ.get('CC', 'cc'))
    parser.add_argument('--sanitizers', action='store_true')
    args = parser.parse_args()
    root = args.install.resolve(strict=True)
    records = json.loads((root / 'sha256.json').read_bytes())
    for file, expected in records.items():
        path = root / file
        if path.resolve() != path or not path.is_relative_to(root) or sha256(path.read_bytes()).hexdigest() != expected:
            raise ValueError(f'package hash mismatch: {file}')
    with tempfile.TemporaryDirectory(prefix='ku-stage5-check-') as tmp:
        result = exercise(root / 'bin', Path(tmp).resolve(), args.cc, args.sanitizers)
    print(json.dumps({**result, 'compiler_sha256': records['bin/ku-bootstrap']}, ensure_ascii=False))


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        sys.exit(f'stage5 test: {error}')
