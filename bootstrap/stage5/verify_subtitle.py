#!/usr/bin/env python3
"""Run an unmodified locked package through Stage 0 and the Ku subset compiler."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

PROJECT = Path(__file__).resolve().parents[2] / 'apps/subtool'
CALLER = '''import { Millis } from "@subtitles/api"
fn main(): null! {
    text = input()?
    println(Millis(text)?)
    return ok(null)
}
'''


def run(command, cwd, data=b'', ok=True):
    proc = subprocess.run(command, cwd=cwd, input=data, capture_output=True, timeout=90)
    if ok and (proc.returncode or proc.stderr):
        raise ValueError(f'{command}: {proc.returncode} {proc.stderr[:400]!r}')
    return proc.returncode, proc.stdout, proc.stderr


def verify(work, stage, ku, cc):
    root = work / '字幕 工程'
    shutil.copytree(PROJECT, root, ignore=shutil.ignore_patterns('.ku', '*.io.lock'))
    before = {p.relative_to(root): sha256(p.read_bytes()).hexdigest()
              for p in (root / 'core').rglob('*.ku')}
    entry = 'src/probe.ku'
    (root / entry).write_text(CALLER, encoding='utf-8')
    args = [stage / 'bin/ku-stage5', 'build', entry, '--root', '.', '--cc', cc, '-o']
    run([*args, work / 'first'], root)
    run([ku, 'i', '--locked'], root)
    # Offline mode deliberately does not write dependency records. Build
    # from the local path once before verifying that offline resolution reuses them.
    run([ku, 'build', '--release', entry, '-o', work / 'updated'], root)
    lock = (root / 'ku.lock').read_text(encoding='utf-8')
    if lock.count('[[dependency]]') != len(before):
        raise ValueError('expected per-module keys from the reference build')
    run([ku, 'build', '--offline', '--release', entry, '-o', work / 'reference'], root)
    run([*args, work / 'second'], root)
    if (root / 'ku.lock').read_text(encoding='utf-8') != lock:
        raise ValueError('offline build changed the lock')
    out = work / 'generated'
    run([stage / 'bin/ku-stage5', 'emit-c', entry, '--root', '.', '-o', out], root)
    units = json.loads((out / 'link-plan.json').read_bytes())['providers']
    names = {u['unit']['export']['source_name'] for u in units if 'export' in u['unit']}
    if not {'main', 'Millis', 'Decimal', 'digit'} <= names:
        raise ValueError(f'missing linked subtitle functions: {names}')
    run([cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
         '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
         *sorted(out.glob('provider-*/unit.c')), '-o', work / 'sanitized'], work)
    if any(sha256((root / name).read_bytes()).hexdigest() != value for name, value in before.items()):
        raise ValueError('dependency input changed')
    root.rename(work / 'removed-project')
    cases = [b'0', b'-0', b'+1', b'009', b'-1000', b'9223372036854775807', b'-9223372036854775808',
             b'9223372036854775808', b'-9223372036854775809', b'+', b'', b'--12', b' 4', '九'.encode()]
    for case in cases:
        data = case + b'\n'
        ref = run([work / 'reference'], work, data, False)
        if case in cases[:7]:
            if ref != (0, f'{int(case)}\n'.encode(), b''):
                raise ValueError(f'unexpected reference number: {case} {ref}')
        elif ref[0] != 1 or ref[1] or not ref[2]:
            raise ValueError(f'expected failure: {case} {ref}')
        for name in ['updated', 'first', 'second', 'sanitized']:
            actual = run([work / name], work, data, False)
            if ref != actual:
                raise ValueError(f'{name} {case!r}: {actual} != {ref}')
    print(json.dumps(dict(sources={str(k): v for k, v in before.items()}, cases=len(cases),
                          functions=sorted(names), matched=True, lock=sha256(lock.encode()).hexdigest())))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with TemporaryDirectory(prefix='subtitle-compiler-') as tmp:
        verify(Path(tmp).resolve(), args.stage.resolve(), args.ku.resolve(), args.cc)
