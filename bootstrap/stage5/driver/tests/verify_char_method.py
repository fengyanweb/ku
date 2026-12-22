"""Verify detached method loops against the user compiler and the linked C implementation."""
import argparse
from pathlib import Path
import sys
import tempfile

from verify_linked_dict import compile_units
from verify_object_growth import run

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from verify_inline_else import CHAINS, VALID, main_source


def examples():
    yield 'interop', VALID['interop'], 'y\n'
    for case, value in [('empty', '1\n2\n'), ('simple', '1\n'), ('return', '3\n')]:
        yield case, VALID[case], value
    for case, statement in CHAINS.items():
        yield case, main_source(statement + '\nprintln(4)'), '2\n3\n4\n' if case == 'block' else '2\n4\n'
    yield 'unicode', main_source('''s="a跳过雪止!"
        for ch in s.chars() {
            if(ch=="跳") continue
            if(ch=="止") break
            println(ch)
        }
        println(s)'''), 'a\n过\n雪\na跳过雪止!\n'
    yield 'empty-source', main_source('for ch in "".chars() { println(ch) } println(2)'), '2\n'
    yield 'invalid', main_source('n=5 for ch in n.chars(){println(ch)}'), None


def verify(stage, ku, cc):
    for name, source, expected in examples():
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            entry = root / 'main.ku'
            entry.write_text(source, encoding='utf-8')
            binary, units = root / 'compiled', root / 'units'
            if expected is None:
                run(root, ku, 'check', entry, expected=1)
                run(root, stage, 'build', entry, '-o', binary, expected=1)
                if binary.exists():
                    raise ValueError(name)
            else:
                if run(root, ku, 'run', entry) != expected.encode():
                    raise ValueError((name, 'reference'))
                run(root, stage, 'build', entry, '-o', binary)
                run(root, stage, 'emit-c', entry, '-o', units)
                checked = root / 'sanitized'
                compile_units(root, cc, units, checked)
                entry.unlink()
                for path in (binary, checked):
                    if run(root, path) != expected.encode():
                        raise ValueError((name, path))
        print('verified', name, flush=True)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--stage', required=True, type=Path)
    cli.add_argument('--ku', required=True, type=Path)
    cli.add_argument('--cc', default='clang')
    args = cli.parse_args()
    verify(args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(), args.cc)
