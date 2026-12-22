"""Bind an independently linked HTTP emitter to a staged PG compiler.

Only assembly needs this script. The installed Ku driver rechecks the linked
emitter before and after use, and checks the same runtime and SDK as before.
The two pins must come from independently accepted receipts.
"""
from pathlib import Path
import argparse
import json
import os
import shutil
import sys
import tempfile

from prepare import inventory, load, need, replace, sha
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import copy_task_http as client


def bind_http(proof, seal, package):
    receipt = load(proof / 'accepted.json', seal)
    build = load(proof / 'build.json', receipt['build'])
    inputs = load(proof / 'inputs.json', build['inputs'])
    run = receipt['replay']
    binary = proof / 'generator'
    pin = sha(binary)
    need(os.access(binary, os.X_OK) and not os.path.lexists(proof / 'ku-runtime.d')
         and pin == build['generator'] == receipt['generator'] == run['moved_binary']
         and receipt['objects'] == build['objects'] > 0, 'generator identity')
    need(inputs['sources'] == client.tool_sources(client.CLIENT)
         and inputs['lock'] == client.SOURCE
         and inputs['image']['bin/ku-stage5'] == receipt['compiler'], 'generator sources')
    need(run['altered_template'],
         'template rejection missing')
    need(run['missing_main'] and run['records'] > 0
         and run['declarations'] == sha(proof / 'declarations.stdout')
         and run['c'] == sha(proof / 'generate.stdout') == sha(proof / 'relocated.stdout'),
         'generator replay')
    linkage = (proof / 'dependencies.stdout').read_bytes()
    need(b'libSystem' in linkage and b'ku-runtime.d' not in linkage and
         b'libku_bridge' not in linkage, 'unexpected external bridge')
    sdk = client.sdk_files(package / 'sdk', True)
    runtime = client.verify_templates(package / 'runtime')
    expected = {'runtime/' + k: v for k, v in runtime.items()}
    expected['runtime/manifest.json'] = client.TEMPLATES
    expected.update({'sdk/' + k: sha(v) for k, v in sdk.items()})
    need(inputs['reference']['runtime_manifest'] == client.TEMPLATES and
         inputs['reference']['archive'] == client.ARCHIVE and
         inputs['reference']['sdk_manifest'] == client.SDK, 'runtime identities')
    return binary, pin, expected


def assemble(args):
    data = load(args.pg / 'manifest.json', args.pg_sha)
    prior = data['inputs']
    need(inventory(args.pg) == dict(prior, **{'manifest.json': args.pg_sha}) and
         all(k.startswith(('driver/', 'task-pg/')) for k in prior) and
         'task-pg/generator' in prior, 'PG compiler source drift')
    generator, pin, expected = bind_http(args.proof, args.seal, args.package)
    out = args.out.absolute()
    need(out.resolve() == out and not os.path.lexists(out) and
         all(p not in out.parents for p in (args.pg, args.proof, args.package)),
         'need fresh output outside the inputs')
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        root = Path(tmp) / 'image'
        root.mkdir(mode=0o700)
        for key in ('driver', 'task-pg'):
            shutil.copytree(args.pg / key, root / key)
        need(inventory(root) == prior, 'changed PG input')
        task = root / 'task-http'
        task.mkdir()
        for group in ('sdk', 'runtime'):
            shutil.copytree(args.package / group, task / group)
        shutil.copy2(generator, task / 'generator')
        need(inventory(task) == dict(expected, generator=pin), 'changed HTTP input')
        # In this build the native host is linked into the generator itself.
        # Only replace the two exact legacy bindings. Template, SDK and all
        # before/after integrity checks still run in the installed driver.
        selector = root / 'driver/src/task_runtime.ku'
        replace(selector, client.TOOL, pin)
        replace(selector, f'    checkedFile(base.clone()+"/{client.BRIDGE}","{client.DYLIB}")?\n', '')
        replace(selector, 'its only Ku native bridge and', 'with its linked host and')
        need(client.BRIDGE not in selector.read_text() and sha(generator) == pin,
             'stale bridge or generator')
        data.update(inputs=inventory(root), http_build=dict(acceptance=args.seal, emit=pin))
        manifest = root / 'manifest.json'
        manifest.write_text(json.dumps(data, sort_keys=True, indent=2) + '\n')
        need(not os.path.lexists(out), 'destination appeared')
        root.rename(out)
    print(sha(out / 'manifest.json'))


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ('pg', 'proof', 'package', 'out'):
        cli.add_argument('--' + key, required=True, type=Path)
    for key in ('pg-sha', 'seal'):
        cli.add_argument('--' + key, required=True)
    opts = cli.parse_args()
    for key in ('pg', 'proof', 'package'):
        setattr(opts, key, getattr(opts, key).absolute())
    assemble(opts)
