"""Run the existing relocation and C/link checks on a separately sealed, static-host generator."""
import argparse
import os
from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(HERE), str(HERE.parent)]
from prepare import inventory, load, need, sha
from copy_task_http import sdk_files, verify_templates
from verify_task_http import MODULE, exercise


def check(args):
    stage = args.stage.resolve(strict=True)
    driver = stage / 'bin/ku-stage5'
    need(sha(driver) == args.driver_sha and os.access(driver, os.X_OK), 'launcher identity')
    package = load(args.manifest.resolve(strict=True), args.seal)
    pin = package['http_build']['emit']
    expected = {k[len('task-http/'):]: v for k, v in package['inputs'].items()
                if k.startswith('task-http/')}
    need(pin == expected['generator'] and
         all(k == 'generator' or k.startswith(('sdk/', 'runtime/')) for k in expected),
         'expected standalone generator with runtime and SDK')

    def verify(root):
        got = inventory(root)
        need(got == expected and os.access(root / 'generator', os.X_OK),
             'HTTP component does not match the assembly')
        verify_templates(root / 'runtime')
        sdk_files(root / 'sdk', True)
        return got

    component = stage / MODULE / 'runtime/task-http'
    before = verify(component)
    with tempfile.TemporaryDirectory(prefix='linked-http-') as temp:
        exercise(args, Path(temp).resolve(), stage, 'self-built emitter', verify)
    need(before == verify(component) and sha(driver) == args.driver_sha,
         'installation changed during verification')


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ('stage', 'manifest', 'source', 'reference'):
        cli.add_argument('--' + name, type=Path, required=True)
    for name in ('driver-sha', 'seal'):
        cli.add_argument('--' + name, required=True)
    cli.add_argument('--cc', default='clang')
    cli.add_argument('--release', action='store_true')
    check(cli.parse_args())
