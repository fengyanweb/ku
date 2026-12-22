"""Exercise checked KuValue null predicates before dropping the temporary."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit


# Keep the exact builtin identity guard in driver/src/plan.ku. In particular a
# nonzero node must never evaluate the missing source_path on the right.
PROGRAM = r'''fn Identity(value: KuValue, node: int): null! {
    if (node != 0 || value["source_path"]? != null) {
        println("other")
        return ok(null)
    }
    if (null == value["source_path"]?) println("builtin")
    println(value["name"]?.as_str()?)
    return ok(null)
}
fn Inspect(&value: KuValue, allowed: bool): null! {
    if (allowed && value != null) println("present")
    if (null == value) println("absent")
    println(json.encode(value)?)
    return ok(null)
}
fn Filter(doc: KuValue): null! {
    for i in 3 {
        item = doc[i]?
        if (item["source"]? != null) continue
        println(item["name"]?.as_str()?)
    }
    return ok(null)
}
fn main():null! {
    Identity(json.decode("{}")?, 1)?
    Identity(json.decode("{\"source_path\":false}")?, 0)?
    Identity(json.decode("{\"source_path\":0}")?, 0)?
    Identity(json.decode("{\"source_path\":[]}")?, 0)?
    Identity(json.decode("{\"source_path\":{\"x\":true}}")?, 0)?
    Identity(json.decode("{\"source_path\":\"\"}")?, 0)?
    try { Identity(json.decode("{}")?, 0)? }
    catch (issue) { println(issue.code) }
    Identity(json.decode("{\"source_path\":null,\"name\":\"int\"}")?, 0)?
    one = json.decode("false")?
    Inspect(one, true)?
    if (one != null) println("retained")
    two = json.decode("null")?
    Inspect(two, true)?
    if (null == two) println("still-null")
    Filter(json.decode("[{\"source\":{}},{\"source\":null,\"name\":\"kept\"},{\"source\":\"null\"}]")?)?
    return ok(null)
}
'''
EXPECTED = (b'other\n' * 6 + b'missing_key\nbuiltin\nint\npresent\nfalse\nretained\n'
            b'absent\nnull\nstill-null\nkept\n')
STABLE = r'''fn Title(value: KuValue):str! {
    return ok(value["name"]?.as_str()?)
}
fn Old(&raw:str):null! {
    v = json.decode(raw.clone())?
    if (v["ok"]? == true && v["name"]? != "") println("seen")
    println(v["node"]?.as_int()?)
    return ok(null)
}
fn main():null! {
    println(Title(json.decode("{\"name\":\"Ku\"}")?)?)
    return ok(null)
}
'''
INVALID = [
    ('fn Take(value: KuValue):str! { return ok(value["name"]?.as_str()?) }\n'
     'fn Bad(value: KuValue):null! { text=Take(value)? if (value==null) println(text) return ok(null) }',
     'unavailable_linked_binding'),
    ('fn Bad(&value: KuValue):null! { if (value["x"]?==null) println("x") return ok(null) }',
     'unsupported_linked_try'),
    ('fn Bad(v:int):null! { if (v==null) println("x") return ok(null) }', 'linked_binary_type'),
]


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
    with TemporaryDirectory(prefix='ku-json-null-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE, encoding='utf-8')
        for symbol in ('Title', 'Old'):
            if emit(root, tool, symbol) != emit(root, args.previous, symbol):
                raise AssertionError(('changed existing JSON projection or comparison', symbol))
        src.write_text(PROGRAM, encoding='utf-8')
        emit(root, args.previous, 'Identity', 'linked_binary_type')
        for symbol in ('Identity', 'Inspect', 'Filter'):
            plan, code = emit(root, tool, symbol)
            if not plan or b'.tag != KU_LJ_NULL;' not in code:
                raise AssertionError(('missing checked null tag comparison', symbol))
            if symbol == 'Inspect':
                if b'ku_lj_value_drop(&a0)' in code or b'const KuLJValue*' not in plan:
                    raise AssertionError('view ownership changed')
            else:
                tag = code.index(b'.tag != KU_LJ_NULL;')
                get = code.index(b'ku_lj_value_get_result(')
                if get >= tag or b'ku_lj_value_drop(&' not in code[tag:]:
                    raise AssertionError(('checked projection lifetime', symbol))
        for bad, reason in INVALID:
            src.write_text(bad + '\nfn main():null! { return ok(null) }\n', encoding='utf-8')
            emit(root, tool, 'Bad', reason)
        binaries(root, args, PROGRAM, EXPECTED)
        print('checked null, reversed comparison, lazy lookup, view, owner, missing key and loop cleanup')


if __name__ == '__main__':
    main()
