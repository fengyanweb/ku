#!/usr/bin/env python3
"""Compare the owned array result from fs.read_dir after relocation and in portable C."""
import argparse
import errno
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ENTRY = '''import { List } from "./list.ku"
fn main(): null! {
    first = List()?
    second = List()?
    println(first.len())
    println(second.len())
    if (first.len() > 0) {
        println(first[0])
        println(second[second.len() - 1])
    }
    return ok(null)
}
'''
HELPER = '''import { fs } from "std"
fn List(): [str]! {
    path = "目录"
    files = fs.read_dir(path)?
    return ok(files)
}
'''


def run(command, cwd, status=0):
    result = subprocess.run(command, capture_output=True, stdin=subprocess.DEVNULL, cwd=cwd, timeout=90)
    if result.returncode != status or (not status and result.stderr):
        raise ValueError(f'{command[0]}: exit={result.returncode} {result.stderr[:500]!r}')
    return result


def exercise(binary, work, data):
    listing = data / '目录'
    listing.mkdir()
    if run([binary], work).stdout != b'0\n0\n':
        raise ValueError('nonempty result for empty directory')
    names = ['.hidden', 'z z', '字幕', 'a', *[f'item{i}' for i in range(80)]]
    for name in names:
        (listing / name).touch()
    # Include directories but do not enumerate their children.
    (listing / 'dir').mkdir()
    (listing / 'dir/unused').touch()
    names.append('dir')
    entries = run([binary], work).stdout.splitlines()
    count = str(len(names)).encode()
    if entries[:2] != [count, count] or len(entries) != 4:
        raise ValueError(f'unexpected directory entries {entries[:4]!r}')
    for raw, expected in zip(entries[2:], ('.hidden', '字幕')):
        path = Path(os.fsdecode(raw))
        if path.name != expected or (work / path.parent).resolve() != listing.resolve():
            raise ValueError(f'wrong sort order or provider base {raw!r}')
    if os.name == 'posix':
        bad = os.fsencode(listing) + b'/bad-\xff'
        try:
            with open(bad, 'xb'):
                pass
        except OSError as exc:
            if exc.errno != errno.EILSEQ:
                raise
            print('host rejected invalid UTF-8 before readdir; filename case unavailable')
        else:
            error = run([binary], work, 1)
            if error.stdout or error.stderr != b'failed to read directory: entry path is not valid UTF-8\n':
                raise ValueError(f'invalid filename {error.stderr!r}')
            os.unlink(bad)
    shutil.rmtree(listing)
    error = run([binary], work, 1)
    if error.stdout or error.stderr != b'failed to read directory\n':
        raise ValueError(f'missing directory {error.stderr!r}')
    return entries


def verify(stage, ku, cc, root):
    app = root / 'src/main.ku'
    app.parent.mkdir()
    app.write_text(ENTRY, encoding='utf8')
    app.with_name('list.ku').write_text(HELPER, encoding='utf8')
    launcher = stage / 'bin/ku-stage5'
    out = root / 'portable'
    run([launcher, 'emit-c', app, '--root', root, '-o', out], root)
    plan = json.loads((out / 'link-plan.json').read_bytes())
    builtins = [p['unit'] for p in plan['providers'] if 'builtin' in p['unit']]
    if builtins != [{'builtin': ['std/fs.ku', 14], 'symbol': 'KuBootstrapFsReadDir'}]:
        raise ValueError(f'wrong provider set {builtins}')
    binary = root / 'sanitized'
    run([cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
         '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
         *sorted(out.glob('provider-*/unit.c')), '-o', binary], root)
    exercise(binary, root, root)
    target = root / 'bin/app'
    target.parent.mkdir()
    dest = root / '独立 路径'
    program = dest / 'bin/app'
    program.parent.mkdir(parents=True)
    data = dest / 'src'
    data.mkdir()
    results = []
    for compiler, flags in [(ku, ['--release', '--offline']), (launcher, ['--root', root])]:
        run([compiler, 'build', app, *flags, '-o', target], root)
        target.rename(program)
        results.append(exercise(program, root, data))
        program.unlink()
    if results[0] != results[1]:
        raise ValueError(f'compiler path mismatch {results}')
    for expr, reason in [('fs.read_dir()', b'linked_dependency_arity'),
                         ('cli.read_dir("a")', b'undefined_linked_dependency')]:
        app.write_text('import "std.fs"\nimport "std.cli"\nfn main(): null! { a = ' +
                       expr + '?; println(a.len()); return ok(null) }\n', encoding='utf8')
        if reason not in run([launcher, 'check', app], root, 1).stderr:
            raise ValueError(f'unexpected rejection for {expr}')
    print('PASS owned directory arrays, exact providers, error cleanup, relocation and rejection checks')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        verify(args.stage.resolve(strict=True), args.ku.resolve(strict=True), args.cc, Path(tmp).resolve())
