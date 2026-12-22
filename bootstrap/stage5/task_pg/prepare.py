"""Verify a source-only PG component, stage a Ku emitter, or rebuild its SDK."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
PROFILES = ('async', 'service')
RUNTIME = '06068a89185b13615dcdf7aaaf93ff4b58cfb3a34d18f8b498ef22ea1c344bab'
SOURCES = {
    'copy_http.py': 'a3e91dec6e65d578b593517396525dbcc34116c35b70fd480109a3824b9c00f7',
    'sync-http.in': '7f3c297dc8d3ec0f84a22d4677cc82bf13269675336df497d0ef8b3dd3d333b9',
    'task_http/rebuild_runtime.py': 'd0c91e7ffbe39dafea7f17ccb47fa3118c44d512fe36497f7433a1f1c1695a52',
    'task_http/runtime.sha256': '1e80bea0fe7652ae67e1380c20dee721efb7c606d861bb6b41fb17b0f5f93de4',
    'task_http/lifecycle.c.in': 'f0c2cd9f7e5a763709e77c9c3ecf894ed5cbb5039a1951f8ec437e26e16e40c6',
}


def need(condition, detail):
    if not condition:
        raise ValueError(detail)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def checked(path, pin=None):
    need(path.is_file() and path.resolve(strict=True) == path, ('non-regular input', path))
    raw = path.read_bytes()
    need(pin is None or sha(raw) == pin, ('SHA256 mismatch', path))
    return raw


def load(name, path, pin):
    checked(path, pin)
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    checked(path, pin)
    return module


def tree(root):
    need(root.is_dir() and root.resolve(strict=True) == root, root)
    files = {}
    for path in sorted(root.rglob('*')):
        need(not path.is_symlink(), ('symlink', path))
        if not path.is_dir():
            files[path.relative_to(root).as_posix()] = checked(path)
    return files


def hashes(files):
    return {name: sha(raw) for name, raw in files.items()}


def fresh(path):
    need(path.parent.resolve(strict=True) == path.parent and not path.exists()
         and not path.is_symlink(), ('expected a new directory', path))


def save(root, files):
    fresh(root)
    root.mkdir(mode=0o700)
    for key, raw in sorted(files.items()):
        need(re.fullmatch(r'[\w.-]+(?:/[\w.-]+)*', key)
             and all(p not in ('.', '..') for p in key.split('/')), ('invalid file', key))
        path = root / key
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open('xb') as stream:
            stream.write(raw)
    need(tree(root) == files, 'written source inventory changed')


def runtime_manifest(folder):
    runtime = json.loads(checked(folder / 'pg-runtime.json', RUNTIME))
    need(runtime['abi'] == 1 and runtime['profile'] == 'stage5-http-pg', 'runtime profile')
    need(hashes(tree(folder)) == {**runtime['files'], 'pg-runtime.json': RUNTIME}, 'runtime drift')
    return runtime


def closure(graph, files):
    """Check the direct Ku import surface of this component before and after merging."""
    edges = {}
    for key, raw in files.items():
        if key in ('ku.lock', 'ku.mod', 'src/host.h', 'src/host.c', 'src/sha256.c', 'src/ku.interop'):
            continue
        need(re.fullmatch(r'src/[a-z0-9_]+\.ku', key), ('unknown source', key))
        imports, definitions, _ = graph.checkparts(raw)
        need(('main' in definitions) == (key == 'src/main.ku'), ('entry point', key))
        edges[key] = set()
        for target, names in imports.items():
            if target == 'std':
                need(set(names) <= {'fs', 'string', 'bytes'}, ('unknown std import', key, names))
                continue
            need(re.fullmatch(r'\./[a-z0-9_]+\.ku', target), ('invalid import', key, target))
            dep = 'src/' + target[2:]
            need(dep in files, ('module missing', key, dep))
            have = set(graph.DECL.findall(files[dep].decode()))
            need(all(n in have and n[0].isupper() for n in names), ('unresolved import', key, target, names))
            edges[key].add(dep)
    reached = set()
    pending = ['src/main.ku']
    while pending:
        key = pending.pop()
        if key not in reached:
            reached.add(key)
            pending.extend(edges[key])
    need(reached == set(edges), ('unreachable modules', sorted(set(edges) - reached)))
    return len(edges)


def assemble(graph, profile, raw):
    files = dict(raw)
    before = closure(graph, files)
    count = before
    folded = {}
    for group in graph.FOLDS:
        if count <= 64:
            break
        folded[group[0]] = graph.fold(files, group)
        count -= len(group) - 1
    need(count == closure(graph, files) <= 64, ('module count', count))
    expected = {'async': (59, 59), 'service': (69, 64)}
    need((before, count) == expected[profile], ('changed graph', profile, before, count))
    return files, dict(raw_modules=before, modules=count, merged=folded, staged=hashes(files))


def verify(here, stage, seal=None):
    lock = checked(here / 'project.json', seal)
    spec = json.loads(lock)
    need(spec['version'] == 1 and spec['runtime'] == RUNTIME and
         set(spec['profiles']) == set(PROFILES), 'unsupported PG source lock')
    source = tree(here)
    need(hashes(source) == {**spec['files'], 'project.json': sha(lock)}, 'changed task_pg inventory')
    deps = {}
    for key, pin in spec['shared'].items():
        need(key in SOURCES or re.fullmatch(r'(?:driver|task_http/consumer)/(?:src/)?[a-z0-9_]+\.[a-z]+', key),
             ('unexpected shared source', key))
        deps[key] = checked(stage / key, pin)
    need(all(spec['shared'].get(k) == v for k, v in SOURCES.items()), 'shared SDK lock')
    graph = load('_task_pg_fold', here / 'fold_pg.py', spec['files']['fold_pg.py'])
    pool = {**deps, **{'task_pg/' + k: v for k, v in source.items()}}
    outputs = {}
    for profile in PROFILES:
        plan = spec['profiles'][profile]
        raw = {key: pool[ref] for key, ref in plan['inputs'].items()}
        output, proof = assemble(graph, profile, raw)
        need(proof == plan['assembly'], ('fold or source mismatch', profile))
        outputs[profile] = output
    return outputs, sha(lock)


def rebuild(here, stage, repo, target, seal):
    """Use locked standard library sources. This never compiles or reads a user application."""
    fresh(target)
    spec = json.loads(checked(here / 'project.json', seal))
    pack = load('_task_pg_pack', here / 'host/pack.py', spec['files']['host/pack.py'])
    http = load('copy_http', stage / 'copy_http.py', SOURCES['copy_http.py'])
    # task_http.standard_header imports copy_http by module name.
    sys.modules['copy_http'] = http
    task = load('_task_runtime', stage / 'task_http/rebuild_runtime.py', SOURCES['task_http/rebuild_runtime.py'])
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        work = Path(tmp)
        task.seal(repo, work / 'task')
        http.copy_http(repo / 'src/backend', work)
        pack.package(argparse.Namespace(header=work / 'ku_stage_http.h', runtime=work / 'task',
                                        backend=repo / 'src/backend', space=here / 'host/unicode-space.h',
                                        out=work / 'runtime'))
        runtime_manifest(work / 'runtime')
        verify(here, stage, seal)
        fresh(target)
        (work / 'runtime').rename(target)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--stage5', type=Path, default=HERE.parent)
    cli.add_argument('--seal', help='expected SHA256 of project.json')
    modes = cli.add_mutually_exclusive_group()
    modes.add_argument('--profile', choices=PROFILES)
    modes.add_argument('--rebuild-runtime', type=Path, metavar='KU_REPO')
    modes.add_argument('--check-runtime', type=Path, metavar='DIR')
    cli.add_argument('--out', type=Path)
    args = cli.parse_args()
    need(bool(args.out) == bool(args.profile or args.rebuild_runtime), 'use --out only for staging or rebuilding')
    stage = args.stage5.resolve(strict=True)
    outputs, seal = verify(HERE, stage, args.seal)
    print('project.json', seal)
    if args.check_runtime:
        runtime_manifest(args.check_runtime.absolute())
        print('pg-runtime.json', RUNTIME)
    if args.profile:
        target = args.out.absolute()
        fresh(target)
        with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
            staged = Path(tmp) / 'project'
            save(staged, outputs[args.profile])
            verify(HERE, stage, seal)
            fresh(target)
            staged.rename(target)
        print(args.profile, target)
    if args.rebuild_runtime:
        rebuild(HERE, stage, args.rebuild_runtime.resolve(strict=True), args.out.absolute(), seal)
        print('pg-runtime.json', RUNTIME, args.out)


if __name__ == '__main__':
    main()
