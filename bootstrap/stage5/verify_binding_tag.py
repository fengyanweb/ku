#!/usr/bin/env python3
"""Check driver/src/interop.ku's guard with a checked JSON right operand."""
import argparse
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
PROGRAM = r'''fn Check(name: str, row: KuValue): null! {
    if (name != row["api"]?) fail "unexpected C binding record"
    if (name == row["api"]?) println(name)
    return ok(null)
}
fn Observe(&raw: str): null! {
    try { Check("Lines", json.decode(raw.clone())?)? }
    catch (issue) { println(issue.message) }
    return ok(null)
}
fn Flag(wanted: bool, row: KuValue): null! {
    if (wanted == row["ok"]?) println("matched")
    if (wanted != row["ok"]?) println("different")
    return ok(null)
}
fn main(): null! {
    Observe("{\"api\":\"Lines\"}")?
    Observe("{\"api\":\"Other\"}")?
    Observe("{\"api\":false}")?
    Observe("{\"api\":null}")?
    Observe("{}")?
    Flag(false, json.decode("{\"ok\":false}")?)?
    Flag(false, json.decode("{\"ok\":\"false\"}")?)?
    return ok(null)
}
'''
EXPECTED = (b'Lines\n' + 3 * b'unexpected C binding record\n'
            + b'missing object key: api\nmatched\ndifferent\n')
STABLE = r'''fn Test(row: KuValue): null! {
    if (row["api"]? == "Lines" && row["ok"]? == true) println("yes")
    return ok(null)
}
fn main(): null! {
    Test(json.decode("{\"api\":\"Lines\",\"ok\":true}")?)?
    return ok(null)
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True, help='previous bin/ku-bootstrap')
    parser.add_argument('--ku', type=Path, required=True, help='offline release compiler')
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    if not __debug__:
        parser.error('the shared verifier requires assertions')
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    sys.dont_write_bytecode = True
    from verify_int_iteration import emit
    from verify_finally_call import binaries
    core = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='binding-tag-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE, encoding='utf-8')
        if emit(root, core, 'Test') != emit(root, args.previous, 'Test'):
            raise AssertionError('changed JSON-left provider or plan')
        src.write_text(PROGRAM, encoding='utf-8')
        for name, tag in [('Check', b'KU_LJ_STR'), ('Flag', b'KU_LJ_BOOL')]:
            emit(root, args.previous, name, 'linked_checked_comparison')
            plan, code = emit(root, core, name)
            if not plan or code.count(b'.tag == ' + tag + b' &&') < 2:
                raise AssertionError((name, 'missing guarded equality'))
        binaries(root, args, PROGRAM, EXPECTED)
        print('checked JSON RHS for str/bool, wrong tags and missing-key propagation')


if __name__ == '__main__':
    main()
