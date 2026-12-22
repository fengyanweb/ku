#!/usr/bin/env python3
"""Exercise the two unmodified libraries via separate, relocated native clients.

These results supplement the library_without_main records. They never count as
standalone program executions in verify_compat.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory


KIT = '''import { cli } from "std"
import { ParseInt, Abs, Clamp, Isqrt } from "@kit/number"
fn main(): null! {
    args = cli.args()?
    n = ParseInt(args[1].clone())?
    if (args[0] == "abs") {
        println(Abs(n)?)
    } else if (args[0] == "sqrt") {
        println(Isqrt(n)?)
    } else {
        lo = ParseInt(args[2].clone())?
        hi = ParseInt(args[3].clone())?
        println(Clamp(n, lo, hi)?)
    }
    return ok(null)
}
'''
SUBTITLES = '''import { cli } from "std"
import { Dropped, Transform, TransformPair } from "@subtitles/api"
fn main(): null! {
    args = cli.args()?
    if (args[0] == "dropped") {
        println(Dropped(args[1].clone(), args[2].clone())?)
    } else if (args[0] == "bilingual" || args[0] == "merge") {
        println(TransformPair(args[1].clone(), args[0].clone(), args[2].clone(), args[3].clone(), "原片", "译文")?)
    } else {
        println(Transform(args[1].clone(), args[0].clone(), args[2].clone(), "")?)
    }
    return ok(null)
}
'''


def cases(library):
    # argv, expected stdout value (before println), expected propagated failure
    if library == 'kit':
        return [
            (('abs', '-9223372036854775807'), '9223372036854775807', None),
            (('abs', '-9223372036854775808'), None, 'int overflow'),
            (('abs', '-9223372036854775809'), None, 'int overflow'),
            (('abs', '+'), None, 'missing digits'),
            (('abs', '2九'), None, 'invalid decimal digit at 2'),
            (('sqrt', '-1'), None, 'square root of a negative integer'),
            (('sqrt', '+00017'), '4', None),
            (('sqrt', '9223372036854775807'), '3037000499', None),
            (('clamp', '-9223372036854775808', '-9', '4'), '-9', None),
            (('clamp', '30', '4', '4'), '4', None),
            (('clamp', '1', '-2', '+9'), '1', None),
            (('clamp', '3', '5', '1'), None, 'reversed bounds'),
            (('clamp', '1', '-2', '9223372036854775808'), None, 'int overflow'),
        ]
    left = "1\n00:00:00,250 --> 00:00:01,000\n甲 🙂\n\n"
    right = "1\n00:00:00,250 --> 00:00:01,000\nA\n\n"
    duet = "1\n00:00:00,250 --> 00:00:01,000\n甲 🙂\nA\n\n"
    return [
        (('dropped', left, '-999'), '0', None),
        (('dropped', left, '-1000'), '1', None),
        (('dropped', left, 'bad'), None, 'expected signed integer milliseconds'),
        (('shift', left, '-250'), '1\n00:00:00,000 --> 00:00:00,750\n甲 🙂\n\n', None),
        (('shift', left, '9223372036854775807'), None, 'cue 1: offset overflow'),
        (('split-right', left, '00:00:01.000'), '', None),
        (('extract', left.replace('\n', '\r\n'), ''), '甲 🙂\n', None),
        (('bilingual', left, '', right), duet, None),
        (('merge', left, '0', right), left + '2' + right[1:], None),
        (('merge', left, '-251', right), None,
         'second cue 1: negative start; shift the second track first'),
        (('bilingual', '1', '', right), None, '原片: line 1: missing cue timing'),
        (('bilingual', left, '', '1'), None, '译文: line 1: missing cue timing'),
        (('bilingual', left, '', right.replace('250', '251')), None,
         'bilingual: cue 1 has different time ranges'),
    ]


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def run(work, *cmd):
    result = subprocess.run(cmd, cwd=work, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    if result.returncode or result.stderr:
        raise ValueError((cmd[:3], result.returncode, result.stderr[:450]))
    return result.stdout


def snapshot(source, target, name):
    path = source / name
    if path.is_symlink() or not path.is_file() or path.resolve() != path:
        raise ValueError(f'expected regular fixture: {path}')
    dest = target / name
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(path, dest)
    if digest(path) != digest(dest):
        raise ValueError(f'fixture changed: {path}')


def prepare(work, fixtures, ku, library, records):
    project = work / '中文 工程'
    (project / 'src').mkdir(parents=True)
    if library == 'kit':
        src, folder, entry, caller = 'apps/kit', 'lib', 'src/main.ku', KIT
        (project / 'ku.mod').write_text(
            'name = "numeric"\nversion = "0.1.0"\nroot = "src"\nmain = "main.ku"\n'
            'dep.kit = "0.1.0"\ndep.kit.source = "path:lib"\n', encoding='utf-8')
    else:
        src, folder, entry, caller = 'apps/subtool/core', 'core', 'src/probe.ku', SUBTITLES
        for file in ['ku.mod', 'ku.lock', 'src/main.ku']:
            snapshot(fixtures / 'apps/subtool', project, file)
    origin = fixtures / src
    target = project / folder
    snapshot(origin, target, 'ku.mod')
    for file in sorted((origin / 'src').rglob('*')):
        if file.is_symlink():
            raise ValueError(f'unexpected symlink: {file}')
        if file.is_file():
            snapshot(origin, target, file.relative_to(origin))
    sources = {str(f.relative_to(target)): digest(f) for f in target.rglob('*') if f.is_file()}
    if records is not None:
        path = src + ('/src/number.ku' if library == 'kit' else '/src/api.ku')
        row, = (r for r in records if r['case'] == path)
        if (row['entry_kind'] != 'library_without_main' or row['library_bind'] != 0
                or any(sources.get(k) != v for k, v in row['inputs'].items())):
            raise ValueError(f'{path} differs from the measured library')
    (project / entry).write_text(caller, encoding='utf-8')
    if library == 'kit':
        run(project, ku, 'i')
    lock = digest(project / 'ku.lock')
    run(project, ku, 'i', '--locked')
    if digest(project / 'ku.lock') != lock:
        raise ValueError('locked resolution changed the lock')
    return project, entry, sources, lock, target


def verify(work, fixtures, stage, ku, cc, library, records):
    root, entry, sources, lock, package = prepare(work, fixtures, ku, library, records)
    driver = stage / 'bin/ku-stage5'
    unit_dir = work / 'code'
    run(root, driver, 'check', entry, '--root', '.')
    run(root, driver, 'emit-c', entry, '--root', '.', '-o', unit_dir)
    plan = unit_dir / 'link-plan.json'
    units = json.loads(plan.read_bytes())['providers']
    names = {u['unit']['export']['source_name'] for u in units if 'export' in u['unit']}
    required = ({'ParseInt', 'Clamp', 'Abs', 'Isqrt', 'Min', 'Max'} if library == 'kit'
                else {'Dropped', 'Transform', 'TransformPair', 'Read', 'Decimal'})
    if not required.issubset(names):
        raise ValueError(f'{library}: missing providers {required - names}')
    run(root, driver, 'build', entry, '--root', '.', '--cc', cc, '-o', work / 'self')
    run(root, ku, 'build', '--release', '--offline', entry, '-o', work / 'native')
    run(work, cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', unit_dir / 'include',
        *sorted(unit_dir.glob('provider-*/unit.c')), '-o', work / 'sanitized')
    if (digest(root / 'ku.lock') != lock or
            {str(f.relative_to(package)): digest(f) for f in package.rglob('*') if f.is_file()} != sources):
        raise ValueError('compilation modified locked inputs')

    location = work / '搬移 目录'
    location.mkdir()
    run_dir = work / '工作目录'
    run_dir.mkdir()
    root.rename(work / 'removed')
    bins = [(work / name).rename(location / name) for name in ['native', 'self', 'sanitized']]
    vectors = cases(library)
    for argv, value, error in vectors:
        expected = (1, b'', (error + '\n').encode()) if error else (0, (value + '\n').encode(), b'')
        for executable in bins:
            p = subprocess.run([executable, *argv], cwd=run_dir, stdin=subprocess.DEVNULL,
                               capture_output=True, timeout=8)
            actual = (p.returncode, p.stdout, p.stderr)
            if actual != expected:
                raise ValueError((executable.name, argv, expected, actual))
        if any(run_dir.iterdir()):
            raise ValueError('unexpected file effects')
    report = dict(library=library, matched=True, cases=len(vectors),
                  failures_expected=sum(err is not None for _, _, err in vectors),
                  inputs=sources, lock=lock, plan=digest(plan), binaries={b.name: digest(b) for b in bins},
                  stage5=digest(driver), reference=digest(ku), caller=digest(work / 'removed' / entry))
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path, help='installed stage5 directory containing bin/')
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--fixtures', type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument('--matrix', type=Path, help='optional frozen compat/results.jsonl')
    parser.add_argument('--only', choices=('kit', 'subtitles'))
    args = parser.parse_args()
    rows = [json.loads(v) for v in args.matrix.read_bytes().splitlines()] if args.matrix else None
    for key in ([args.only] if args.only else ['kit', 'subtitles']):
        with TemporaryDirectory(prefix='ku-library-') as directory:
            verify(Path(directory).resolve(), args.fixtures.resolve(), args.stage.resolve(),
                   args.ku.resolve(), args.cc, key, rows)
