#!/usr/bin/env python3
"""Check local bool arrays without widening integer-array contracts."""
import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run
from verify_int_iteration import emit

STABLE = '''fn main(): null! {
    values: [int] = [1, 2]
    values = values.push(values[0])
    values[1] = values[2] + 4
    println(values[1])
    return ok(null)
}
'''

PROGRAM = '''fn main(): null! {
    indices: [int] = [1, 2]
    bits: [bool] = []
    if (bits.len() == 0 || bits[0]) println("empty")
    bits = bits.push(false)
    bits = bits.push(bits[0])
    for i in indices.len() {
        child = indices[i]
        if (child <= 0 || child > bits.len() || bits[child - 1]) fail "invalid"
        bits[child - 1] = true
    }
    bits[0] = false
    if (bits[0] == false && bits[1]) println("paired")
    copied: [bool] = [false, true]
    moved: [bool] = copied
    moved = moved.push(moved[1])
    for flag in moved {
        if (flag) println("yes")
        moved = moved.push(false)
    }
    println(moved.len())
    indices[0] = 17
    println(indices[0])
    return ok(null)
}
'''
EXPECTED = b'empty\npaired\nyes\nyes\n6\n17\n'


def case(body):
    return '''fn main(): null! {
    bits: [bool] = []
    bits = bits.push(false)
    ''' + body + '''
    return ok(null)
}
'''


REJECT = {
    'push': (case('bits = bits.push(0)'), 'linked_move_append'),
    'store': (case('bits[0] = 1'), 'linked_index_value'),
    'index': (case('bits[false] = true'), 'linked_index_type'),
    'literal': (case('bad: [bool] = [0]'), 'linked_int_array_literal'),
    'mixed': (case('bad: [bool] = [false, 1]'), 'linked_int_array_literal'),
    'as-int': (case('ints: [int] = bits'), 'linked_array_local'),
    'from-int': (case('ints: [int] = [1]\n    flags: [bool] = ints'), 'linked_array_local'),
    'rebind': (case('ints: [int] = [1]\n    bits = ints'), 'linked_rebind_type'),
    'int-write': (case('ints: [int] = [1]\n    ints[0] = bits[0]'), 'linked_index_value'),
    'after-move': (case('next: [bool] = bits\n    println(bits.len())'), 'unavailable_linked_binding'),
    'borrow': ('fn Read(&ints: [int]): null! { println(ints.len())\n return ok(null) }\n' +
               case('Read(bits)?'), 'linked_argument_type'),
}

# Require a failing process, array bounds diagnostic and no success output.
BOUNDS = {
    'read-past-end': case('if (bits[1]) println("invalid")'),
    'write-past-end': case('bits[1] = false'),
    'write-negative': case('offset = 0 - 1\n    bits[offset] = true'),
}


def bounds(args, folder, source):
    folder.mkdir()
    entry = folder / 'main.ku'
    entry.write_text(source, encoding='utf-8')
    old, new = folder / 'reference', folder / 'linked'
    run(folder, args.ku, 'build', '--offline', '--release', entry, '-o', old)
    run(folder, args.stage/'bin/ku-stage5', 'build', entry, '--cc', args.cc, '-o', new)
    for program in (old, new):
        result = subprocess.run([program], cwd=folder, capture_output=True,
                                stdin=subprocess.DEVNULL, timeout=8)
        if result.returncode != 1 or result.stdout or b'index_out_of_bounds' not in result.stderr:
            raise AssertionError((program, result.returncode, result.stdout, result.stderr[:180]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-flags-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE, encoding='utf-8')
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('existing integer array code changed')
        src.write_text(PROGRAM, encoding='utf-8')
        emit(root, tool, 'main')
        for name, (source, diagnostic) in REJECT.items():
            src.write_text(source, encoding='utf-8')
            emit(root, tool, 'main', diagnostic)
        binaries(root, args, PROGRAM, EXPECTED)
        for name, source in BOUNDS.items():
            bounds(args, root / name, source)
        print('bool array elements, move, copy, iteration, invalid types and bounds checked')


if __name__ == '__main__':
    main()
