#!/usr/bin/env python3
"""Verify fs.is_file/dir on relocated programs, source guards and portable C."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


ENTRY = '''import { fs, cli } from "std"

fn checkFile(&path: str): bool {
    return fs.is_file(path.clone())
}

fn main(): null! {
    args = cli.args()?
    suffix = ".srt"
    i = 0
    while (i < args.len()) {
        path = args[i].clone()
        name = path.clone()
        if (name.lower().ends_with(suffix) && name.len() > 4 && fs.is_file(path.clone())) {
            println("hit")
        }
        if (!fs.is_file(path.clone())) { println("not file") }
        if (fs.is_dir(path.clone())) { println("dir") }
        first = fs.is_file(path)
        second = fs.is_dir(path)
        println(first)
        println(second)
        println(checkFile(path))
        i += 1
    }
    return ok(null)
}
'''


def run(cmd, cwd, reject=False):
    result = subprocess.run(cmd, cwd=cwd, capture_output=True, stdin=subprocess.DEVNULL, timeout=90)
    if reject:
        if result.returncode not in (1, 2) or not result.stderr:
            raise ValueError(f'expected rejection: {cmd[:2]} {result.returncode} {result.stderr[:200]!r}')
    elif result.returncode or result.stderr:
        raise ValueError(f'{cmd[:2]}: exit={result.returncode} {result.stderr[:400]!r}')
    return result.stdout, result.stderr


def exercise(data, programs, cwd):
    data.mkdir(parents=True, exist_ok=True)
    regular = '字幕 A.SrT'
    folder = '目录.srt'
    (data / regular).write_bytes(b'unchanged')
    (data / folder).mkdir()
    cases = [(regular, 'hit'), (folder, 'dir'), (folder + '/.', 'dir'),
             ('missing.srt', 'missing'), ('', 'missing'), (str(data / regular), 'hit')]
    if os.name == 'posix':
        # Check the final object without dereferencing a link, including a
        # directory followed by slash or dot, as the native path helper does.
        (data / 'link.srt').symlink_to(regular)
        (data / 'linked').symlink_to(folder, target_is_directory=True)
        (data / 'dangling').symlink_to('missing.srt')
        os.mkfifo(data / 'pipe.srt')
        cases.extend((item, 'missing') for item in
                     ('link.srt', 'linked', 'linked/', 'linked/.', 'dangling', 'pipe.srt', 'x' * 32769))
    expected = []
    for _, kind in cases:
        if kind == 'hit':
            expected.extend(['hit', 'true', 'false', 'true'])
        elif kind == 'dir':
            expected.extend(['not file', 'dir', 'false', 'true', 'false'])
        else:
            expected.extend(['not file', 'false', 'false', 'false'])
    for executable in programs:
        actual, _ = run([executable, *[name for name, _ in cases]], cwd)
        if actual != ('\n'.join(expected) + '\n').encode():
            raise ValueError(f'{executable} returned {actual[:700]!r}')
    if (data / regular).read_bytes() != b'unchanged':
        raise ValueError('predicate changed the input file')


def rejection():
    prelude = 'import "std.fs"\n'
    for expr in ['fs.is_file()', 'fs.is_dir("x", "y")', 'fs.is_file(1)', 'fs.is_dir(false)',
                 'fs.is_file("x")?', 'fs.is_dir("x")?']:
        yield prelude + 'fn main(): null! { v = ' + expr + ' println(v) return ok(null) }'
    for method in ('is_file', 'is_dir'):
        yield prelude + 'fn test(&p:str):bool{return fs.' + method + '(p)} fn main(){println(test("."))}'
        yield prelude + 'fn test(&p:str):bool{if(fs.' + method + '(p)){println(1)} return true} fn main(){println(test("."))}'
        yield prelude + 'fn main(){s="x" t=s println(fs.' + method + '(s)) println(t)}'
        yield 'import "std.cli"\nfn main(){println(cli.' + method + '("."))}'
        yield 'fn main(){println(fs.' + method + '("."))}'


def verify(stage, ku, cc, work):
    root = work / 'project'
    app = root / 'src/main.ku'
    app.parent.mkdir(parents=True)
    app.write_text(ENTRY, encoding='utf8')
    launcher = stage / 'bin/ku-stage5'
    out = work / 'portable'
    run([launcher, 'emit-c', app, '--root', root, '-o', out], root)
    plan = json.loads((out / 'link-plan.json').read_bytes())
    symbols = [(u['unit']['builtin'][1], u['unit']['symbol']) for u in plan['providers']
               if u['unit'].get('builtin', [''])[0] == 'std/fs.ku']
    if sorted(symbols) != [(16, 'KuBootstrapFsIsFile'), (17, 'KuBootstrapFsIsDir')]:
        raise ValueError(f'wrong query providers {symbols}')
    sanitized = work / 'sanitized'
    run([cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
         '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
         *sorted(out.glob('provider-*/unit.c')), '-o', sanitized], root)
    # emit-c resolves from the working directory. Installed builds use the
    # original source-relative layout beside the moved executable instead.
    data = work / 'plain'
    exercise(data, [sanitized], data)
    destination = work / '搬移 目录'
    (root / 'bin').mkdir()
    (destination / 'bin').mkdir(parents=True)
    programs = []
    for compiler, flags, name in [(ku, ['--release', '--offline'], 'native'),
                                  (launcher, ['--root', root], 'bootstrap')]:
        target = root / 'bin' / name
        run([compiler, 'build', app, *flags, '-o', target], root)
        programs.append(target.rename(destination / 'bin' / name))
    exercise(destination / 'src', programs, work)
    for source in rejection():
        app.write_text(source + '\n', encoding='utf8')
        for compiler in (ku, launcher):
            run([compiler, 'check', app], root, reject=True)
        dest = root / 'bad'
        run([launcher, 'build', app, '-o', dest], root, reject=True)
        if dest.exists():
            raise ValueError('rejected filesystem query produced a binary')
    app.write_text('fn main(){println(7)}\n', encoding='utf8')
    clean = work / 'ordinary'
    run([launcher, 'emit-c', app, '--root', root, '-o', clean], root)
    if (list((clean / 'include').glob('*fs*')) or b'KuBootstrapFs' in (clean / 'link-plan.json').read_bytes()):
        raise ValueError('filesystem helper leaked into an unrelated program')
    print('PASS native and staged predicates, relocation, guard ownership, exact identities and rejection checks')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        verify(args.stage.resolve(strict=True), args.ku.resolve(strict=True), args.cc, Path(tmp).resolve())
