#!/usr/bin/env python3
"""Compare two rebuilt Stage5 kits against the original language and import tests.

This test runs after rebuild-family.sh. Only clang and the system linker tools
are on the compiler PATH. The corpus is loaded from a source checkout,
never from the compilers being compared.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE))
import verify_compat as compat

sys.path.insert(0, str(HERE / 'driver/tests'))
import verify_import_groups as groups
import verify_dictionary_calls as maps


EXPECTED_SUITE = '73072e2d03ab18db48d70c6981b2d33201cdd5b4d32631126a2d5c872d524ae8'


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def checked_kit(root, seal):
    manifest = (root / 'SHA256SUMS').read_bytes()
    require(digest(manifest) == seal, ('different kit', root))
    files = {}
    for line in manifest.decode('ascii').splitlines():
        pin, name = line.split('  ')
        require(name.startswith(('projects/', 'stage5/')) and name not in files, name)
        path = compat.local(root, name)
        require(path.is_file() and digest(path.read_bytes()) == pin, ('drift', name))
        files[name] = pin
    paths = set()
    for path in root.rglob('*'):
        require(not path.is_symlink(), ('symlink', path))
        if not path.is_dir():
            paths.add(path.relative_to(root).as_posix())
    require(paths == set(files) | {'SHA256SUMS'}, ('extra files', root))
    tools = {k: v for k, v in files.items() if os.access(root / k, os.X_OK)}
    expected = {'stage5/bin/' + tool for tool in ['ku-bootstrap', 'ku-flow', 'ku-graph', 'ku-stage5']}
    expected.update('stage5/bootstrap/stage5/runtime/task-' + service + '/generator'
                    for service in ('pg', 'http'))
    require(set(tools) == expected, ('different executable set', root))
    return tools


def fixtures():
    for name, text, expected in compat.corpus():
        yield 'original', name, {'main.ku': text}, expected, None
    for name, entry, library, expected in maps.cases():
        files = {'main.ku': entry.encode()}
        if library:
            files['lib.ku'] = library.encode()
        yield 'dictionary', name, files, expected, maps.ERRORS[name][1] if expected is None else None
    for suite, valid in [(groups.VALID, True), (groups.INVALID, False)]:
        for name, (entry, library, outcome) in suite.items():
            files = {'main.ku': entry.encode(), 'lib.ku': library.encode()}
            yield 'imports', name, files, outcome if valid else None, None if valid else outcome


def exercise(kit, work, suite, name, files, expected, error):
    root = work / 'project'
    root.mkdir()
    for key, data in files.items():
        (root / key).write_bytes(data)
    tools = kit / 'stage5/bin'
    checks = {}
    if error:
        exe = work / 'invalid'
        for action, extra in [('check', []), ('build', ['-o', exe])]:
            rc, stdout, stderr = compat.invoke([tools / 'ku-stage5', action, 'main.ku', *extra], root)
            require(rc == 1 and not stdout and error in stderr and not os.path.lexists(exe),
                    ('wrong rejection', name, action, rc, stderr[:180]))
            checks[action] = stderr.decode()
    elif suite != 'original':
        # A module with a dictionary can reject the general linked layout
        # and still have a fully checked closed-key plan. Inspect that plan.
        exe = work / 'compiled'
        emitted = work / 'generated'
        for action, extra in [('check', []), ('ir', []), ('emit-c', ['-o', emitted]), ('build', ['-o', exe])]:
            rc, data, err = compat.invoke([tools / 'ku-stage5', action, 'main.ku', *extra], root)
            require(rc == 0 and not err and (action == 'ir' or not data), (name, action, rc, err))
            if action == 'ir':
                plan = json.loads(data)
                checks['ir'] = digest(data)
        require(json.loads((emitted / 'link-plan.json').read_bytes()) == plan and
                set(plan['operations']) == set(files) and plan['providers'], (name, 'IR/plan mismatch'))
        checks['units'] = [unit['c_sha256'] for unit in plan['providers']]
        require(not (emitted / 'include/objects.h').exists(), (name, 'unexpected runtime dictionary'))
        checks['binary'] = digest(exe.read_bytes())
        rc, data, err = compat.invoke([exe], work)
        require(rc == 0 and not err and data == expected, (name, rc, data, err))
        checks['output'] = digest(data)
    else:
        row = compat.measure(tools, root, 'main.ku', name, work, expected)
        require(compat.outcome(row) == 'matched' and row['exec'] == 0, (name, row))
        checks = row
    if not error:
        emitted = work / 'generated'
        checks['sources'] = {str(path.relative_to(emitted)): digest(path.read_bytes())
                             for path in emitted.rglob('*') if path.suffix in ('.c', '.h')}
        require(checks['sources'] and checks['units'] and checks['ir'] and checks['binary'],
                ('missing output', name))
        for i, pin in enumerate(checks['units']):
            folder = f'provider-{i:04d}/'
            require(checks['sources'].get(folder + 'emitted.c') == pin and
                    folder + 'unit.c' in checks['sources'], (name, 'unbound provider', i))
        require(sum(key.endswith('/caller.c') for key in checks['sources']) == 1, (name, 'missing caller'))
    require({p.name: p.read_bytes() for p in root.iterdir()} == files, ('modified fixture', name))
    return checks


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('first', type=Path)
    parser.add_argument('second', type=Path)
    parser.add_argument('seal', help='SHA-256 of the sealed kit manifest')
    parser.add_argument('out', type=Path)
    parser.add_argument('--fixtures', type=Path, default=compat.ROOT)
    args = parser.parse_args()
    compat.ROOT = args.fixtures.resolve(strict=True)
    kits = [p.resolve(strict=True) for p in (args.first, args.second)]
    tools = checked_kit(kits[0], args.seal)
    require(checked_kit(kits[1], args.seal) == tools, 'tool sets differ')
    require(all(not (kits[0] / k).samefile(kits[1] / k) for k in tools), 'need two independent generations')
    out = args.out.resolve()
    require(not any(root == out or root in out.parents for root in kits), 'output under kit')
    vectors = list(fixtures())
    require(len(set((v[0], v[1]) for v in vectors)) == len(vectors), 'duplicate case')
    population = {}
    for suite, name, files, expected, error in vectors:
        require((expected is None) != (error is None), (name, 'ambiguous oracle'))
        key = (suite, error is None)
        population[key] = population.get(key, 0) + 1
    require(population == {('original', True): 156, ('dictionary', True): 7, ('dictionary', False): 5,
                           ('imports', True): 5, ('imports', False): 6}, ('changed fixtures', population))
    frozen = [(suite, name, {k: digest(v) for k, v in files.items()},
               digest(expected if error is None else error), error is not None)
              for suite, name, files, expected, error in vectors]
    oracle = digest(json.dumps(frozen, sort_keys=True, separators=(',', ':')).encode())
    require(oracle == EXPECTED_SUITE, ('changed input or oracle', oracle))
    out.mkdir(mode=0o700)
    counts = {}
    delta = []
    with tempfile.TemporaryDirectory(prefix='ku-stage-generations-') as tmp:
        scratch = Path(tmp).resolve()
        for directory in ('tools', 'home', 'tmp'):
            (scratch / directory).mkdir()
        for tool in ('clang', 'as', 'ld', 'xcrun'):
            (scratch / 'tools' / tool).symlink_to(Path('/usr/bin') / tool)
        os.environ.clear()
        os.environ.update(PATH=str(scratch / 'tools'), LC_ALL='C', HOME=str(scratch / 'home'),
                          TMPDIR=str(scratch / 'tmp'), KU_CC='/usr/bin/clang', CC='/usr/bin/clang')
        with (out / 'records.jsonl').open('x', encoding='utf-8') as sink:
            for i, (suite, name, files, expected, error) in enumerate(sorted(vectors, key=lambda v: v[0] == 'original'), 1):
                rows = []
                for kit in kits:
                    with tempfile.TemporaryDirectory(dir=scratch) as work:
                        rows.append(exercise(kit, Path(work), suite, name, files, expected, error))
                require(not list((scratch / 'tmp').iterdir()), ('temporary output', name))
                if rows[0] != rows[1]:
                    delta.append([suite, name])
                counts[suite] = counts.get(suite, 0) + 1
                data = dict(suite=suite, name=name, inputs={k:digest(v) for k,v in files.items()}, results=rows)
                print(json.dumps(data, ensure_ascii=False, sort_keys=True), file=sink, flush=True)
                if i % 20 == 0:
                    print(i, 'paired checks', flush=True)
    require(all(checked_kit(p, args.seal) == tools for p in kits), 'changed kit')
    require(vectors == list(fixtures()), 'fixture drift')
    result = dict(kits=list(map(str, kits)), seal=args.seal, tools=tools, tests=counts, oracle=oracle,
                  differences=delta, results=digest((out / 'records.jsonl').read_bytes()))
    (out / 'result.json').write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
    require(not delta, ('generation differences', delta))
    print(counts, 'matched across generations')


if __name__ == '__main__':
    main()
