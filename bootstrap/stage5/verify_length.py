#!/usr/bin/env python3
"""Validate terminal length scans and the unmodified kit/path source."""
from argparse import ArgumentParser
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import subprocess


BASE = '''import { cli } from "std"
fn main(): null! {
    args = cli.args()?
    n = 0
    if (args.len() >= 3) n = 3
    end = "end"
    while (n <= args.len()) {
        if (n < args.len()) { println(args[n]) } else { println(end) }
        n += 1
    }
    return ok(null)
}
'''
VALID = {
    'guarded-start': BASE,
    'ordinary-start': BASE.replace('    if (args.len() >= 3) n = 3\n', ''),
}
STEP = 'n += 1'
CHECK = 'if (n < args.len()) { println(args[n]) } else { println(end) }'
BAD = {
    'changing-source': (BASE.replace(CHECK, 'args = args.push("extra")'), b'linked_loop_bound_write'),
    'nested-reset': (BASE.replace(CHECK, 'if (n == 1) n = 0'), b'linked_loop_cursor_write'),
    'wrong-stride': (BASE.replace(STEP, 'n += 2'), b'unsupported_linked_loop'),
    'wrong-variable': (BASE.replace(STEP, 'm = n + 1'), b'unsupported_linked_loop'),
    'negative': (BASE.replace(STEP, 'n -= 1'), b'unsupported_linked_loop'),
    'no-step': (BASE.replace(STEP, 'println(n)'), b'unsupported_linked_loop'),
    'skip-step': (BASE.replace(CHECK, 'if (n == 1) continue'), b'unsupported_linked_statement'),
    'inclusive-int': (BASE.replace('n <= args.len()', 'n <= 12'), b'unsupported_linked_loop'),
}
ENTRY = '''import { cli, fs } from "std"
import { NormalizePath } from "./path.ku"

fn main(): null! {
    args = cli.args()?
    path = fs.read(args[0].clone())?
    normalized = NormalizePath(path, args[1] == "win")?
    println(normalized)
    return ok(null)
}
'''
GOOD = [
    ('posix', '', '.'),
    ('posix', 'abc', 'abc'),
    ('posix', '中文/空 格//../final', '中文/final'),
    ('posix', r'a\b', r'a\b'),
    ('posix', 'a//./b/..', 'a'),
    ('posix', '/../../', '/'),
    ('posix', '//share//folder', '//share/folder'),
    ('posix', '///share//folder', '/share/folder'),
    ('posix', '../../../here', '../../../here'),
    ('win', 'C:/', 'C:\\'),
    ('win', r'C:\a\b\..\file', r'C:\a\file'),
    ('win', 'C:/../a/../../b', r'C:\b'),
    ('win', r'..\.\folder\file', r'..\folder\file'),
    ('win', r'\\server\share', r'\\server\share'),
    ('win', '//服务器/share/../child', '\\\\服务器\\share\\child'),
    ('win', '//s/t/a/./../..', r'\\s\t'),
]
FAILURES = [
    ('posix', 'abc\x00tail', 'NUL in path'),
    ('posix', 'x' * 32769, 'path exceeds 32768 UTF-8 bytes'),
    ('win', 'C:', 'expected an absolute drive path'),
    ('win', 'C:folder', 'expected an absolute drive path'),
    ('win', '/root', 'expected a drive or UNC share'),
    ('win', '//server', 'missing UNC share'),
    ('win', '//server/', 'invalid UNC share or device path'),
    ('win', '//?/device', 'invalid UNC share or device path'),
    ('win', '//server/../file', 'invalid UNC share or device path'),
    ('win', 'a/b:c', 'unexpected colon in Windows path'),
]


def invoke(folder, *args, denied=False):
    p = subprocess.run(args, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if p.returncode != int(denied) or (denied and (p.stdout or not p.stderr)) or (not denied and p.stderr):
        raise AssertionError((args, p.returncode, p.stdout[:240], p.stderr[:500]))
    return p.stderr if denied else p.stdout


def emit(folder, compiler, denied):
    return tuple(invoke(folder, compiler, op, 'modules.txt', 'main', denied=denied)
                 for op in ('emit-unit-plan', 'emit-unit'))


def check_core(root, core, previous):
    project = root / 'core'
    project.mkdir()
    source = project / 'main.ku'
    (project / 'modules.txt').write_bytes(b'main.ku\n')
    source.write_text(BASE.replace('n <= args', 'n < args'), encoding='utf8')
    if emit(project, core, False) != emit(project, previous, False):
        raise AssertionError('unchanged half-open scan changed emitted C or plan')
    for name, body in VALID.items():
        source.write_text(body, encoding='utf8')
        for error in emit(project, previous, True):
            if b'unsupported_linked_loop' not in error:
                raise AssertionError((name, 'original rejection', error))
        plan, code = emit(project, core, False)
        if json.loads(plan)['mode'] != 'linked-null' or b' <= ' not in code or b'while (true)' not in code:
            raise AssertionError((name, 'expected direct inclusive comparison'))
    for name, (body, category) in BAD.items():
        source.write_text(body, encoding='utf8')
        for error in emit(project, core, True):
            if category not in error:
                raise AssertionError((name, category, error[:512]))
    print('PASS inclusive loops', len(VALID), 'positive', len(BAD), 'negative and unchanged half-open control', flush=True)


def check_path(root, stage, ku, source):
    folder = root / 'application'
    folder.mkdir()
    app = folder / 'main.ku'
    app.write_text(ENTRY, encoding='utf8')
    (folder / 'path.ku').write_bytes(source.read_bytes())
    oracle = root / 'native'
    independent = root / 'independent'
    invoke(folder, ku, 'build', '--release', '--offline', app, '-o', oracle)
    invoke(folder, stage / 'bin/ku-stage5', 'build', app, '-o', independent)
    test_input = root / 'path input'
    for mode, path, expected in GOOD:
        test_input.write_bytes(path.encode('utf8'))
        for binary in (oracle, independent):
            output = invoke(root, binary, test_input, mode)
            if output != (expected + '\n').encode('utf8'):
                raise AssertionError((binary, mode, path, output, expected))
    for mode, path, expected in FAILURES:
        test_input.write_bytes(path.encode('utf8'))
        for binary in (oracle, independent):
            error = invoke(root, binary, test_input, mode, denied=True)
            if expected.encode() not in error:
                raise AssertionError((binary, mode, path[:128], error[:512], expected))
    print('PASS kit/path', len(GOOD), 'valid', len(FAILURES), 'rejected')


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('core', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--stage', type=Path)
    parser.add_argument('--ku', type=Path)
    parser.add_argument('--path', type=Path, help='original apps/kit/src/path.ku')
    args = parser.parse_args()
    if len({bool(args.stage), bool(args.ku), bool(args.path)}) != 1:
        parser.error('use --stage, --ku and --path together')
    core = args.core.resolve(strict=True)
    old = args.previous.resolve(strict=True)
    with TemporaryDirectory(prefix='ku-length-') as folder:
        root = Path(folder).resolve()
        check_core(root, core, old)
        if args.stage:
            stage = args.stage.resolve(strict=True)
            if core.read_bytes() != (stage / 'bin/ku-bootstrap').read_bytes():
                raise ValueError('stage installation differs from tested core')
            check_path(root, stage, args.ku.resolve(strict=True), args.path.resolve(strict=True))


if __name__ == '__main__':
    main()
