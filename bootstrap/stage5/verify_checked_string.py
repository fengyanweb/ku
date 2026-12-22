#!/usr/bin/env python3
"""Exercise the lifetime of checked needles used in string predicates."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run

PROGRAM = r'''fn Key(bad:bool):str! {
    println("key")
    if (bad) { fail "not-" + "ready" }
    return ok("b-" + "c")
}
fn Contains(enabled:bool, bad:bool):null! {
    path = "a-b" + "-c"
    if (enabled && path.clone().contains(Key(bad)?)) { println("found") }
    if (enabled && path.ends_with(Key(false)?)) { println(path) }
    if (path.starts_with(Key(false)?)) { println("invalid") }
    return ok(null)
}
fn Inspect(bad:bool):null! {
    try { Contains(true,bad)?; return ok(null) }
    catch (e) { println(e.message); return ok(null) }
}
fn Path(&path:str):null! {
    nul = json.decode("\"\\u0000\"")?
    if (path.clone().contains(nul.as_str()?)) fail "NUL in module path"
    println(path)
    return ok(null)
}
fn ReadNumber(s:str):int! {
    item = json.decode(s)?
    return item.as_int()
}
fn Extract(s:str):str! {
    item = json.decode(s)?
    return item.as_str()
}
fn CheckNumber(s:str):null! {
    try { println(ReadNumber(s)?); return ok(null) }
    catch (e) { println(e.message); return ok(null) }
}
fn main():null! {
    Contains(false,true)?
    Inspect(false)?
    Inspect(true)?
    Path("module")?
    CheckNumber("-24")?
    CheckNumber("false")?
    println(Extract("\"ok\"")?)
    return ok(null)
}
'''
EXPECTED = b'key\nkey\nfound\nkey\na-b-c\nkey\nkey\nnot-ready\nmodule\n-24\nexpected int value\nok\n'
BAD = {
    'outer': ('value.contains(Take(value)?)', 'linked_control_move'),
    'field': ('data.label.ends_with(Take(data.label)?)', 'linked_control_move'),
    'wrong': ('value.starts_with(Number()?)', 'linked_string_predicate'),
    'receiver': ('enabled.contains(Take("x")?)', 'linked_string_predicate'),
}
PREFIX = '''struct Info { label:str }
fn Take(owned:str):str! { return ok(owned) }
fn Number():int! { return ok(7) }
fn Bad(enabled:bool, value:str, data:Info):null! {
'''
PLAIN = '''fn main():null! {
    name = "name"
    if (name.contains("am") && name.ends_with("e")) println(name)
    return ok(null)
}
'''


def emit(root, compiler, source, name, error=None):
    (root / 'main.ku').write_text(source, encoding='utf-8')
    return tuple(run(root, compiler, op, 'modules.txt', name, rejected=error)
                 for op in ('emit-unit-plan', 'emit-unit'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='cc')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for attr in ('stage', 'ku', 'previous'):
        setattr(args, attr, getattr(args, attr).resolve(strict=True))
    compiler = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-checked-string-') as d:
        root = Path(d)
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        for fn in ('Path', 'Contains'):
            emit(root, args.previous, PROGRAM, fn, 'unsupported_linked_read')
            emit(root, compiler, PROGRAM, fn)
        if emit(root, compiler, PLAIN, 'main') != emit(root, args.previous, PLAIN, 'main'):
            raise AssertionError('plain string plan or C changed')
        for expr, reason in BAD.values():
            emit(root, compiler, PREFIX + 'if (enabled && ' + expr + ') { println("x") } return ok(null) }\n', 'Bad', reason)
        for invalid, reason in (
            ('s = item.as_str()?; println(item.as_str()?)', 'unavailable_linked_binding'),
            ('if (enabled && text.contains(item.as_str()?)) { println(text) }', 'linked_control_move'),
        ):
            src = ('fn Bad(enabled:bool, text:str):null! { item = json.decode(text.clone())?; '
                   + invalid + '; return ok(null) }')
            emit(root, compiler, src, 'Bad', reason)
        binaries(root, args, PROGRAM, EXPECTED)
    print('checked string methods, JSON, error propagation, ownership rejections and plain C matched')


if __name__ == '__main__':
    main()
