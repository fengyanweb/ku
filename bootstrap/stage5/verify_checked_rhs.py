#!/usr/bin/env python3
"""Check fallible right operands, left snapshots and lazy ownership."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

BORROWED = r'''fn Fetch(&key:str, bad:bool):str! {
    println("called")
    if (bad) fail "unavailable"
    return ok(key.clone())
}
fn Check(&value:str, skip:bool, bad:bool):null! {
    doc = json.decode("{\"c_target\":\"mac\"}")?
    if (value == "" || value != doc["c_target"]?.as_str()?) println("other")
    if (skip || value == Fetch(value, bad)?) println(value)
    return ok(null)
}
fn main():null! {
    Check("mac",false,false)?
    Check("linux",true,true)?
    try { Check("mac",false,true)? }
    catch (err) { println(err.message) }
    return ok(null)
}
'''
MOVED = '''fn Consume(x:str):str! { return ok(x) }
fn main():null! {
    s="a"+"b"
    if (s == Consume(s)?) println(1)
    return ok(null)
}
'''
LENGTH = r'''fn Consume(values:[str]):int! {
    return ok(values.len())
}
fn main():null! {
    values = ["alpha", "beta"]
    if (values.len() == Consume(values)?) println("match")
    paths = ["a","b","c"]
    receipt = json.decode("{\"modules\":3}")?
    if (paths.len() != receipt["modules"]?.as_int()?) fail "wrong count"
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
    with TemporaryDirectory(prefix='ku-checked-rhs-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(COUNT)
        if emit(root, tool, 'main') != emit(root, args.previous, 'main'):
            raise AssertionError('changed scalar iteration')
        for name, fn, source, expected in (
            ('borrow', 'Check', BORROWED, b'called\nmac\nother\nlinux\ncalled\nunavailable\n'),
            ('length', 'main', LENGTH, b'match\n'),
            ('consume', 'main', MOVED, b'1\n'),
        ):
            src.write_text(source)
            emit(root, args.previous, fn, 'unsupported_linked_read')
            plan, code = emit(root, tool, fn)
            assert plan and code
            work = root / name
            work.mkdir()
            binaries(work, args, source, expected)
        src.write_text(MOVED.replace('println(1)', 'println(1)\n    println(s)'))
        emit(root, tool, 'main', 'read_after_owned_transfer')
        print('checked RHS, lazy failure, original left value and use after move')


if __name__ == '__main__':
    main()
