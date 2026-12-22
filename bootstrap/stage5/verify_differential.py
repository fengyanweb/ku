#!/usr/bin/env python3
"""Rebuild matching, side-effect-free fixtures with both installed compilers.

The comparison never invokes the bootstrap on behalf of Stage 0 or vice versa.
Each observation covers one invocation (including children). These samples are
a correctness and resource smoke test, not a timing threshold or a benchmark.
"""
import argparse
import hashlib
import json
from pathlib import Path
import resource
import re
import shutil
import subprocess
import tempfile
import time

from verify_compat import ROOT, corpus, examples, hashes, inputs_for, local, materialize, write_oracle


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def invoke(cmd, cwd, data=b''):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    start = time.monotonic_ns()
    result = subprocess.run(cmd, cwd=cwd, input=data, capture_output=True, timeout=120)
    elapsed = time.monotonic_ns() - start
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return result, dict(wall_ns=elapsed, exit=result.returncode,
                        user_s=after.ru_utime - before.ru_utime,
                        system_s=after.ru_stime - before.ru_stime,
                        stderr=result.stderr[:500].decode('utf-8', errors='replace'))


def inputs(nonce):
    for label, source, answer in corpus():
        yield label, {'main.ku': source}, 'main.ku', answer, (), b''
    yield from examples(nonce)


def snapshot(graph, case, result, work):
    label, project, src, answer, argv, stdin = case
    if label == 'src/cli.rs#template-fs' and result.get('file_effects') is not True:
        raise ValueError('missing filesystem check: ' + label)
    if answer.decode() != result['stdout']:
        raise ValueError('changed fixture output: ' + label)
    if isinstance(project, dict):
        materialize(work / 'project', project)
        project = work / 'project'
    else:
        local(ROOT, project.relative_to(ROOT).as_posix())
    stage = work / 'staged'
    stage.mkdir()
    scan, _ = invoke([graph, src, '--stage-interop', stage], project)
    if scan.returncode or scan.stderr:
        raise ValueError('original graph rejected: ' + label)
    paths = scan.stdout.decode().splitlines()
    if (paths != list(result['modules']) or
            {name: sha(local(stage, name)) for name in paths} != result['modules']):
        raise ValueError('staged modules changed: ' + label)
    files = inputs_for(project, paths, label)
    recorded = result.get('inputs', result['modules'])
    if (hashes(files) != recorded or recorded[src] != result['sha256'] or
            any(recorded.get(name) != result.get(name) for name in ('ku.mod', 'ku.lock'))):
        raise ValueError('original inputs changed: ' + label)
    return files


def offline_cache(root):
    # Reconstruct only the sealed path packages from the verified source
    # snapshot. Stage 0 offline mode never populates an absent package cache.
    if not (root / 'ku.lock').is_file():
        return
    lock = (root / 'ku.lock').read_text(encoding='utf-8')
    cache = re.search(r'^cache = "([^"]+)"$', lock, re.M).group(1)
    for section in lock.split('[[package_dependency]]')[1:]:
        fields = dict(re.findall(r'^([a-z_]+) = "([^"]+)"$', section, re.M))
        if not fields['source'].startswith('path:'):
            raise ValueError('expected a locked local package')
        source = local(root, fields['source'][5:])
        target = local(root, f"{cache}/packages/{fields['name']}/{fields['cache_key']}")
        if target.is_relative_to(source):
            raise ValueError('package overlaps cache')
        shutil.copytree(source, target)


def exercise(compiler, bootstrap, case, files, work):
    label, project, src, answer, argv, stdin = case
    if answer is None:
        raise ValueError('missing execution oracle: ' + label)
    srcdir = work / '源 文件'
    materialize(srcdir, files)
    if not bootstrap:
        offline_cache(srcdir)

    cmd = [compiler, 'build']
    cmd += [src, '--root', '.'] if bootstrap else ['--release', '--offline', src]
    binary = work / 'app'
    compiled, stats = invoke([*cmd, '-o', binary], srcdir)
    row = dict(compiler=stats)
    if compiled.returncode or not binary.is_file():
        row['failure'] = 'build'
        return row
    if not bootstrap and b'native c ok:' not in compiled.stdout:
        raise ValueError('native build required')
    # Relocate the layout without its source code. A fixture with runtime
    # data retains the entry directory, never the original absolute path.
    detached = work / '分离'
    detached.mkdir()
    binary = binary.rename(detached / binary.name)
    # Remove only the private source snapshot and its generated caches.
    # Recreate an empty entry directory for the wrong-base checks below.
    shutil.rmtree(srcdir)
    (srcdir / Path(src).parent).mkdir(parents=True)
    target = detached / srcdir.name / Path(src).parent
    target.mkdir(parents=True)
    if label == 'apps/subtool/src/main.ku':
        materialize(detached / 'project', {'samples/采访 中文.srt': files['samples/采访 中文.srt']})
    if 'try_read.ku' in label:
        (detached / 'missing-config.ku').write_text('working directory', encoding='utf-8')
        (srcdir / 'missing-config.ku').write_text('original entry', encoding='utf-8')
        if label.endswith('#present'):
            (target / 'missing-config.ku').write_text('已读', encoding='utf-8')
    row.update(sha256=sha(binary), size=binary.stat().st_size)
    effects = write_oracle(label, target, detached, srcdir / Path(src).parent)
    result, run = invoke([binary, *argv], detached, stdin)
    row['application'] = run
    row['stdout_sha256'] = hashlib.sha256(result.stdout).hexdigest()
    row['expected_sha256'] = hashlib.sha256(answer).hexdigest()
    if result.returncode or result.stderr or result.stdout != answer:
        row['failure'] = 'execution'
    elif effects is not None:
        row['file_effects'] = effects()
        if not row['file_effects']:
            row['failure'] = 'filesystem'
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('installation', type=Path)
    parser.add_argument('compat', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    installation = args.installation.resolve()
    ku = installation / 'ku'
    stage = installation / 'stage5/bin'
    ids = json.loads((args.compat / 'summary.json').read_bytes())['tools']
    if any(sha(stage / name) != ids[name] for name in ('ku-stage5', 'ku-bootstrap', 'ku-graph', 'ku-flow')):
        raise ValueError('unexpected bootstrap identity')
    manifest = json.loads((installation / 'ku-runtime.json').read_bytes())
    if sha(ku) != manifest['cli']['sha256']:
        raise ValueError('unexpected stage 0 identity')
    results = [json.loads(line) for line in (args.compat / 'results.jsonl').read_bytes().splitlines()]
    args0 = next(r['argv'][0] for r in results if r['case'] == 'apps/devtools/src/child.ku')
    cases = list(inputs(args0.rsplit(' ', 1)[-1]))
    if [c[0] for c in cases] != [r['case'] for r in results]:
        raise ValueError('incomplete comparison corpus')
    total = bad = 0
    with args.output.open('x', encoding='utf-8') as stream:
        for case, result in zip(cases, results):
            if (list(case[4]) != result.get('argv', []) or case[5].decode() != result.get('stdin', '') or
                    (case[3] is not None and case[3].decode() != result.get('expected_stdout'))):
                raise ValueError('changed fixture input or oracle: ' + case[0])
            # Only execute known, deterministic local examples with an oracle.
            if not result.get('match') or case[3] is None:
                continue
            with tempfile.TemporaryDirectory() as temp:
                files = snapshot(stage / 'ku-graph', case, result, Path(temp).resolve())
            row = dict(case=case[0], stage0=sha(ku), stage5=ids['ku-stage5'],
                       argv=case[4], modules=result['modules'], inputs=hashes(files))
            builds = [('rust', ku), ('ku', stage / 'ku-stage5')]
            for name, comp in builds[::1 if total % 2 == 0 else -1]:
                with tempfile.TemporaryDirectory() as temp:
                    row[name] = exercise(comp, name == 'ku', case, files, Path(temp).resolve())
            row['match'] = all('failure' not in row[k] for k in ('rust', 'ku'))
            print(json.dumps(row, ensure_ascii=False), file=stream, flush=True)
            if not row['match']:
                print('failed', row['case'], flush=True)
                bad += 1
            total += 1
    print(f'{total-bad}/{total} pairs agree')
    if bad or not total:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
