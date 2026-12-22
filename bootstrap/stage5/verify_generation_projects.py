"""Compare the original projects across independently built stage5 families.

This is a parity check, never a replacement for the service and library tests.
No project without a standalone execution oracle is started by this command.
"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import secrets
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_generations import checked_kit, compat, digest, require


def normalized(row):
    # The original verifier generates a fresh random argument for *each*
    # devtools invocation. Check its full stdout before comparing records.
    if row['case'] != 'apps/devtools/src/main.ku':
        return row
    child = row['child_text']
    require(re.fullmatch(r'开发版 "参数" [0-9a-f]{16}', child), 'missing child nonce')
    encoded = json.dumps([child, '', 'a b', '--'], ensure_ascii=False, separators=(',', ':'))
    require(row['child_expected'] == row['stdout'] == 'exit=0\nstdout=' + encoded + '\n\nstderr=\n'
            and row['exec'] == 0 and row['match'] is True, 'child invocation mismatch')
    return {k: v for k, v in row.items() if k not in ('child_text', 'child_expected', 'stdout')}


def run(args):
    kits = [path.resolve(strict=True) for path in (args.first, args.second)]
    out = args.out.resolve()
    require(not any(root == out or root in out.parents for root in kits), 'output under kit')
    tools = checked_kit(kits[0], args.seal)
    require(checked_kit(kits[1], args.seal) == tools, 'different tool sets')
    require(all(not (kits[0]/p).samefile(kits[1]/p) for p in tools), 'aliased executables')
    compat.ROOT = args.fixtures.resolve(strict=True)
    # The devtools *application* imports one Rust static library. Make its
    # explicit offline toolchain available only for that project, never
    # for self compilation or any of the other thirty project builds.
    interop = {k: str(v.resolve(strict=True)) for k, v in
               [('KU_INTEROP_RUSTC', args.rustc), ('KU_INTEROP_CARGO', args.cargo)]}
    native = {v: digest(Path(v).read_bytes()) for v in interop.values()}
    cargo_home = Path(os.environ.get('CARGO_HOME') or Path.home()/'.cargo').resolve(strict=True)
    require((cargo_home/'registry').is_dir(), 'need the existing offline devtools crate cache')
    nonce = secrets.token_hex(6)
    cases = list(compat.examples(nonce))
    require(len(cases) == len({case[0] for case in cases}) == 31, 'different suite')
    out.mkdir(mode=0o700)
    outcomes = Counter()
    differences = []
    with tempfile.TemporaryDirectory(prefix='ku-project-pair-') as tmp:
        scratch = Path(tmp).resolve()
        for name in ('tmp', 'home', 'tools'):
            (scratch / name).mkdir()
        for name in ('as', 'ld', 'clang', 'xcrun', 'cc'):
            (scratch/'tools'/name).symlink_to(Path('/usr/bin') / name)
        os.environ.clear()
        os.environ.update(PATH=str(scratch/'tools'), LC_ALL='C', HOME=str(scratch/'home'),
                          TMPDIR=str(scratch/'tmp'), KU_CC='/usr/bin/clang', CC='/usr/bin/clang')
        for i, case in enumerate(cases, 156):
            rows = []
            for kit in kits:
                with tempfile.TemporaryDirectory(dir=scratch) as d:
                    if case[0] == 'apps/devtools/src/main.ku':
                        os.environ.update(interop, CARGO_HOME=str(cargo_home))
                    try:
                        row = compat.measure_example(kit/'stage5/bin', case, Path(d))
                    finally:
                        for key in (*interop, 'CARGO_HOME'):
                            os.environ.pop(key, None)
                    rows.append(row)
                require(not list((scratch/'tmp').iterdir()), ('temporary output', case[0]))
            path = out / f'{i:03d}.json'
            path.write_text(json.dumps(rows, ensure_ascii=False, indent=1, sort_keys=True))
            left, right = map(normalized, rows)
            delta = sorted(k for k in left.keys() | right.keys() if left.get(k) != right.get(k))
            if delta:
                differences.append([case[0], delta])
            status = compat.outcome(rows[0])
            outcomes[status] += 1
            print(i, case[0], status, delta, flush=True)
            if case[3] is not None or case[0] == 'apps/devtools/src/main.ku':
                require(all(row.get('match') is True and row.get('exec') == 0 for row in rows),
                        ('execution failed', i, case[0]))
            if case[0] in ('apps/subtool/core/src/api.ku', 'apps/kit/src/number.ku'):
                require(all(row.get('library_bind') == 0 for row in rows), ('binding failed', i))
    require(cases == list(compat.examples(nonce)), 'changed fixture')
    require(all(checked_kit(kit, args.seal) == tools for kit in kits), 'changed installation')
    require(native == {v: digest(Path(v).read_bytes()) for v in interop.values()}, 'external library toolchain drift')
    records = {p.name: digest(p.read_bytes()) for p in sorted(out.glob('*.json'))}
    record = dict(interop=native, tools=tools, seal=args.seal, inputs=str(compat.ROOT), nonce=nonce, records=records,
                  outcomes=outcomes, differences=differences, generation_parity_only=True)
    (out/'result.json').write_text(json.dumps(record, ensure_ascii=False, indent=1, sort_keys=True))
    require(not differences and outcomes['matched'] >= 24, ('changed project results', differences))
    print(dict(outcomes))


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('first', type=Path)
    cli.add_argument('second', type=Path)
    cli.add_argument('seal')
    cli.add_argument('out', type=Path)
    cli.add_argument('--fixtures', type=Path, default=compat.ROOT)
    cli.add_argument('--cargo', type=Path, required=True)
    cli.add_argument('--rustc', type=Path, required=True)
    run(cli.parse_args())
