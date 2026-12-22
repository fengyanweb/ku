"""Iterate a checked integer field once, without changing array iteration."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''struct Size { count: int }
struct Batch { size: Size }
fn Count(&batch:Batch):null! {
    for i in batch.size.count {
        if (i == 1) continue
        if (i == 4) break
        println(i)
    }
    println(batch.size.count)
    return ok(null)
}
fn main():null! {
    a = Batch { size:Size { count:0 } }
    b = Batch { size:Size { count:6 } }
    Count(a)?
    Count(b)?
    return ok(null)
}
'''
ROWS = '''struct Batch { rows:[int] }
fn Rows(b:Batch):null! {
    for i in b.rows { println(i) }
    println(b.rows.len())
    return ok(null)
}
'''
SINGLE = '''struct Counter { n:int }
fn Single(value:Counter):null! {
    for i in value.n { println(i) }
    return ok(null)
}
'''


def main():
    if not __debug__:
        raise SystemExit('run without -O')
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--previous',type=Path,required=True)
    parser.add_argument('--ku',type=Path,required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    old=args.previous
    tool=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-field-count-') as folder:
        root=Path(folder)
        entry=root/'main.ku'
        (root/'modules.txt').write_text('main.ku\n')
        for body in [ROWS, ROWS.replace('[int]','[str]')]:
            entry.write_text(body)
            assert emit(root,old,'Rows')==emit(root,tool,'Rows')
        entry.write_text(PROGRAM)
        emit(root,tool,'Count','linked_record_for_source')
        owned=PROGRAM.replace('Count(&batch:', 'Count(batch:')
        for body,name in [(owned,'Count'),(SINGLE,'Single')]:
            entry.write_text(body)
            emit(root,old,name,'linked_record_for_source')
            _,code=emit(root,tool,name)
            assert code.count(b'invalid_int_count = true') == 1
        for src,reason in [(SINGLE.replace('n:int','n:bool'),'unsupported_linked_for'),
                           (SINGLE.replace('value.n','value.wrong'),'linked_unknown_field')]:
            entry.write_text(src)
            emit(root,tool,'Single',reason)
        binaries(root,args,owned,b'0\n0\n2\n3\n6\n')
        print('borrowed root rejected, nested owned and direct counts, 0/6, continue and break, array identity, invalid fields')


if __name__=='__main__':
    main()
