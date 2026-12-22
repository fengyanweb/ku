#!/usr/bin/env python3
"""Verify a Ku-built module scanner using the scanner's own complete sources."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def rebuild(tools, source, work, cc):
    # The app contains the Ku launcher, scanner, IR reader and provider compiler.
    # No Stage0 CLI or SDK is copied into this project.
    graph = tools / 'bin/ku-graph'
    driver = tools / 'bin/ku-stage5'
    inventory = source / 'bootstrap/stage5/graph.sources'
    entry = 'bootstrap/stage5/graph.ku'
    manifest = inventory.read_bytes()
    files = {}
    for name in manifest.decode('utf8').splitlines():
        if (not name.endswith('.ku') or Path(name).is_absolute() or '..' in Path(name).parts
                or name in files or (source / name).resolve(strict=True) != source / name):
            raise ValueError(name)
        target = work / 'inputs' / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / name, target)
        files[name] = digest(target)
    home = work / 'home'
    temp = work / 'temp'
    private = work / 'tools'
    for directory in (home, temp, private):
        directory.mkdir()
    for name in ('ld', 'as', 'xcrun', 'clang'):
        tool = shutil.which(name)
        if tool:
            (private / name).symlink_to(tool)
    env = dict(PATH=str(private), HOME=str(home), TMPDIR=str(temp), LC_ALL='C')
    project = work / 'inputs'

    def run(*command):
        p = subprocess.run(command, cwd=project, env=env, capture_output=True,
                           stdin=subprocess.DEVNULL, timeout=600, check=False)
        if p.returncode or p.stderr:
            raise ValueError((command, p.returncode, p.stderr[:800]))
        return p.stdout

    if run(graph, entry) != manifest:
        raise ValueError('unexpected seed closure')
    result = work / 'next'
    run(driver, 'build', entry, '--root', '.', '--cc', cc, '-o', result)
    if any(temp.iterdir()):
        raise ValueError('build left temporary files')
    if run(result, entry) != manifest:
        raise ValueError('unexpected next scanner closure')
    if files != {name: digest(project / name) for name in files}:
        raise ValueError('scanner inputs changed')
    tools_used = {name: digest(tools / 'bin' / name) for name in
                  ('ku-graph', 'ku-bootstrap', 'ku-stage5', 'ku-flow')}
    return dict(boot=tools_used, sources=files, next=digest(result), cc=cc)


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('stage', type=Path)
    args.add_argument('--source', type=Path, help='scanner source root (default installed stage)')
    args.add_argument('--cc', default='clang')
    opts = args.parse_args()
    command = shutil.which(opts.cc)
    if not command:
        args.error('missing C compiler')
    with tempfile.TemporaryDirectory(prefix='ku-graph-bootstrap-') as directory:
        print(json.dumps(rebuild(opts.stage.resolve(strict=True),
                                 (opts.source or opts.stage).resolve(strict=True),
                                 Path(directory).resolve(), command), indent=2))
