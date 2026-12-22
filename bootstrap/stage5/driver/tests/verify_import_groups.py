"""Check local names and source names independently during dictionary specialization."""
import argparse
from pathlib import Path
import tempfile

from verify_dictionary_calls import COUNT, verify
from verify_object_growth import run


LIB = COUNT + 'fn Size(items:[str]):int {return items.len()}\n'
CALLS = 'fn main(){println(Unique(["A","A","B"])) println(Size(["甲","甲","乙"]))}\n'


def program(names, body=CALLS):
    return f'import {{ {names} }} from "./lib.ku"\n' + body


SINGLE = 'fn main(){println(Unique(["a","a","b"]))}\n'
VALID = {
    'group': (program('Count, Size', CALLS.replace('Unique', 'Count')), LIB, b'2\n3\n'),
    'alias': (program('Count as Unique', SINGLE), COUNT, b'2\n'),
    'reordered': (program('Size, Count as Unique'), LIB, b'2\n3\n'),
    'two-aliases': (program('Count as Unique, Size as Total', CALLS.replace('Size', 'Total')), LIB, b'2\n3\n'),
    'local-name': (program('Count as Unique',
                            'fn Count(x:int):int{return x+1}\n' + SINGLE.replace('}', ' println(Count(4))}')),
                   COUNT, b'2\n5\n'),
}
INVALID = {
    'same-local': (program('Count as Unique, Size as Unique', SINGLE), LIB, b'duplicate'),
    'same-source': (program('Count as Unique, Count as Size'), LIB, b'duplicate'),
    'missing': (program('Absent as Unique, Size'), LIB, b'missing exported function'),
    'private': (program('count as Unique, Size'), LIB.replace('Count', 'count'), b'private module member'),
    'conflict': (program('Count as Unique', COUNT.replace('Count', 'Unique') + SINGLE), LIB, b'conflicting'),
    'unused': (program('Count as Unique, Size', SINGLE), LIB, b'unused import'),
}


def test(stage, ku, cc):
    for name, fixture in VALID.items():
        with tempfile.TemporaryDirectory() as tmp:
            verify(Path(tmp).resolve(), stage, ku, cc, name, *fixture)
        print('compiled', name, flush=True)
    for name, (entry, lib, reason) in INVALID.items():
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / 'main.ku').write_text(entry)
            (root / 'lib.ku').write_text(lib)
            run(root, ku, 'check', 'main.ku', expected=1)
            run(root, stage, 'check', 'main.ku', expected=1, contains=reason)
            run(root, stage, 'build', 'main.ku', '-o', root / 'out', expected=1, contains=reason)
            if (root / 'out').exists():
                raise AssertionError(name)
        print('rejected', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stage', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    test(args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(), args.cc)
