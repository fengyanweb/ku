"""Assembly must fail closed and leave no partial destination on input drift."""
import argparse
import contextlib
import io
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from attach_http import assemble, client, inventory, need, sha


def check(args):
    with tempfile.TemporaryDirectory(prefix='ku-assembly-') as tmp:
        root = Path(tmp).resolve(strict=True)
        proof = root / 'proof'
        proof.mkdir()
        for key in ('accepted.json', 'inputs.json', 'build.json', 'generator',
                    'declarations.stdout', 'generate.stdout', 'relocated.stdout', 'dependencies.stdout'):
            shutil.copy2(args.proof / key, proof / key)
        for key in ('runtime', 'sdk'):
            shutil.copytree(args.package / key, root / 'bundle' / key)
        shutil.copytree(args.pg, root / 'base')
        args.pg, args.proof, args.package = root / 'base', proof, root / 'bundle'
        args.out = root / 'image'
        original = inventory(root)

        def reject(label, reason):
            try:
                assemble(args)
            except ValueError as error:
                need(reason in str(error), (label, error))
                need(not os.path.lexists(args.out), 'partial destination')
                print('rejected', label)
                return
            raise AssertionError(('unexpected assembly', label))

        seal = args.seal
        args.seal = '0' * 64
        reject('wrong seal', 'wrong SHA256')
        args.seal = seal
        for entry, reason in (
            ('base/task-pg/generator', 'PG compiler source drift'),
            ('proof/generator', 'generator identity'),
            ('proof/inputs.json', 'wrong SHA256'),
            ('proof/relocated.stdout', 'generator replay'),
            ('bundle/sdk/' + client.LIB, 'identity mismatch'),
            ('bundle/runtime/base.h', 'identity mismatch'),
        ):
            target = root / entry
            valid_size = target.stat().st_size
            with target.open('ab') as f:
                f.write(b'x')
            reject(entry, reason)
            with target.open('rb+') as f:
                f.truncate(valid_size)
        (proof / 'ku-runtime.d').mkdir()
        reject('unexpected bridge', 'generator identity')
        (proof / 'ku-runtime.d').rmdir()
        generator = proof / 'generator'
        allowed = generator.stat().st_mode
        generator.chmod(0o600)
        reject('missing execute permission', 'generator identity')
        generator.chmod(allowed)
        need(inventory(root) == original, 'test did not restore inputs')
        with contextlib.redirect_stdout(io.StringIO()):
            assemble(args)
        need(sha(args.out / 'manifest.json') == args.expected, 'unmatched restored image')
        need(inventory(args.out / 'task-pg') == inventory(args.pg / 'task-pg'), 'PG changed')
        before = inventory(args.out)
        try:
            assemble(args)
        except ValueError as error:
            need('fresh output' in str(error), error)
        else:
            raise AssertionError('overwrote existing destination')
        need(inventory(args.out) == before, 'destination modified')
        print('restored and protected', args.expected)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ('pg', 'proof', 'package'):
        cli.add_argument('--' + key, required=True, type=Path)
    for key in ('pg-sha', 'seal', 'expected'):
        cli.add_argument('--' + key, required=True)
    check(cli.parse_args())
