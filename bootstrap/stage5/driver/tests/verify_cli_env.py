#!/usr/bin/env python3
"""Check cli.env bindings against native Ku using only synthetic child environments."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile


ENV_ONLY = '''import "std.cli"
fn Read(&name: str): str! {
    value = cli.env(name.clone())?
    return ok(value)
}
fn main(): null! {
    name = "KU_TEST_VALUE"
    first = cli.env(name)?
    second = Read(name)?
    if (first != second) fail "different reads"
    println(first)
    return ok(null)
}
'''
ARG_FIRST = '''import "std.cli"
fn environment(name: str, fallback: str): str! {
    try {
        return ok(cli.env(name)?)
    } catch (issue) {
        if (issue.code != "not_found") fail issue.message
        return ok(fallback)
    }
}
fn main(): null! {
    args = cli.args()?
    result = environment(args[0].clone(), "fallback")?
    println(result)
    return ok(null)
}
'''
ENV_FIRST = '''import "std.cli"
fn main(): null! {
    value = cli.env("KU_TEST_VALUE")?
    args = cli.args()?
    println(args.len())
    println(value)
    return ok(null)
}
'''
ARGS_ONLY = '''import "std.cli"
fn main(): null! {
    args = cli.args()?
    println(args.len())
    return ok(null)
}
'''
K = 'KU_TEST_VALUE'
SAMPLE = '测试 🙂\n=7'
VALUE = (SAMPLE + '\n').encode('utf8')
BAD_VALUE = b'environment value exceeds 65536 bytes or is not UTF-8\n'
CLI_ARGS = (8, 'KuBootstrapCliArgs')
CLI_ENV = (25, 'KuBootstrapCliEnv')


def call(root, *argv, reject=False, reason=None):
    home = root / 'home'
    home.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='scratch-', dir=root) as private:
        env = {'PATH': '/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin',
               'HOME': str(home), 'TMPDIR': private, 'LC_ALL': 'C'}
        p = subprocess.run(argv, cwd=root, env=env, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=90)
        if Path(argv[0]).name == 'ku-stage5' and any(Path(private).iterdir()):
            raise AssertionError('stage5 scratch was not cleaned')
    if reject:
        if (p.returncode not in (1, 2) or not p.stderr or (reason and reason not in p.stderr) or
                b'Sanitizer' in p.stderr or b'runtime error:' in p.stderr):
            raise AssertionError(('unexpected rejection', argv[:2], reason, p.returncode))
    elif p.returncode or p.stderr:
        raise AssertionError(('compiler failed', argv[:2], p.returncode, p.stderr[:500]))
    return p.stdout


def cases(order):
    if order == (CLI_ENV,):
        yield [], {K: SAMPLE}, VALUE, b''
        yield [], {K: ''}, b'\n', b''
        yield [], {}, b'', b'environment variable is absent\n'
        if os.name == 'posix':
            yield [], {K: b'\xff'}, b'', BAD_VALUE
            yield [], {K: 'a' * 65536}, b'a' * 65536 + b'\n', b''
            yield [], {K: 'a' * 65537}, b'', BAD_VALUE
    elif order == (CLI_ARGS, CLI_ENV):
        yield [K], {K: SAMPLE}, VALUE, b''
        yield [K], {K: ''}, b'\n', b''
        yield [K], {}, b'fallback\n', b''
        for key in ('', 'KU_TEST_BAD=NAME', 'KU_TEST_' + 'a' * 4089):
            yield [key], {}, b'', b'invalid environment variable name\n'
        if os.name == 'posix':
            yield [K], {K: b'\xff'}, b'', BAD_VALUE
    else:
        yield ['中文', 'a b'], {K: SAMPLE}, b'2\n' + VALUE, b''


def exercise(binary, cwd, order):
    for index, (args, synthetic, stdout, stderr) in enumerate(cases(order)):
        process = subprocess.run([binary, *args], cwd=cwd, env=synthetic, capture_output=True,
                                 stdin=subprocess.DEVNULL, timeout=12)
        if (process.returncode, process.stdout, process.stderr) != (int(bool(stderr)), stdout, stderr):
            raise AssertionError((binary.name, index, 'wrong status, output or error', process.returncode))


def verify(root, options, code, order):
    main = root / 'main.ku'
    root.mkdir()
    main.write_text(code, encoding='utf-8')
    driver = options.stage / 'bin/ku-stage5'
    emit = root / 'portable'
    call(root, driver, 'emit-c', main, '-o', emit)
    plan = json.loads((emit / 'link-plan.json').read_bytes())
    providers = sorted((p['unit']['builtin'][1], p['unit']['symbol']) for p in plan['providers']
                       if p['unit'].get('builtin', [''])[0] == 'std/cli.ku')
    if providers != sorted(order):
        raise ValueError(('unexpected CLI providers', providers))
    caller, = emit.glob('provider-*/caller.c')
    entry = caller.read_bytes()
    for tag, name, header in [(CLI_ENV, b'KuBootstrapCliEnvStart(', 'c_cli_env.c'),
                              (CLI_ARGS, b'KuBootstrapCliStart(', 'c_cli_args.c')]:
        if entry.count(name) != (2 if tag in order else 0) or (emit / 'include' / header).exists() != (tag in order):
            raise ValueError(('incorrect on-demand startup', tag))
    if CLI_ENV not in order:
        return
    if sha256((emit / 'include/c_cli_env.c').read_bytes()).hexdigest() != (
            'c0b07000ab0bbc498797be2bc6d45ff767b32d43b4e208946f10730a971f61d0'):
        raise ValueError('unexpected cli.env runtime')
    moved = root / '移动 目录'
    moved.mkdir()
    for compiler, flags, label in [(options.ku, ['--offline', '--release'], 'native'),
                                   (driver, ['--cc', options.cc], 'bootstrap')]:
        target = root / label
        log = call(root, compiler, 'build', main, *flags, '-o', target)
        if compiler == options.ku and b'native c ok:' not in log:
            raise AssertionError('expected a native reference build')
        exercise(target.rename(moved / label), root, order)
    if order == (CLI_ARGS, CLI_ENV):
        checked = root / 'sanitized'
        call(root, options.cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
             '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emit / 'include',
             *sorted(emit.glob('provider-*/unit.c')), '-o', checked)
        exercise(checked, root, order)
    print('PASS synthetic cli.env values, ownership, errors and startup', root.name)


def negatives(root, options):
    source = root / 'main.ku'
    driver = options.stage / 'bin/ku-stage5'
    target = root / 'invalid'
    bad = [('fn main(): null! { v = cli.env(' + arg + ')? println(v) return ok(null) }', reason)
           for arg, reason in [('', b'linked_dependency_arity'), ('"a", "b"', b'linked_dependency_arity'), ('13', None)]]
    bad.append(('fn Bad(&p: str): str! { v = cli.env(p)? return ok(v) }\n'
                'fn main(): null! { v = Bad("KU_TEST_VALUE")? println(v) return ok(null) }', b'linked_cli_borrow'))
    bad.append(('fn main(): null! { name = "KU_TEST_VALUE" moved = name '
                'v = cli.env(name)? println(v) println(moved) return ok(null) }', None))
    for code, reason in bad:
        source.write_text('import "std.cli"\n' + code + '\n', encoding='utf-8')
        call(root, options.ku, 'check', source, reject=True)
        call(root, driver, 'check', source, reject=True, reason=reason)
        call(root, driver, 'build', source, '-o', target, reject=True)
        if target.exists() or target.is_symlink():
            raise AssertionError('published invalid cli.env program')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--scratch', type=Path, default=Path('/tmp') if os.name == 'posix' else Path.cwd())
    options = parser.parse_args()
    options.stage = options.stage.resolve(strict=True)
    options.ku = options.ku.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku-env-cli-', dir=options.scratch) as folder:
        work = Path(folder).resolve()
        verify(work / 'ordinary', options, 'fn main() { println(42) }\n', ())
        verify(work / 'args-only', options, ARGS_ONLY, (CLI_ARGS,))
        verify(work / 'env-only', options, ENV_ONLY, (CLI_ENV,))
        verify(work / 'args-env', options, ARG_FIRST, (CLI_ARGS, CLI_ENV))
        verify(work / 'env-args', options, ENV_FIRST, (CLI_ENV, CLI_ARGS))
        negatives(work, options)
    print('PASS selective providers and rejection tests')
