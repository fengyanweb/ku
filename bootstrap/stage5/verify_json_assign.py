"""Keep a JSON owner live through checked replacement and count evaluation."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_int_iteration import emit
from verify_finally_call import binaries

PROGRAM = r'''fn Limit(stop:bool):int! {
    println("limit")
    if (stop) fail "no count"
    return ok(3)
}
fn Values():[int]! {
    numbers: [int] = [12, 23]
    return ok(numbers)
}
fn Iterate(stop:bool):null! {
    for i in Limit(stop)? {
        if (i == 1) continue
        println(i)
    }
    for n in Values()? { println(n) }
    return ok(null)
}
fn Traverse(&raw:str):null! {
    doc = json.decode(raw.clone())?
    args = doc["args"]?
    regions = doc["regions"]?
    for i in 3 {
        sequence = doc["args"]?
        if (i > 0) sequence = regions[i - 1]?
        println(sequence[0]?.as_str()?)
    }
    args = args[0]?
    println(args.as_str()?)
    return ok(null)
}
fn main():null! {
    Traverse("{\"args\":[\"a\"],\"regions\":[[\"b\"],[\"c\"]]}")?
    try { Traverse("{\"args\":[\"d\"],\"regions\":[]}")? }
    catch(issue) { println(issue.code) }
    try { Iterate(true)? }
    catch(issue) { println(issue.message) }
    Iterate(false)?
    return ok(null)
}
'''
EXPECTED = b'a\nb\nc\na\nd\nindex_out_of_bounds\nlimit\nno count\nlimit\n0\n2\n12\n23\n'
INVALID = [
    ('x = json.decode("null")? x = x', 'linked_rebind_type'),
    ('x = json.decode("4")? x = 3', 'linked_rebind_type'),
    ('x = json.decode("4")? y = json.decode("5")? x = y println(y.as_int()?)',
     'unavailable_linked_binding'),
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
    with TemporaryDirectory(prefix='ku-sequence-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(PROGRAM, encoding='utf-8')
        for name, code in (('Iterate', 'linked_record_for_source'), ('Traverse', 'linked_rebind_type')):
            emit(root, args.previous, name, code)
            emit(root, tool, name)
        for part, code in INVALID:
            src.write_text('fn main():null! { ' + part + ' return ok(null) }\n', encoding='utf-8')
            emit(root, tool, 'main', code)
        binaries(root, args, PROGRAM, EXPECTED)
        print('JSON replacement, nested lookup, checked counts/arrays, move and cleanup')


if __name__ == '__main__':
    main()
