"""Verify the scanner's native tree reader and an optional built ku-graph."""
from argparse import ArgumentParser
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from graph_bridge import HERE, checked as read

DOMAIN = b'ku-package-tree-v1\0'
DESCRIPTOR = b'kind = "native"'
MANIFEST = b'name = "math"'
BASE_PATHS = b'ku.mod\nsrc/ku.interop\n'


def check(ok, why):
    if not ok:
        raise ValueError(why)


def adapter():
    return {k: read(HERE / k if k.startswith('tree_stream') else HERE / 'driver/src' / k)
            for k in ('tree_stream.c', 'tree_stream.h', 'host.h', 'sha256.c')}


def files(root):
    for path in sorted(root.iterdir(), key=lambda f: os.fsencode(f.name)):
        check(not path.is_symlink(), path)
        if path.is_dir():
            yield from files(path)
        else:
            check(path.is_file(), path)
            yield path


def oracle(root):
    h = sha256(DOMAIN)
    framed = len(DOMAIN)
    ordered = bytearray()
    for file in files(root):
        relative = os.fsencode(file.relative_to(root))
        check(b'\n' not in relative, relative)
        ordered += relative + b'\n'
        size = file.stat().st_size
        prefix = len(relative).to_bytes(8, 'little') + relative + size.to_bytes(8, 'little')
        h.update(prefix)
        framed += len(prefix) + size
        count = 0
        with file.open('rb') as f:
            for chunk in iter(lambda: f.read(65536), b''):
                h.update(chunk)
                count += len(chunk)
        check(count == size, 'input changed')
    return bytes(ordered), h.hexdigest(), framed


def run(cmd, cwd, data=b'', status=0, *, env=None, timeout=20):
    p = subprocess.run(cmd, cwd=cwd, input=data, stdout=subprocess.PIPE,
                       stderr=subprocess.PIPE, env=env, timeout=timeout)
    check(p.returncode == status, (cmd, p.returncode, p.stdout[:200], p.stderr[:350]))
    return p


def compile_probe(tmp, cc, sanitize):
    for key, value in adapter().items():
        (tmp / key).write_bytes(value)
    (tmp / 'probe.c').write_bytes(read(HERE / 'verify_tree_stream.c'))
    flags = [cc, '-std=c11', '-Werror', '-Wall', '-Wextra', '-Wpedantic', '-O2']
    if sanitize:
        flags += ['-fsanitize=address,undefined', '-fno-sanitize-recover=all',
                  '-fno-omit-frame-pointer']
    run(flags + ['-fsyntax-only', 'tree_stream.c'], tmp)
    run(flags + ['probe.c', '-o', 'probe'], tmp, timeout=60)
    return tmp / 'probe'


def probe_checks(exe, tmp):
    cases = 0

    def probe(root, order, *, mode='normal', expected=None, error=None, rc=1):
        nonlocal cases
        p = run([exe, root, mode], tmp, order, status=rc if error else 0)
        check(not p.stderr, p.stderr[:300])
        if error:
            check(p.stdout.startswith(b'!') and error in p.stdout, (mode, p.stdout[:120]))
        else:
            check(p.stdout == expected + b'\n', (mode, p.stdout[:140], expected))
        cases += 1

    def good(root, *, mode='normal', header=DESCRIPTOR):
        order, h, _ = oracle(root)
        probe(root, order, expected=h.encode() + header, mode=mode)

    root = tmp / '依赖 目录'
    sub = root / 'src'
    sub.mkdir(parents=True)
    manifest, desc = root / 'ku.mod', sub / 'ku.interop'
    manifest.write_bytes(MANIFEST)
    for data in (DESCRIPTOR, DESCRIPTOR + b'\n', DESCRIPTOR + b'\r\nmore',
                 DESCRIPTOR + b'\n' + b'X' * 16400):
        desc.write_bytes(data)
        good(root)
    for data in (DESCRIPTOR + b'\0trailing', b'Z' * 34, b'', '非 ASCII'.encode()):
        desc.write_bytes(data)
        good(root, header=b'')
    desc.write_bytes(DESCRIPTOR + b'\r\n')
    for mode in ('byte', 'retry'):
        good(root, mode=mode)
    for mode in ('eintr', 'io', 'short'):
        probe(root, BASE_PATHS, mode=mode, error=b'failed package read')
    probe(root, BASE_PATHS, mode='extra', error=b'changed')
    for mode in ('digest-oom', 'result-oom'):
        probe(root, BASE_PATHS, mode=mode, error=b'out of memory', rc=2)
    nested = sub / 'a'
    nested.mkdir()
    leaf = nested / 'X.ku'
    leaf.write_bytes(b'x')
    (sub / 'a.txt').write_bytes(b'Y')
    target = sub / '边界.txt'
    target.write_bytes(b'')
    _, _, minimum = oracle(root)
    for residue in (0, 1, 2, 55, 56, 57, 62, 63):
        target.write_bytes(b'0' * ((residue - minimum) % 64))
        good(root)
    for size in (0, 1, 63, 64, 65, 16383, 16384, 16385):
        target.write_bytes(b'\0' * size)
        good(root)
    for chars in ('é', '中', '🐏', '\U0010ffff'):
        sequence = chars.encode()
        for i in range(1, len(sequence)):
            target.write_bytes(b'x' * (16384-i) + sequence + b'\0')
            good(root)
    order, _, _ = oracle(root)
    probe(root, b''.join(sorted(order.splitlines(keepends=True))), error=b'unordered')
    for invalid in (b'\xff', b'\x80', b'\xc0\x80', b'\xc2', b'\xe0\x80\x80',
                    b'\xed\xa0\x80', b'\xf0\x80\x80\x80', b'\xf4\x90\x80\x80',
                    b'\xf5\x80\x80\x80', b'\xe1\x80x'):
        target.write_bytes(b'x' * 16383 + invalid)
        probe(root, order, error=b'UTF-8')
    other = sum(p.stat().st_size for p in files(root) if p != target)
    with target.open('wb') as f:
        f.truncate(10000000 - other)
    good(root)
    with target.open('ab') as f:
        f.write(b'!')
    probe(root, order, error=b'checksum limits')
    target.unlink()
    probe(root, BASE_PATHS[::-1], error=b'invalid')
    probe(root, b'ku.mod\n', error=b'expected authenticated')
    probe(root, b'src/ku.interop\n', error=b'expected authenticated')
    probe(root, b'ku.mod\nku.mod\n', error=b'unordered')
    probe(root, b'a' * 513 + b'\n', error=b'invalid')
    probe(root, b'\xff\n', error=b'invalid')
    probe(root, b'src\\x\n', error=b'invalid')
    for path in (b'../ku.mod', b'src/../ku.mod', b'src//ku.interop', b'./ku.mod',
                 b'/ku.mod', b'src/ku.interop/', b'missing', b'src'):
        probe(root, path + b'\n', error=b'regular')
    symlink = tmp / 'link'
    symlink.symlink_to(root, target_is_directory=True)
    probe(symlink, BASE_PATHS, error=b'canonical')
    probe(symlink / 'src', BASE_PATHS, error=b'canonical')
    (sub / 'bad').symlink_to(leaf)
    probe(root, b'src/bad\n', error=b'regular')
    (sub / 'loop').symlink_to(sub, target_is_directory=True)
    probe(root, b'src/loop/ku.interop\n', error=b'regular')
    fifo = sub / 'fifo'
    os.mkfifo(fifo)
    probe(root, b'src/fifo\n', error=b'regular')
    levels = sub
    for _ in range(15):
        levels = levels / 'level'
        levels.mkdir()
    (levels / 'read').touch()
    paths = BASE_PATHS + os.fsencode((levels / 'read').relative_to(root)) + b'\n'
    paths = b''.join(sorted(paths.splitlines(keepends=True)))
    h = sha256(DOMAIN)
    for path in paths.splitlines():
        for data in (path, (root / os.fsdecode(path)).read_bytes()):
            h.update(len(data).to_bytes(8, 'little') + data)
    probe(root, paths, expected=h.hexdigest().encode()+DESCRIPTOR)
    (levels / 'extra').mkdir()
    (levels / 'extra/read').touch()
    key = os.fsencode((levels / 'extra/read').relative_to(root))
    probe(root, key + b'\n', error=b'regular')
    # Independent boundary fixtures, excluding earlier negative inputs.
    many = tmp / 'count'
    (many / 'src').mkdir(parents=True)
    (many / 'src/ku.interop').write_bytes(DESCRIPTOR)
    (many / 'ku.mod').write_bytes(MANIFEST)
    for i in range(254):
        (many / f'src/f{i:03}').touch()
    good(many)
    (many / 'src/z').touch()
    probe(many, oracle(many)[0], error=b'path list')
    print(json.dumps(dict(probe_checks=cases, live_fds_unchanged=True)), flush=True)


def integration(graph, tmp):
    # A project with no foreign runtime must never load the bridge, even
    # if the scanner was moved and its optional companion was not moved.
    import runpy
    make_project = runpy.run_path(str(HERE / 'packages/verify.py'))['make_project']
    nocodec = tmp / 'isolated-graph'
    shutil.copy2(graph, nocodec)
    plain = tmp / 'plain'
    make_project(plain)
    entry = 'src/main.ku'
    isolated = {'PATH': str(tmp / 'disabled')}
    output = run([nocodec, entry], plain, env=isolated)
    check(output.stdout == b'src/main.ku\ncore/src/data.ku\nlib/src/more.ku\n' and
          not output.stderr, output)
    large = tmp / '外部 依赖'
    make_project(large, interop=True)
    pkg = large / 'lib'
    lock = large / 'ku.lock'
    old_hash = oracle(pkg)[1]
    # 1 MB + 1, deliberately over the plain text file operation bound.
    source = pkg / 'src/long.c'
    with source.open('wb') as f:
        f.truncate(1000001)
    new_hash = oracle(pkg)[1]
    text = read(lock).decode()
    check(text.count(old_hash) == 2, 'bad fixture checksum')
    lock.write_text(text.replace(old_hash, new_hash))
    absent = run([nocodec, entry], large, status=1, env=isolated)
    check(not absent.stdout and absent.stderr, 'missing bridge was not diagnosed')
    ready = run([graph, entry], large, env=isolated)
    check(ready.stdout == b'src/main.ku\ncore/src/data.ku\n' and not ready.stderr, ready)
    with source.open('r+b') as f:
        f.seek(-1, 2)
        f.write(b'!')
    dest = tmp / 'stage'
    dest.mkdir()
    bad = run([graph, entry, '--stage', dest], large, env=isolated, status=1)
    check(not bad.stdout and b'ku.lock does not match' in bad.stderr and
          not list(dest.iterdir()), bad.stderr)
    print('verified optional scanner bridge, missing companion, large tree and changed byte')


if __name__ == '__main__':
    p = ArgumentParser(description=__doc__)
    p.add_argument('--graph', type=Path)
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    options = p.parse_args()
    with TemporaryDirectory(prefix='ku-stream-') as folder:
        tmp = Path(folder).resolve()
        probe_checks(compile_probe(tmp, options.cc, options.sanitize), tmp)
        if options.graph:
            integration(options.graph.resolve(strict=True), tmp)
