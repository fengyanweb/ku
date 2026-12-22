"""Check conversions and snapshot keys in the linked dictionary path."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse

from verify_finally_call import binaries
from verify_int_iteration import emit

RECORDS = '''struct Item { text:str n:int }
struct Box { items:[Item] }
'''
PROJECTION = RECORDS + '''fn Use(&b:Box):null! {
    slots = {}
    for i in b.items.len() {
        slots[b.items[i].text.clone()] = i
    }
    for i in b.items.len() {
        got = slots.get_or(b.items[i].text.clone(), 91).as_int()?
        println(got)
    }
    return ok(null)
}
fn main():null! {
    a = Item { text:"京" + "都", n:1 }
    b = Item { text:"", n:2 }
    c = Item { text:"京都", n:3 }
    box = Box { items:[a,b,c] }
    Use(box)?
    return ok(null)
}
'''
NUMERIC = '''fn Use(n:int):null! {
    slots = {}
    for i in n {
        slots[str(i)] = i
    }
    for i in n {
        got = slots.get_or(str(i), 91).as_int()?
        println(got)
    }
    return ok(null)
}
fn main():null! {
    Use(4)?
    Use(0)?
    return ok(null)
}
'''


def main():
    if not __debug__:
        raise SystemExit('requires assertions')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args = parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    tool=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-key-errors-') as tmp:
        root=Path(tmp)
        src=root/'main.ku'
        (root/'modules.txt').write_text('main.ku\n')
        for source, reason in [
            (PROJECTION.replace('text.clone()]','bad.clone()]'), 'linked_unknown_field'),
            (PROJECTION.replace('text.clone()]','n.clone()]'), 'unsupported_linked_read'),
            (PROJECTION.replace('text.clone()]','text]'), 'linked_dictionary_path'),
            (NUMERIC.replace('str(i)]','i]'), 'linked_dictionary_type'),
            (NUMERIC.replace('str(i)]','str(i,i)]'), 'linked_dictionary_operand'),
            (NUMERIC.replace('str(i)]','bad(i)]'), 'linked_dictionary_operand'),
            (NUMERIC.replace('    slots = {}','    str = 1\n    slots = {}'), 'linked_dictionary_operand'),
        ]:
            src.write_text(source)
            emit(root,tool,'Use',reason)
        print('invalid paths, conversions and shadowed builtin rejected',flush=True)
    for label,source,expected in [('indexed',PROJECTION,b'2\n1\n2\n'),('integer',NUMERIC,b'0\n1\n2\n3\n')]:
        with TemporaryDirectory(prefix='ku-keys-') as tmp:
            root=Path(tmp)
            src=root/'main.ku'
            (root/'modules.txt').write_text('main.ku\n')
            src.write_text(source)
            emit(root,args.previous,'Use','linked_dictionary_operand')
            emit(root,tool,'Use')
            binaries(root,args,source,expected)
            print(label,'use, hit, replacement and lifetime matched',flush=True)


if __name__=='__main__':
    main()
