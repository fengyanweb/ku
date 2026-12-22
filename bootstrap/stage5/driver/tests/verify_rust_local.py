#!/usr/bin/env python3
"""Locked local Rust bridge. Run graph checks first, then explicit link tests.

No application receives an inherited environment. --link exercises one
real bridge independently. --devtools also requires every higher-level
feature used by the unmodified CLI and its child.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import secrets
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[4] / 'apps' / 'devtools'
MODULES = [b'src/main.ku', b'process/src/api.ku', b'process/src/bridge.ku']
FILES = ('ku.mod', 'ku.lock', 'src/child.ku', 'src/main.ku', 'process/ku.mod',
         'process/src/api.ku', 'process/src/bridge.ku', 'process/src/ku.interop',
         'process/src/bindings.interop', 'process/src/bridge.h',
         'process/src/rust/Cargo.toml', 'process/src/rust/Cargo.lock',
         'process/src/rust/src/lib.rs')


def invoke(argv, cwd, *, env=None, failure=None):
    p = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, env=env,
                       capture_output=True, timeout=120)
    if failure is None:
        if p.returncode or p.stderr:
            raise ValueError((argv, p.returncode, p.stderr[:500]))
    elif p.returncode != 1 or p.stdout or failure not in p.stderr:
        raise ValueError((argv, p.returncode, p.stderr[:500], failure))
    return p.stdout


def copy_project(directory):
    for name in FILES:
        src = ROOT
        for part in name.split('/'):
            src /= part
            if src.is_symlink():
                raise ValueError(f'linked fixture {name}')
        dest = directory / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        with dest.open('xb') as out:
            out.write(src.read_bytes())


def digest(folder):
    # ku-package-tree-v1, the same ordered path/content fields as package.rs.
    result = sha256(b'ku-package-tree-v1\0')

    def include(root):
        for path in sorted(root.iterdir()):
            if path.is_symlink():
                raise ValueError('fixture contains a link')
            if path.is_dir():
                include(path)
            else:
                for data in (path.relative_to(folder).as_posix().encode(), path.read_bytes()):
                    result.update(len(data).to_bytes(8, 'little'))
                    result.update(data)
    include(folder)
    return 'sha256-' + result.hexdigest()


def graph_tests(bin_dir, temp):
    graph = bin_dir / 'ku-graph'
    root = temp / 'local project'
    copy_project(root)
    env = {'PATH': str(temp / 'absent')}
    stage = temp / 'staged'
    stage.mkdir()
    command = [graph, 'src/main.ku', '--stage-interop', stage]
    if invoke(command, root, env=env).splitlines() != MODULES:
        raise ValueError('wrong module closure')
    record = json.loads((stage / '.ku-interop.json').read_bytes())
    detail = json.loads((stage / '.ku-interop-rust.json').read_bytes())
    if (record['module'] != MODULES[-1].decode() or record['files']
            or [op['primitive'] for op in record['edits']] != ['__ku_interop_str'] * 3
            or {op['release'] for op in record['ops']} != {'owned_cstr:devtools_release'}):
        raise ValueError('wrong C ABI declaration')
    original = digest(root / 'process')
    lock = (root / 'ku.lock').read_text(encoding='utf-8')
    if (detail['manifest'] != 'rust/Cargo.toml' or detail['checksum'] != original
            or lock.count(original) != 2
            or set(detail['paths']) != {f.removeprefix('process/src/') for f in FILES
                                        if f.startswith('process/src/')}):
        raise ValueError('unauthenticated Rust inputs')
    for name in detail['paths']:
        if (stage / '.ku-interop' / name).read_bytes() != (root / 'process/src' / name).read_bytes():
            raise ValueError('input changed during staging: ' + name)
    inert = temp / 'inert'
    inert.mkdir()
    invoke([graph, 'src/child.ku', '--stage-interop', inert], root, env=env)
    if sorted(f.relative_to(inert).as_posix() for f in inert.rglob('*')) != ['src', 'src/child.ku']:
        raise ValueError('unused bridge was staged')

    def rejected(project, error):
        dest = project / 'rejected'
        dest.mkdir()
        invoke(command[:-1] + [dest], project, env=env, failure=error)
        if list(dest.iterdir()):
            raise ValueError('invalid graph published partial source files')

    # Re-seal negative descriptor variants so a stale digest cannot mask a
    # missing path, C ABI or toolchain validation. No original is changed.
    for number, (file, before, after, error) in enumerate([
        ('ku.interop', 'rust/Cargo.toml', '../Cargo.toml', b'unsafe'),
        ('ku.interop', 'bindings.interop', 'ku.interop', b'invalid Rust binding'),
        ('ku.interop', 'kind = "rust"', 'kind = "go"', b'expected a locked Rust'),
        ('bindings.interop', 'language = "c"', 'language = "cpp"', b'expected native C'),
        ('bindings.interop', 'owned_cstr:devtools_release', 'ambiguous', b'unrecognized'),
        ('bindings.interop', 'module = "bridge"', 'module = "api"', b'outside'),
        ('bindings.interop', 'header = "bridge.h"', 'target = "host"\nheader = "bridge.h"', b'unsupported'),
        ('rust/Cargo.lock', '', None, b'missing locked Rust'),
        ('rust/.cargo/config.toml', '', '# no build override', b'reserved'),
    ]):
        project = temp / f'bad-{number}'
        copy_project(project)
        target = project / 'process/src' / file
        if after is None:
            target.unlink()
        elif before:
            text = target.read_text(encoding='utf-8')
            if before not in text:
                raise ValueError('fixture drift')
            target.write_text(text.replace(before, after), encoding='utf-8')
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(after, encoding='utf-8')
        replacement = digest(project / 'process')
        (project / 'ku.lock').write_text(lock.replace(original, replacement), encoding='utf-8')
        rejected(project, error)

    for kind in ('tamper', 'link', 'foreign'):
        project = temp / kind
        copy_project(project)
        target = project / 'process/src/rust/src/lib.rs'
        if kind == 'tamper':
            target.write_text('// changed\n', encoding='utf-8')
            rejected(project, b'ku.lock does not match')
        elif kind == 'link':
            target.unlink()
            target.symlink_to(root / 'process/src/rust/src/lib.rs')
            rejected(project, b'link')
        else:
            with (project / 'src/main.ku').open('a', encoding='utf-8') as stream:
                stream.write('\nfn Leak(): str! { return __ku_interop_str("self","EnvText","X") }\n')
            rejected(project, b'outside')


def build(bin_dir, project, entry, binary):
    invoke([bin_dir / 'ku-stage5', 'build', entry, '--root', '.', '-o', binary], project)


def bridge_test(bin_dir, temp):
    # A separate consumer of the unchanged locked package. This is not
    # credited as an execution of apps/devtools/src/main.ku.
    project = temp / 'bridge'
    copy_project(project)
    entry = 'src/consumer.ku'
    (project / entry).write_text('''import { EnvText } from "@localprocess/bridge"
fn main(): null! {
    response = EnvText("KU_DEMO")?
    println(response)
    return ok(null)
}
''', encoding='utf-8')
    driver = bin_dir / 'ku-stage5'
    out = temp / 'emit'
    cmd = [entry, '--root', '.']
    invoke([driver, 'check', *cmd], project)
    ir = json.loads(invoke([driver, 'ir', *cmd], project))
    invoke([driver, 'emit-c', *cmd, '-o', out], project)
    if (ir != json.loads((out / 'link-plan.json').read_bytes())
            or not any(v['unit'].get('mode') == 'native-c' for v in ir['providers'])
            or (out / 'rust-target').exists()
            or (out / 'ku-rust/rust/Cargo.lock').read_bytes() != (project / 'process/src/rust/Cargo.lock').read_bytes()):
        raise ValueError('bad library source snapshot or IR')
    binary = temp / 'app'
    build(bin_dir, project, entry, binary)
    moved = binary.rename(temp / '中文 移动')
    text = '中文 "空格" ' + secrets.token_hex(8)
    answer = invoke([moved], temp, env={'KU_DEMO': text})
    if json.loads(answer) != {'error': '', 'value': text}:
        raise ValueError('wrong owned string result')
    absent = json.loads(invoke([moved], temp, env={}))
    if absent != {'error': 'environment variable is not set'}:
        raise ValueError('missing value handling changed')


def project_test(bin_dir, temp):
    project = temp / 'full'
    copy_project(project)
    child, parent = temp / '子 进程', temp / '主 进程'
    build(bin_dir, project, 'src/child.ku', child)
    build(bin_dir, project, 'src/main.ku', parent)
    text = '开发版 "参数" ' + secrets.token_hex(8)
    payload = json.dumps([text, '', 'a b', '--'], ensure_ascii=False, separators=(',', ':'))
    data = invoke([parent], temp, env={'KU_DEV_CHILD': str(child), 'KU_DEV_TEXT': text})
    if data != f'exit=0\nstdout={payload}\n\nstderr=\n'.encode():
        raise ValueError('devtools parent/child output mismatch')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage5', type=Path)
    parser.add_argument('--link', action='store_true')
    parser.add_argument('--devtools', action='store_true')
    args = parser.parse_args()
    bin_dir = args.stage5.resolve() / 'bin'
    with tempfile.TemporaryDirectory(prefix='ku-rust-') as name:
        temp = Path(name).resolve()
        graph_tests(bin_dir, temp)
        print('locked Rust package scan passed', flush=True)
        if args.link:
            bridge_test(bin_dir, temp)
            print('direct Rust C ABI consumer passed', flush=True)
        if args.devtools:
            project_test(bin_dir, temp)
            print('devtools parent and child passed', flush=True)


if __name__ == '__main__':
    main()
