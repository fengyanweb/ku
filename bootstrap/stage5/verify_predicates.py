#!/usr/bin/env python3
"""Exercise the linked checked-result predicate independently of fallback paths."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile


def invoke(root, *args):
    return subprocess.run(args, cwd=root, input=b'', capture_output=True, timeout=60)


def test(stage, folder, root):
    fixtures = sorted(folder.glob('*.ku'))
    if len(fixtures) != 8:
        raise ValueError('incomplete predicate fixture set')
    for source in fixtures:
        name = source.stem
        shutil.copyfile(source, root / 'main.ku')
        output = root / name
        graph = invoke(root, stage / 'ku-graph', 'main.ku')
        if graph.returncode:
            raise RuntimeError((name, graph.stderr))
        (root / 'modules.txt').write_bytes(graph.stdout)
        unit = invoke(root, stage / 'ku-bootstrap', 'emit-unit-plan', 'modules.txt', 'main')
        bad = name.startswith('reject_')
        if bad:
            reason = b'linked_cloned_comparison' if name == 'reject_clone_int' else b'linked_checked_comparison'
            if unit.returncode != 1 or reason not in unit.stderr:
                raise RuntimeError((name, unit.returncode, unit.stderr[:500]))
        elif unit.returncode != 0:
            raise RuntimeError((name, unit.stderr[:500]))
        build = invoke(root, stage / 'ku-stage5', 'build', 'main.ku', '--root', '.', '-o', output)
        if bad:
            if build.returncode != 1 or output.exists():
                raise RuntimeError((name, 'accepted invalid comparison', build.stderr))
        else:
            if build.returncode:
                raise RuntimeError((name, build.stderr[:500]))
            run = invoke(root, output)
            if name == 'error_propagated':
                if run.returncode != 1 or b'upstream' not in run.stderr or b'predicate evaluated' in run.stderr:
                    raise RuntimeError((name, run.returncode, run.stderr))
            elif run.returncode or run.stdout or run.stderr:
                raise RuntimeError((name, run.returncode, run.stdout, run.stderr))
        print(name, 'ok', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('bin', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku predicate ') as temp:
        test(args.bin.resolve(strict=True), Path(__file__).resolve().parent / 'tests/predicate', Path(temp))
