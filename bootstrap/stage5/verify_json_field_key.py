#!/usr/bin/env python3
"""Verify variable JSON keys, the cloned owner and checked projections."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = r'''fn Read(&name:str):str! { return ok(name.clone()) }
fn Verify(&name:str):null! {
    sums = json.decode("{\"entry\":\"entry\",\"count\":4}")?
    if (Read(name)? != sums[name.clone()]?.as_str()?) fail "mismatch"
    println(name)
    println(sums[name.clone()]?.as_str()?)
    count = "co" + "unt"
    println(sums[count.clone()]?.as_int()?)
    println(count)
    return ok(null)
}
fn Lookup(&name:str):str! {
    data = json.decode("{\"answer\":\"done\"}")?
    return data[name.clone()]?.as_str()
}
fn main():null! {
    Verify("entry")?
    println(Lookup("answer")?)
    try { Verify("absent")? }
    catch (err) { println(err.message) }
    return ok(null)
}
'''
COUNT = '''fn Count():int { return 3 }
fn main():null! {
    for i in Count() { println(i) }
    return ok(null)
}
'''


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
    with TemporaryDirectory(prefix='ku-field-key-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        for name in ('Verify', 'Lookup'):
            emit(root, args.previous, name, 'undefined_linked_dependency')
            plan, code = emit(root, tool, name)
            assert b'ku_lj_project_str(' in code and plan, name
        # Keep the original working path byte-identical.
        src.write_text(PROGRAM.replace('[name.clone()]', '[name]').replace('[count.clone()]', '[count]'))
        for name in ('Verify', 'Lookup'):
            assert emit(root, tool, name) == emit(root, args.previous, name)
        for change, rejection in (
            ('count = [1]', 'linked_json_input'),
            ('count = "ok"; Read(count)?; count = "count"; Sink(count)?', 'read_after_owned_transfer'),
        ):
            src.write_text('fn Sink(key:str):null! { println(key) return ok(null) }\n'
                           + PROGRAM.replace('count = "co" + "unt"', change))
            emit(root, tool, 'Verify', rejection)
        binaries(root, args, PROGRAM, b'entry\nentry\n4\ncount\ndone\nmissing object key: absent\n')
        print('checked and tail projection, missing key, wrong type, moved key, stable borrowed projection')


if __name__ == '__main__':
    main()
