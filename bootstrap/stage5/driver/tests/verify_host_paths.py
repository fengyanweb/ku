#!/usr/bin/env python3
"""Exercise driver_run with strict C diagnostics, collisions and cleanup."""
import argparse
from hashlib import sha256
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent


def check(ok, detail):
    if not ok:
        raise AssertionError(detail)


def digest(data):
    return sha256(data).hexdigest()


def tree(folder):
    return {p.name: digest(p.read_bytes()) for p in folder.iterdir()}


def command(cwd, *cmd, timeout=60):
    result = subprocess.run(cmd, cwd=cwd, check=True, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=timeout)
    check(result.stderr == b"", result.stderr)
    return result.stdout


def check_paths(tmp, project, cc):
    work = tmp / 'run-paths'
    work.mkdir()
    src = project / 'src'
    exe = work / 'host child'
    command(work, cc, '-std=c11', '-O1', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
                '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', src,
                src / 'host.c', HERE / 'host_paths.c', '-o', exe)
    cases = [
        ('unicode', 'quiet', 'strict', '', '输出 file %🙂', None),
        ('absolute', 'quiet', 'strict', '', 'absolute', None),
        ('warning', 'warning', 'ordinary', '', 'stdout', None),
        ('strict', 'warning', 'strict', 'child diagnostic', 'stdout', None),
        ('failure', 'failure', 'ordinary', 'child diagnostic', 'stdout', None),
        ('existing-output', 'quiet', 'strict', '<null>', 'stdout', 'stdout'),
        ('existing-sidecar', 'quiet', 'strict', '<null>', 'stdout', 'stdout.err'),
        ('no-redirection', 'quiet', 'ordinary', '', '', None),
    ]
    for label, child, mode, message, filename, existing in cases:
        cwd = work / label
        cwd.mkdir()
        wanted = {}
        if existing:
            (cwd / existing).write_bytes(b'preserve')
            wanted[existing] = b'preserve'
        # On sidecar collision driver_run has already created the output.
        # It closes it without running a child and preserves the unrelated file.
        if filename and filename != existing:
            wanted[filename] = b'' if existing else b'child stdout\n'
        output = str(cwd / filename) if label == 'absolute' else filename
        packed = ''.join(str(len(arg.encode())) + ':' + arg for arg in (str(exe), child))
        stdout = command(cwd, exe, packed, output, mode, message, timeout=10)
        check(stdout == (b'' if filename else b'child stdout\n'), label)
        check(tree(cwd) == {key: digest(value) for key, value in wanted.items()}, label)
    print(len(cases), 'host runtime checks passed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cc', default='clang')
    with TemporaryDirectory() as tmp:
        check_paths(Path(tmp), HERE.parent, parser.parse_args().cc)
