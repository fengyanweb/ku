#!/usr/bin/env python3
r"""Prepare a source kit once from separately verified Stage5 rebuilds.

Specify each receipt as FILE SHA256. Supply hashes from independent acceptance
records. The six executables come from their respective rebuild directories.
The installed stage supplies only the byte oracle, locked sources and runtime.
The result is a local build input, not a full-language self-hosting assertion.
Subsequent generations use rebuild-family.sh with no Python dependency.

Example with receipt paths and independently recorded digests in variables:

    python3 -I -B assemble_family.py --stage "$STAGE" \
        --identity "$IMAGE/identity.json" "$IMAGE_SHA" \
        --core "$DIRECT/verified.json" "$CORE_SHA" \
        --launcher "$DRIVER/receipt.json" "$DRIVER_SHA" \
        --scanners "$READERS/comparison.json" "$READERS_SHA" \
        --http "$HTTP/component.json" "$HTTP_SHA" \
        --pg "$PG/component.json" "$PG_SHA" \
        --expect "$SEAL" --out "$KIT"
    sh rebuild-family.sh "$KIT" "$GEN1" "$SEAL"
    sh rebuild-family.sh "$GEN1/next" "$GEN2" "$SEAL"

Keep each receipt beside its original outputs. For a new kit only, omit
--expect and retain the printed digest as SEAL for both shell invocations.
"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile


SHARE = 'bootstrap/stage5/'
RUNTIME = SHARE + 'runtime/'
CORE = 'bin/ku-bootstrap'
LAUNCHER = 'bin/ku-stage5'
SCANNERS = {'graph': 'ku-graph', 'flow': 'ku-flow'}


def require(ok, why):
    if not ok:
        raise ValueError(why)


def directory(path):
    require(path.resolve(strict=True) == path and path.is_dir(), f'not a plain directory: {path}')
    return path


def regular(path):
    require(path.resolve(strict=True) == path and stat.S_ISREG(path.lstat().st_mode),
            f'not a regular file: {path}')


def digest(path):
    regular(path)
    h = sha256()
    with path.open('rb') as src:
        for block in iter(lambda: src.read(131072), b''):
            h.update(block)
    return h.hexdigest()


def unique(items):
    result = {}
    for key, value in items:
        require(key not in result, f'duplicate JSON key: {key}')
        result[key] = value
    return result


def load(path, pin):
    regular(path)
    data = path.read_bytes()
    require(sha256(data).hexdigest() == pin, f'incorrect receipt digest: {path}')
    return json.loads(data, object_pairs_hook=unique)


def below(index, prefix):
    return {k[len(prefix):]: v for k, v in index.items() if k.startswith(prefix)}


def inventory(root):
    result = {}

    def visit(folder):
        for item in folder.iterdir():
            if stat.S_ISDIR(item.lstat().st_mode):
                visit(item)
            else:
                result[item.relative_to(root).as_posix()] = digest(item)

    visit(directory(root))
    return result


def require_name(name):
    # Use precisely the names that the POSIX rebuilder's SHA256SUMS reader accepts.
    require(re.fullmatch(r'(stage5|projects)/[a-zA-Z0-9.+_/-]+', name) and
            not set(name.split('/')).intersection(('', '.', '..')), f'invalid kit name: {name}')


def installation(stage, system):
    files = below(system['products'], 'stage5/')
    require(inventory(stage) == files, 'installation differs from the trusted product inventory')
    nested = load(stage / 'sha256.json', files['sha256.json'])
    require('sha256.json' not in nested and {**nested, 'sha256.json': files['sha256.json']} == files,
            'inconsistent installed sha256.json')
    chain = load(stage / SHARE / 'chain.json', files[SHARE + 'chain.json'])
    require(chain['status'] == 'passed' and chain['sanitizers'] == 'required' and
            chain['comparison']['c_and_plans_identical'] is True and
            chain['comparison']['objects_identical'] is True and
            chain['stage3']['sha256'] == chain['fourth_sha256'] == system['core'] == files[CORE] and
            chain['launcher_sha256'] == system['launcher'] == files[LAUNCHER] and
            chain['flow']['sha256'] == files['bin/ku-flow'] and
            chain['graph_sha256'] == files['bin/ku-graph'], 'incomplete compiler chain')
    return files, chain


def core_source(root, receipt, files, chain):
    data = load(root / 'inputs.json', receipt['input_sha256'])
    comparison = receipt['comparison']
    require(receipt['stage3_byte_identical'] is True and
            receipt['identity']['sha256'] == receipt['identity']['producer_sha256'] == files[CORE] and
            data['manifest_sha256'] == files['sha256.json'] and
            data['launcher_sha256'] == files[LAUNCHER] and
            data['chain_sha256'] == files[SHARE + 'chain.json'] and
            data['raw_chain'] == chain['raw_chain'] and
            comparison['c_files'] == comparison['plans'] == comparison['strict_objects'] ==
            comparison['providers'] == chain['comparison']['providers'] > 0 and
            comparison['modules'] == chain['modules'], 'wrong direct core proof')
    binary = root / 'product/ku-bootstrap'
    require(digest(binary.parent / 'units/ledger.json') == receipt['identity']['ledger_sha256'],
            'core build ledger changed')
    return binary


def launcher_source(root, receipt, pin, files, chain):
    driver = below(files, SHARE + 'driver/')
    inputs = {k: v for k, v in driver.items() if not k.startswith('tests/')}
    require(receipt['input'] == inputs and 'src/main.ku' in inputs and
            receipt['components'][CORE] == files[CORE] and
            receipt['tool'] == chain['launcher_generations'][-1]['result'] == files[LAUNCHER] and
            pin == chain['launcher_build_proof'] == chain['launcher_generations'][-1]['receipt'],
            'launcher sources or generation do not match the installation')
    return root / 'next' / LAUNCHER


def scanners(root, receipt, files, tools, projects):
    data = load(root / 'inputs.json', receipt['inputs'])
    projection = load(root / 'project-sha256.json', receipt['projection'])
    require(data['stage5'] == files['sha256.json'] and data['projection'] == projection and
            data['launcher'] == receipt['launcher'] == files[LAUNCHER] and
            data['core'] == receipt['core'] == files[CORE] and
            'src/bootstrap/stage5/graph.ku' in projection, 'wrong scanner input projection')
    projects['scanner'] = root / 'project', projection
    for kind, tool in SCANNERS.items():
        record = receipt['binaries'][tool]
        built = load(root / kind / 'built.json', record['receipt'])
        key = 'bin/' + tool
        require(record['identical'] is True and
                record['installed'] == record['rebuilt'] == built['sha256'] == files[key],
                f'wrong scanner output: {tool}')
        tools[key] = root / kind / tool


def component(kind, root, receipt, files, tools, projects):
    data = load(root / 'inputs.json', receipt['inputs'])
    result = load(root / 'comparison.json', receipt['comparison'])
    build = load(root / 'build.json', receipt['build'])
    prefix = RUNTIME + 'task-' + kind + '/'
    target = prefix + 'generator'
    require(receipt['component'] == data['component'] == kind and
            data['issuer'] == receipt['issuer'] == files[LAUNCHER] and
            data['installation'] == files['sha256.json'] and
            build['inputs'] == receipt['inputs'] and result['proof'] == receipt['build'] and
            build['objects'] == receipt['objects'] == result['objects'] > 0 and
            result['identical'] is True and result['c_identical'] is True and
            result['c'] == result['expected_c'] == receipt['c'] and
            result['generator'] == result['expected'] == build['generator'] ==
            receipt['generator'] == files[target] and
            result['templates'] == below(files, prefix + 'runtime/') and
            'src/main.ku' in data['sources'], f'wrong {kind} component proof')
    tools[target] = root / 'generator'
    projects[kind] = root / ('consumer' if kind == 'http' else 'project'), data['sources']


def collect(stage, proof):
    files, chain = installation(stage, proof['identity'][1])
    tools = {CORE: core_source(*proof['core'][:2], files, chain),
             LAUNCHER: launcher_source(*proof['launcher'], files, chain)}
    projects = {}
    scanners(*proof['scanners'][:2], files, tools, projects)
    for key in ('http', 'pg'):
        component(key, *proof[key][:2], files, tools, projects)

    executable = {k for k in files if (stage / k).stat().st_mode & 0o111}
    require(executable == set(tools), 'unexpected executable set')
    plan = {}
    for name, pin in files.items():
        original = stage / name
        src = tools.get(name, original)
        if name in tools:
            require(digest(src) == pin and os.access(src, os.X_OK) and not src.samefile(original),
                    f'missing independent binary: {name}')
        plan['stage5/' + name] = src, pin, name in tools
    for key, (root, expected) in projects.items():
        require(inventory(root) == expected, f'project inventory changed: {key}')
        for name, pin in expected.items():
            plan['projects/' + key + '/' + name] = root / name, pin, False
    return plan


def write_kit(plan, out, expected):
    for name in plan:
        require_name(name)
    text = ''.join(f'{plan[k][1]}  {k}\n' for k in sorted(plan)).encode('ascii')
    seal = sha256(text).hexdigest()
    require(expected is None or seal == expected, f'kit SHA256SUMS would be {seal}, expected {expected}')
    with tempfile.TemporaryDirectory(dir=out.parent) as scratch:
        private = Path(scratch) / 'kit'
        for name, (src, pin, executable) in plan.items():
            dest = private / name
            dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            regular(src)
            with src.open('rb') as reader, dest.open('xb') as writer:
                shutil.copyfileobj(reader, writer)
            dest.chmod(0o700 if executable else 0o600)
            require(not src.samefile(dest) and digest(dest) == pin, f'copy mismatch: {name}')
        require(inventory(private) == {k: v[1] for k, v in plan.items()}, 'kit contains unexpected files')
        (private / 'SHA256SUMS').write_bytes(text)
        require(digest(private / 'SHA256SUMS') == seal, 'manifest copy mismatch')
        # Never replace an existing kit. Publish the replay marker last.
        out.mkdir(mode=0o700)
        for name in ('stage5', 'projects', 'SHA256SUMS'):
            (private / name).rename(out / name)
    return seal


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--stage', type=Path, required=True, help='installed stage5 directory')
    for k in ('identity', 'core', 'launcher', 'scanners', 'http', 'pg'):
        parser.add_argument('--' + k, nargs=2, required=True, metavar=('RECEIPT', 'SHA256'))
    parser.add_argument('--out', type=Path, required=True, help='new directory outside all inputs')
    parser.add_argument('--expect', help='optional previously accepted SHA-256 of the kit SHA256SUMS')
    args = parser.parse_args()
    if os.name != 'posix':
        parser.error('the current Stage5 family requires a POSIX host')
    out = args.out.absolute()
    directory(out.parent)
    require(not os.path.lexists(out), f'output already exists: {out}')
    stage = directory(args.stage.absolute())
    proof = {}
    for k in ('identity', 'core', 'launcher', 'scanners', 'http', 'pg'):
        name, pin = getattr(args, k)
        path = Path(name).absolute()
        proof[k] = path.parent, load(path, pin), pin
    for origin in (stage, *(item[0] for item in proof.values())):
        require(not out.is_relative_to(origin), f'output inside input directory: {origin}')
    seal = write_kit(collect(stage, proof), out, args.expect)
    print(f'{seal}  {out / "SHA256SUMS"}')


if __name__ == '__main__':
    try:
        main()
    except (OSError, KeyError, ValueError, TypeError, IndexError) as error:
        raise SystemExit(f'stage5 kit assembly failed: {error}') from error
