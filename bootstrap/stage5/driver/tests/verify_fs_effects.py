#!/usr/bin/env python3
"""Check the shipped fs template and standalone mutations after relocation."""
import argparse
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


WRITE_ONLY = '''import { fs } from "std"
fn main(): null! {
    fs.write("记录.txt", "字幕🙂\\n短行")?
    return ok(null)
}
'''.encode()
MKDIR = '''import { fs } from "std"
fn main(): null! {
    fs.mkdir("目录 空间")?
    return ok(null)
}
'''.encode()


def cases(cli_source):
    # Copy the literal bytes including the trailing newline from project_main_source.
    found = re.findall(rb'(?ms)^[ \t]*"fs" => \{\r?\n[ \t]*r#"(.*?)"#', cli_source.read_bytes())
    if len(found) != 1:
        raise ValueError('expected one fs project template in src/cli.rs')
    yield 'template', found[0], 'hello.txt', b'Hello Ku', b'Hello Ku\n'
    yield 'write-only', WRITE_ONLY, '记录.txt', '字幕🙂\n短行'.encode(), b''
    yield 'mkdir', MKDIR, '目录 空间', None, b''


def regular(path, expected):
    if path.is_symlink() or not path.is_file() or path.read_bytes() != expected:
        raise ValueError(f'wrong file type or contents at {path}')


def directory(path):
    if path.is_symlink() or not path.is_dir():
        raise ValueError(f'expected an ordinary directory at {path}')


def exercise(root, compiler, bootstrap, case):
    label, source, name, contents, stdout = case
    initial = root / 'initial'
    entry = Path('中文 "源"') / 'main.ku'
    binary = Path('bin') / 'tools' / 'app'
    for item in (entry, binary):
        (initial / item.parent).mkdir(parents=True)
    (initial / entry).write_bytes(source)
    flags = ['--root', initial] if bootstrap else ['--release', '--offline']
    build = subprocess.run([compiler, 'build', initial / entry, *flags, '-o', initial / binary],
                           stdin=subprocess.DEVNULL, capture_output=True, cwd=initial, timeout=90)
    if (build.returncode or build.stderr or
            (not bootstrap and b'native c ok:' not in build.stdout)):
        raise ValueError(f'{compiler.name} {label} build: {build.returncode} {build.stderr[:500]!r}')

    # Move only the executable and remove all Ku sources and generated caches.
    moved = root / '分发 目录'
    program = moved / binary
    program.parent.mkdir(parents=True)
    (initial / binary).rename(program)
    shutil.rmtree(initial)
    cwd = root / '工作目录'
    target = moved / entry.parent / name
    target.parent.mkdir()
    decoys = {}
    for folder in (initial / entry.parent, cwd, program.parent, moved):
        folder.mkdir(parents=True, exist_ok=True)
        decoys[folder / name] = b'untouched-' + str(len(decoys)).encode()
    for path, guard in decoys.items():
        path.write_bytes(guard)
    alias = cwd / 'alias'
    alias.symlink_to(program)

    def run(command, error=b''):
        proc = subprocess.run([command], stdin=subprocess.DEVNULL, cwd=cwd,
                              capture_output=True, timeout=10)
        actual = proc.returncode, proc.stdout, proc.stderr
        expected = (1, b'', error) if error else (0, stdout, b'')
        if actual != expected:
            raise ValueError(f'{compiler.name} {label}: expected {expected!r}, got {actual!r}')
        for path, guard in decoys.items():
            regular(path, guard)

    run(program)
    if contents is not None:
        regular(target, contents)
        target.write_bytes(b'old and deliberately much longer content')
        run(alias)
        regular(target, contents)
        target.unlink()
        target.mkdir()
        (target / 'guard').write_bytes(b'keep')
        run(program, b'failed to open file for writing\n')
        directory(target)
        regular(target / 'guard', b'keep')
    else:
        directory(target)
        guard = target / 'guard'
        guard.write_bytes(b'keep')
        run(alias)
        directory(target)
        regular(guard, b'keep')
        guard.unlink()
        target.rmdir()
        target.write_bytes(b'keep')
        run(program, b'cannot create directory\n')
        regular(target, b'keep')
    print(compiler.name, label, 'relocation, exact effects, alias, propagation and decoys passed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cli-source', type=Path,
                        default=Path(__file__).resolve().parents[4] / 'src/cli.rs')
    args = parser.parse_args()
    samples = tuple(cases(args.cli_source))
    for compiler, bootstrap in [(args.ku.resolve(strict=True), False),
                                (args.stage.resolve(strict=True) / 'bin/ku-stage5', True)]:
        for case in samples:
            with tempfile.TemporaryDirectory(prefix='ku-fs-') as tmp:
                exercise(Path(tmp).resolve(), compiler, bootstrap, case)


if __name__ == '__main__':
    main()
