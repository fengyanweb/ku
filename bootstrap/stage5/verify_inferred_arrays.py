"""Run next to the stage5 verification modules. Preserve the original REPLACE input."""
import argparse
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
from verify_guarded_stores import REPLACE
from verify_int_iteration import emit
from verify_finally_call import binaries
from verify_bool_arrays import REJECT, STABLE

TYPED = REPLACE.replace("after=[false,true]", "after:[bool]=[false,true]")
EXPRESSION = '''fn main():null! {
    flag=true
    lhs=[flag,false]
    rhs=[!flag,lhs[0]]
    cmp=[rhs[0]==false,!lhs[1]]
    lhs[0]=false
    println(rhs[0])
    println(rhs[1])
    println(cmp[0])
    println(cmp[1])
    return ok(null)
}
'''
INTEGER = '''fn main():null! {
    before=[9,11,24]
    after=before.clone()
    before[0]=20
    println(after[0])
    return ok(null)
}
'''
EXPECTED = b'9\n3\n3\nfalse\ntrue\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True, help='guarded17 ku-bootstrap')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    args.stage = args.stage.resolve(strict=True)
    args.ku = args.ku.resolve(strict=True)
    old = args.previous.resolve(strict=True)
    new = args.stage/'bin/ku-bootstrap'
    for label, program, result in [
        ('replace', REPLACE, EXPECTED),
        ('typed', TYPED, EXPECTED),
        ('expr', EXPRESSION, b'false\ntrue\ntrue\ntrue\n'),
        ('int', INTEGER, b'9\n'),
        ('existing', STABLE, None),
    ]:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/'modules.txt').write_text('main.ku\n')
            (root/'main.ku').write_text(program)
            if label in ('replace', 'expr'):
                emit(root, old, 'main', 'linked_int_array_literal')
                emit(root, new, 'main')
            elif emit(root, old, 'main') != emit(root, new, 'main'):
                raise AssertionError(('changed plan or generated C', label))
            if result is not None:
                binaries(root, args, program, result)
            print('PASS', label, flush=True)
    negative = dict(REJECT)
    for init in ['[false,1]', '[1,false]', '[true,0]', '[0,true]']:
        negative[init] = (REPLACE.replace('[false,true]', init), 'linked_int_array_literal')
    negative['bad-write'] = (REPLACE.replace('after[0]=true', 'after[0]=0'), 'linked_index_value')
    negative['bad-clone'] = (REPLACE.replace('before.clone()', 'after.clone()'), 'linked_member_rebind_type')
    negative['borrowed'] = (REPLACE.replace('before.clone()', 'parts[1].ids'), 'linked_member_target')
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root/'modules.txt').write_text('main.ku\n')
        for label, (program, reason) in negative.items():
            (root/'main.ku').write_text(program)
            emit(root, new, 'main', reason)
            print('PASS rejection', label, flush=True)


if __name__ == '__main__':
    main()
