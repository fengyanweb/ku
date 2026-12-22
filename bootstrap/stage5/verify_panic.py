#!/usr/bin/env python3
"""Validate statement kind, error recovery and byte spans of panic in the Ku reader."""
import argparse
from pathlib import Path
import shutil
import tempfile

from verify_flow04 import check_tree, invoke


def validate(flow, tmp, source, expected):
    status, data, error = invoke(flow, tmp, 'declared', source)
    if status != 0 or error:
        raise RuntimeError(error[:400])
    nodes = check_tree(source, data)
    actual = []
    for node in nodes:
        if node['kind'] in ('Panic', 'Fail'):
            if node['op'] != node['kind'].lower() or len(node['args']) != 1:
                raise ValueError(node)
            begin, end = node['span']
            if not source[begin:end].startswith(node['op'].encode('ascii')):
                raise ValueError(('wrong source location', node))
            actual.append(node['kind'])
    if actual != expected:
        raise ValueError((expected, actual))


def check(reader, examples):
    with tempfile.TemporaryDirectory(prefix='ku parse ') as temp:
        tmp = Path(temp)
        # Stage 0 resolves data files against the executable and the linked
        # reader uses cwd. Keep the test sandbox identical for both.
        reader = Path(shutil.copy2(reader, tmp / reader.name))
        for name in ['json.ku', 'json_typed.ku']:
            source = (examples / name).read_bytes()
            validate(reader, tmp, source, ['Panic'] * source.count(b'panic('))
            print('declared', name, flush=True)
        validate(reader, tmp, 'fn main(): null! { if (true) panic("中文") else fail "错" }'.encode(),
                 ['Panic', 'Fail'])
        for src in [b'fn main(){ panic }', b'fn main(){ panic() }', b'fn main(){ panic; }']:
            rc, data, error = invoke(reader, tmp, 'declared', src)
            if rc != 1 or data or not error:
                raise ValueError((src, rc, data[:120], error))
        print('panic kept distinct from fail, missing expressions rejected')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('flow', type=Path)
    parser.add_argument('--examples', type=Path, default=Path(__file__).resolve().parents[2] / 'examples')
    args = parser.parse_args()
    check(args.flow.resolve(strict=True), args.examples)
