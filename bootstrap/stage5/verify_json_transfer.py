#!/usr/bin/env python3
"""Exercise transfer to owned JSON parameters and failed argument unwind."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = r'''fn Title(row: KuValue):str! {
    return ok(row["title"]?.as_str()?)
}
fn Save(value: KuValue, suffix: str):str! {
    return ok(Title(value)? + suffix)
}
fn Fail(bad:bool):str! {
    if (bad) fail "stopped"
    return ok("!")
}
fn Trial(bad:bool):null! {
    document = json.decode("{\"item\":{\"title\":\"Ku\"}}")?
    item = document["item"]?
    println(Save(item, Fail(bad)?)?)
    println(Title(document["item"]?)?)
    return ok(null)
}
fn main():null! {
    Trial(false)?
    try { Trial(true)? }
    catch (err) { println(err.message) }
    try { println(Title(json.decode("{}")?)?) }
    catch (err) { println(err.message) }
    Trial(false)?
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
    with TemporaryDirectory(prefix='ku-json-transfer-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Title', 'unsupported_linked_type')
        for name in ('Title','Save'):
            plan, code = emit(root, tool, name)
            assert b'"passing":"value"' in plan and b'"c_type":"KuLJValue"' in plan
            assert b'ku_lj_value_drop(&a0)' in code
        src.write_text(PROGRAM.replace('println(Title(document["item"]?)?)','println(Title(item)?)'))
        emit(root, tool, 'Trial', 'unavailable_linked_binding')
        src.write_text(PROGRAM.replace('fn Save(value:', 'fn Save(&value:'))
        emit(root, tool, 'Save', 'linked_argument_type')
        binaries(root, args, PROGRAM, b'Ku!\nKu\nstopped\nmissing object key: title\nKu!\nKu\n')
        print('JSON parameter ownership, transfer, later failure, cleanup and following requests')


if __name__ == '__main__':
    main()
