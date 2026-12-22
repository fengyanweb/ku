"""Differential checks for a checked, positive, clipped cursor advance."""
import argparse
import re
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''fn Chunks(size:int): null! {
    offset = 0
    while (offset < size) {
        end = offset + 3
        if (end > size) end = size
        println(end)
        offset = end
    }
    return ok(null)
}
fn main():null! {
    Chunks(0)?
    Chunks(1)?
    Chunks(6)?
    Chunks(7)?
    return ok(null)
}
'''
OLD = '''fn Scan(size:int): null! {
    offset = 0
    while (offset < size) {
        println(offset)
        offset = offset + 2
    }
    return ok(null)
}
'''


def main():
    if not __debug__:
        raise SystemExit('requires assertions')
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--previous',type=Path,required=True)
    parser.add_argument('--ku',type=Path,required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    compiler=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='clipped-step-') as folder:
        root=Path(folder)
        (root/'modules.txt').write_text('main.ku\n')
        entry=root/'main.ku'
        entry.write_text(OLD)
        assert emit(root,compiler,'Scan')==emit(root,args.previous,'Scan')
        for stride in (1,3,8191):
            entry.write_text(PROGRAM.replace('+ 3','+ '+str(stride)))
            emit(root,args.previous,'Chunks','unsupported_linked_loop')
            _,code=emit(root,compiler,'Chunks')
            assert re.search(rb'ku_guard_try_add\([^,]+, INT64_C\('+str(stride).encode()+rb'\),',code), code[:512]
        for before,after in [
            ('+ 3','+ 0'),('+ 3','+ size'),('offset + 3','size + 3'),
            ('end > size','end < size'),('end = size','end = offset'),
            ('println(end)','end = offset'),('offset = end','offset = offset')
        ]:
            invalid=PROGRAM.replace(before,after)
            assert invalid!=PROGRAM
            entry.write_text(invalid)
            for tool in (args.previous,compiler):
                emit(root,tool,'Chunks','unsupported_linked_loop')
        binaries(root,args,PROGRAM,b'1\n3\n6\n3\n6\n7\n')
        print('checked clipped constants, 7 rejected variants, old loop identity, tails, empty and exact bounds')


if __name__=='__main__':
    main()
