#!/usr/bin/env python3
"""Compare emit-unit-pair against both original invocations, without linking."""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import tempfile


PLAN = 'emit-unit-plan'
CODE = 'emit-unit'
PAIR = 'emit-unit-pair'
LEGACY = (PLAN, CODE)
ALL = (*LEGACY, PAIR)


def require(ok, problem):
    if not ok:
        raise ValueError(problem)


def resolve(path):
    path = path.resolve(strict=True)
    if path.is_file():
        return path
    for name in ['ku-bootstrap', 'ku-bootstrap.exe']:
        for root in [path / 'bin', path]:
            if (root / name).is_file():
                return (root / name).resolve(strict=True)
    raise ValueError(('no ku-bootstrap producer under', path))


def invoke(cwd, compiler, mode, *args, status=0, contains=b''):
    r = subprocess.run([compiler, mode, *args], cwd=cwd, input=b'',
                       capture_output=True, timeout=30)
    require(r.returncode == status and contains in r.stderr and
            (not r.stdout if status else not r.stderr),
            (compiler, mode, args, r.returncode, r.stdout[:150], r.stderr[:650]))
    return r.stderr if status else r.stdout


def verify(cwd, tool, previous, manifest, name, *, marker=None, dependency=None):
    old = tuple(invoke(cwd, previous, m, manifest, name) for m in LEGACY)
    plan, code = (invoke(cwd, tool, m, manifest, name) for m in LEGACY)
    require(old == (plan, code), ('legacy output changed', name))
    pair = invoke(cwd, tool, PAIR, manifest, name)
    head, lf, tail = pair.partition(b'\n')
    require(lf and head and tail and head + lf == plan and tail == code,
            ('pair boundary or bytes differ', name, len(plan), len(code), len(pair)))
    item = json.loads(head)
    require(item['schema'] == 'ku-bootstrap-link-plan-v1' and item['mode'] == 'linked-null'
            and item['export']['source_name'] == name
            and item['export']['symbol'].encode() in code, ('bad plan', name))
    if marker is not None:
        require(not item['dependencies'] and marker in code, ('static JSON path missed', name, marker))
    if dependency is not None:
        require(any(dep['source_name'] == dependency for dep in item['dependencies']),
                ('missing cross-module edge', dependency))
    print(name, 'plan', len(plan), 'C', len(code), 'pair SHA256', sha256(pair).hexdigest(), flush=True)


def rejected(root, tool, previous, manifest, name, marker):
    args = (manifest, name)
    diagnostic = invoke(root, previous, PLAN, *args, status=1, contains=marker)
    for compiler, modes in [(previous, (CODE,)), (tool, ALL)]:
        for mode in modes:
            now = invoke(root, compiler, mode, *args, status=1, contains=marker)
            require(now == diagnostic, ('diagnostics diverged', compiler, mode, name, marker))


def main():
    p = ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path, help='producer executable or its stage directory')
    p.add_argument('--previous', type=Path, required=True, help='previous producer or stage directory')
    p.add_argument('--manifest', type=Path, help='also verify a real manifest with both producers')
    p.add_argument('--function', default='BootstrapEntry')
    p.add_argument('--receipt', type=Path, help='write a NEW <producer>.pair-v1 SHA after verification')
    opts = p.parse_args()
    tool, previous = resolve(opts.stage), resolve(opts.previous)
    current, old = [sha256(x.read_bytes()).hexdigest() for x in (tool, previous)]
    require(current != old, 'the two producers have identical bytes')
    print('producer', current, 'previous', old, flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-pair-') as work:
        root = Path(work).resolve()
        project = root / '目录 with spaces'
        project.mkdir()
        spec = project / 'modules.txt'
        manifest = spec.relative_to(root)
        source = project / 'main.ku'
        # Exercise the ordinary linked-null path with a real cross-module edge.
        spec.write_bytes('main.ku\r\n数字.ku\r\n'.encode())
        source.write_text('import { Increment as Step } from "./数字.ku"\n'
                          'fn Answer(): int { return Step(41) }\n', encoding='utf-8')
        (project / '数字.ku').write_bytes(b'fn Increment(n: int): int { return n + 1 }\n')
        verify(root, tool, previous, manifest, 'Answer', dependency='Increment')
        spec.write_bytes(b'main.ku\n')
        rejected(root, tool, previous, manifest, 'Answer', b'unresolved_import')
        # Literal decoding has a separate emitter and distinct empty/plain/escaped allocations.
        for literal, marker in [('abc', b'malloc(3u)'), (r'a\u0042', b'realloc(NULL, 64u)'),
                                ('', b'.value = {(uint8_t*)"", 0u, 0u, 0u}')]:
            quoted = json.dumps('"' + literal + '"')
            source.write_text('import "std.json"\nfn Decode(): str! {\n'
                              f'    parsed = json.parse({quoted})?\n'
                              '    return parsed.as_str()\n}\n', encoding='utf-8')
            verify(root, tool, previous, manifest, 'Decode', marker=marker)
        source.write_bytes(b'fn Reject(xs:[int]):str { return str(xs) }\n')
        rejected(root, tool, previous, manifest, 'Reject', b'linked_int_format')
        spec.write_bytes(b'main.ku\nmain.ku\n')
        rejected(root, tool, previous, manifest, 'Reject', b'ambiguous_module')
        spec.write_bytes(b'x' * 32769)
        rejected(root, tool, previous, manifest, 'Reject', b'exceeds 32768 UTF-8 bytes')
        spec.write_bytes(b''.join(f'unit{i}.ku\n'.encode() for i in range(65)))
        rejected(root, tool, previous, manifest, 'Reject', b'accepts at most 64 modules')
        for mode in ALL:
            invoke(root, tool, mode, manifest, status=2, contains=b'usage:')
            invoke(root, tool, mode, manifest, 'f', 'extra', status=2, contains=b'usage:')
            for symbol in ['', 'x' * 513, '词' * 171]:
                invoke(root, tool, mode, manifest, symbol, status=2, contains=b'1 to 512 bytes')
            invoke(root, tool, mode, manifest, 'x' * 512, status=1, contains=b'accepts at most 64 modules')
        if opts.manifest:
            real = opts.manifest.resolve(strict=True)
            verify(real.parent, tool, previous, real.name, opts.function)
    if opts.receipt:
        require(opts.receipt.name == tool.name + '.pair-v1' and opts.receipt.resolve().parent == tool.parent,
                'the optional receipt must be beside the producer')
        require(sha256(tool.read_bytes()).hexdigest() == current and
                sha256(previous.read_bytes()).hexdigest() == old, 'producer changed during verification')
        with opts.receipt.open('xb') as proof:
            proof.write((current + '\n').encode('ascii'))
    print('PASS old and combined output bytes, diagnostics, argv, manifests, static JSON and linked C')


if __name__ == '__main__':
    main()
