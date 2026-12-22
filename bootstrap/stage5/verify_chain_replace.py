#!/usr/bin/env python3
"""Direct and chained string replacement must keep their borrowed inputs alive."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit


SINGLE = '''fn Change(x:str):str { return x.replace("aa","bb") }
'''
BORROWED = '''struct Tag { name:str }
fn Change(&line:str, &t:Tag):str {
    return line.replace("%%", "x").replace("a", "ab").replace("x", "<"+t.name.clone()+">").replace("b","B")
}
fn main():null! {
    text = "a" + "%%"
    tag = Tag {name:"一"}
    for i in 3 {
        value = Change(text, tag)
        println(value)
    }
    println(text)
    println(tag.name)
    return ok(null)
}
'''


PROGRAM = BORROWED.replace('Change(&line', 'Change(line').replace('Change(text,', 'Change(text.clone(),')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('stage', type=Path)
    ap.add_argument('--previous', type=Path, required=True)
    ap.add_argument('--ku', type=Path, required=True)
    ap.add_argument('--cc', default='clang')
    ap.add_argument('--sanitize', action='store_true')
    args = ap.parse_args()
    for field in ('previous', 'stage', 'ku'):
        setattr(args, field, getattr(args, field).resolve(strict=True))
    app = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory() as td:
        root = Path(td)
        (root/'modules.txt').write_bytes(b'main.ku\n')
        src = root/'main.ku'
        src.write_text(SINGLE)
        if emit(root, app, 'Change') != emit(root, args.previous, 'Change'):
            raise AssertionError('single replacement changed')
        src.write_text(BORROWED)
        emit(root, app, 'Change', 'linked_replace_borrow')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Change', 'undefined_linked_dependency')
        _, code = emit(root, app, 'Change')
        if code.count(b'= ku_scalar_string_replace(') != 4:
            raise AssertionError('expected four replacements')
        for bad, error in [
            (PROGRAM.replace('"b","B"', '"b",2'), 'linked_replace_type'),
            (PROGRAM.replace('"b","B"', '"b"'), 'linked_replace_shape'),
            (PROGRAM.replace('.replace("b","B")', '.replace("b","B")' * 36), 'linked_expression_depth')
        ]:
            src.write_text(bad)
            emit(root, app, 'Change', error)
        binaries(root, args, PROGRAM, ('aB<一>\n' * 3 + 'a%%\n一\n').encode())
        print('replacement chain, retained inputs, single-call identity, depth, shape and type checked')


if __name__ == '__main__':
    main()
