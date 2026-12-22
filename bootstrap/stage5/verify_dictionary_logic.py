#!/usr/bin/env python3
"""Validate ordered, short-circuit dictionary tests against runtime arguments."""
from argparse import ArgumentParser
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


SOURCE = '''import { cli } from "std"
fn main(): null! {
    args = cli.args()?
    table = {}
    key = "present"
    table[key] = 7
    if (args.len() == 0 || table.get_or(key, 0) == 7 && args[0] == "yes") {
        println("pass")
    }
    if (table.get_or(key, 0) != 7 && args[90] == "no") {
        println("unreachable")
    }
    if (table.get_or(key, 0).as_int()? == 7 || args[90] == "never") {
        println("hit")
    }
    if (args.len() != 0 && table.get_or("absent", 12) != 11) {
        println("miss")
    }
    return ok(null)
}
'''
FAIL = {
    "key": SOURCE.replace("table[key] = 7", "table[key] = 7\n    other = key\n    println(other)"),
    "integer-as-condition": SOURCE.replace("args.len() == 0 ||", "args.len() ||"),
    "wrong-payload": SOURCE.replace("table[key] = 7", 'table[key] = "not a number"'),
    "unbound": SOURCE.replace("args[90]", "missing[90]"),
}
VECTORS = [((), b'pass\nhit\n'), (('yes',), b'pass\nhit\nmiss\n'),
           (('other', '中文'), b'hit\nmiss\n')]


def invoke(work, *argv, reject=False):
    r = subprocess.run(argv, cwd=work, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    if r.returncode != int(reject) or (reject and (r.stdout or not r.stderr)) or (not reject and r.stderr):
        raise AssertionError((argv, r.returncode, r.stdout[:200], r.stderr[:350]))
    return r.stderr if reject else r.stdout


def verify(work, stage, ku, old, cc):
    exe = stage / 'bin/ku-stage5'
    entry = work / 'module.ku'
    entry.write_text(SOURCE, encoding='utf-8')
    if old:
        (work / 'modules.txt').write_text('module.ku\n')
        error = invoke(work, old, 'check-project', 'modules.txt', reject=True)
        if b'empty object has no fixed layout' not in error:
            raise ValueError(error)
    invoke(work, ku, 'check', entry)
    invoke(work, exe, 'check', entry)
    out = work / 'emitted'
    invoke(work, exe, 'emit-c', entry, '-o', out)
    sources = sorted(out.glob('provider-*/unit.c'))
    if sum(p.read_bytes().count(b'(void)ku_ob_get(') for p in out.glob('provider-*/emitted.c')) != 4:
        raise ValueError('each source lookup must be lowered once')
    invoke(work, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
           '-fsanitize=address,undefined', '-fno-sanitize-recover=all',
           '-I', out / 'include', *sources, '-o', work / 'asan')
    for tool, name, args in [(ku, 'native', ['--offline', '--release']), (exe, 'independent', [])]:
        invoke(work, tool, 'build', entry, *args, '-o', work / name)
    entry.unlink()
    for args, expected in VECTORS:
        for name in ('native', 'independent', 'asan'):
            if invoke(work, work / name, *args) != expected:
                raise ValueError((name, args, 'wrong control flow'))
    for name, text in FAIL.items():
        entry.write_text(text, encoding='utf-8')
        if name != 'wrong-payload':
            invoke(work, ku, 'check', entry, reject=True)
        invoke(work, exe, 'check', entry, reject=True)
        out = work / name
        invoke(work, exe, 'build', entry, '-o', out, reject=True)
        if out.exists():
            raise ValueError('application produced for failed build')
    print('PASS dictionary guard operands, lazy evaluation, moved key and malformed input')


if __name__ == '__main__':
    parser = ArgumentParser()
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    a = parser.parse_args()
    with TemporaryDirectory() as t:
        verify(Path(t).resolve(), a.stage.resolve(), a.ku.resolve(), a.previous and a.previous.resolve(), a.cc)
