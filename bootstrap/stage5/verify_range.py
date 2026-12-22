#!/usr/bin/env python3
"""Keep range recognition separate from the numeric program specialization."""
import argparse
import math
from pathlib import Path
import shutil
import subprocess
import tempfile


def run(root, *cmd, success=True):
    result = subprocess.run(cmd, cwd=root, input=b'', capture_output=True, timeout=90)
    if result.returncode != (0 if success else 1):
        raise RuntimeError((cmd, result.returncode, result.stderr[:650], result.stdout[:300]))
    return result


def probes(root, graph, core):
    # Ask the linked provider directly. In particular, do not execute programs
    # with deliberately non-terminating loops, even when testing a broken build.
    tests = {
        'Stride': ('if (a < 3) { a = a + 2 } else { b = b - 1 }', ''),
        'Reverse': ('if (a < 3) { b = b - 2 } else { a = a + 1 }', ''),
        'Thirds': ('p = a + (b - a + 2) / 3 if (p < 3) { a = p } else { b = p - 1 }', ''),
        'Stuck': ('if (a == 0) { a = a + 0 } else { b = b - 1 }', 'unsupported_linked_loop'),
        'Widen': ('if (a < 3) { b = b + 1 } else { a = a + 1 }', 'unsupported_linked_loop'),
        'Down': ('p = a + (b - a) / 2 if (p < 3) { a = p } else { b = p - 1 }', 'unsupported_linked_loop'),
        'Keep': ('p = a + (b - a + 1) / 2 if (p < 3) { a = p } else { b = p }', 'unsupported_linked_loop'),
        'Reset': ('a = 0 if (a < 3) { a = a + 1 } else { b = b - 1 }', 'unsupported_linked_loop'),
        'ZeroStride': ('a = a + 0', 'unsupported_linked_loop'),
        'MutableBound': ('if (a == 1) { b = b + 1 } a = a + 1', 'linked_loop_bound_write'),
    }
    for name, (body, error) in tests.items():
        src = ('fn ' + name + '(start: int): null! {\n b = start\n a = 0\n'
               ' while (a < b) { ' + body + ' }\n return ok(null)\n}\n')
        (root / 'range.ku').write_text(src, encoding='utf-8')
        (root / 'modules.txt').write_bytes(run(root, graph, 'range.ku').stdout)
        out = run(root, core, 'emit-unit-plan', 'modules.txt', name, success=not error)
        if error and error.encode() not in out.stderr:
            raise RuntimeError((name, error, out.stderr))
        if not error:
            run(root, core, 'emit-unit', 'modules.txt', name)
        print(name, error or 'plan and C', flush=True)


def integrate(root, cli, stage, kit):
    project = root / '项目'
    (project / 'src').mkdir(parents=True)
    (project / 'lib').mkdir()
    shutil.copyfile(kit / 'ku.mod', project / 'lib' / 'ku.mod')
    shutil.copytree(kit / 'src', project / 'lib' / 'src')
    (project / 'ku.mod').write_text('name = "bounds"\nversion = "0.1.0"\nroot = "src"\nmain = "main.ku"\n'
                                    'dep.kit = "0.1.0"\ndep.kit.source = "path:lib"\n', encoding='utf-8')
    values = (0, 1, 2, 3, 4, 15, 16, 2147483647, 9223372036854775807)
    program = 'import { Isqrt } from "@kit/number"\nfn main(): null! {\n'
    for i, n in enumerate(values):
        program += f'    result{i} = Isqrt({n})?\n    println(result{i})\n'
    (project / 'src/main.ku').write_text(program + '    return ok(null)\n}\n', encoding='utf-8')
    run(project, cli, 'i')
    run(project, cli, 'i', '--locked')
    run(project, stage, 'build', 'src/main.ku', '--root', '.', '-o', root / 'linked')
    run(project, cli, 'build', '--release', '--offline', 'src/main.ku', '-o', root / 'native')
    project.rename(root / 'source moved')
    detached = root / 'outside'
    detached.mkdir()
    expected = ''.join(f'{math.isqrt(x)}\n' for x in values).encode()
    for name in ('linked', 'native'):
        result = run(detached, (root / name).rename(detached / name))
        if result.stdout != expected or result.stderr:
            raise RuntimeError((name, result.stdout, result.stderr, expected))
    print('kit.Isqrt', len(values), 'results match across both compilers')


if __name__ == '__main__':
    ap = argparse.ArgumentParser()
    ap.add_argument('stage', type=Path, help='bootstrap bin directory')
    ap.add_argument('cli', type=Path)
    ap.add_argument('--kit', type=Path, default=Path(__file__).resolve().parents[2] / 'apps/kit')
    args = ap.parse_args()
    tools = args.stage.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku bounds ') as folder:
        base = Path(folder).resolve()
        probes(base, tools / 'ku-graph', tools / 'ku-bootstrap')
        integrate(base, args.cli.resolve(strict=True), tools / 'ku-stage5', args.kit.resolve(strict=True))
