#!/usr/bin/env python3
"""Differential no-clobber and rollback checks on relocated native applications."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile


def source(body):
    return ('import { fs } from "std"\nfn main(): null! {\n' +
            body + '\n    return ok(null)\n}\n').encode()


def check(root, compiler, bootstrap, body, *, invalid=False):
    project = root / '输入'
    entry = project / 'src' / 'main.ku'
    output = project / 'bin' / 'app'
    entry.parent.mkdir(parents=True)
    output.parent.mkdir()
    entry.write_bytes(source(body))
    flags = ['--root', project] if bootstrap else ['--offline', '--release']
    proc = subprocess.run([compiler, 'build', entry, *flags, '-o', output],
                          cwd=project, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if invalid:
        if proc.returncode != 1 or not proc.stderr or output.exists():
            raise ValueError(f'bad input not rejected cleanly: {compiler} {proc.stderr[:300]!r}')
        return
    if (proc.returncode or proc.stderr or
            (not bootstrap and b'native c ok:' not in proc.stdout)):
        raise ValueError(f'{compiler.name} build: {proc.returncode} {proc.stderr[:500]!r}')
    dist = root / '搬移 目录'
    app = dist / 'bin' / 'app'
    app.parent.mkdir(parents=True)
    output.rename(app)
    shutil.rmtree(project)
    cwd = root / '工作目录'
    cwd.mkdir()
    folder = dist / 'src'
    folder.mkdir()

    def run(initial, expected, error=b'', stdout=b''):
        for filename, data in initial.items():
            (folder / filename).write_bytes(data)
        proc = subprocess.run([app], cwd=cwd, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=10)
        actual = (proc.returncode, proc.stdout, proc.stderr)
        want = (int(bool(error)), stdout, error)
        if actual != want:
            raise ValueError(f'{compiler.name} expected {want!r}, received {actual!r}')
        found = {f.name: f.read_bytes() for f in folder.iterdir() if not f.is_symlink()}
        if (found != expected or len(list(folder.iterdir())) != len(expected)
                or list(cwd.iterdir()) or list(app.parent.iterdir()) != [app]
                or set(dist.iterdir()) != {app.parent, folder} or project.exists()):
            raise ValueError(f'{compiler.name} unexpected files: {found!r}')
        for f in folder.iterdir():
            f.unlink()
    return run


def exercise(root, compiler, bootstrap):
    conflict = b'output exists or is inaccessible; choose a new path\n'
    def build(name, body):
        return check(root / name, compiler, bootstrap, body)

    single = build('one', '    fs.write_new("新.txt", "你好")?')
    single({}, {'新.txt': '你好'.encode()})
    old = {'新.txt': b'keep'}
    single(old, old, conflict)
    pair = build('pair', '    data = "字幕"\n    fs.write_pair("左.srt", data, "右.srt", data)?\n    println(data)')
    pair({}, {'左.srt': '字幕'.encode(), '右.srt': '字幕'.encode()}, stdout='字幕\n'.encode())
    keep = {'右.srt': b'keep'}
    pair(keep, keep, conflict)
    same = build('rollback', '    fs.write_pair("一", "xx", "一", "yy")?')
    same({}, {}, b'output conflict or hard links unavailable\n')
    both = build('both', '    fs.write_new("a", "1")?\n    fs.write_pair("b", "2", "c", "3")?')
    both({}, {'a': b'1', 'b': b'2', 'c': b'3'})
    for i, body in enumerate(('    fs.write_new("x", 1)?',
                              '    fs.write_pair("x", "a", "y")?')):
        check(root / f'bad{i}', compiler, bootstrap, body, invalid=True)
    print(compiler.name, 'PASS relocation, existing files, borrowed strings, rollback, both providers, bad arguments')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        exercise(base / 'stage0', args.ku.resolve(), False)
        exercise(base / 'independent', args.stage.resolve() / 'bin' / 'ku-stage5', True)
